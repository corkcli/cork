//! Compiler-exact links from a SCIP index (the server's half is exact.rs).
//!
//! A language's indexer (`scip-typescript index`, `scip-python index`,
//! `rust-analyzer scip .`, `scip-java index`, `scip-go`, `scip-clang`,
//! `scip-ruby`, `scip-dotnet index`) writes `index.scip`: every definition
//! and reference the compiler resolved. Read here, on this machine, and
//! mapped onto the symbols Cork's own parser sees in each file: for each
//! symbol, the symbols it references, by path and name. Only those names
//! leave the machine, never a line of the file.
//!
//! `cork scip [index.scip]` sends it; the session-start index sends a repo's
//! `index.scip` by itself whenever it is newer than the last one sent.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::http;

/// Files one upload carries.
const BATCH_FILES: usize = 200;
/// Largest index read, and largest source file mapped.
const MAX_INDEX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

// ------------------------------------------------------------ the wire format

/// A protobuf reader for the few SCIP fields this needs.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Other,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.buf.get(self.pos)?;
            self.pos += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// The next (field number, value), `None` at the end or on a malformed
    /// message.
    fn next(&mut self) -> Option<(u64, Field<'a>)> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let tag = self.varint()?;
        let field = match tag & 7 {
            0 => Field::Varint(self.varint()?),
            1 => {
                self.pos = self.pos.checked_add(8).filter(|p| *p <= self.buf.len())?;
                Field::Other
            }
            2 => {
                let len = usize::try_from(self.varint()?).ok()?;
                let end = self.pos.checked_add(len).filter(|e| *e <= self.buf.len())?;
                let bytes = &self.buf[self.pos..end];
                self.pos = end;
                Field::Bytes(bytes)
            }
            5 => {
                self.pos = self.pos.checked_add(4).filter(|p| *p <= self.buf.len())?;
                Field::Other
            }
            _ => return None,
        };
        Some((tag >> 3, field))
    }
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// One occurrence: the 0-based line it starts on, the symbol, and whether
/// it is the symbol's definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub line: u32,
    pub symbol: String,
    pub definition: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Document {
    pub path: String,
    pub occurrences: Vec<Occurrence>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Index {
    pub tool: String,
    pub project_root: String,
    pub documents: Vec<Document>,
}

fn occurrence(bytes: &[u8]) -> Option<Occurrence> {
    let mut reader = Reader::new(bytes);
    let (mut line, mut symbol, mut roles) = (None, String::new(), 0u64);
    while let Some((number, field)) = reader.next() {
        match (number, field) {
            // range: packed, or one varint per element from an older writer
            (1, Field::Bytes(packed)) if line.is_none() => line = Reader::new(packed).varint(),
            (1, Field::Varint(v)) if line.is_none() => line = Some(v),
            (2, Field::Bytes(b)) => symbol = text_of(b),
            (3, Field::Varint(v)) => roles = v,
            _ => {}
        }
    }
    // a local (a parameter, a variable) never leaves its symbol
    if symbol.is_empty() || symbol.starts_with("local ") {
        return None;
    }
    Some(Occurrence { line: u32::try_from(line?).ok()?, symbol, definition: roles & 1 == 1 })
}

fn document(bytes: &[u8]) -> Document {
    let mut doc = Document::default();
    let mut reader = Reader::new(bytes);
    while let Some((number, field)) = reader.next() {
        match (number, field) {
            (1, Field::Bytes(b)) => doc.path = text_of(b),
            (2, Field::Bytes(b)) => doc.occurrences.extend(occurrence(b)),
            _ => {}
        }
    }
    doc
}

/// An `index.scip`, read for its documents' occurrences.
pub fn decode(bytes: &[u8]) -> Index {
    let mut index = Index::default();
    let mut reader = Reader::new(bytes);
    while let Some((number, field)) = reader.next() {
        match (number, field) {
            (1, Field::Bytes(meta)) => {
                let mut m = Reader::new(meta);
                while let Some((n, f)) = m.next() {
                    match (n, f) {
                        (2, Field::Bytes(tool)) => {
                            let mut t = Reader::new(tool);
                            let mut parts: Vec<String> = Vec::new();
                            while let Some((tn, tf)) = t.next() {
                                if let (1 | 2, Field::Bytes(b)) = (tn, tf) {
                                    parts.push(text_of(b));
                                }
                            }
                            index.tool = parts.join(" ");
                        }
                        (3, Field::Bytes(root)) => index.project_root = text_of(root),
                        _ => {}
                    }
                }
            }
            (2, Field::Bytes(b)) => {
                let doc = document(b);
                if !doc.path.is_empty() {
                    index.documents.push(doc);
                }
            }
            _ => {}
        }
    }
    index
}

// ------------------------------------------------------------ onto Cork's symbols

/// The name a SCIP symbol's last descriptor gives: `…tax/compute_tax().`
/// is `compute_tax`, `…/Order#` is `Order`, `…Snapshot#predecessors().`
/// is `predecessors`.
pub fn descriptor_name(symbol: &str) -> String {
    let mut s = symbol.trim_end_matches(['.', '#', '/', '!', ':']);
    if s.ends_with(')') {
        if let Some(open) = s.rfind('(') {
            s = &s[..open];
        }
    }
    if s.ends_with(']') {
        if let Some(open) = s.rfind('[') {
            s = &s[..open];
        }
    }
    if let Some(stripped) = s.strip_suffix('`') {
        if let Some(open) = stripped.rfind('`') {
            return stripped[open + 1..].to_string();
        }
    }
    s.rsplit(['/', '#', '.', ' ', '(', '[']).next().unwrap_or(s).to_string()
}

fn bare(name: &str) -> &str {
    cork_core::local::bare_name(name)
}

/// A file's symbols as (name, first line, last line), 1-based.
type Spans = Vec<(String, u32, u32)>;

/// The innermost symbol whose lines hold `line` (1-based), and its name
/// matches `named` when given.
fn innermost<'a>(spans: &'a Spans, line: u32, named: Option<&str>) -> Option<&'a str> {
    spans
        .iter()
        .filter(|(name, from, to)| *from <= line && line <= *to && named.is_none_or(|n| bare(name) == n))
        .min_by_key(|(_, from, to)| to - from)
        .map(|(name, _, _)| name.as_str())
}

