//! `cork score`: how you and your agents worked, scored, read on this
//! machine. Paxel's builder report, tuned for Cork, with nothing uploaded
//! and no model asked:
//!
//! - **what you missed** since you last ran it: teammates' changes to the
//!   files your agents touched (Cork's activity feed);
//! - **right now**: who is at work in your repos, and on what;
//! - **your agents**: sessions, agent hours (as Cork bills them,
//!   transcript.rs), models, plan mode, prompts, agents at once, the longest
//!   run, when you work: read from Claude Code's and Codex's transcripts;
//! - **shipping**: your commits, lines, pull requests merged, merge commits
//!   and conflict fixes (git), and what Cork caught and saved;
//! - **a score** out of 100 across five axes, each shown with the counts it
//!   comes from (`AXES` says how), your Cork type, and a growth edge.
//!
//!   cork score [--since 30d] [--json]
//!
//! Every source is optional: no account, no git, no Codex, and the report
//! says what it has. Nothing here is sent anywhere; the Cork calls are the
//! same reads the dashboard makes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::machine;
use crate::transcript::{active_seconds, beat_of, epoch_of, Beat};

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

// ---------------------------------------------------------------- reading

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// A command that runs a test suite.
fn is_test_command(command: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)\b(cargo (test|nextest)|(npm|pnpm|yarn|bun)( run)? test|pytest|python3? -m (pytest|unittest)|go test|jest|vitest|mix test|rspec|phpunit|dotnet test|gradle\w* test|mvn test|make test|deno test|swift test|node --test|tox)\b")
        .is_match(command)
}

/// A test run's output that says something failed.
fn failed_output(output: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(test result: failed|\b[1-9]\d* (failed|failing)\b|\bfailures:|\bFAIL\b|exit code:? [1-9])").is_match(output)
}

/// A prompt that turns the agent around mid-task.
fn is_redirect(prompt: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)^\s*(no\b|nope\b|stop\b|wait\b|actually\b|instead\b|don'?t\b|not that\b|undo\b|revert\b|that'?s (wrong|not)\b|wrong\b|hold on\b|never ?mind\b|why did you\b)")
        .is_match(prompt)
}

fn is_thanks(prompt: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)\b(thanks|thank you|thx|ty)\b").is_match(prompt)
}

/// What a harness writes into the person's turn that the person did not
/// type: commands, hook output, reminders, notifications.
fn not_typed(prompt: &str) -> bool {
    let p = prompt.trim_start();
    p.is_empty()
        || ["<command-", "<local-command", "<system-reminder", "<task-notification", "<environment_context", "<user_instructions", "Caveat:", "<bash-"]
            .iter()
            .any(|tag| p.starts_with(tag))
}

#[derive(Default, Clone, Debug)]
struct Prompt {
    ts: f64,
    words: usize,
    redirect: bool,
    thanks: bool,
}

/// One agent session, as its transcript tells it.
#[derive(Default, Clone, Debug)]
struct Session {
    harness: &'static str,
    cwd: String,
    sub: bool,
    start: f64,
    end: f64,
    active: f64,
    models: BTreeMap<String, u64>,
    prompts: Vec<Prompt>,
    interrupts: u64,
    plan: bool,
    todos: bool,
    tool_calls: u64,
    tool_errors: u64,
    edits: u64,
    edited: BTreeSet<String>,
    last_edit: f64,
    /// (when, passed)
    tests: Vec<(f64, bool)>,
    prs: BTreeSet<String>,
}

impl Session {
    fn touch(&mut self, ts: f64) {
        if ts <= 0.0 {
            return;
        }
        if self.start == 0.0 || ts < self.start {
            self.start = ts;
        }
        self.end = self.end.max(ts);
    }
    /// It changed code and ran the tests after its last change.
    fn tested_after_edit(&self) -> Option<bool> {
        if self.edits == 0 {
            return None;
        }
        self.tests.iter().filter(|(ts, _)| *ts >= self.last_edit).last().map(|(_, passed)| *passed)
    }
}

fn prompt_of(text: &str, ts: f64, first: bool) -> Prompt {
    Prompt { ts, words: text.split_whitespace().count(), redirect: !first && is_redirect(text), thanks: is_thanks(text) }
}

