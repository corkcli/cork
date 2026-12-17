//! What this machine's agents spent, and where they ran into each other,
//! read from their own transcripts: what Cork can show at install, before
//! it has done anything. `cork history`; the installers run `--scan` while
//! they install (its progress lines are the install's) and `--summary` once
//! the machine is corked in.
//!
//! Read on this machine only: nothing is sent. Claude Code's transcripts
//! (`~/.claude/projects/<project>/<session>.jsonl`, each session's
//! subagents in `<session>/subagents/`) and Codex's rollouts
//! (`~/.codex/sessions/...`) from the last 30 days, one pass over each file:
//!
//! - spend: each API message's usage once, read the way billing reads it
//!   (transcript.rs), priced at the providers' list prices (cork-core's
//!   pricing table). A subscription pays otherwise; this is what the tokens
//!   are worth.
//! - edits: Claude Code's Edit, Write, MultiEdit and NotebookEdit calls and
//!   Codex's patches, by repo and file, with their times.
//! - with Cork or without: a session Cork's hooks briefed carries a
//!   `hook_success` line with Cork's briefing in its transcript.
//!
//! From those, facts: what was spent and on which models, how many sessions
//! ran alongside another in the same repo, how often two sessions edited one
//! file within 30 minutes, and what code-changing sessions spent before
//! their first edit. Then either an estimate, said to be one (Cork's
//! benchmarks applied to that spend), or, once enough sessions ran with Cork
//! and enough without, the two measured against each other. The sessions
//! without Cork are kept (`baseline.json`) so the comparison outlives the
//! transcripts, which Claude Code deletes after a month.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cork_core::pricing;
use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::machine::Paint;
use crate::transcript::{self, Beat, Ultra};

/// How far back the scan reads.
const DAYS: f64 = 30.0;
/// Two sessions editing one file this close together overlapped.
const OVERLAP_S: f64 = 1800.0;
/// The slices concurrency is counted in: two sessions at work in the same
/// ten minutes of the same repo ran in parallel.
const SLOT_S: f64 = 600.0;
/// The installers' scan stops here and says what it read.
const INSTALL_BUDGET: Duration = Duration::from_secs(180);
/// Agent hours each side needs before with and without Cork are compared:
/// less than this and one long task decides the answer.
const MIN_HOURS: f64 = 10.0;
/// Cork's benchmarks (https://corkcli.com/benchmarks): total tokens with
/// Cork against without, one agent and sixteen.
const SAVED_ONE: f64 = 0.24;
const SAVED_SIXTEEN: f64 = 0.47;

const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];
const PATCH_MARKS: [&str; 3] = ["*** Update File: ", "*** Add File: ", "*** Delete File: "];

/// One agent session: its main transcript and its subagents'.
#[derive(Debug, Default, Clone)]
struct Session {
    tool: &'static str,
    /// the repo's main checkout, and the checkout the session worked in
    repo: String,
    root: String,
    with_cork: bool,
    active_s: f64,
    usd: f64,
    /// the main transcript's spend, and its part before the first edit
    main_usd: f64,
    before_edit_usd: f64,
    edited: bool,
    /// input, output, cache read, cache write
    tokens: [i64; 4],
    models: BTreeMap<String, (f64, i64)>,
    unpriced: BTreeSet<String>,
    /// (when, the file within its checkout)
    edits: Vec<(f64, String)>,
    slots: BTreeSet<i64>,
}

/// What one file holds, read in one pass.
#[derive(Default)]
struct Read {
    with_cork: bool,
    cwd: String,
    active_s: f64,
    slots: BTreeSet<i64>,
    /// priced messages in order: (model, usd, tokens), and how many came
    /// before the first edit
    priced: Vec<(String, f64, [i64; 4])>,
    first_edit: Option<usize>,
    edits: Vec<(f64, String)>,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// `(repo, checkout)` for a working folder: the folder holding `.git`, and
/// for a worktree the main checkout its `.git` file points into.
fn checkout_of(cwd: &str) -> (String, String) {
    let mut dir = PathBuf::from(cwd);
    loop {
        let git = dir.join(".git");
        if git.is_dir() {
            let at = dir.to_string_lossy().to_string();
            return (at.clone(), at);
        }
        if git.is_file() {
            let at = dir.to_string_lossy().to_string();
            let main = std::fs::read_to_string(&git).ok().and_then(|text| {
                let pointer = text.trim().strip_prefix("gitdir:")?.trim().replace('\\', "/");
                pointer.split_once("/.git/worktrees/").map(|(main, _)| main.to_string())
            });
            return (main.unwrap_or_else(|| at.clone()), at);
        }
        if !dir.pop() {
            return (cwd.to_string(), cwd.to_string());
        }
    }
}

/// `path` within `root`, or None when it lies outside it.
fn within(path: &str, root: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let rest = path.strip_prefix(&root)?.strip_prefix('/')?;
    (!rest.is_empty()).then(|| rest.to_string())
}

fn counts_of(c: &[i64; 5]) -> pricing::Counts {
    pricing::Counts { input: c[0], output: c[1], cache_read: c[2], cache_write: c[3], cache_write_1h: c[4] }
}

/// A router's free tier (OpenRouter's `vendor/model:free`) costs nothing.
fn free(model: &str) -> bool {
    model.ends_with(":free")
}

fn price(message: &transcript::Message) -> (String, f64, [i64; 4]) {
    let (_, model, _, serving, c) = message;
    let serving = pricing::Serving { fast: serving.fast, us: serving.us, prompt_over: serving.prompt_over };
    let usd = if free(model) { 0.0 } else { pricing::usd(model, &counts_of(c), &serving) };
    (model.clone(), usd, [c[0], c[1], c[2], c[3]])
}

/// The file paths a Codex patch names, as written (relative to its cwd).
fn patched(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        for mark in PATCH_MARKS {
            if let Some(path) = line.trim_start().strip_prefix(mark) {
                out.push(path.trim().to_string());
            }
        }
    }
    out
}