/// For each file the index covers and Cork can parse, each symbol's
/// references to other symbols: `path -> symbol -> {(path, symbol)}`. Every
/// symbol of a covered file is listed, with no references when it has none:
/// the compiler looked, and that is what it found. A file changed since the
/// index was written is left out: its lines no longer match.
pub fn links(index: &Index, prefix: &str, root: &Path, written: Option<std::time::SystemTime>) -> BTreeMap<String, BTreeMap<String, BTreeSet<(String, String)>>> {
    let rel = |path: &str| if prefix.is_empty() { path.to_string() } else { format!("{prefix}/{path}") };
    let mut spans: HashMap<String, Option<Spans>> = HashMap::new();
    let mut spans_of = |path: &str| -> Option<Spans> {
        spans.entry(path.to_string()).or_insert_with(|| {
            let full = root.join(path);
            let meta = std::fs::metadata(&full).ok()?;
            if meta.len() > MAX_FILE_BYTES || written.zip(meta.modified().ok()).is_some_and(|(w, m)| m > w) {
                return None;
            }
            let content = std::fs::read_to_string(&full).ok()?;
            let parsed = cork_core::local::symbols(path, &content)?;
            parsed.clean.then(|| parsed.symbols.into_iter().map(|s| (s.name, s.span.0, s.span.1)).collect())
        }).clone()
    };
    // where each symbol is defined, as Cork names it
    let mut defined: HashMap<&str, (String, String)> = HashMap::new();
    for doc in &index.documents {
        let path = rel(&doc.path);
        let Some(file) = spans_of(&path) else { continue };
        for occ in doc.occurrences.iter().filter(|o| o.definition) {
            let wanted = descriptor_name(&occ.symbol);
            if let Some(name) = innermost(&file, occ.line + 1, Some(&wanted)) {
                defined.entry(occ.symbol.as_str()).or_insert_with(|| (path.clone(), name.to_string()));
            }
        }
    }
    let mut out: BTreeMap<String, BTreeMap<String, BTreeSet<(String, String)>>> = BTreeMap::new();
    for doc in &index.documents {
        let path = rel(&doc.path);
        let Some(file) = spans_of(&path) else { continue };
        let entry = out.entry(path.clone()).or_default();
        for (name, _, _) in &file {
            entry.entry(name.clone()).or_default();
        }
        for occ in doc.occurrences.iter().filter(|o| !o.definition) {
            let Some(target) = defined.get(occ.symbol.as_str()) else { continue };
            let from = innermost(&file, occ.line + 1, None).unwrap_or("");
            if from.is_empty() || (target.0 == path && target.1 == from) {
                continue;
            }
            entry.entry(from.to_string()).or_default().insert(target.clone());
        }
    }
    out
}

/// The repo-relative folder an index's paths are relative to: its project
/// root under the repo root ("" when they are the same, or it lies outside).
fn prefix_of(project_root: &str, root: &Path) -> String {
    let given = project_root.strip_prefix("file://").unwrap_or(project_root);
    if given.is_empty() {
        return String::new();
    }
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(Path::new(given))
        .strip_prefix(canon(root))
        .map(|p| p.to_string_lossy().replace('\\', "/").trim_matches('/').to_string())
        .unwrap_or_default()
}

