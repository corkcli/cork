//! Cork's merge resolver: the conflicts git stops on that have one right
//! answer.
//!
//! Two branches that each add something at the same spot (an entry at the
//! top of a changelog, a route at the end of a table, a function after the
//! same one) are a conflict to git: both sides changed the same lines, and
//! it cannot tell that the answer is "keep both". Every pull request that
//! adds to such a list conflicts with the one merged before it, and someone
//! opens the file and keeps both by hand.
//!
//! Git runs `cork merge-file` (a merge driver) for every file both sides
//! changed. Git's own merge goes first, and whatever it settles stays
//! exactly as git made it. Where git stops on a conflict, Cork settles it
//! only when:
//!
//! - every side of it only added lines, so keeping both loses nothing;
//! - the two additions are different things: two functions of one name
//!   would be duplicate code, and that stays a conflict;
//! - the file still parses afterwards (Cork's parser, or JSON's), or is
//!   plain text (Markdown, a list of lines). Lockfiles never.
//!
//! Each addition is kept whole (a line-wise "keep both" would splice two
//! entries into one), and a list sorted by date stays sorted. Anything else
//! is git's own conflict, markers and all.
//!
//! Registered per clone, never in the repo: the clone's
//! `core.attributesFile` names Cork's attributes file (`* merge=cork`,
//! then the person's own global attributes, which come later and win), so a
//! repo's own `.gitattributes` merge settings still win too. Every merge git
//! makes there uses it: `git merge`, `rebase`, `pull`, `cherry-pick`,
//! `merge-tree` and Cork's landing; GitHub's merge button does not, which
//! is what branchwatch.rs is for. `cork merge off` takes it out everywhere.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::journal::{self, Hunk};
use crate::land::git;

/// Files bigger than this are git's alone.
const MAX_BYTES: usize = 2 * 1024 * 1024;
/// Past this many edits a side is one hunk (journal::diff).
const MAX_D: usize = 4000;
/// Merges Cork settled, kept for `cork merge`.
const LOG_KEEP: usize = 200;
/// The driver's name in git's config and the attributes file.
const DRIVER: &str = "cork";
const MARK: &str = "# Cork's merge resolver";