/// One transcript, from `cutoff` on, in one pass.
fn read_file(path: &Path, cutoff: f64) -> Read {
    let mut read = Read::default();
    let Ok(file) = std::fs::File::open(path) else { return read };
    let mut lines = BufReader::with_capacity(1 << 20, file);
    let mut buf: Vec<u8> = Vec::new();
    let mut last_beat: Option<(f64, Beat)> = None;
    // claude: id -> (first position, the message's last line); codex:
    // records and counts, each in order (a rollout that logs both: records)
    let mut order: Vec<String> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut messages: HashMap<String, transcript::Message> = HashMap::new();
    let mut records: Vec<transcript::Message> = Vec::new();
    let mut counts: Vec<transcript::Message> = Vec::new();
    let (mut edit_order, mut edit_records, mut edit_counts) = (None, None, None);
    let (mut model, mut effort) = (String::new(), String::new());
    loop {
        buf.clear();
        match lines.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim();
        if !read.with_cork && line.contains("\"hook_success\"") && (line.contains("Cork briefing") || line.contains("Collide briefing")) {
            read.with_cork = true;
        }
        let beat = transcript::beat_of(line);
        if let Some(beat) = beat {
            if beat.0 >= cutoff {
                if let Some(from) = last_beat {
                    read.active_s += transcript::active_seconds(from, beat);
                }
                read.slots.insert((beat.0 / SLOT_S) as i64);
            }
            last_beat = Some(beat);
        }
        let at = beat.map(|b| b.0).unwrap_or(0.0);
        let claude = line.contains("\"type\":\"assistant\"");
        let codex_meta = line.contains("\"session_meta\"") || line.contains("\"turn_context\"");
        let codex_tokens = line.contains("\"token_usage_record\"") || line.contains("\"token_count\"");
        let codex_patch = (line.contains("custom_tool_call") || line.contains("function_call")) && PATCH_MARKS.iter().any(|m| line.contains(m.trim()));
        if !claude && !codex_meta && !codex_tokens && !codex_patch {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        if read.cwd.is_empty() {
            let cwd = entry.get("cwd").or_else(|| entry.get("payload").and_then(|p| p.get("cwd")));
            if let Some(cwd) = cwd.and_then(Value::as_str) {
                read.cwd = cwd.to_string();
            }
        }
        if codex_meta {
            if let Some(payload) = entry.get("payload").filter(|_| entry.get("type").and_then(Value::as_str) == Some("turn_context")) {
                if let Some(named) = payload.get("model").and_then(Value::as_str) {
                    model = named.to_string();
                }
                effort = transcript::codex_effort(payload);
            }
            continue;
        }
        if at > 0.0 && at < cutoff {
            continue;
        }
        if claude {
            let Some(message) = transcript::claude_message(&entry, Ultra::default()) else { continue };
            let id = message.0.clone();
            let position = *positions.entry(id.clone()).or_insert_with(|| {
                order.push(id.clone());
                order.len() - 1
            });
            messages.insert(id, message);
            let content = entry.get("message").and_then(|m| m.get("content")).and_then(Value::as_array);
            for item in content.into_iter().flatten() {
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                if item.get("type").and_then(Value::as_str) != Some("tool_use") || !EDIT_TOOLS.contains(&name) {
                    continue;
                }
                let input = item.get("input");
                let file = input.and_then(|i| i.get("file_path").or_else(|| i.get("notebook_path"))).and_then(Value::as_str);
                if let Some(file) = file {
                    read.edits.push((at, file.to_string()));
                    edit_order.get_or_insert(position);
                }
            }
        } else if codex_tokens {
            if let Some((record, message)) = transcript::codex_message(&entry, &model, &effort) {
                if record { records.push(message) } else { counts.push(message) }
            }
        } else if codex_patch {
            let payload = entry.get("payload");
            let text = payload.and_then(|p| p.get("input").or_else(|| p.get("arguments"))).and_then(Value::as_str).unwrap_or("");
            let files = patched(text);
            if !files.is_empty() {
                edit_records.get_or_insert(records.len());
                edit_counts.get_or_insert(counts.len());
            }
            for file in files {
                let full = if Path::new(&file).is_absolute() { file } else { format!("{}/{file}", read.cwd.trim_end_matches('/')) };
                read.edits.push((at, full));
            }
        }
    }
    let (list, first): (Vec<transcript::Message>, Option<usize>) = if !order.is_empty() {
        (order.iter().filter_map(|id| messages.remove(id)).collect(), edit_order)
    } else if !records.is_empty() {
        (records, edit_records)
    } else {
        (counts, edit_counts)
    };
    read.priced = list.iter().filter(|m| m.4.iter().any(|c| *c > 0)).map(price).collect();
    // the first edit, among the priced messages: those before it
    read.first_edit = first.map(|at| list.iter().take(at).filter(|m| m.4.iter().any(|c| *c > 0)).count());
    read
}

/// Every transcript to read: `(tool, session key, files)`, newest first,
/// and the bytes they hold.
fn sources(env: &Env, cutoff: f64) -> Vec<(&'static str, String, Vec<PathBuf>)> {
    let fresh = |path: &Path| {
        path.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .is_some_and(|t| t.as_secs_f64() >= cutoff)
    };
    let home = PathBuf::from(crate::check::home(env));
    let mut out = Vec::new();
    let claude = {
        let given = config::get(env, "CLAUDE_CONFIG_DIR");
        if given.is_empty() { home.join(".claude") } else { PathBuf::from(given) }
    };
    for project in std::fs::read_dir(claude.join("projects")).into_iter().flatten().flatten() {
        for entry in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("jsonl") || !fresh(&path) {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let mut files = vec![path.clone()];
            let subagents = project.path().join(&stem).join("subagents");
            for sub in std::fs::read_dir(subagents).into_iter().flatten().flatten() {
                if sub.path().extension().and_then(|x| x.to_str()) == Some("jsonl") {
                    files.push(sub.path());
                }
            }
            out.push(("Claude Code", format!("claude:{stem}"), files));
        }
    }
    let codex = {
        let given = config::get(env, "CODEX_HOME");
        if given.is_empty() { home.join(".codex") } else { PathBuf::from(given) }
    };
    let mut stack = vec![codex.join("sessions")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|x| x.to_str()) == Some("jsonl") && fresh(&path) {
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                out.push(("Codex", format!("codex:{stem}"), vec![path]));
            }
        }
    }
    out
}