/// What `send` did: files linked, references, files the server skipped.
#[derive(Debug, Default, PartialEq)]
pub struct Sent {
    pub files: usize,
    pub references: usize,
    pub skipped: usize,
    pub tool: String,
}

/// Read `index_path`, map it onto the repo at `root` and send it.
pub fn send(index_path: &Path, root: &Path, cfg: &config::Config, budget: Duration) -> Result<Sent, String> {
    let meta = std::fs::metadata(index_path).map_err(|e| format!("cannot read {}: {e}", index_path.display()))?;
    if meta.len() > MAX_INDEX_BYTES {
        return Err(format!("{} is over {} MB", index_path.display(), MAX_INDEX_BYTES / 1024 / 1024));
    }
    let bytes = std::fs::read(index_path).map_err(|e| format!("cannot read {}: {e}", index_path.display()))?;
    let index = decode(&bytes);
    if index.documents.is_empty() {
        return Err(format!("{} holds no documents: is it a SCIP index?", index_path.display()));
    }
    let prefix = prefix_of(&index.project_root, root);
    let linked = links(&index, &prefix, root, meta.modified().ok());
    let started = std::time::Instant::now();
    let mut sent = Sent { tool: index.tool.clone(), ..Sent::default() };
    let files: Vec<Value> = linked
        .into_iter()
        .map(|(path, symbols)| {
            let exact: serde_json::Map<String, Value> = symbols
                .into_iter()
                .map(|(symbol, refs)| (symbol, json!(refs.into_iter().map(|(p, s)| json!([p, s])).collect::<Vec<_>>())))
                .collect();
            json!({"path": path, "exact": exact})
        })
        .collect();
    for batch in files.chunks(BATCH_FILES) {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let payload = json!({"repo_id": cfg.repo_id, "tool": index.tool, "files": batch});
        let answer = http::post(&cfg.server, "/graph/exact", &cfg.token, "cork-scip/1", &payload, remaining.min(Duration::from_secs(60)))
            .map_err(|_| "Cork's server did not answer (offline, or the sign-in expired: run `cork login`)".to_string())?;
        let count = |k: &str| answer.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
        sent.files += count("linked");
        sent.references += count("references");
        sent.skipped += count("skipped");
    }
    Ok(sent)
}

fn state_path(root: &Path, env: &Env, cfg: &config::Config) -> PathBuf {
    let index = crate::report::index_state_path(root, env, &cfg.server, &cfg.repo_id);
    index.with_extension("scip.json")
}