/// What Cork makes of one file both sides changed.
#[derive(Debug, PartialEq)]
pub enum Merged {
    /// no spot where both sides changed: the merge every tool would make
    Clean(String),
    /// both sides added at the same spot, and Cork kept both
    Kept(String),
    /// a spot both sides changed that only a person can settle; the lines
    /// it covers in ours (1-based, inclusive) when known
    Conflict(Option<(usize, usize)>),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Side {
    Ours,
    Theirs,
}

fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn line_keys(lines: &[&str]) -> Vec<u64> {
    journal::keys(&lines.iter().map(|l| l.as_bytes()).collect::<Vec<_>>())
}

/// The three-way merge, by lines, with git's rule for what conflicts: two
/// sides' changes that overlap or touch. Where both only inserted at the
/// same spot, both are kept (in the list's order) and checked.
pub fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Merged {
    if base.len().max(ours.len()).max(theirs.len()) > MAX_BYTES {
        return Merged::Conflict(None);
    }
    let (b, o, t) = (split(base), split(ours), split(theirs));
    let kb = line_keys(&b);
    let mut edits: Vec<(Side, Hunk)> = journal::diff(&kb, &line_keys(&o), MAX_D).into_iter().map(|h| (Side::Ours, h)).collect();
    edits.extend(journal::diff(&kb, &line_keys(&t), MAX_D).into_iter().map(|h| (Side::Theirs, h)));
    edits.sort_by_key(|(side, h)| (h.os, *side));

    let new_lines = |side: Side, h: &Hunk| -> String {
        let lines = if side == Side::Ours { &o } else { &t };
        lines[h.ns..h.ns + h.nl].concat()
    };
    let mut out = String::with_capacity(ours.len().max(theirs.len()));
    let mut at = 0; // next base line to copy
    let mut kept = false;
    let mut i = 0;
    while i < edits.len() {
        // a cluster: edits that overlap or touch, git's conflict rule
        let start = edits[i].1.os;
        let mut end = start + edits[i].1.ol;
        let mut j = i + 1;
        while j < edits.len() && edits[j].1.os <= end {
            end = end.max(edits[j].1.os + edits[j].1.ol);
            j += 1;
        }
        let cluster = &edits[i..j];
        out.push_str(&b[at..start].concat());
        let sides: Vec<Side> = cluster.iter().map(|(s, _)| *s).collect();
        if !sides.contains(&Side::Ours) || !sides.contains(&Side::Theirs) {
            // one side's change alone
            let mut cursor = start;
            for (side, h) in cluster {
                out.push_str(&b[cursor..h.os].concat());
                out.push_str(&new_lines(*side, h));
                cursor = h.os + h.ol;
            }
            out.push_str(&b[cursor..end].concat());
        } else {
            let text_of = |side: Side| -> String {
                let mut s = String::new();
                let mut cursor = start;
                for (_, h) in cluster.iter().filter(|(x, _)| *x == side) {
                    s.push_str(&b[cursor..h.os].concat());
                    s.push_str(&new_lines(side, h));
                    cursor = h.os + h.ol;
                }
                s.push_str(&b[cursor..end].concat());
                s
            };
            let (mine, other) = (text_of(Side::Ours), text_of(Side::Theirs));
            if mine == other {
                // the same change on both sides
                out.push_str(&mine);
            } else if cluster.len() == 2 && cluster.iter().all(|(_, h)| h.ol == 0) {
                // both inserted at one spot (pure insertions that touch are
                // at the same line): keep both, each whole
                let before = b[start.saturating_sub(40)..start].concat();
                let after = b[start..(start + 40).min(b.len())].concat();
                if ours_first(&mine, &other, &before, &after) {
                    out.push_str(&mine);
                    out.push_str(&other);
                } else {
                    out.push_str(&other);
                    out.push_str(&mine);
                }
                kept = true;
            } else {
                let (from, to) = ours_span(cluster);
                return Merged::Conflict(Some((from + 1, to.max(from + 1))));
            }
        }
        at = end;
        i = j;
    }
    out.push_str(&b[at..].concat());
    if !kept {
        return Merged::Clean(out);
    }
    if sound(path, base, ours, theirs, &out) { Merged::Kept(out) } else { Merged::Conflict(None) }
}

/// Where a conflict sits in ours: its edits' lines there (0-based start,
/// exclusive end), or the spot when ours only removed lines.
fn ours_span(cluster: &[(Side, Hunk)]) -> (usize, usize) {
    let ours: Vec<&Hunk> = cluster.iter().filter(|(s, _)| *s == Side::Ours).map(|(_, h)| h).collect();
    let from = ours.iter().map(|h| h.ns).min().unwrap_or(0);
    let to = ours.iter().map(|h| h.ns + h.nl).max().unwrap_or(from);
    (from, to)
}

fn date_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").expect("date pattern"))
}

/// Which addition goes first. A list of dated entries keeps its order:
/// newest first when the entry below the spot is older than both, oldest
/// first when the one above is. Otherwise ours, then theirs.
fn ours_first(mine: &str, other: &str, before: &str, after: &str) -> bool {
    let first = |text: &str| date_re().find(text).map(|m| m.as_str().to_string());
    let (Some(a), Some(b)) = (first(mine), first(other)) else { return true };
    if a == b {
        return true;
    }
    let low = a.clone().min(b.clone());
    if first(after).is_some_and(|next| next <= low) {
        return a > b;
    }
    if date_re().find_iter(before).last().is_some_and(|prev| prev.as_str() <= low.as_str()) {
        return a < b;
    }
    true
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rfind('.').map(|i| name[i..].to_ascii_lowercase()).unwrap_or_default()
}