fn bytes_of(files: &[PathBuf]) -> u64 {
    files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum()
}

/// What the scan read, by tool: (sessions, bytes).
type ReadBy = BTreeMap<&'static str, (usize, u64)>;

/// Read every session, saying so as it goes when `progress`; true when it
/// stopped at `budget`.
fn scan(env: &Env, days: f64, budget: Option<Duration>, progress: bool) -> (Vec<Session>, ReadBy, bool) {
    let cutoff = now() - days * 86_400.0;
    let all = sources(env, cutoff);
    let paint = Paint::new(env);
    let live = progress && std::io::stdout().is_terminal();
    let started = Instant::now();
    let mut checkouts: HashMap<String, (String, String)> = HashMap::new();
    let mut sessions = Vec::new();
    let mut read: ReadBy = BTreeMap::new();
    let mut stopped = false;
    if progress {
        println!("  {}", paint.dim(&format!("Reading your agents' sessions from the last {} days, on this machine. Nothing is sent.", days as i64)));
    }
    for tool in ["Claude Code", "Codex"] {
        let mine: Vec<&(&str, String, Vec<PathBuf>)> = all.iter().filter(|(t, _, _)| *t == tool).collect();
        if mine.is_empty() {
            continue;
        }
        let total_bytes: u64 = mine.iter().map(|(_, _, files)| bytes_of(files)).sum();
        let (mut done, mut done_bytes) = (0usize, 0u64);
        let mut drawn: Option<Instant> = None;
        for (_, _, files) in &mine {
            if budget.is_some_and(|b| started.elapsed() > b) {
                stopped = true;
                break;
            }
            let mut session = Session { tool, ..Session::default() };
            for (i, file) in files.iter().enumerate() {
                let r = read_file(file, cutoff);
                session.with_cork |= r.with_cork;
                session.active_s += r.active_s;
                session.slots.extend(r.slots.iter().copied());
                if session.root.is_empty() && !r.cwd.is_empty() {
                    let (repo, root) = checkouts.entry(r.cwd.clone()).or_insert_with(|| checkout_of(&r.cwd)).clone();
                    session.repo = repo;
                    session.root = root;
                }
                for (n, (model, usd, tokens)) in r.priced.iter().enumerate() {
                    session.usd += usd;
                    if i == 0 {
                        session.main_usd += usd;
                        if r.first_edit.is_some_and(|first| n < first) {
                            session.before_edit_usd += usd;
                        }
                    }
                    for k in 0..4 {
                        session.tokens[k] += tokens[k];
                    }
                    let slot = session.models.entry(model.clone()).or_default();
                    slot.0 += usd;
                    slot.1 += tokens.iter().sum::<i64>();
                    if !free(model) && !pricing::lookup(model).1 {
                        session.unpriced.insert(model.clone());
                    }
                }
                session.edited |= !r.edits.is_empty();
                for (at, file) in r.edits {
                    let inside = within(&file, &session.root).or_else(|| within(&file, &session.repo));
                    if let Some(rel) = inside {
                        session.edits.push((at, rel));
                    }
                }
                done_bytes += file.metadata().map(|m| m.len()).unwrap_or(0);
            }
            done += 1;
            if live && drawn.is_none_or(|d| d.elapsed() > Duration::from_millis(80)) {
                drawn = Some(Instant::now());
                let here = Path::new(&session.repo).file_name().and_then(|n| n.to_str()).unwrap_or("");
                print!(
                    "\r\x1b[2K  {} {tool}  {}  {}",
                    paint.yellow("·"),
                    paint.dim(&format!("{done}/{} sessions · {} of {}", mine.len(), size(done_bytes), size(total_bytes))),
                    paint.dim(here),
                );
                let _ = std::io::stdout().flush();
            }
            if session.usd > 0.0 || session.edited {
                sessions.push(session);
            }
        }
        read.insert(tool, (done, done_bytes));
        if progress {
            if live {
                print!("\r\x1b[2K");
            }
            let short = if done < mine.len() { format!(" (of {}, stopped at {} minutes)", mine.len(), budget.map(|b| b.as_secs() / 60).unwrap_or(0)) } else { String::new() };
            println!("  {} {tool}  {}", paint.yellow("✓"), paint.dim(&format!("{done} sessions{short} · {}", size(done_bytes))));
        }
        if stopped {
            break;
        }
    }
    (sessions, read, stopped)
}