/// A Claude Code transcript (`~/.claude/projects/<folder>/<session>.jsonl`,
/// a subagent's under `subagents/`).
fn read_claude(path: &Path) -> Option<Session> {
    let body = std::fs::read_to_string(path).ok()?;
    let mut s = Session { harness: "Claude Code", sub: path.components().any(|c| c.as_os_str() == "subagents"), ..Default::default() };
    let mut last_beat: Option<(f64, Beat)> = None;
    let mut test_ids: HashMap<String, f64> = HashMap::new();
    for line in body.lines() {
        if let Some(beat) = beat_of(line) {
            if let Some(prev) = last_beat {
                s.active += active_seconds(prev, beat);
            }
            last_beat = Some(beat);
        }
        // a tool's result can be megabytes: parse it only when it is a test run's
        let tool_result = line.contains("\"tool_result\"");
        if tool_result && !test_ids.keys().any(|id| line.contains(id.as_str())) {
            if line.contains("\"is_error\":true") {
                s.tool_errors += 1;
            }
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        let kind = text(&entry, "type");
        let ts = epoch_of(&text(&entry, "timestamp")).unwrap_or(0.0);
        if text(&entry, "permissionMode") == "plan" {
            s.plan = true;
        }
        if entry.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            s.sub = true;
        }
        if s.cwd.is_empty() {
            s.cwd = text(&entry, "cwd");
        }
        match kind.as_str() {
            "pr-link" => {
                s.prs.insert(format!("{}#{}", text(&entry, "prRepository"), entry.get("prNumber").map(Value::to_string).unwrap_or_default()));
            }
            "assistant" => {
                s.touch(ts);
                let message = entry.get("message").cloned().unwrap_or(Value::Null);
                let model = text(&message, "model");
                if !model.is_empty() && !model.starts_with('<') {
                    *s.models.entry(model).or_default() += 1;
                }
                for block in message.get("content").and_then(Value::as_array).into_iter().flatten() {
                    if text(block, "type") != "tool_use" {
                        continue;
                    }
                    s.tool_calls += 1;
                    let name = text(block, "name");
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    match name.as_str() {
                        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                            s.edits += 1;
                            s.last_edit = s.last_edit.max(ts);
                            let path = text(&input, "file_path");
                            if !path.is_empty() {
                                s.edited.insert(path);
                            }
                        }
                        "TodoWrite" | "TaskCreate" | "TaskUpdate" => s.todos = true,
                        "ExitPlanMode" => s.plan = true,
                        "Bash" if is_test_command(&text(&input, "command")) => {
                            test_ids.insert(text(block, "id"), ts);
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                s.touch(ts);
                if entry.get("isMeta").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let content = entry.get("message").and_then(|m| m.get("content")).cloned().unwrap_or(Value::Null);
                let mut said = String::new();
                match &content {
                    Value::String(t) => said = t.clone(),
                    Value::Array(blocks) => {
                        for block in blocks {
                            match text(block, "type").as_str() {
                                "text" => said.push_str(&text(block, "text")),
                                "tool_result" => {
                                    let id = text(block, "tool_use_id");
                                    if let Some(at) = test_ids.remove(&id) {
                                        let output = block.get("content").map(Value::to_string).unwrap_or_default();
                                        // started in the background: its verdict arrives elsewhere, unread here
                                        if output.contains("running in background") {
                                            continue;
                                        }
                                        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true) || failed_output(&output);
                                        s.tests.push((at.max(ts), !failed));
                                        if failed {
                                            s.tool_errors += 1;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                if said.trim_start().starts_with("[Request interrupted") {
                    s.interrupts += 1;
                } else if !not_typed(&said) {
                    let first = s.prompts.is_empty();
                    s.prompts.push(prompt_of(&said, ts, first));
                }
            }
            _ => {}
        }
    }
    (s.start > 0.0).then_some(s)
}

/// A Codex rollout (`~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`).
fn read_codex(path: &Path) -> Option<Session> {
    let body = std::fs::read_to_string(path).ok()?;
    let mut s = Session { harness: "Codex", ..Default::default() };
    let mut last_beat: Option<(f64, Beat)> = None;
    let mut model = String::new();
    let mut test_calls: HashMap<String, f64> = HashMap::new();
    for line in body.lines() {
        if let Some(beat) = beat_of(line) {
            if let Some(prev) = last_beat {
                s.active += active_seconds(prev, beat);
            }
            last_beat = Some(beat);
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        let ts = epoch_of(&text(&entry, "timestamp")).unwrap_or(0.0);
        let payload = entry.get("payload").cloned().unwrap_or(Value::Null);
        match text(&entry, "type").as_str() {
            "session_meta" | "turn_context" => {
                if s.cwd.is_empty() {
                    s.cwd = text(&payload, "cwd");
                }
                let m = text(&payload, "model");
                if !m.is_empty() {
                    model = m;
                }
            }
            "response_item" => {
                s.touch(ts);
                match text(&payload, "type").as_str() {
                    "message" if text(&payload, "role") == "user" => {
                        let said: String = payload.get("content").and_then(Value::as_array).into_iter().flatten()
                            .map(|b| text(b, "text")).collect::<Vec<_>>().join(" ");
                        if !not_typed(&said) {
                            let first = s.prompts.is_empty();
                            s.prompts.push(prompt_of(&said, ts, first));
                        }
                    }
                    "message" if text(&payload, "role") == "assistant" && !model.is_empty() => {
                        *s.models.entry(model.clone()).or_default() += 1;
                    }
                    "function_call" | "custom_tool_call" => {
                        s.tool_calls += 1;
                        let name = text(&payload, "name");
                        let args = format!("{}{}", text(&payload, "arguments"), text(&payload, "input"));
                        if name == "apply_patch" || args.contains("*** Begin Patch") {
                            s.edits += 1;
                            s.last_edit = s.last_edit.max(ts);
                            for file in args.lines().filter_map(|l| l.strip_prefix("*** Update File: ").or_else(|| l.strip_prefix("*** Add File: "))) {
                                s.edited.insert(file.trim().to_string());
                            }
                        } else if name == "update_plan" {
                            s.todos = true;
                        } else if is_test_command(&args) {
                            test_calls.insert(text(&payload, "call_id"), ts);
                        }
                    }
                    "function_call_output" | "custom_tool_call_output" => {
                        let output = payload.get("output").map(Value::to_string).unwrap_or_default();
                        if let Some(at) = test_calls.remove(&text(&payload, "call_id")) {
                            let failed = failed_output(&output) || output.contains("\\\"exit_code\\\":1") || output.contains("\"exit_code\":1");
                            s.tests.push((at.max(ts), !failed));
                        }
                        if output.contains("\"exit_code\":1") || output.contains("Exit code: 1") {
                            s.tool_errors += 1;
                        }
                    }
                    _ => {}
                }
            }
            "event_msg" => {
                s.touch(ts);
                if text(&payload, "type") == "turn_aborted" {
                    s.interrupts += 1;
                }
            }
            _ => {}
        }
    }
    (s.start > 0.0).then_some(s)
}

/// The `.jsonl` files under `dir` changed since `since`.
fn transcripts(dir: &Path, since: f64, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            transcripts(&path, since, out);
        } else if path.extension().is_some_and(|e| e == "jsonl") {
            let modified = entry.metadata().ok().and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            if modified >= since {
                out.push(path);
            }
        }
    }
}

fn sessions(env: &Env, since: f64) -> Vec<Session> {
    let home = PathBuf::from(crate::check::home(env));
    let mut files = Vec::new();
    transcripts(&home.join(".claude").join("projects"), since, &mut files);
    let claude = files.len();
    transcripts(&home.join(".codex").join("sessions"), since, &mut files);
    files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| if i < claude { read_claude(f) } else { read_codex(f) })
        .filter(|s| s.end >= since)
        .collect()
}

// ------------------------------------------------------------------ git

#[derive(Default, Debug)]
struct Shipping {
    repos: usize,
    commits: u64,
    added: u64,
    removed: u64,
    merges: u64,
    prs_merged: u64,
    conflict_fixes: u64,
    reverts: u64,
    hours: [u64; 24],
    weekdays: [u64; 7],
}

fn git_out(root: &Path, args: &[&str]) -> String {
    Command::new("git").arg("-C").arg(root).args(args).stderr(std::process::Stdio::null()).output()
        .ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

/// Your commits since `since` in each repo your agents worked in, by every
/// email you commit as there.
fn shipping(roots: &BTreeSet<PathBuf>, since: f64, emails: &BTreeSet<String>) -> Shipping {
    let mut out = Shipping::default();
    let since_arg = format!("--since=@{}", since as i64);
    // a repository opened through several worktrees or folders is read once
    let mut repos: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for root in roots {
        let common = git_out(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        if common.trim().is_empty() || !repos.insert(common.trim().to_string()) {
            continue;
        }
        let mut mine: BTreeSet<String> = emails.clone();
        for key in ["user.email", "user.name"] {
            let own = git_out(root, &["config", key]);
            if !own.trim().is_empty() {
                mine.insert(own.trim().to_string());
            }
        }
        let authors: Vec<String> = mine.iter().map(|e| format!("--author={}", regex::escape(e))).collect();
        // every branch and what the remotes have: work merged on GitHub is
        // there before this checkout pulls it
        let mut args: Vec<&str> = vec!["log", since_arg.as_str(), "--branches", "--remotes", "--no-merges", "--format=@%H %at %s", "--numstat"];
        args.extend(authors.iter().map(String::as_str));
        let log = git_out(root, &args);
        if log.is_empty() {
            continue;
        }
        out.repos += 1;
        let mut counting = false;
        for line in log.lines() {
            if let Some(rest) = line.strip_prefix('@') {
                let (hash, rest) = rest.split_once(' ').unwrap_or((rest, ""));
                let (at, subject) = rest.split_once(' ').unwrap_or((rest, ""));
                counting = seen.insert(hash.to_string());
                if !counting {
                    continue;
                }
                out.commits += 1;
                let lower = subject.to_lowercase();
                if lower.contains("conflict") {
                    out.conflict_fixes += 1;
                }
                if lower.starts_with("revert") {
                    out.reverts += 1;
                }
                if let Ok(at) = at.parse::<i64>() {
                    let local = chrono::DateTime::from_timestamp(at, 0).map(|t| t.with_timezone(&chrono::Local));
                    if let Some(t) = local {
                        use chrono::{Datelike, Timelike};
                        out.hours[t.hour() as usize] += 1;
                        out.weekdays[t.weekday().num_days_from_monday() as usize] += 1;
                    }
                }
            } else if counting {
                let mut cols = line.split('\t');
                if let (Some(a), Some(d)) = (cols.next(), cols.next()) {
                    out.added += a.parse::<u64>().unwrap_or(0);
                    out.removed += d.parse::<u64>().unwrap_or(0);
                }
            }
        }
        let mut args: Vec<&str> = vec!["log", since_arg.as_str(), "--branches", "--remotes", "--merges", "--format=%H %s"];
        args.extend(authors.iter().map(String::as_str));
        for line in git_out(root, &args).lines() {
            let (hash, subject) = line.split_once(' ').unwrap_or((line, ""));
            if !seen.insert(hash.to_string()) {
                continue;
            }
            out.merges += 1;
            if subject.starts_with("Merge pull request #") || subject.contains("(#") {
                out.prs_merged += 1;
            }
        }
    }
    out
}

// ------------------------------------------------------------------ Cork

#[derive(Default, Debug)]
struct CorkView {
    habits: Value,
    missed: Vec<Value>,
    now: Vec<Value>,
    undone: Option<(u64, u64)>,
    overrode: u64,
    /// every time Cork stopped one of your agents (evals' `blocks`, absent
    /// from a server older than it)
    blocks: Option<u64>,
}

/// The email this machine's account signs in as (`account.user` in
/// machine.json; `email` in older records).
fn account_email(settings: &Value) -> String {
    let account = settings.get("account").cloned().unwrap_or(Value::Null);
    Some(text(&account, "user")).filter(|u| u.contains('@')).unwrap_or_else(|| text(&account, "email"))
}

fn encode(repo: &str) -> String {
    repo.replace('/', "%2F")
}

/// What Cork's server says, for the repos your agents worked in most:
/// teammates' changes since `missed_since`, who is at work now, your
/// people's evals, and your Cork type.
fn cork_view(env: &Env, roots: &[(PathBuf, f64)], my_paths: &BTreeSet<String>, missed_since: f64) -> CorkView {
    let mut view = CorkView::default();
    let machine_settings = machine::settings(env);
    let account = machine_settings.get("account").cloned().unwrap_or(Value::Null);
    let me_email = account_email(&machine_settings);
    let workspace = text(&account, "workspace");
    let ua = crate::report::user_agent();
    let mut asked_habits = false;
    let mut undone = (0u64, 0u64);
    let mut now_seen: BTreeSet<String> = BTreeSet::new();
    for (root, _) in roots.iter().take(6) {
        let Some(cfg) = machine::repo_config(root, env) else { continue };
        if !cfg.usable() {
            continue;
        }
        let ws = if cfg.machine_local || workspace.is_empty() { String::new() } else { format!("?workspace={workspace}") };
        if !asked_habits && !cfg.machine_local {
            asked_habits = true;
            view.habits = crate::http::get(&cfg.server, "/api/me/habits", &cfg.token, &ua, Duration::from_secs(4)).unwrap_or(Value::Null);
        }
        let activity = crate::http::get(&cfg.server, &format!("/api/activity/{}{ws}", encode(&cfg.repo_id)), &cfg.token, &ua, Duration::from_secs(4))
            .unwrap_or(Value::Null);
        let mine = |user: &str| user == me_email || user.starts_with("agent-") || user.is_empty();
        for event in activity.get("recent_events").and_then(Value::as_array).into_iter().flatten() {
            let (user, path) = (text(event, "user"), text(event, "path"));
            let ts = event.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
            if text(event, "kind") != "edit" || mine(&user) || ts < missed_since {
                continue;
            }
            if my_paths.is_empty() || my_paths.iter().any(|p| p.ends_with(&path)) {
                view.missed.push(json!({"repo": cfg.repo_id, "user": user, "path": path, "ts": ts}));
            }
        }
        // the workspace's rows, every repo's: each session once, under its own repo
        for row in activity.get("workspaces").and_then(Value::as_array).into_iter().flatten() {
            let fresh = row.get("last_activity_s").and_then(Value::as_f64).is_some_and(|s| s < 900.0);
            let key = format!("{}#{}#{}", text(row, "user"), text(row, "session"), text(row, "repo_id"));
            if (row.get("live").and_then(Value::as_bool) == Some(true) || fresh) && now_seen.insert(key) {
                let repo = Some(text(row, "repo_id")).filter(|r| !r.is_empty()).unwrap_or_else(|| cfg.repo_id.clone());
                view.now.push(json!({
                    "repo": repo, "user": text(row, "user"), "task": text(row, "task"),
                    "path": text(row, "current_path"), "mine": mine(&text(row, "user")),
                }));
            }
        }
        let evals = crate::http::post(&cfg.server, "/evals", &cfg.token, &ua, &json!({"repo_id": cfg.repo_id}), Duration::from_secs(5))
            .unwrap_or(Value::Null);
        for card in evals.get("people").and_then(Value::as_array).into_iter().flatten() {
            let who = text(card, "person");
            if who == me_email || who == "this machine" {
                undone.0 += card.get("changes").and_then(Value::as_u64).unwrap_or(0);
                undone.1 += card.get("undone").and_then(Value::as_u64).unwrap_or(0);
                view.overrode += card.get("overrode").and_then(Value::as_u64).unwrap_or(0);
                if let Some(blocks) = card.get("blocks").and_then(Value::as_u64) {
                    view.blocks = Some(view.blocks.unwrap_or(0) + blocks);
                }
            }
        }
    }
    if undone.0 > 0 {
        view.undone = Some(undone);
    }
    view.missed.sort_by(|a, b| b["ts"].as_f64().partial_cmp(&a["ts"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    view
}

// ----------------------------------------------------------------- score

/// How each axis is figured, said where the score is shown (`--json` has
/// the inputs). Each is 0 to 100; an axis without its inputs is left out of
/// the total rather than guessed.
pub const AXES: [(&str, &str); 5] = [
    ("Steering", "first prompts with enough to go on (12+ words), and few mid-task turnarounds or interruptions"),
    ("Execution", "sessions that end with their tests passing after the last change, and tool calls that work"),
    ("Engineering", "sessions that change code and then run the tests, and changes no one had to undo"),
    ("Planning", "plan mode, and to-do lists on the longer sessions"),
    ("Coordination", "Cork's blocks your agents adapted to instead of going around, and merges without conflict fixes"),
];

fn share(n: u64, of: u64) -> Option<f64> {
    (of > 0).then(|| n as f64 / of as f64)
}

/// The five axes, each with its score and the counts behind it.
fn axes(main: &[&Session], git: &Shipping, cork: &CorkView) -> Vec<(String, Option<f64>, String)> {
    let first_prompts: Vec<&Prompt> = main.iter().filter_map(|s| s.prompts.first()).collect();
    let all_prompts: u64 = main.iter().map(|s| s.prompts.len() as u64).sum();
    let later: u64 = all_prompts.saturating_sub(first_prompts.len() as u64);
    let turnarounds: u64 = main.iter().map(|s| s.prompts.iter().filter(|p| p.redirect).count() as u64 + s.interrupts).sum();
    let specific = first_prompts.iter().filter(|p| p.words >= 12).count() as u64;
    let steering = match (share(specific, first_prompts.len() as u64), share(turnarounds, later.max(turnarounds))) {
        (Some(spec), turn) => Some(100.0 * (0.4 * spec + 0.6 * (1.0 - turn.unwrap_or(0.0)))),
        _ => None,
    };

    let tested: Vec<bool> = main.iter().filter_map(|s| s.tested_after_edit()).collect();
    let green = tested.iter().filter(|ok| **ok).count() as u64;
    let calls: u64 = main.iter().map(|s| s.tool_calls).sum();
    let errors: u64 = main.iter().map(|s| s.tool_errors).sum();
    let tool_ok = share(calls.saturating_sub(errors), calls);
    let execution = match (share(green, tested.len() as u64), tool_ok) {
        (Some(g), Some(t)) => Some(100.0 * (0.6 * g + 0.4 * t)),
        (None, Some(t)) => Some(100.0 * t),
        (g, None) => g.map(|g| 100.0 * g),
    };

    let edited = main.iter().filter(|s| s.edits > 0).count() as u64;
    let kept = cork.undone.map(|(n, u)| 1.0 - u as f64 / n as f64)
        .or_else(|| share(git.commits.saturating_sub(git.reverts), git.commits));
    let engineering = match (share(tested.len() as u64, edited), kept) {
        (Some(t), Some(k)) => Some(100.0 * (0.5 * t + 0.5 * k)),
        (Some(t), None) => Some(100.0 * t),
        (None, k) => k.map(|k| 100.0 * k),
    };

    let planned = main.iter().filter(|s| s.plan).count() as u64;
    let long: Vec<&&Session> = main.iter().filter(|s| s.tool_calls >= 15).collect();
    let listed = long.iter().filter(|s| s.todos).count() as u64;
    let planning = share(planned, main.len() as u64).map(|p| {
        let todo = share(listed, long.len() as u64).unwrap_or(p.min(1.0));
        100.0 * (0.5 * (p / 0.25).min(1.0) + 0.5 * (todo / 0.5).min(1.0))
    });

    // the blocks and the ones gone around, from one window (evals'); a server
    // without `blocks` leaves the axis to the merges
    let blocks = cork.blocks.unwrap_or(0);
    let adapted = share(blocks.saturating_sub(cork.overrode), blocks);
    let clean_merges = share(git.merges.saturating_sub(git.conflict_fixes), git.merges);
    let coordination = match (adapted, clean_merges) {
        (Some(a), Some(m)) => Some(100.0 * (0.6 * a + 0.4 * m)),
        (Some(a), None) => Some(100.0 * a),
        (None, m) => m.map(|m| 100.0 * m),
    };

    let pct = |v: Option<f64>| v.map(|v| format!("{:.0}%", v * 100.0)).unwrap_or_else(|| "n/a".into());
    vec![
        ("Steering".into(), steering, format!(
            "{} of first prompts had 12+ words; {} turnarounds or interruptions in {} later prompts",
            pct(share(specific, first_prompts.len() as u64)), turnarounds, later)),
        ("Execution".into(), execution, format!(
            "{green} of {} sessions that changed code and tested it ended green; {} of tool calls worked",
            tested.len(), pct(tool_ok))),
        ("Engineering".into(), engineering, format!(
            "tests run after the last change in {} of {edited} sessions that changed code; {}",
            tested.len(),
            match cork.undone {
                Some((n, u)) => format!("{u} of {n} changes undone (Cork evals)"),
                None => format!("{} revert commit(s) in {}", git.reverts, git.commits),
            })),
        ("Planning".into(), planning, format!(
            "plan mode in {planned} of {} sessions; to-do lists in {listed} of {} longer sessions",
            main.len(), long.len())),
        ("Coordination".into(), coordination, match cork.blocks {
            Some(_) => format!(
                "{} of {blocks} Cork block(s) gone around (Cork evals, 90 days); {} merge(s), {} conflict fix(es)",
                cork.overrode.min(blocks), git.merges, git.conflict_fixes),
            None => format!("{} merge(s), {} conflict fix(es)", git.merges, git.conflict_fixes),
        }),
    ]
}

/// The tip for an axis that came out low.
fn tip(axis: &str) -> &'static str {
    match axis {
        "Steering" => "Put what done looks like in the first prompt (the files, the behaviour, how to check it): fewer turnarounds later.",
        "Execution" => "End each task with the tests green: ask the agent to run them after its last change, or set the repo's check (verify) so Cork runs it after every write.",
        "Engineering" => "Have the agent run the tests before it calls a change done, and look at what got undone in cork evals.",
        "Planning" => "Start the bigger tasks in plan mode (shift+tab in Claude Code) and let the agent keep a to-do list.",
        _ => "When Cork holds a write, let the agent adapt to the teammate's change instead of writing around it; cork evals shows who went around.",
    }
}

// ---------------------------------------------------------------- report

fn duration(seconds: f64) -> String {
    let m = (seconds / 60.0).round() as i64;
    if m < 60 { format!("{m}m") } else { format!("{}h {}m", m / 60, m % 60) }
}

pub(crate) fn ago(seconds: f64) -> String {
    if seconds < 3600.0 { format!("{}m ago", (seconds / 60.0).max(1.0) as i64) } else if seconds < 86_400.0 { format!("{}h ago", (seconds / 3600.0) as i64) } else { format!("{}d ago", (seconds / 86_400.0) as i64) }
}

fn bar(score: f64) -> String {
    let full = (score / 10.0).round().clamp(0.0, 10.0) as usize;
    format!("{}{}", "█".repeat(full), "░".repeat(10 - full))
}

/// The most agents at work at once: overlapping main sessions.
fn most_at_once(main: &[&Session]) -> usize {
    let mut edges: Vec<(f64, i32)> = main.iter().flat_map(|s| [(s.start, 1), (s.end, -1)]).collect();
    edges.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (mut at, mut most) = (0i32, 0i32);
    for (_, d) in edges {
        at += d;
        most = most.max(at);
    }
    most.max(0) as usize
}

fn since_arg(args: &[String]) -> f64 {
    let given = args.iter().position(|a| a == "--since").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "30d".into());
    let (n, unit) = given.split_at(given.len().saturating_sub(1));
    let n: f64 = n.parse().unwrap_or(30.0);
    let s = match unit {
        "h" => n * 3600.0,
        "w" => n * 7.0 * 86_400.0,
        _ => n * 86_400.0,
    };
    now() - s
}

pub fn run(args: &[String], env: &Env) -> i32 {
    let started = now();
    let since = since_arg(args);
    let days = ((started - since) / 86_400.0).round();
    let stamp_path = machine::local_dir(env).join("score.json");
    let last_run = config::load_json(&stamp_path).get("last").and_then(Value::as_f64);
    let missed_since = last_run.unwrap_or(started - 86_400.0);

    let all = sessions(env, since);
    let main: Vec<&Session> = all.iter().filter(|s| !s.sub).collect();
    let subagents = all.len() - main.len();

    // the repos the agents worked in, busiest first
    let mut by_root: BTreeMap<PathBuf, f64> = BTreeMap::new();
    for s in &main {
        if s.cwd.is_empty() {
            continue;
        }
        if let Some(root) = config::find_repo_root(&[Some(PathBuf::from(&s.cwd))]) {
            *by_root.entry(root).or_default() += s.active;
        }
    }
    let mut roots: Vec<(PathBuf, f64)> = by_root.into_iter().collect();
    roots.sort_by(|a, b| b.1.total_cmp(&a.1));
    let root_set: BTreeSet<PathBuf> = roots.iter().map(|(r, _)| r.clone()).collect();

    let settings = machine::settings(env);
    let mut emails: BTreeSet<String> = BTreeSet::new();
    let signed_in_as = account_email(&settings);
    if !signed_in_as.is_empty() {
        emails.insert(signed_in_as);
    }
    let global = Command::new("git").args(["config", "--global", "user.email"]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !global.is_empty() {
        emails.insert(global);
    }
    let git = shipping(&root_set, since, &emails);

    let my_paths: BTreeSet<String> = main.iter().flat_map(|s| s.edited.iter().cloned()).collect();
    let cork = cork_view(env, &roots, &my_paths, missed_since);

    // the numbers
    let active: f64 = all.iter().map(|s| s.active).sum();
    let mut models: BTreeMap<String, u64> = BTreeMap::new();
    for s in &main {
        if let Some((m, _)) = s.models.iter().max_by_key(|(_, n)| **n) {
            *models.entry(m.clone()).or_default() += 1;
        }
    }
    let mut models: Vec<(String, u64)> = models.into_iter().collect();
    models.sort_by(|a, b| b.1.cmp(&a.1));
    let mut tools: BTreeMap<&str, u64> = BTreeMap::new();
    for s in &main {
        *tools.entry(s.harness).or_default() += 1;
    }
    let prompts: Vec<&Prompt> = main.iter().flat_map(|s| s.prompts.iter()).collect();
    let short = prompts.iter().filter(|p| p.words < 10).count();
    let thanks = prompts.iter().filter(|p| p.thanks).count();
    let plan = main.iter().filter(|s| s.plan).count();
    let longest = main.iter().max_by(|a, b| a.active.total_cmp(&b.active)).map(|s| s.active).unwrap_or(0.0);
    let at_once = most_at_once(&main);
    let prs: BTreeSet<String> = all.iter().flat_map(|s| s.prs.iter().cloned()).collect();
    let mut hours = [0u64; 24];
    let mut weekdays = [0u64; 7];
    for p in &prompts {
        if let Some(t) = chrono::DateTime::from_timestamp(p.ts as i64, 0).map(|t| t.with_timezone(&chrono::Local)) {
            use chrono::{Datelike, Timelike};
            hours[t.hour() as usize] += 1;
            weekdays[t.weekday().num_days_from_monday() as usize] += 1;
        }
    }
    let night = hours[22] + hours[23] + hours[0] + hours[1] + hours[2] + hours[3];
    const DAYS: [&str; 7] = ["Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays", "Sundays"];
    let best_day = weekdays.iter().enumerate().max_by_key(|(_, n)| **n).filter(|(_, n)| **n > 0).map(|(i, _)| DAYS[i]);
    let best_hour = hours.iter().enumerate().max_by_key(|(_, n)| **n).filter(|(_, n)| **n > 0).map(|(h, _)| h);

    let axes = axes(&main, &git, &cork);
    let scored: Vec<f64> = axes.iter().filter_map(|(_, s, _)| *s).collect();
    let total = (!scored.is_empty()).then(|| scored.iter().sum::<f64>() / scored.len() as f64);
    let mut low: Vec<&(String, Option<f64>, String)> = axes.iter().filter(|(_, s, _)| s.is_some()).collect();
    low.sort_by(|a, b| a.1.unwrap_or(0.0).total_cmp(&b.1.unwrap_or(0.0)));
    let edges: Vec<(String, &'static str)> = low.iter().take(3).filter(|(_, s, _)| s.unwrap_or(100.0) < 80.0).map(|(a, _, _)| (a.clone(), tip(a))).collect();
    let cork_type = cork.habits.get("type").cloned().unwrap_or(Value::Null);

    let _ = crate::report::save_json(&stamp_path, &json!({"last": started}));

    if args.iter().any(|a| a == "--json") {
        let report = json!({
            "since": since, "days": days, "score": total.map(f64::round),
            "type": cork_type,
            "axes": axes.iter().map(|(a, s, why)| json!({"axis": a, "score": s.map(f64::round), "from": why})).collect::<Vec<_>>(),
            "growth_edge": edges.iter().map(|(a, t)| json!({"axis": a, "tip": t})).collect::<Vec<_>>(),
            "agents": {
                "sessions": main.len(), "subagents": subagents, "tools": tools, "agent_hours": active / 3600.0, "longest_s": longest,
                "most_at_once": at_once, "models": models, "prompts": prompts.len(), "short_prompts": short,
                "thanks": thanks, "plan_mode_sessions": plan, "pull_requests_in_sessions": prs.len(),
                "busiest_day": best_day, "busiest_hour": best_hour, "night_prompts": night,
            },
            "shipping": {
                "repos": git.repos, "commits": git.commits, "lines_added": git.added, "lines_removed": git.removed,
                "merges": git.merges, "pull_requests_merged": git.prs_merged, "conflict_fixes": git.conflict_fixes, "reverts": git.reverts,
            },
            "cork": {"card": cork.habits.get("card"), "week": cork.habits.get("week"), "streak": cork.habits.get("streak")},
            "missed": cork.missed, "now": cork.now,
        });
        println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
        return 0;
    }

    let paint = machine::Paint::new(env);
    let header = match total {
        Some(t) => format!("Cork score: {:.0}/100", t),
        None => "Cork score".to_string(),
    };
    println!("{header} · the last {days:.0} days on this machine");
    if let Some(name) = cork_type.get("name").and_then(Value::as_str) {
        println!("You're {} (your Cork type): {}", name, text(&cork_type, "line"));
    }

    println!();
    match last_run {
        Some(_) => println!("What you missed since you last ran it ({})", ago(started - missed_since)),
        None => println!("What you missed in the last day"),
    }
    if cork.missed.is_empty() {
        println!("  nothing: no teammate changed the files your agents work on");
    }
    for event in cork.missed.iter().take(6) {
        println!("  {} changed {} ({}), {}", text(event, "user"), text(event, "path"), text(event, "repo"), ago(started - event["ts"].as_f64().unwrap_or(started)));
    }
    if cork.missed.len() > 6 {
        println!("  … and {} more", cork.missed.len() - 6);
    }

    println!();
    println!("Right now");
    if cork.now.is_empty() {
        println!("  no one else is at work in your repos");
    }
    for row in cork.now.iter().take(8) {
        let who = if row["mine"].as_bool() == Some(true) { "you".to_string() } else { text(row, "user") };
        let on: String = [text(row, "task"), text(row, "path")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        let on = if on.chars().count() > 90 { format!("{}…", on.chars().take(89).collect::<String>().trim_end()) } else { on };
        println!("  {who}: {}{}", text(row, "repo"), if on.is_empty() { String::new() } else { format!(" · {on}") });
    }

    println!();
    println!("Your agents");
    println!("  {} sessions ({} subagents), {:.1} agent hours · longest {} · up to {} at once", main.len(), subagents, active / 3600.0, duration(longest), at_once);
    if tools.len() > 1 {
        println!("  tools: {}", tools.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(" · "));
    }
    if !models.is_empty() {
        let n: u64 = models.iter().map(|(_, c)| c).sum();
        println!("  models: {}", models.iter().take(3).map(|(m, c)| format!("{m} {:.0}%", 100.0 * *c as f64 / n as f64)).collect::<Vec<_>>().join(" · "));
    }
    if !prompts.is_empty() {
        println!(
            "  plan mode in {:.0}% of sessions · {:.0}% of prompts under 10 words · {} thank-you{}",
            100.0 * plan as f64 / main.len().max(1) as f64, 100.0 * short as f64 / prompts.len() as f64, thanks, if thanks == 1 { "" } else { "s" }
        );
    }
    if let (Some(day), Some(hour)) = (best_day, best_hour) {
        let owl = if prompts.is_empty() { 0.0 } else { night as f64 / prompts.len() as f64 };
        println!("  busiest on {day}, around {hour}:00{}", if owl >= 0.3 { format!(" · night owl: {:.0}% of prompts 10 PM–4 AM", owl * 100.0) } else { String::new() });
    }

    println!();
    println!("Shipping");
    if git.repos == 0 {
        println!("  no commits of yours in the repos your agents worked in");
    } else {
        println!(
            "  {} commits in {} repo{} · +{} −{} lines · {} pull request{} merged · {} merge{} · {} conflict fix{}",
            git.commits, git.repos, if git.repos == 1 { "" } else { "s" }, git.added, git.removed,
            git.prs_merged, if git.prs_merged == 1 { "" } else { "s" }, git.merges, if git.merges == 1 { "" } else { "s" },
            git.conflict_fixes, if git.conflict_fixes == 1 { "" } else { "es" }
        );
    }
    if !prs.is_empty() {
        println!("  {} pull request{} in your agents' sessions", prs.len(), if prs.len() == 1 { "" } else { "s" });
    }
    if let Some(week) = cork.habits.get("week").and_then(|w| w.get("last")) {
        let saved = week.get("tokens_saved").and_then(Value::as_f64).unwrap_or(0.0);
        println!(
            "  Cork this week: {} collision{} caught, {:.1}M tokens saved, {} handoff{}",
            week.get("catches").and_then(Value::as_u64).unwrap_or(0), if week.get("catches").and_then(Value::as_u64) == Some(1) { "" } else { "s" },
            saved / 1e6, week.get("handoffs").and_then(Value::as_u64).unwrap_or(0), if week.get("handoffs").and_then(Value::as_u64) == Some(1) { "" } else { "s" }
        );
    }

    println!();
    println!("Score{}", total.map(|t| format!(": {t:.0}/100")).unwrap_or_default());
    for (axis, score, why) in &axes {
        match score {
            Some(s) => println!("  {axis:<13}{:>4}  {}  {why}", format!("{s:.0}"), bar(*s)),
            None => println!("  {axis:<13} n/a  {}  {why}", "·".repeat(10)),
        }
    }
    if !edges.is_empty() {
        println!();
        println!("Growth edge");
        for (i, (axis, tip)) in edges.iter().enumerate() {
            println!("  {}. {axis}: {tip}", i + 1);
        }
    }
    println!();
    println!("Read on this machine; nothing was sent. {} has the numbers.", paint.command(&machine::cork_command(env, "score --json")));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, lines: &[Value]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        path
    }

    #[test]
    fn a_claude_code_session_reads_as_prompts_tools_tests_and_plan_mode() {
        let dir = std::env::temp_dir().join(format!("cork-score-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = write(&dir, "s1.jsonl", &[
            json!({"type": "permission-mode", "permissionMode": "plan", "sessionId": "s1"}),
            json!({"type": "user", "timestamp": "2026-12-20T10:00:00.000Z", "cwd": "/repo", "message": {"role": "user", "content": "Add a refund endpoint to billing.py that reverses a charge and records why, with a test"}}),
            json!({"type": "assistant", "timestamp": "2026-12-20T10:00:05.000Z", "message": {"model": "claude-opus-5-5", "content": [
                {"type": "tool_use", "id": "t1", "name": "TodoWrite", "input": {}},
                {"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/repo/billing.py"}}]}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:00:06.000Z", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t2", "content": "ok"}]}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:01:00.000Z", "message": {"role": "user", "content": "no, use the existing charge id instead"}}),
            json!({"type": "assistant", "timestamp": "2026-12-20T10:01:10.000Z", "message": {"model": "claude-opus-5-5", "content": [
                {"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "cargo test --release"}}]}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:02:00.000Z", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t3", "content": "test result: ok. 48 passed; 0 failed"}]}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:03:00.000Z", "message": {"role": "user", "content": "[Request interrupted by user]"}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:04:00.000Z", "message": {"role": "user", "content": "<command-name>/clear</command-name>"}}),
            json!({"type": "user", "timestamp": "2026-12-20T10:05:00.000Z", "message": {"role": "user", "content": "thanks!"}}),
            json!({"type": "pr-link", "prNumber": 12, "prRepository": "acme/api", "sessionId": "s1"}),
        ]);
        let s = read_claude(&path).unwrap();
        assert_eq!(s.cwd, "/repo");
        assert!(s.plan && s.todos, "plan mode and a to-do list");
        assert_eq!((s.edits, s.tool_calls), (1, 3));
        assert_eq!(s.prompts.len(), 3, "the person's three prompts; the interruption and the command are not prompts");
        assert!(!s.prompts[0].redirect && s.prompts[0].words >= 12);
        assert!(s.prompts[1].redirect, "\"no, … instead\" turns the agent around");
        assert!(s.prompts[2].thanks);
        assert_eq!(s.interrupts, 1);
        assert_eq!(s.tests, vec![(epoch_of("2026-12-20T10:02:00.000Z").unwrap(), true)]);
        assert_eq!(s.tested_after_edit(), Some(true), "the tests ran after the last change, and passed");
        assert_eq!(s.prs.len(), 1);
        assert_eq!(s.models.get("claude-opus-5-5"), Some(&2));
        assert!(s.active > 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_test_run_and_the_axes_it_moves() {
        assert!(failed_output("test result: FAILED. 47 passed; 1 failed"));
        assert!(failed_output("Tests: 2 failed, 40 passed"));
        assert!(!failed_output("test result: ok. 48 passed; 0 failed"));
        assert!(is_test_command("cd hooks && cargo test --release --no-fail-fast"));
        assert!(is_test_command("npm run test -- --watch=false"));
        assert!(!is_test_command("cargo build --release"));

        let mut green = Session { prompts: vec![prompt_of("Add a refund endpoint that reverses a charge and records the reason why", 1.0, true)], tool_calls: 10, edits: 1, last_edit: 5.0, tests: vec![(6.0, true)], plan: true, ..Default::default() };
        green.start = 1.0;
        green.end = 9.0;
        let red = Session { prompts: vec![prompt_of("fix it", 1.0, true), prompt_of("no, stop", 2.0, false)], tool_calls: 10, tool_errors: 5, edits: 1, last_edit: 5.0, tests: vec![(6.0, false)], ..Default::default() };
        let git = Shipping { commits: 10, merges: 4, conflict_fixes: 1, ..Default::default() };
        let cork = CorkView { overrode: 1, blocks: Some(10), undone: Some((20, 2)), ..Default::default() };
        let main = vec![&green, &red];
        let scored = axes(&main, &git, &cork);
        let by = |name: &str| scored.iter().find(|(a, _, _)| a == name).and_then(|(_, s, _)| *s).unwrap();
        assert!((0.0..=100.0).contains(&by("Steering")));
        // one of two tested sessions ended green; 15 of 20 tool calls worked
        assert!((by("Execution") - 100.0 * (0.6 * 0.5 + 0.4 * 0.75)).abs() < 0.01);
        // both sessions tested after changing code; 18 of 20 changes kept
        assert!((by("Engineering") - 100.0 * (0.5 * 1.0 + 0.5 * 0.9)).abs() < 0.01);
        // 9 of 10 blocks adapted to; 3 of 4 merges without a conflict fix
        assert!((by("Coordination") - 100.0 * (0.6 * 0.9 + 0.4 * 0.75)).abs() < 0.01);
        assert!(scored.iter().all(|(_, _, why)| !why.is_empty()), "every axis says what it came from");
    }

    #[test]
    fn the_most_agents_at_once_counts_overlapping_sessions() {
        let s = |a: f64, b: f64| Session { start: a, end: b, ..Default::default() };
        let (one, two, three) = (s(0.0, 10.0), s(5.0, 15.0), s(12.0, 20.0));
        assert_eq!(most_at_once(&[&one, &two, &three]), 2);
        assert_eq!(most_at_once(&[]), 0);
    }
}