/// Files whose lines another tool wrote and checks: a merged lockfile can
/// parse and still be wrong.
fn lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock") || name.ends_with("-lock.json") || name.ends_with("-lock.yaml") || name == "go.sum" || name == "npm-shrinkwrap.json"
}

const TEXT: &[&str] = &[".md", ".mdx", ".markdown", ".txt", ".rst", ".adoc", ".csv", ".tsv"];

/// Whether keeping both left a file as sound as the two sides were: it
/// parses where they did, and the two additions are not one thing twice.
fn sound(path: &str, base: &str, ours: &str, theirs: &str, merged: &str) -> bool {
    if lockfile(path) {
        return false;
    }
    if let Some(after) = cork_core::local::symbols(path, merged) {
        let parse = |text: &str| cork_core::local::symbols(path, text);
        let (b, o, t) = (parse(base), parse(ours), parse(theirs));
        let both_clean = o.as_ref().is_some_and(|p| p.clean) && t.as_ref().is_some_and(|p| p.clean);
        if both_clean && !after.clean {
            return false;
        }
        let names = |p: &Option<cork_core::local::LocalParse>| -> std::collections::BTreeSet<String> {
            p.as_ref().map(|p| p.symbols.iter().map(|s| s.name.clone()).collect()).unwrap_or_default()
        };
        let had = names(&b);
        let added_o: Vec<String> = names(&o).difference(&had).cloned().collect();
        let added_t = names(&t);
        // the same new name on both sides: duplicate code, a person's call
        return !added_o.iter().any(|n| added_t.contains(n));
    }
    let ext = extension(path);
    if ext == ".json" {
        let parses = |text: &str| serde_json::from_str::<Value>(text).is_ok();
        return parses(merged) || !(parses(ours) && parses(theirs));
    }
    TEXT.contains(&ext.as_str())
}

// ------------------------------------------------------------ the driver

/// `cork merge-file BASE OURS THEIRS MARKER PATH [BASE_NAME OURS_NAME
/// THEIRS_NAME]`, as git runs it (`%O %A %B %L %P %S %X %Y`). Writes the
/// merge into OURS; exits 0 when it is clean, 1 when a conflict is left.
pub fn driver(args: &[String], env: &Env) -> i32 {
    if args.len() < 5 {
        eprintln!("usage: cork merge-file BASE OURS THEIRS MARKER PATH (git runs this as a merge driver)");
        return 2;
    }
    let (base_file, ours_file, theirs_file, path) = (&args[0], &args[1], &args[2], &args[4]);
    let marker = args[3].parse::<usize>().unwrap_or(7).clamp(3, 64);
    // older gits pass %S %X %Y through unexpanded
    let label = |i: usize, fallback: &str| {
        args.get(i).filter(|l| !l.is_empty() && !l.starts_with('%')).cloned().unwrap_or_else(|| fallback.to_string())
    };
    let (base_name, ours_name, theirs_name) = (label(5, "base"), label(6, "ours"), label(7, "theirs"));

    // git's own merge first: whatever it settles stays exactly as git made it
    let mut command = Command::new("git");
    command.args(["merge-file", "-p", &format!("--marker-size={marker}")]);
    match git_style() {
        Some(style) => {
            command.arg(format!("--{style}"));
        }
        None => {}
    }
    command
        .args(["-L", &ours_name, "-L", &base_name, "-L", &theirs_name, ours_file, base_file, theirs_file])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let Ok(out) = command.output() else { return 1 };
    let conflicts = out.status.code().unwrap_or(-1);
    if conflicts < 0 {
        // an error (a binary file): ours stays, as git leaves it
        return 1;
    }
    if conflicts == 0 {
        return if std::fs::write(ours_file, &out.stdout).is_ok() { 0 } else { 1 };
    }
    let read = |file: &str| std::fs::read(file).ok().and_then(|b| String::from_utf8(b).ok());
    if let (Some(base), Some(ours), Some(theirs)) = (read(base_file), read(ours_file), read(theirs_file)) {
        if let Merged::Kept(text) = merge(path, &base, &ours, &theirs) {
            if std::fs::write(ours_file, text).is_ok() {
                log_kept(path, &ours_name, &theirs_name, env);
                return 0;
            }
        }
    }
    let _ = std::fs::write(ours_file, &out.stdout);
    1
}