/// What a set of sessions adds up to.
fn totals(sessions: &[&Session]) -> Value {
    let usd: f64 = sessions.iter().map(|s| s.usd).sum();
    let hours: f64 = sessions.iter().map(|s| s.active_s).sum::<f64>() / 3600.0;
    let mut tokens = [0i64; 4];
    let mut models: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    let mut tools: BTreeMap<&str, f64> = BTreeMap::new();
    let mut unpriced: BTreeSet<String> = BTreeSet::new();
    for s in sessions {
        *tools.entry(s.tool).or_default() += s.usd;
        for k in 0..4 {
            tokens[k] += s.tokens[k];
        }
        for (model, (u, t)) in &s.models {
            let slot = models.entry(model.clone()).or_default();
            slot.0 += u;
            slot.1 += t;
        }
        unpriced.extend(s.unpriced.iter().cloned());
    }
    let mut by_cost: Vec<(String, f64, i64)> = models.into_iter().map(|(m, (u, t))| (m, u, t)).collect();
    by_cost.sort_by(|a, b| b.1.total_cmp(&a.1));
    // code-changing sessions: their spend, and the main transcripts' part
    // before the first edit
    let edited: Vec<&&Session> = sessions.iter().filter(|s| s.edited).collect();
    let edited_usd: f64 = edited.iter().map(|s| s.usd).sum();
    let main_usd: f64 = edited.iter().map(|s| s.main_usd).sum();
    let before: f64 = edited.iter().map(|s| s.before_edit_usd).sum();
    let files: BTreeSet<(String, String)> = sessions.iter()
        .flat_map(|s| s.edits.iter().map(move |(_, f)| (s.repo.clone(), f.clone())))
        .collect();
    // parallel: sessions at work in the same ten minutes of the same repo
    let mut at: BTreeMap<(String, i64), BTreeSet<usize>> = BTreeMap::new();
    for (i, s) in sessions.iter().enumerate() {
        if s.repo.is_empty() {
            continue;
        }
        for slot in &s.slots {
            at.entry((s.repo.clone(), *slot)).or_default().insert(i);
        }
    }
    let peak = at.values().map(BTreeSet::len).max().unwrap_or(0);
    let parallel: BTreeSet<usize> = at.values().filter(|set| set.len() > 1).flat_map(|set| set.iter().copied()).collect();
    // overlaps: two sessions editing one file within OVERLAP_S, each pair
    // of sessions counted once per file
    let mut by_file: BTreeMap<(String, String), Vec<(f64, usize)>> = BTreeMap::new();
    for (i, s) in sessions.iter().enumerate() {
        for (when, file) in &s.edits {
            if *when > 0.0 {
                by_file.entry((s.repo.clone(), file.clone())).or_default().push((*when, i));
            }
        }
    }
    let mut overlaps = 0usize;
    let mut hot: Vec<(String, usize)> = Vec::new();
    for ((repo, file), mut edits) in by_file {
        edits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
        for (j, (when, who)) in edits.iter().enumerate() {
            for (earlier, other) in edits[..j].iter().rev() {
                if when - earlier > OVERLAP_S {
                    break;
                }
                if other != who {
                    pairs.insert(((*who).min(*other), (*who).max(*other)));
                }
            }
        }
        if !pairs.is_empty() {
            overlaps += pairs.len();
            // the repo's folder name with the file: "cork-cloud/src/db.rs"
            let name = Path::new(&repo).file_name().and_then(|n| n.to_str()).unwrap_or("");
            hot.push((if name.is_empty() { file } else { format!("{name}/{file}") }, pairs.len()));
        }
    }
    hot.sort_by(|a, b| b.1.cmp(&a.1));
    json!({
        "sessions": sessions.len(),
        "agent_hours": round(hours, 1),
        "usd": round(usd, 2),
        "tokens": {"input": tokens[0], "output": tokens[1], "cache_read": tokens[2], "cache_write": tokens[3]},
        "models": by_cost.iter().map(|(m, u, t)| json!({"model": m, "usd": round(*u, 2), "tokens": t})).collect::<Vec<_>>(),
        "tools": tools.iter().map(|(t, u)| json!({"tool": t, "usd": round(*u, 2)})).collect::<Vec<_>>(),
        "unpriced_models": unpriced,
        "edited_sessions": edited.len(),
        "edited_usd": round(edited_usd, 2),
        "edited_main_usd": round(main_usd, 2),
        "before_first_edit_usd": round(before, 2),
        "files_changed": files.len(),
        "parallel_sessions": parallel.len(),
        "peak_parallel": peak,
        "overlaps": overlaps,
        "overlap_files": hot.iter().take(3).map(|(f, n)| json!({"file": f, "times": n})).collect::<Vec<_>>(),
    })
}