/// At session start: the repo's `index.scip`, when it is newer than the
/// last one sent. Quiet: the index line says what happened.
pub fn send_if_new(root: &Path, cfg: &config::Config, env: &Env, budget: Duration) -> Option<Sent> {
    let index_path = root.join("index.scip");
    let modified = std::fs::metadata(&index_path).ok()?.modified().ok()?;
    let stamp = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
    let state = state_path(root, env, cfg);
    if config::load_json(&state).get("mtime").and_then(Value::as_f64) == Some(stamp) {
        return None;
    }
    let sent = send(&index_path, root, cfg, budget).ok()?;
    crate::report::save_json(&state, &json!({"mtime": stamp, "files": sent.files, "references": sent.references}));
    Some(sent)
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `cork scip [index.scip]`: send a SCIP index's links for this repo.
pub fn command(args: &[String], env: &Env) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let Some(root) = config::find_repo_root(&[Some(cwd.clone())]) else {
        eprintln!("cork scip: run it inside a git repository");
        return 1;
    };
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("cork scip [path/to/index.scip]\n\nSends the compiler's links from a SCIP index (default: index.scip at the repo root) to Cork,\n\
so the code graph links this repo the way the compiler does. Write one with your language's indexer:\n\
  scip-typescript index    scip-python index    rust-analyzer scip .    scip-java index\n\
  scip-go                  scip-clang           scip-ruby               scip-dotnet index\n\
Only names leave this machine. Once index.scip exists, each session start sends it again when it is newer.");
        return 0;
    }
    let given = args.iter().find(|a| !a.starts_with('-')).map(PathBuf::from);
    let index_path = given.map(|p| if p.is_absolute() { p } else { cwd.join(p) }).unwrap_or_else(|| root.join("index.scip"));
    let cfg = config::config(Some(&root), env);
    if !cfg.usable() {
        eprintln!("cork scip: this repo is not set up with Cork yet (run `cork install`)");
        return 1;
    }
    match send(&index_path, &root, &cfg, Duration::from_secs(300)) {
        Ok(sent) => {
            let by = if sent.tool.is_empty() { String::new() } else { format!(" ({})", sent.tool) };
            println!("Cork: compiler-exact links from {}{by}: {} reference(s) in {} file(s). The code graph uses them in place of name matches there.",
                index_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                thousands(sent.references), thousands(sent.files));
            if sent.skipped > 0 {
                println!("{} file(s) are not in Cork's map yet; the next session start indexes them, and the next `cork scip` links them.", sent.skipped);
            }
            if let Ok(meta) = std::fs::metadata(&index_path) {
                if let Some(stamp) = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()) {
                    crate::report::save_json(&state_path(&root, env, &cfg), &json!({"mtime": stamp.as_secs_f64(), "files": sent.files, "references": sent.references}));
                }
            }
            0
        }
        Err(why) => {
            eprintln!("cork scip: {why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    fn bytes_field(number: u64, body: &[u8], out: &mut Vec<u8>) {
        varint(number << 3 | 2, out);
        varint(body.len() as u64, out);
        out.extend_from_slice(body);
    }

    fn occ(line: u64, symbol: &str, def: bool) -> Vec<u8> {
        let mut range = Vec::new();
        for v in [line, 4, 12] {
            varint(v, &mut range);
        }
        let mut out = Vec::new();
        bytes_field(1, &range, &mut out);
        bytes_field(2, symbol.as_bytes(), &mut out);
        if def {
            varint(3 << 3, &mut out);
            varint(1, &mut out);
        }
        out
    }

    fn doc(path: &str, occs: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        bytes_field(1, path.as_bytes(), &mut out);
        for o in occs {
            bytes_field(2, o, &mut out);
        }
        out
    }

    const TAX: &str = "scip-python python shop 0.1 tax/compute_tax().";
    const OTHER: &str = "scip-python python shop 0.1 cache/compute_tax().";

    fn index() -> Vec<u8> {
        let mut tool = Vec::new();
        bytes_field(1, b"scip-python", &mut tool);
        bytes_field(2, b"0.6.0", &mut tool);
        let mut meta = Vec::new();
        bytes_field(2, &tool, &mut meta);
        let mut out = Vec::new();
        bytes_field(1, &meta, &mut out);
        bytes_field(2, &doc("tax.py", &[occ(0, TAX, true)]), &mut out);
        bytes_field(2, &doc("cache.py", &[occ(0, OTHER, true)]), &mut out);
        // billing calls tax's compute_tax on line 6 (0-based 5); a local is ignored
        bytes_field(2, &doc("billing.py", &[occ(0, TAX, false), occ(5, TAX, false), occ(4, "local 3", false)]), &mut out);
        out
    }

    #[test]
    fn an_index_is_read_for_its_documents_and_occurrences() {
        let read = decode(&index());
        assert_eq!(read.tool, "scip-python 0.6.0");
        assert_eq!(read.documents.len(), 3);
        assert_eq!(read.documents[2].occurrences, vec![
            Occurrence { line: 0, symbol: TAX.into(), definition: false },
            Occurrence { line: 5, symbol: TAX.into(), definition: false },
        ]);
        assert_eq!(decode(b"not an index at all").documents.len(), 0, "garbage reads as nothing");
    }

    #[test]
    fn a_descriptor_names_what_cork_calls_the_symbol() {
        assert_eq!(descriptor_name(TAX), "compute_tax");
        assert_eq!(descriptor_name("scip-typescript npm app 1.0 src/`billing.ts`/Order#"), "Order");
        assert_eq!(descriptor_name("rust-analyzer cargo cork 0.1 graphview/Snapshot#predecessors()."), "predecessors");
        assert_eq!(descriptor_name("scip-go gomod x v1 `x/y`/Fetch(+1)."), "Fetch");
        assert_eq!(descriptor_name("scip-python python shop 0.1 `tax.rates`/RATE."), "RATE");
    }

    #[test]
    fn references_map_onto_the_symbols_that_make_them() {
        let dir = std::env::temp_dir().join(format!("cork-scip-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("tax.py"), "def compute_tax(amount, rate):\n    return round(amount * rate, 2)\n").unwrap();
        std::fs::write(dir.join("cache.py"), "def compute_tax(key):\n    return key\n").unwrap();
        std::fs::write(dir.join("billing.py"),
            "from tax import compute_tax\n\n\ndef invoice_total(lines):\n    subtotal = sum(lines)\n    return subtotal + compute_tax(subtotal, 0.2)\n").unwrap();
        let found = links(&decode(&index()), "", &dir, None);
        let billing = &found["billing.py"];
        // the import at the top is the module's, not a symbol's; the call is invoice_total's
        assert_eq!(billing["invoice_total"], BTreeSet::from([("tax.py".to_string(), "compute_tax".to_string())]), "{found:?}");
        assert!(found["cache.py"]["compute_tax"].is_empty(), "covered, references nothing");
        assert!(!billing.contains_key(""), "{billing:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