/// The conflict style the person chose (`merge.conflictStyle`), for
/// `git merge-file`, which does not read it.
fn git_style() -> Option<&'static str> {
    let out = Command::new("git").args(["config", "--get", "merge.conflictStyle"]).stderr(Stdio::null()).output().ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "diff3" => Some("diff3"),
        "zdiff3" => Some("zdiff3"),
        _ => None,
    }
}

fn log_path(env: &Env) -> PathBuf {
    config::data_dir(env).join("merges.jsonl")
}

/// A merge Cork settled: in `merges.jsonl` (`cork merge` shows them), and
/// in `CORK_MERGE_LOG` when the run that started git asked (branchwatch).
fn log_kept(path: &str, ours: &str, theirs: &str, env: &Env) {
    let repo = std::env::current_dir().map(|d| d.to_string_lossy().to_string()).unwrap_or_default();
    let row = json!({"at": crate::journal::now_s(), "path": path, "ours": ours, "theirs": theirs, "repo": repo});
    let asked = config::get(env, "CORK_MERGE_LOG");
    if !asked.is_empty() {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(asked) {
            let _ = writeln!(file, "{path}");
        }
    }
    let log = log_path(env);
    let mut rows: Vec<String> = std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect();
    rows.push(row.to_string());
    let from = rows.len().saturating_sub(LOG_KEEP);
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&log, rows[from..].join("\n") + "\n");
}

// ------------------------------------------------------------ registration

fn settings_path(env: &Env) -> PathBuf {
    config::data_dir(env).join("merge.json")
}

/// Off by `cork merge off` (every repo on the machine) or `CORK_MERGE=0`.
pub fn is_on(env: &Env) -> bool {
    !matches!(config::get(env, "CORK_MERGE"), "0" | "off" | "false") && config::load_json(&settings_path(env)).get("off").and_then(Value::as_bool) != Some(true)
}

/// Cork's attributes file: `* merge=cork`, then the person's own global
/// attributes (later lines win), which a clone's `core.attributesFile`
/// would otherwise stop reading.
pub fn attributes_path(env: &Env) -> PathBuf {
    config::data_dir(env).join("git").join("attributes")
}