fn round(x: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (x * m).round() / m
}

fn history_dir(env: &Env) -> PathBuf {
    config::data_dir(env).join("history")
}

/// Scan, keep what was found (`latest.json`, and the first sessions without
/// Cork as `baseline.json`), and return it.
fn scan_and_keep(env: &Env, days: f64, budget: Option<Duration>, progress: bool) -> Value {
    let (sessions, read, stopped) = scan(env, days, budget, progress);
    let all: Vec<&Session> = sessions.iter().collect();
    let with: Vec<&Session> = sessions.iter().filter(|s| s.with_cork).collect();
    let without: Vec<&Session> = sessions.iter().filter(|s| !s.with_cork).collect();
    let report = json!({
        "scanned_at": now(),
        "days": days,
        "read": read.iter().map(|(tool, (n, b))| json!({"tool": tool, "sessions": n, "bytes": b})).collect::<Vec<_>>(),
        "stopped": stopped,
        "all": totals(&all),
        "with_cork": totals(&with),
        "without_cork": totals(&without),
    });
    let dir = history_dir(env);
    let _ = std::fs::create_dir_all(&dir);
    crate::report::save_json(&dir.join("latest.json"), &report);
    let hours = |v: &Value| v.get("agent_hours").and_then(Value::as_f64).unwrap_or(0.0);
    let kept = config::load_json(&dir.join("baseline.json"));
    if hours(&report["without_cork"]) >= MIN_HOURS && hours(&report["without_cork"]) > hours(&kept["without_cork"]) {
        crate::report::save_json(&dir.join("baseline.json"), &json!({"scanned_at": report["scanned_at"], "without_cork": report["without_cork"]}));
    }
    report
}

fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else if b >= 1e6 { format!("{:.0} MB", b / 1e6) } else { format!("{:.0} KB", b / 1e3) }
}

fn dollars(usd: f64) -> String {
    if usd >= 100.0 {
        let whole = usd.round() as i64;
        let digits = whole.to_string();
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        format!("${out}")
    } else {
        format!("${usd:.2}")
    }
}

fn tokens_short(n: i64) -> String {
    let n = n as f64;
    if n >= 1e9 { format!("{:.1}B", n / 1e9) } else if n >= 1e6 { format!("{:.0}M", n / 1e6) } else if n >= 1e3 { format!("{:.0}K", n / 1e3) } else { format!("{n:.0}") }
}

/// A model id as people say it: `claude-opus-5-5` is Opus 5.5, `gpt-5.5`
/// is GPT-5.5.
fn model_name(id: &str) -> String {
    let id = pricing::normalize(id);
    if let Some(rest) = id.strip_prefix("claude-") {
        let mut parts = rest.split('-');
        let family = parts.next().unwrap_or("");
        let version: Vec<&str> = parts.take_while(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())).collect();
        let mut name: String = family.chars().take(1).flat_map(char::to_uppercase).chain(family.chars().skip(1)).collect();
        if !version.is_empty() {
            name = format!("{name} {}", version.join("."));
        }
        return name;
    }
    if let Some(rest) = id.strip_prefix("gpt-") {
        return format!("GPT-{rest}");
    }
    id
}

fn pct(part: f64, whole: f64) -> i64 {
    if whole <= 0.0 { 0 } else { (100.0 * part / whole).round() as i64 }
}

/// Cork's benchmark saving at `peak` agents at once: 24% for one, 47% for
/// sixteen, between them by doublings.
fn saved_at(peak: usize) -> f64 {
    let n = peak.clamp(1, 16) as f64;
    SAVED_ONE + (SAVED_SIXTEEN - SAVED_ONE) * n.log2() / 4.0
}

/// The lines a person reads: what the agents spent and did, then either
/// the estimate or the measured comparison.
fn summary_lines(report: &Value, baseline: &Value, paint: &Paint) -> Vec<String> {
    let all = &report["all"];
    let f = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
    let days = report.get("days").and_then(Value::as_f64).unwrap_or(DAYS) as i64;
    if n(all, "sessions") == 0 {
        return vec![format!("  {}", paint.dim(&format!("No Claude Code or Codex sessions from the last {days} days on this machine yet: `cork history` shows them once there are.")))];
    }
    let label = |s: &str| paint.dim(&format!("{s:<22}"));
    let mut lines = vec![format!("  Your agents, the last {days} days on this machine")];
    let t = &all["tokens"];
    let tokens: i64 = ["input", "output", "cache_read", "cache_write"].iter().map(|k| t[*k].as_i64().unwrap_or(0)).sum();
    lines.push(format!(
        "    {}{} at API list prices · {} tokens · {} sessions · {:.0} agent hours",
        label("spent"), dollars(f(all, "usd")), tokens_short(tokens), n(all, "sessions"), f(all, "agent_hours"),
    ));
    let total = f(all, "usd");
    let models: Vec<String> = all["models"].as_array().into_iter().flatten()
        .filter(|m| pct(f(m, "usd"), total) >= 1)
        .take(4)
        .map(|m| format!("{} {}%", model_name(m["model"].as_str().unwrap_or("")), pct(f(m, "usd"), total)))
        .collect();
    if !models.is_empty() {
        lines.push(format!("    {}{}", label("models"), models.join(" · ")));
    }
    let peak = n(all, "peak_parallel");
    if n(all, "parallel_sessions") > 0 {
        lines.push(format!(
            "    {}{} sessions ran alongside another in the same repo, up to {peak} at once",
            label("in parallel"), n(all, "parallel_sessions"),
        ));
    }
    if n(all, "overlaps") > 0 {
        let files: Vec<String> = all["overlap_files"].as_array().into_iter().flatten()
            .filter_map(|o| o["file"].as_str().map(str::to_string)).take(2).collect();
        lines.push(format!(
            "    {}{} times two sessions edited the same file within 30 minutes{}",
            label("overlaps"), n(all, "overlaps"),
            if files.is_empty() { String::new() } else { format!(" · most: {}", files.join(", ")) },
        ));
    }
    if f(all, "edited_main_usd") > 0.0 {
        lines.push(format!(
            "    {}{} ({}% of what code-changing sessions spent) went to reading, searching and planning",
            label("before the first edit"), dollars(f(all, "before_first_edit_usd")), pct(f(all, "before_first_edit_usd"), f(all, "edited_main_usd")),
        ));
    }
    // with and without Cork, measured, when both have enough hours
    let with = &report["with_cork"];
    let without = if f(&report["without_cork"], "agent_hours") >= MIN_HOURS { &report["without_cork"] } else { &baseline["without_cork"] };
    if f(with, "agent_hours") >= MIN_HOURS && f(without, "agent_hours") >= MIN_HOURS {
        let per_file = |v: &Value| if n(v, "files_changed") == 0 { 0.0 } else { f(v, "usd") / n(v, "files_changed") as f64 };
        let per_hours = |v: &Value| 10.0 * n(v, "overlaps") as f64 / f(v, "agent_hours").max(0.1);
        let (a, b) = (per_file(with), per_file(without));
        let change = if b > 0.0 { format!(" ({:+.0}%)", 100.0 * (a - b) / b) } else { String::new() };
        lines.push(format!(
            "    {}{} vs {} per file changed{change} · {}% vs {}% before the first edit · {:.1} vs {:.1} overlaps per 10 agent hours",
            label("with Cork, measured"), dollars(a), dollars(b),
            pct(f(with, "before_first_edit_usd"), f(with, "edited_main_usd")),
            pct(f(without, "before_first_edit_usd"), f(without, "edited_main_usd")),
            per_hours(with), per_hours(without),
        ));
        lines.push(format!(
            "    {}{}",
            label(""),
            paint.dim(&format!("{:.0} agent hours with Cork, {:.0} without, on your own repos; different tasks, so read it as a trend", f(with, "agent_hours"), f(without, "agent_hours"))),
        ));
    } else if f(with, "agent_hours") < MIN_HOURS {
        // too little with Cork yet: the benchmarks, applied to what the
        // code-changing sessions spent, said to be an estimate
        let base = f(all, "edited_usd");
        if base > 0.0 {
            let (low, high) = (SAVED_ONE * base, saved_at(peak) * base);
            let range = if high - low < 1.0 { format!("about {}", dollars(low)) } else { format!("about {} to {}", dollars(low), dollars(high)) };
            lines.push(format!(
                "    {}{range} less on those sessions {}",
                label("with Cork, estimated"),
                paint.dim("(Cork's benchmarks: 24% fewer tokens with one agent, 47% with sixteen)"),
            ));
        }
        lines.push(format!(
            "    {}{}",
            label("measured"),
            paint.dim("your own numbers, with Cork against without, show here after a few hours of work: cork history"),
        ));
    } else {
        let without_hours = f(without, "agent_hours");
        let why = if without_hours < 0.5 {
            format!("every session here in the last {days} days ran with Cork, so there is none without it to compare against")
        } else {
            format!("{without_hours:.0} agent hours ran without Cork in the last {days} days: too few to compare against")
        };
        lines.push(format!("    {}{}", label("measured"), paint.dim(&why)));
    }
    if all["unpriced_models"].as_array().is_some_and(|u| !u.is_empty()) {
        lines.push(format!("    {}", paint.dim("models with no list price are counted at $3 in and $15 out per million tokens")));
    }
    lines
}