fn global_attributes(env: &Env) -> String {
    let named = Command::new("git")
        .args(["config", "--global", "--get", "core.attributesFile"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let home = crate::check::home(env);
    let path = if named.is_empty() {
        let xdg = config::get(env, "XDG_CONFIG_HOME");
        let dir = if xdg.is_empty() { Path::new(&home).join(".config") } else { PathBuf::from(xdg) };
        dir.join("git").join("attributes")
    } else if let Some(rest) = named.strip_prefix("~/") {
        Path::new(&home).join(rest)
    } else {
        PathBuf::from(named)
    };
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The program git runs: the installed `cork`, else this one when it is a
/// cork build (a checkout's own binary, the tests).
fn program(env: &Env) -> Option<PathBuf> {
    let installed = crate::machine::program_path(env);
    if installed.is_file() {
        return Some(installed);
    }
    let me = std::env::current_exe().ok()?;
    let stem = me.file_stem()?.to_string_lossy().to_string();
    matches!(stem.as_str(), "cork" | "cork-hook" | "collide" | "collide-hook").then_some(me)
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

/// The driver line: Cork when its program is there, git's own merge when it
/// is not (an uninstalled cork never leaves merges broken).
fn driver_line(program: &Path) -> String {
    let p = quote(program);
    format!("test -x {p} && exec {p} merge-file %O %A %B %L %P %S %X %Y; exec git merge-file --marker-size=%L %A %O %B")
}

fn local_config(root: &Path, key: &str) -> String {
    git(root, &["config", "--local", "--get", key], 10).1.trim().to_string()
}

fn set_local(root: &Path, key: &str, value: &str) -> bool {
    local_config(root, key) == value || git(root, &["config", "--local", key, value], 10).0
}

/// Register the resolver in this clone (and its worktrees), when it is on.
/// A clone whose `core.attributesFile` someone else set is left alone.
/// Returns whether it is registered.
pub fn ensure(root: &Path, env: &Env) -> bool {
    if !is_on(env) {
        remove(root, env);
        return false;
    }
    let Some(program) = program(env) else { return false };
    let attributes = attributes_path(env);
    let current = local_config(root, "core.attributesFile");
    if !current.is_empty() && Path::new(&current) != attributes {
        return false;
    }
    let wanted = format!("{MARK}: two branches' additions at one spot are both kept (cork merge off removes it)\n* merge={DRIVER}\n\n{}", global_attributes(env));
    if std::fs::read_to_string(&attributes).ok().as_deref() != Some(wanted.as_str()) {
        if let Some(dir) = attributes.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&attributes, &wanted).is_err() {
            return false;
        }
    }
    let ok = set_local(root, &format!("merge.{DRIVER}.name"), "Cork: keep both sides' additions")
        && set_local(root, &format!("merge.{DRIVER}.driver"), &driver_line(&program))
        && set_local(root, "core.attributesFile", &attributes.to_string_lossy());
    if ok {
        remember_repo(root, env);
    }
    ok
}

/// Take the resolver out of this clone (only what Cork put there).
pub fn remove(root: &Path, env: &Env) {
    if Path::new(&local_config(root, "core.attributesFile")) == attributes_path(env) {
        git(root, &["config", "--local", "--unset", "core.attributesFile"], 10);
    }
    git(root, &["config", "--local", "--remove-section", &format!("merge.{DRIVER}")], 10);
}

fn remember_repo(root: &Path, env: &Env) {
    let common = common_dir(root);
    let path = settings_path(env);
    let mut settings = config::load_json(&path);
    let repos = settings.get("repos").and_then(Value::as_array).cloned().unwrap_or_default();
    if repos.iter().any(|r| r.as_str() == Some(common.as_str())) {
        return;
    }
    let mut repos: Vec<Value> = repos.into_iter().rev().take(499).collect::<Vec<_>>().into_iter().rev().collect();
    repos.push(json!(common));
    settings["repos"] = json!(repos);
    let _ = std::fs::write(&path, settings.to_string());
}

/// The clone's shared git folder (worktrees share one config).
pub(crate) fn common_dir(root: &Path) -> String {
    let dir = git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"], 10).1.trim().to_string();
    if dir.is_empty() { root.to_string_lossy().to_string() } else { dir }
}

/// Every clone the resolver was registered in: `cork merge off` and
/// `cork uninstall` take it out of each.
pub fn remove_everywhere(env: &Env) {
    let settings = config::load_json(&settings_path(env));
    for repo in settings.get("repos").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        let dir = Path::new(repo);
        // a clone's .git folder (or a bare one): git runs in its work tree's parent
        let work = if dir.file_name().is_some_and(|n| n == ".git") { dir.parent().unwrap_or(dir) } else { dir };
        if work.exists() {
            remove(work, env);
        }
    }
}

// ------------------------------------------------------------ cork merge

/// The repo the command runs in, by git (Cork need not be set up in it).
pub(crate) fn repo_here() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let top = git(&cwd, &["rev-parse", "--show-toplevel"], 10).1.trim().to_string();
    (!top.is_empty()).then(|| PathBuf::from(top))
}

/// `cork merge [on|off]`: whether git's merges on this machine keep both
/// sides' additions, and the last ones Cork settled.
pub fn command(args: &[String], env: &Env) -> i32 {
    let path = settings_path(env);
    let mut settings = config::load_json(&path);
    let root = repo_here();
    match args.first().map(String::as_str) {
        Some("off") => {
            settings["off"] = json!(true);
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, settings.to_string());
            remove_everywhere(env);
            if let Some(root) = &root {
                remove(root, env);
            }
            println!("Cork's merge resolver is off on this machine: git stops on every conflict again. `cork merge on` brings it back.");
            return 0;
        }
        Some("on") => {
            if let Some(map) = settings.as_object_mut() {
                map.remove("off");
            }
            let _ = std::fs::write(&path, settings.to_string());
        }
        Some(other) if other != "status" => {
            eprintln!("usage: cork merge [on|off|status]");
            return 2;
        }
        _ => {}
    }
    let here = match &root {
        Some(root) if ensure(root, env) => "on in this repo",
        Some(_) if !is_on(env) => "off (`cork merge on` turns it on)",
        Some(_) => "not set up in this repo (its core.attributesFile is someone else's, or cork is not installed)",
        None => "on (run it in a repo to set that repo up)",
    };
    println!("Cork's merge resolver: {here}.");
    println!(
        "When two branches each add at the same spot (an entry at the top of a changelog, a function after the same one), \
git's merges keep both instead of stopping, once the file still parses and the two are not the same thing twice. \
Anything else stays git's conflict."
    );
    let rows: Vec<Value> = std::fs::read_to_string(log_path(env))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if !rows.is_empty() {
        println!("\nSettled lately:");
        for row in rows.iter().rev().take(8) {
            let text = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let ago = crate::journal::now_s() - row.get("at").and_then(Value::as_f64).unwrap_or(0.0);
            println!("  {} ({} with {}), {}", text("path"), text("ours"), text("theirs"), crate::score::ago(ago));
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "export const ENTRIES = [\n  {\n    id: \"2026-12-19-rooms\",\n    date: \"2026-12-19\",\n  },\n];\n";

    fn entry(id: &str, date: &str) -> String {
        format!("  {{\n    id: \"{id}\",\n    date: \"{date}\",\n  }},\n")
    }

    fn with(entries: &[String]) -> String {
        BASE.replacen("export const ENTRIES = [\n", &format!("export const ENTRIES = [\n{}", entries.concat()), 1)
    }

    #[test]
    fn two_entries_added_at_the_top_of_a_list_are_both_kept_whole_newest_first() {
        let score = entry("2026-12-21-cork-score", "2026-12-21");
        let pq = entry("2026-12-20-post-quantum", "2026-12-20");
        let want = with(&[score.clone(), pq.clone()]);
        // whichever side is ours, the list stays sorted
        assert_eq!(merge("entries.ts", BASE, &with(&[score.clone()]), &with(&[pq.clone()])), Merged::Kept(want.clone()));
        assert_eq!(merge("entries.ts", BASE, &with(&[pq]), &with(&[score])), Merged::Kept(want));
    }

    #[test]
    fn a_list_sorted_oldest_first_stays_so() {
        let base = "# Log\n\n- 2026-12-01 first\n";
        let ours = format!("{base}- 2026-12-21 ours\n");
        let theirs = format!("{base}- 2026-12-20 theirs\n");
        assert_eq!(merge("log.md", base, &ours, &theirs), Merged::Kept(format!("{base}- 2026-12-20 theirs\n- 2026-12-21 ours\n")));
    }

    #[test]
    fn two_new_functions_after_the_same_one_are_both_kept_and_still_parse() {
        let base = "def a():\n    return 1\n";
        let ours = format!("{base}\n\ndef b():\n    return 2\n");
        let theirs = format!("{base}\n\ndef c():\n    return 3\n");
        let Merged::Kept(text) = merge("lib.py", base, &ours, &theirs) else { panic!("not kept") };
        assert_eq!(text, format!("{base}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n"));
        assert!(cork_core::local::symbols("lib.py", &text).unwrap().clean);
    }

    #[test]
    fn the_same_new_name_on_both_sides_is_duplicate_code_and_stays_a_conflict() {
        let base = "def a():\n    return 1\n";
        let ours = format!("{base}\n\ndef b():\n    return 2\n");
        let theirs = format!("{base}\n\ndef b():\n    return 20\n");
        assert_eq!(merge("lib.py", base, &ours, &theirs), Merged::Conflict(None));
    }

    #[test]
    fn both_sides_changing_one_line_is_a_conflict_with_where_it_is() {
        let base = "a\nb\nc\n";
        assert_eq!(merge("x.txt", base, "a\nB1\nc\n", "a\nB2\nc\n"), Merged::Conflict(Some((2, 2))));
    }

    #[test]
    fn changes_apart_merge_as_git_would_and_the_same_change_once() {
        let base = "a\nb\nc\nd\ne\n";
        assert_eq!(merge("x.txt", base, "A\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n"), Merged::Clean("A\nb\nc\nd\nE\n".into()));
        assert_eq!(merge("x.txt", base, "a\nb\nC\nd\ne\n", "a\nb\nC\nd\ne\n"), Merged::Clean("a\nb\nC\nd\ne\n".into()));
    }

    #[test]
    fn an_addition_beside_a_change_is_left_to_a_person() {
        // touching edits are a conflict to git: an insertion just before a
        // line the other side changed is not a pure both-added spot
        let base = "a\nb\nc\n";
        assert!(matches!(merge("x.txt", base, "a\nnew\nb\nc\n", "a\nB\nc\n"), Merged::Conflict(_)));
    }

    #[test]
    fn json_must_still_parse_and_lockfiles_are_never_merged() {
        let base = "[\n  1\n]\n";
        // a line each after `[`: kept, it reads `[ 2, 3, 1 ]`... only if it parses
        assert_eq!(merge("list.json", base, "[\n  2,\n  1\n]\n", "[\n  3,\n  1\n]\n"), Merged::Kept("[\n  2,\n  3,\n  1\n]\n".into()));
        // the same insertions without commas would not parse: a conflict
        assert_eq!(merge("list.json", "[\n]\n", "[\n  2\n]\n", "[\n  3\n]\n"), Merged::Conflict(None));
        assert_eq!(merge("Cargo.lock", "a\n", "a\nb\n", "a\nc\n"), Merged::Conflict(None));
        assert_eq!(merge("package-lock.json", "[\n]\n", "[\n 1,\n]\n", "[\n 2,\n]\n"), Merged::Conflict(None));
    }

    #[test]
    fn a_file_cork_cannot_check_stays_gits() {
        assert_eq!(merge("deploy.yaml", "a:\n", "a:\n  - x\n", "a:\n  - y\n"), Merged::Conflict(None));
    }

    #[test]
    fn crlf_lines_are_kept_as_they_are() {
        let base = "# T\r\n\r\n- old\r\n";
        let ours = "# T\r\n\r\n- ours\r\n- old\r\n";
        let theirs = "# T\r\n\r\n- theirs\r\n- old\r\n";
        assert_eq!(merge("t.md", base, ours, theirs), Merged::Kept("# T\r\n\r\n- ours\r\n- theirs\r\n- old\r\n".into()));
    }

    #[test]
    fn the_driver_line_falls_back_to_gits_own_merge_without_cork() {
        let line = driver_line(Path::new("/Users/o'neil/.cork/bin/cork"));
        assert!(line.starts_with("test -x '/Users/o'\\''neil/.cork/bin/cork' && exec "), "{line}");
        assert!(line.ends_with("; exec git merge-file --marker-size=%L %A %O %B"), "{line}");
    }
}