/// `cork history [--days N]`: read the sessions and say what they show.
/// `--scan`: read them, with the progress lines only (an installer runs
/// it while installing; at most three minutes). `--summary`: say what the
/// last scan found, without reading anything. CORK_NO_HISTORY=1 makes the
/// installers' two calls do nothing.
pub fn command(args: &[String], env: &Env) -> i32 {
    let scan_only = args.iter().any(|a| a == "--scan");
    let summary_only = args.iter().any(|a| a == "--summary");
    if (scan_only || summary_only) && config::get(env, "CORK_NO_HISTORY") == "1" {
        return 0;
    }
    let days = args.iter().position(|a| a == "--days")
        .and_then(|i| args.get(i + 1))
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| *d > 0.0)
        .unwrap_or(DAYS);
    let paint = Paint::new(env);
    let dir = history_dir(env);
    let report = if summary_only {
        config::load_json(&dir.join("latest.json"))
    } else {
        scan_and_keep(env, days, scan_only.then_some(INSTALL_BUDGET), true)
    };
    if scan_only || !report.is_object() {
        return 0;
    }
    let baseline = config::load_json(&dir.join("baseline.json"));
    if !summary_only {
        println!();
    }
    for line in summary_lines(&report, &baseline, &paint) {
        println!("{line}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(v: Value) -> String {
        format!("{}\n", v)
    }

    fn assistant(id: &str, at: &str, model: &str, usage: Value, content: Value) -> String {
        line(json!({
            "type": "assistant", "timestamp": at, "cwd": "/repo", "sessionId": "s",
            "message": {"id": id, "model": model, "usage": usage, "content": content},
        }))
    }

    fn usage(input: i64, output: i64) -> Value {
        json!({"input_tokens": input, "output_tokens": output, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0})
    }

    #[test]
    fn a_claude_transcript_is_priced_once_per_message_and_split_at_the_first_edit() {
        let dir = std::env::temp_dir().join(format!("cork-history-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("s.jsonl");
        let edit = json!([{"type": "tool_use", "name": "Edit", "input": {"file_path": "/repo/src/a.ts"}}]);
        let text = [
            line(json!({"type": "attachment", "attachment": {"type": "hook_success", "content": "Cork briefing — scoped"}, "timestamp": "2026-11-17T10:00:00Z"})),
            // one message written as two lines: counted once, at its last counts
            assistant("m1", "2026-11-17T10:00:05Z", "claude-sonnet-5-5", usage(1000, 10), json!([])),
            assistant("m1", "2026-11-17T10:00:06Z", "claude-sonnet-5-5", usage(1000, 100), json!([])),
            assistant("m2", "2026-11-17T10:01:00Z", "claude-sonnet-5-5", usage(2000, 200), edit),
            assistant("m3", "2026-11-17T10:02:00Z", "claude-sonnet-5-5", usage(500, 50), json!([])),
        ].concat();
        std::fs::write(&path, text).unwrap();
        let read = read_file(&path, 0.0);
        assert!(read.with_cork);
        assert_eq!(read.cwd, "/repo");
        assert_eq!(read.priced.len(), 3);
        assert_eq!(read.priced[0].2, [1000, 100, 0, 0]);
        // m1 came before the edit in m2
        assert_eq!(read.first_edit, Some(1));
        assert_eq!(read.edits.len(), 1);
        assert_eq!(read.edits[0].1, "/repo/src/a.ts");
        // Sonnet 5.5: $2 in, $10 out per million
        let expected = (1000.0 * 2.0 + 100.0 * 10.0) / 1e6;
        assert!((read.priced[0].1 - expected).abs() < 1e-12);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn talking_about_cork_is_not_running_with_it() {
        let dir = std::env::temp_dir().join(format!("cork-history-talk-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("s.jsonl");
        let text = line(json!({"type": "user", "timestamp": "2026-11-17T10:00:00Z", "message": {"content": "what is a Cork briefing?"}}));
        std::fs::write(&path, text).unwrap();
        assert!(!read_file(&path, 0.0).with_cork);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_codex_patch_names_its_files_relative_to_the_session() {
        assert_eq!(patched("*** Begin Patch\n*** Update File: src/a.rs\n@@\n*** Add File: b.md\n*** End Patch"), vec!["src/a.rs", "b.md"]);
    }

    fn session(repo: &str, slots: &[i64], edits: &[(f64, &str)], usd: f64) -> Session {
        Session {
            repo: repo.into(),
            root: repo.into(),
            usd,
            main_usd: usd,
            edited: !edits.is_empty(),
            active_s: 3600.0,
            slots: slots.iter().copied().collect(),
            edits: edits.iter().map(|(t, f)| (*t, f.to_string())).collect(),
            ..Session::default()
        }
    }

    #[test]
    fn parallel_sessions_and_overlaps_are_counted_by_repo_slot_and_file() {
        let a = session("/r", &[1, 2], &[(100.0, "x.ts"), (5000.0, "y.ts")], 1.0);
        let b = session("/r", &[2, 3], &[(900.0, "x.ts")], 1.0);
        // another repo, same slot: not parallel with them
        let c = session("/other", &[2], &[(950.0, "x.ts")], 1.0);
        // the same file much later: not an overlap
        let d = session("/r", &[50], &[(100_000.0, "x.ts")], 1.0);
        let t = totals(&[&a, &b, &c, &d]);
        assert_eq!(t["parallel_sessions"], 2);
        assert_eq!(t["peak_parallel"], 2);
        assert_eq!(t["overlaps"], 1);
        assert_eq!(t["overlap_files"][0]["file"], "r/x.ts");
        assert_eq!(t["files_changed"], 3);
    }

    #[test]
    fn a_worktree_belongs_to_its_main_checkout() {
        let base = std::env::temp_dir().join(format!("cork-history-wt-{}", std::process::id()));
        let main = base.join("repo");
        let tree = main.join(".claude/worktrees/one");
        std::fs::create_dir_all(main.join(".git/worktrees/one")).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}/.git/worktrees/one\n", main.display())).unwrap();
        let (repo, root) = checkout_of(&tree.join("src").to_string_lossy());
        assert_eq!(repo, main.to_string_lossy());
        assert_eq!(root, tree.to_string_lossy());
        assert_eq!(within(&format!("{}/src/a.ts", tree.display()), &root).as_deref(), Some("src/a.ts"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn models_read_the_way_people_say_them() {
        assert_eq!(model_name("claude-opus-5-5-20261101"), "Opus 5.5");
        assert_eq!(model_name("claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(model_name("gpt-5.5"), "GPT-5.5");
    }

    #[test]
    fn the_estimate_runs_from_one_agent_to_sixteen() {
        assert!((saved_at(1) - SAVED_ONE).abs() < 1e-9);
        assert!((saved_at(16) - SAVED_SIXTEEN).abs() < 1e-9);
        assert!((saved_at(64) - SAVED_SIXTEEN).abs() < 1e-9);
        assert!(saved_at(4) > SAVED_ONE && saved_at(4) < SAVED_SIXTEEN);
    }

    #[test]
    fn the_summary_says_estimated_until_both_sides_have_hours() {
        let paint = Paint::new(&Env::new());
        let a = session("/r", &[1], &[(100.0, "x.ts")], 10.0);
        let all = totals(&[&a]);
        let report = json!({"days": 30.0, "all": all, "with_cork": totals(&[]), "without_cork": all});
        let text = summary_lines(&report, &Value::Null, &paint).join("\n");
        assert!(text.contains("with Cork, estimated"), "{text}");
        assert!(text.contains("$2.40"), "24% of $10: {text}");
        assert!(!text.contains("with Cork, measured"), "{text}");
    }
}
