//! `cork eval`: how you and your agents worked, scored, read on this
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
//!   comes from (`AXES` says how), your Cork type, and a growth edge;
//! - **your record** (Cork's evals, the engine's evals.rs): your agents'
//!   changes in each repo, how many someone undid, by area and by model,
//!   and the bar a repo sets;
//! - **your weeks**: each finished week's score, and the axes that moved;
//! - **your sheet**: a page your own agent writes about how you work.
//!
//!   cork eval [--since 30d] [--json]
//!   cork eval --write [--save|--share]
//!                                 your agent writes your sheet (and keeps it on Cork)
//!   cork eval --save | --share | --unshare [--server NAME] [--repo [REPO]] [--desc "…"]
//!                                 keep it for a server (this machine's, or the one named) or
//!                                 one repo in it; teammates there read it once shared
//!   --repo [REPO], with no value the repo it runs in: the eval reads only the work in it and
//!                                 is about what works best there; --desc says what it is for
//!   cork eval team [--json]     everyone's record in this repo, and the bar
//!   cork eval require AREA [--changes N] [--undone-at-most P%] | drop AREA | watch | enforce
//!   cork eval upload on|off     each finished week's numbers to your dashboard (on)
//!
//! Every source is optional: no account, no git, no Codex, and the report
//! says what it has. The report itself is read on this machine. What
//! leaves it: each finished week's numbers (`eval-weeks`, run detached at
//! session start: the axes, the session count and the counts behind them,
//! never a prompt, a path or code) go to the person's own dashboard when
//! they have an account and `upload` is on; the sheet goes only when they
//! put it there. Writing the sheet runs their own `claude` or `codex` on
//! their plan, with no tools and no hooks, and hands it their score and a
//! sample of their prompts, and what ways.rs read about how they work: it
//! writes the page about them and, beside it, how to work the way they do
//! as rules anyone can follow in any codebase.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::machine;
use crate::transcript::{active_seconds, beat_of, epoch_of, not_typed, Beat};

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
pub(crate) fn is_test_command(command: &str) -> bool {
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


#[derive(Default, Clone, Debug)]
pub(crate) struct Prompt {
    pub(crate) ts: f64,
    pub(crate) words: usize,
    pub(crate) redirect: bool,
    pub(crate) thanks: bool,
    /// its first words, for the sheet's writer (never sent to Cork)
    pub(crate) text: String,
    /// the kinds of concrete thing it names, and the engineering words it
    /// uses (asks.rs)
    pub(crate) anchors: Vec<&'static str>,
    pub(crate) terms: Vec<&'static str>,
}

/// The person turning the agent around or stopping it, and what the agent
/// had just done: what they want done differently (ways.rs).
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct Correction {
    pub(crate) ts: f64,
    /// "ran `git push`", "Edit /repo/billing.py", "replied"
    pub(crate) after: String,
    /// the file the agent's last action touched, when it touched one
    pub(crate) path: String,
    /// what they said ("" for a bare interruption)
    pub(crate) said: String,
    pub(crate) interrupt: bool,
}

/// One agent session, as its transcript tells it.
#[derive(Default, Clone, Debug)]
pub(crate) struct Session {
    pub(crate) harness: &'static str,
    pub(crate) cwd: String,
    pub(crate) sub: bool,
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) active: f64,
    pub(crate) models: BTreeMap<String, u64>,
    pub(crate) prompts: Vec<Prompt>,
    pub(crate) interrupts: u64,
    pub(crate) plan: bool,
    pub(crate) todos: bool,
    pub(crate) tool_calls: u64,
    pub(crate) tool_errors: u64,
    pub(crate) edits: u64,
    pub(crate) edited: BTreeSet<String>,
    pub(crate) last_edit: f64,
    /// (when, passed)
    pub(crate) tests: Vec<(f64, bool)>,
    pub(crate) prs: BTreeSet<String>,
    pub(crate) corrections: Vec<Correction>,
    /// tool calls the person refused at the permission prompt: (action, path)
    pub(crate) refused: Vec<(String, String)>,
    /// the shell commands the agent ran, in order: (when, command)
    pub(crate) commands: Vec<(f64, String)>,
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

/// How much of a prompt the sheet's writer sees.
const PROMPT_CHARS: usize = 400;

/// The part of a shell command that says what it runs: before a heredoc's
/// body, without quoted text (a commit message that says "cargo test" runs
/// no tests).
pub(crate) fn command_head(command: &str) -> String {
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    let head = command.split("<<").next().unwrap_or(command);
    re(&QUOTED, r#""[^"]*"|'[^']*'"#).replace_all(head, "\"\"").to_string()
}

/// A shell command in a few words, as a habit reads: `cd hooks && cargo
/// test --release 2>&1 | tail` is "cargo test --release (in hooks)".
/// Assignments (`TOKEN=…`), quoted text and what a pipe does with the
/// output are left out, so a command's secrets and data never come along.
pub(crate) fn command_shape(command: &str) -> String {
    let first = command.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let mut place = String::new();
    let mut rest = first;
    // `cd X && …`: where it ran
    if let Some(after_cd) = rest.strip_prefix("cd ") {
        if let Some((dir, tail)) = after_cd.split_once("&&") {
            let dir = dir.trim().trim_matches(['"', '\'']).trim_end_matches('/');
            place = dir.rsplit('/').next().unwrap_or("").to_string();
            rest = tail.trim();
        }
    }
    let rest = rest.split(['|', ';']).next().unwrap_or("").split("&&").next().unwrap_or("").trim();
    let mut words: Vec<String> = Vec::new();
    for (i, w) in rest.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-')).enumerate() {
        // the program: its name, quoted or by path (`"$HOME/.cork/bin/cork"` is cork)
        let w = if i == 0 { w.trim_matches(['"', '\'']).rsplit('/').next().unwrap_or(w).to_string() } else { w.to_string() };
        if i > 0 && (w.starts_with(['"', '\'', '>', '<', '$', '`']) || w.starts_with("2>")) || words.len() == 6 {
            break;
        }
        if w.contains('=') && !w.starts_with('-') {
            continue;
        }
        words.push(if w.chars().count() > 40 { "…".to_string() } else { w });
    }
    let mut shape: String = words.join(" ");
    if !place.is_empty() && place != "." && !place.is_empty() {
        shape = format!("{shape} (in {place})");
    }
    shape
}

/// What a tool call did, in a few words, and the file it touched.
fn action_of(name: &str, input: &Value) -> (String, String) {
    let path = ["file_path", "notebook_path", "path"].iter().map(|k| text(input, k)).find(|p| !p.is_empty()).unwrap_or_default();
    match name {
        "Bash" => (format!("ran `{}`", command_shape(&text(input, "command"))), String::new()),
        _ if !path.is_empty() => (format!("{name} {path}"), path),
        _ => (name.to_string(), String::new()),
    }
}

pub(crate) fn prompt_of(text: &str, ts: f64, first: bool) -> Prompt {
    let ask = crate::asks::read(text);
    Prompt {
        ts,
        words: text.split_whitespace().count(),
        redirect: !first && is_redirect(text),
        thanks: is_thanks(text),
        text: text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(PROMPT_CHARS).collect(),
        anchors: ask.anchors,
        terms: ask.terms,
    }
}

/// A Claude Code transcript (`~/.claude/projects/<folder>/<session>.jsonl`,
/// a subagent's under `subagents/`).
fn read_claude(path: &Path) -> Option<Session> {
    let body = std::fs::read_to_string(path).ok()?;
    let mut s = Session { harness: "Claude Code", sub: path.components().any(|c| c.as_os_str() == "subagents"), ..Default::default() };
    let mut last_beat: Option<(f64, Beat)> = None;
    let mut test_ids: HashMap<String, f64> = HashMap::new();
    // what the agent did last, and each tool call by id: what a correction
    // or a refusal was about
    let mut last_action: (String, String) = (String::new(), String::new());
    let mut actions: HashMap<String, (String, String)> = HashMap::new();
    for line in body.lines() {
        if let Some(beat) = beat_of(line) {
            if let Some(prev) = last_beat {
                s.active += active_seconds(prev, beat);
            }
            last_beat = Some(beat);
        }
        // a tool's result can be megabytes: parse it only when it is a test
        // run's, or the person refused the call
        let tool_result = line.contains("\"tool_result\"");
        let refused = tool_result && line.contains("doesn't want to proceed with this tool use");
        if refused {
            if let Some(id) = serde_json::from_str::<Value>(line).ok().and_then(|e| {
                e.pointer("/message/content").and_then(Value::as_array).and_then(|b| b.iter().find_map(|b| b.get("tool_use_id").and_then(Value::as_str).map(str::to_string)))
            }) {
                if let Some(action) = actions.get(&id) {
                    s.refused.push(action.clone());
                }
            }
            continue;
        }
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
                let blocks: Vec<Value> = message.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
                if blocks.iter().any(|b| text(b, "type") == "text") && !blocks.iter().any(|b| text(b, "type") == "tool_use") {
                    last_action = ("replied".to_string(), String::new());
                }
                for block in &blocks {
                    if text(block, "type") != "tool_use" {
                        continue;
                    }
                    s.tool_calls += 1;
                    let name = text(block, "name");
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    last_action = action_of(&name, &input);
                    actions.insert(text(block, "id"), last_action.clone());
                    if name == "Bash" {
                        s.commands.push((ts, text(&input, "command")));
                    }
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
                        "Bash" if is_test_command(&command_head(&text(&input, "command"))) => {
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
                    s.corrections.push(Correction { ts, after: last_action.0.clone(), path: last_action.1.clone(), said: String::new(), interrupt: true });
                // Cork's own wake prompt is no prompt of the person's
                } else if !not_typed(&said) && !crate::wake::is_wake_prompt(&said) {
                    let first = s.prompts.is_empty();
                    let prompt = prompt_of(&said, ts, first);
                    // a turnaround, or what they said right after stopping it
                    let stopped = s.corrections.last().is_some_and(|c| c.interrupt && c.said.is_empty() && c.ts >= ts - 600.0);
                    if prompt.redirect || stopped {
                        let said: String = prompt.text.chars().take(300).collect();
                        match s.corrections.last_mut().filter(|_| stopped) {
                            Some(c) => c.said = said,
                            None => s.corrections.push(Correction { ts, after: last_action.0.clone(), path: last_action.1.clone(), said, interrupt: false }),
                        }
                    }
                    s.prompts.push(prompt);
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
    let mut last_action: (String, String) = (String::new(), String::new());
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
                        if !not_typed(&said) && !crate::wake::is_wake_prompt(&said) {
                            let first = s.prompts.is_empty();
                            let prompt = prompt_of(&said, ts, first);
                            let stopped = s.corrections.last().is_some_and(|c| c.interrupt && c.said.is_empty() && c.ts >= ts - 600.0);
                            if prompt.redirect || stopped {
                                let said: String = prompt.text.chars().take(300).collect();
                                match s.corrections.last_mut().filter(|_| stopped) {
                                    Some(c) => c.said = said,
                                    None => s.corrections.push(Correction { ts, after: last_action.0.clone(), path: last_action.1.clone(), said, interrupt: false }),
                                }
                            }
                            s.prompts.push(prompt);
                        }
                    }
                    "message" if text(&payload, "role") == "assistant" => {
                        if !model.is_empty() {
                            *s.models.entry(model.clone()).or_default() += 1;
                        }
                        last_action = ("replied".to_string(), String::new());
                    }
                    "function_call" | "custom_tool_call" => {
                        s.tool_calls += 1;
                        let name = text(&payload, "name");
                        let args = format!("{}{}", text(&payload, "arguments"), text(&payload, "input"));
                        if name == "apply_patch" || args.contains("*** Begin Patch") {
                            s.edits += 1;
                            s.last_edit = s.last_edit.max(ts);
                            let files: Vec<String> = args.lines()
                                .filter_map(|l| l.strip_prefix("*** Update File: ").or_else(|| l.strip_prefix("*** Add File: ")))
                                .map(|f| f.trim().to_string()).collect();
                            last_action = (format!("Edit {}", files.first().cloned().unwrap_or_default()), files.first().cloned().unwrap_or_default());
                            s.edited.extend(files);
                        } else if name == "update_plan" {
                            s.todos = true;
                        } else {
                            // a shell call: `{"command": ["bash", "-lc", "…"]}` or `{"cmd": "…"}`
                            let parsed: Value = serde_json::from_str(&text(&payload, "arguments")).unwrap_or(Value::Null);
                            let command = match parsed.get("command").or_else(|| parsed.get("cmd")) {
                                Some(Value::Array(parts)) => parts.last().and_then(Value::as_str).unwrap_or("").to_string(),
                                Some(Value::String(c)) => c.clone(),
                                _ => String::new(),
                            };
                            if !command.is_empty() {
                                last_action = (format!("ran `{}`", command_shape(&command)), String::new());
                                s.commands.push((ts, command.clone()));
                            } else {
                                last_action = (name.clone(), String::new());
                            }
                            if is_test_command(&command_head(if command.is_empty() { &args } else { &command })) {
                                test_calls.insert(text(&payload, "call_id"), ts);
                            }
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
                    s.corrections.push(Correction { ts, after: last_action.0.clone(), path: last_action.1.clone(), said: String::new(), interrupt: true });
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
pub(crate) struct Shipping {
    repos: usize,
    pub(crate) commits: u64,
    added: u64,
    removed: u64,
    merges: u64,
    pub(crate) prs_merged: u64,
    conflict_fixes: u64,
    reverts: u64,
    hours: [u64; 24],
    weekdays: [u64; 7],
    /// each commit's files and lines (lockfiles and generated files left
    /// out), and its subject's words
    pub(crate) commit_files: Vec<u64>,
    pub(crate) commit_lines: Vec<u64>,
    pub(crate) subject_words: Vec<u64>,
    /// commits that changed a test file
    pub(crate) with_tests: u64,
    /// lines changed per language
    pub(crate) languages: BTreeMap<String, u64>,
    /// commits made straight on the default branch, not through a branch
    pub(crate) on_main: u64,
}

/// A file that is not anyone's code: a lockfile, a build's output.
fn generated(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".lock") || name.ends_with("-lock.json") || name.ends_with(".min.js") || name.ends_with(".map")
        || ["dist/", "build/", "node_modules/", "vendor/", "target/", ".next/"].iter().any(|d| path.contains(d))
}

/// The language a file is written in, by its extension.
pub(crate) fn language(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next().filter(|e| e.len() < path.len())?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => "Rust",
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "py" => "Python",
        "go" => "Go",
        "rb" => "Ruby",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" => "C++",
        "cs" => "C#",
        "php" => "PHP",
        "sql" => "SQL",
        "sh" | "bash" | "zsh" => "Shell",
        "css" | "scss" => "CSS",
        "html" => "HTML",
        "md" | "mdx" => "Markdown",
        "dart" => "Dart",
        "ex" | "exs" => "Elixir",
        "vue" => "Vue",
        "svelte" => "Svelte",
        _ => return None,
    })
}

fn is_test_path(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.contains("/tests/") || p.starts_with("tests/") || p.contains("/test/") || p.contains("__tests__") || p.contains(".test.") || p.contains(".spec.")
        || p.contains("_test.") || p.rsplit('/').next().is_some_and(|n| n.starts_with("test_"))
}

/// A repo's `origin`, as git has it.
pub(crate) fn git_remote(root: &Path) -> String {
    git_out(root, &["remote", "get-url", "origin"]).trim().to_string()
}

fn git_out(root: &Path, args: &[&str]) -> String {
    Command::new("git").arg("-C").arg(root).args(args).stderr(std::process::Stdio::null()).output()
        .ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

/// Your commits from `since` (until `until`, when given) in each repo your
/// agents worked in, by every email you commit as there.
fn shipping(roots: &BTreeSet<PathBuf>, since: f64, until: Option<f64>, emails: &BTreeSet<String>) -> Shipping {
    let mut out = Shipping::default();
    let since_arg = format!("--since=@{}", since as i64);
    let until_arg = format!("--until=@{}", until.unwrap_or(0.0) as i64);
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
        if until.is_some() {
            args.push(until_arg.as_str());
        }
        args.extend(authors.iter().map(String::as_str));
        let log = git_out(root, &args);
        if log.is_empty() {
            continue;
        }
        out.repos += 1;
        let mut counting = false;
        // the commit being read: its files, lines and whether it changed a test
        let mut current: Option<(u64, u64, bool)> = None;
        let close = |out: &mut Shipping, current: &mut Option<(u64, u64, bool)>| {
            if let Some((files, lines, tests)) = current.take() {
                out.commit_files.push(files);
                out.commit_lines.push(lines);
                out.with_tests += u64::from(tests);
            }
        };
        for line in log.lines() {
            if let Some(rest) = line.strip_prefix('@') {
                close(&mut out, &mut current);
                let (hash, rest) = rest.split_once(' ').unwrap_or((rest, ""));
                let (at, subject) = rest.split_once(' ').unwrap_or((rest, ""));
                counting = seen.insert(hash.to_string());
                if !counting {
                    continue;
                }
                out.commits += 1;
                current = Some((0, 0, false));
                out.subject_words.push(subject.split_whitespace().count() as u64);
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
                if let (Some(a), Some(d), Some(path)) = (cols.next(), cols.next(), cols.next()) {
                    let (a, d) = (a.parse::<u64>().unwrap_or(0), d.parse::<u64>().unwrap_or(0));
                    out.added += a;
                    out.removed += d;
                    if let Some(c) = current.as_mut().filter(|_| !generated(path)) {
                        c.0 += 1;
                        c.1 += a + d;
                        c.2 |= is_test_path(path);
                        if let Some(lang) = language(path) {
                            *out.languages.entry(lang.to_string()).or_default() += a + d;
                        }
                    }
                }
            }
        }
        close(&mut out, &mut current);
        // straight on the default branch: its first-parent line, merges left out
        let default = ["origin/main", "origin/master", "main", "master"].into_iter()
            .find(|b| !git_out(root, &["rev-parse", "--verify", "-q", b]).trim().is_empty());
        if let Some(branch) = default {
            let mut args: Vec<&str> = vec!["log", since_arg.as_str(), "--first-parent", "--no-merges", "--format=%H", branch];
            if until.is_some() {
                args.push(until_arg.as_str());
            }
            args.extend(authors.iter().map(String::as_str));
            out.on_main += git_out(root, &args).lines().filter(|l| !l.trim().is_empty()).count() as u64;
        }
        let mut args: Vec<&str> = vec!["log", since_arg.as_str(), "--branches", "--remotes", "--merges", "--format=%H %s"];
        if until.is_some() {
            args.push(until_arg.as_str());
        }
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
    /// your record in each repo: `{repo, card, policy}`
    record: Vec<Value>,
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
/// people's evals, and your Cork type. With a `window`, only your record
/// in it (a week's numbers).
fn cork_view(env: &Env, roots: &[(PathBuf, f64)], my_paths: &BTreeSet<String>, missed_since: f64, window: Option<(f64, f64)>) -> CorkView {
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
        let mut ask = json!({"repo_id": cfg.repo_id});
        if let Some((since, until)) = window {
            ask["since"] = json!(since);
            ask["until"] = json!(until);
            let evals = crate::http::post(&cfg.server, "/evals", &cfg.token, &ua, &ask, Duration::from_secs(5)).unwrap_or(Value::Null);
            // a server older than the window answers for 90 days: not this week's
            let days = evals.get("lookback_days").and_then(Value::as_f64).unwrap_or(f64::MAX);
            if days <= ((until - since) / 86_400.0).ceil() {
                add_my_cards(&mut view, &mut undone, &evals, &me_email, &cfg.repo_id);
            }
            continue;
        }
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
                // the name it has now: a renamed repo's history stays under its first one
                let repo = [text(row, "repo_name"), text(row, "repo_id")].into_iter().find(|r| !r.is_empty()).unwrap_or_else(|| cfg.repo_id.clone());
                view.now.push(json!({
                    "repo": repo, "user": text(row, "user"), "task": text(row, "task"),
                    "path": text(row, "current_path"), "mine": mine(&text(row, "user")),
                }));
            }
        }
        let evals = crate::http::post(&cfg.server, "/evals", &cfg.token, &ua, &ask, Duration::from_secs(5)).unwrap_or(Value::Null);
        add_my_cards(&mut view, &mut undone, &evals, &me_email, &cfg.repo_id);
    }
    if undone.0 > 0 {
        view.undone = Some(undone);
    }
    view.missed.sort_by(|a, b| b["ts"].as_f64().partial_cmp(&a["ts"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    view
}

/// Your card in one repo's evals answer, added to the view.
fn add_my_cards(view: &mut CorkView, undone: &mut (u64, u64), evals: &Value, me_email: &str, repo: &str) {
    for card in evals.get("people").and_then(Value::as_array).into_iter().flatten() {
        let who = text(card, "person");
        if who == me_email || who == "this machine" {
            undone.0 += card.get("changes").and_then(Value::as_u64).unwrap_or(0);
            undone.1 += card.get("undone").and_then(Value::as_u64).unwrap_or(0);
            view.overrode += card.get("overrode").and_then(Value::as_u64).unwrap_or(0);
            if let Some(blocks) = card.get("blocks").and_then(Value::as_u64) {
                view.blocks = Some(view.blocks.unwrap_or(0) + blocks);
            }
            view.record.push(json!({"repo": repo, "card": card, "policy": evals.get("policy").cloned().unwrap_or(Value::Null)}));
        }
    }
}

// ----------------------------------------------------------------- score

/// How each axis is figured, said where the score is shown (`--json` has
/// the inputs). Each is 0 to 100; an axis without its inputs is left out of
/// the total rather than guessed.
pub const AXES: [(&str, &str); 5] = [
    ("Steering", "first prompts with enough to go on (12+ words, or the exact file, function, status or error), asks that name the exact thing, and few mid-task turnarounds or interruptions"),
    ("Execution", "sessions that end with their tests passing after the last change, and tool calls that work"),
    ("Engineering", "sessions that change code and then run the tests, and changes no one had to undo"),
    ("Planning", "plan mode, and to-do lists on the longer sessions"),
    ("Coordination", "Cork's blocks your agents adapted to instead of going around, and merges without conflict fixes"),
];

fn share(n: u64, of: u64) -> Option<f64> {
    (of > 0).then(|| n as f64 / of as f64)
}

/// The asks in these sessions (prompts of `asks::ASK_WORDS` or more), and
/// how many of them named something exact.
fn exact_asks(main: &[&Session]) -> (u64, u64) {
    let asks: Vec<&Prompt> = main.iter().flat_map(|s| s.prompts.iter()).filter(|p| p.words >= crate::asks::ASK_WORDS).collect();
    (asks.len() as u64, asks.iter().filter(|p| !p.anchors.is_empty()).count() as u64)
}

/// How you ask, for the report: the asks, those that named something
/// exact, each kind of thing named (prompts that named it), and the
/// engineering words used, most used first. Read here and shown here (and
/// to the sheet's writer); the week sent to Cork carries only Steering's
/// counts.
fn how_you_ask(main: &[&Session]) -> Value {
    let (asks, exact) = exact_asks(main);
    let prompts: Vec<&Prompt> = main.iter().flat_map(|s| s.prompts.iter()).collect();
    let mut named: Vec<(&str, usize)> = crate::asks::KINDS.iter()
        .map(|(kind, label)| (*label, prompts.iter().filter(|p| p.anchors.contains(kind)).count()))
        .filter(|(_, n)| *n > 0)
        .collect();
    named.sort_by(|a, b| b.1.cmp(&a.1));
    let named: Vec<Value> = named.iter().map(|(label, n)| json!({"what": label, "prompts": n})).collect();
    let mut terms: BTreeMap<&str, u64> = BTreeMap::new();
    for term in prompts.iter().flat_map(|p| p.terms.iter()) {
        *terms.entry(term).or_default() += 1;
    }
    let mut terms: Vec<(&str, u64)> = terms.into_iter().collect();
    terms.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    json!({
        "asks": asks, "exact": exact, "named": named, "terms_in_all": terms.len(),
        "terms": terms.iter().take(12).map(|(term, n)| json!({"term": term, "prompts": n})).collect::<Vec<_>>(),
    })
}

/// The five axes, each with its score and the counts behind it.
fn axes(main: &[&Session], git: &Shipping, cork: &CorkView) -> Vec<(String, Option<f64>, String)> {
    let first_prompts: Vec<&Prompt> = main.iter().filter_map(|s| s.prompts.first()).collect();
    let all_prompts: u64 = main.iter().map(|s| s.prompts.len() as u64).sum();
    let later: u64 = all_prompts.saturating_sub(first_prompts.len() as u64);
    let turnarounds: u64 = main.iter().map(|s| s.prompts.iter().filter(|p| p.redirect).count() as u64 + s.interrupts).sum();
    // a short first prompt that names the exact thing has enough to go on
    let specific = first_prompts.iter().filter(|p| p.words >= 12 || !p.anchors.is_empty()).count() as u64;
    // asks (not "yes, go on") that name a file, a function, a status, an
    // error or a command: half of them is full marks, as an engineer's asks
    // run (asks.rs)
    let (asks, exact) = exact_asks(main);
    let named = share(exact, asks);
    let steering = match (share(specific, first_prompts.len() as u64), share(turnarounds, later.max(turnarounds))) {
        (Some(spec), turn) => Some(100.0 * match named {
            Some(n) => 0.3 * spec + 0.2 * (n / 0.5).min(1.0) + 0.5 * (1.0 - turn.unwrap_or(0.0)),
            None => 0.4 * spec + 0.6 * (1.0 - turn.unwrap_or(0.0)),
        }),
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
            "{} of first prompts had 12+ words or named the exact thing; {} of {asks} asks named a file, function, status, error or command; {} turnarounds or interruptions in {} later prompts",
            pct(share(specific, first_prompts.len() as u64)), pct(named), turnarounds, later)),
        ("Execution".into(), execution, format!(
            "{green} of {} sessions that changed code and tested it ended green; {} of tool calls worked",
            tested.len(), pct(tool_ok))),
        ("Engineering".into(), engineering, format!(
            "tests run after the last change in {} of {edited} sessions that changed code; {}",
            tested.len(),
            match cork.undone {
                Some((n, u)) => format!("{u} of {n} changes undone"),
                None => format!("{} revert commit(s) in {}", git.reverts, git.commits),
            })),
        ("Planning".into(), planning, format!(
            "plan mode in {planned} of {} sessions; to-do lists in {listed} of {} longer sessions",
            main.len(), long.len())),
        ("Coordination".into(), coordination, match cork.blocks {
            Some(_) => format!(
                "{} of {blocks} Cork block(s) gone around; {} merge(s), {} conflict fix(es)",
                cork.overrode.min(blocks), git.merges, git.conflict_fixes),
            None => format!("{} merge(s), {} conflict fix(es)", git.merges, git.conflict_fixes),
        }),
    ]
}

/// The tip for an axis that came out low.
fn tip(axis: &str) -> &'static str {
    match axis {
        "Steering" => "Put what done looks like in the first prompt, and name the exact thing: the file and function, the status code or error you saw, the command that fails. Fewer turnarounds later.",
        "Execution" => "End each task with the tests green: ask the agent to run them after its last change, or set the repo's check (verify) so Cork runs it after every write.",
        "Engineering" => "Have the agent run the tests before it calls a change done, and look at what got undone under Your record.",
        "Planning" => "Start the bigger tasks in plan mode (shift+tab in Claude Code) and let the agent keep a to-do list.",
        _ => "When Cork holds a write, let the agent adapt to the teammate's change instead of writing around it; cork eval team shows who went around.",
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

/// A score's bar, in its band's colour, its empty part grey.
fn paint_bar(paint: &machine::Paint, score: f64) -> String {
    let full = (score / 10.0).round().clamp(0.0, 10.0) as usize;
    format!("{}{}", paint.band(score, &"█".repeat(full)), paint.dim(&"░".repeat(10 - full)))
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

/// The emails you commit as: the account's, and git's global one.
fn my_emails(env: &Env) -> BTreeSet<String> {
    let mut emails: BTreeSet<String> = BTreeSet::new();
    let signed_in_as = account_email(&machine::settings(env));
    if !signed_in_as.is_empty() {
        emails.insert(signed_in_as);
    }
    let global = Command::new("git").args(["config", "--global", "user.email"]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if !global.is_empty() {
        emails.insert(global);
    }
    emails
}

/// The repos the sessions worked in, busiest first.
fn roots_of(main: &[&Session]) -> Vec<(PathBuf, f64)> {
    let mut by_root: BTreeMap<PathBuf, f64> = BTreeMap::new();
    for s in main {
        if s.cwd.is_empty() {
            continue;
        }
        if let Some(root) = config::find_repo_root(&[Some(PathBuf::from(&s.cwd))]) {
            *by_root.entry(root).or_default() += s.active;
        }
    }
    let mut roots: Vec<(PathBuf, f64)> = by_root.into_iter().collect();
    roots.sort_by(|a, b| b.1.total_cmp(&a.1));
    roots
}

/// The total (the scored axes' mean), and the growth edge: the lowest
/// axes under 80, each with its tip.
fn total_and_edge(axes: &[(String, Option<f64>, String)]) -> (Option<f64>, Vec<(String, &'static str)>) {
    let scored: Vec<f64> = axes.iter().filter_map(|(_, s, _)| *s).collect();
    let total = (!scored.is_empty()).then(|| scored.iter().sum::<f64>() / scored.len() as f64);
    let mut low: Vec<&(String, Option<f64>, String)> = axes.iter().filter(|(_, s, _)| s.is_some()).collect();
    low.sort_by(|a, b| a.1.unwrap_or(0.0).total_cmp(&b.1.unwrap_or(0.0)));
    let edge = low.iter().take(3).filter(|(_, s, _)| s.unwrap_or(100.0) < 80.0).map(|(a, _, _)| (a.clone(), tip(a))).collect();
    (total, edge)
}

// ----------------------------------------------------------------- weeks

const DAY_S: f64 = 86_400.0;
const WEEK_S: f64 = 7.0 * DAY_S;
/// Finished weeks worked out the first time, from the transcripts left.
const BACKFILL_WEEKS: i64 = 8;
/// A week due (or not yet sent) is tried again after this long.
const WEEKS_RETRY_S: f64 = 6.0 * 3600.0;
/// A move, as the dashboard counts one (the engine's scores.rs): this many
/// points, between two weeks of at least `MIN_SESSIONS` sessions.
const MOVE: f64 = 10.0;
const MIN_SESSIONS: u64 = 3;

fn weeks_path(env: &Env) -> PathBuf {
    machine::local_dir(env).join("eval-weeks.json")
}

fn told_path(env: &Env) -> PathBuf {
    machine::local_dir(env).join("eval-told.json")
}

/// Monday 00:00 UTC of the week `ts` is in (1970-01-01 was a Thursday).
fn monday_of(ts: f64) -> f64 {
    let day = (ts / DAY_S).floor();
    (day - (day + 3.0).rem_euclid(7.0)) * DAY_S
}

/// `2026-12-14`: how a week is keyed, here and on the dashboard.
fn day_key(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// `W51` for the week keyed `2026-12-14`.
fn week_label(key: &str) -> String {
    use chrono::Datelike;
    chrono::NaiveDate::parse_from_str(key, "%Y-%m-%d").map(|d| format!("W{:02}", d.iso_week().week())).unwrap_or_else(|_| key.to_string())
}

/// Whether each finished week's numbers go to the person's dashboard: on
/// unless `cork eval upload off`.
fn upload_on(env: &Env) -> bool {
    machine::settings(env).pointer("/eval/upload").and_then(Value::as_bool) != Some(false)
}

/// This machine's account, its server and credential; None in the free
/// version.
fn account(env: &Env) -> Option<(String, String)> {
    let settings = machine::settings(env);
    if text(&settings, "mode") != "cloud" {
        return None;
    }
    let server = config::canonical_server(&text(&settings, "server_url"));
    let creds = config::load_json(&config::credentials_path(env));
    let token = config::resolve_token(&creds, &server, &text(&settings, "workspace"));
    (!server.is_empty() && !token.is_empty()).then_some((server, token))
}

/// One week's numbers, as kept here and sent: the score, the sessions,
/// each axis and the counts behind it, and the growth edge. Never a
/// prompt, a path or code.
fn week_numbers(main: &[&Session], git: &Shipping, cork: &CorkView) -> Value {
    let axes = axes(main, git, cork);
    let (total, edge) = total_and_edge(&axes);
    json!({
        "score": total.map(f64::round),
        "sessions": main.len(),
        "axes": axes.iter().map(|(a, s, _)| (a.clone(), json!(s.map(f64::round)))).collect::<serde_json::Map<_, _>>(),
        "from": axes.iter().map(|(a, _, why)| (a.clone(), json!(why))).collect::<serde_json::Map<_, _>>(),
        "edge": edge.iter().map(|(a, t)| json!({"axis": a, "tip": t})).collect::<Vec<_>>(),
    })
}

/// The axes that moved by `MOVE` or more from `prev` to `last`, biggest
/// first: "Steering up 12". None unless both weeks had `MIN_SESSIONS`.
fn moves(last: &Value, prev: &Value) -> Vec<String> {
    let enough = |w: &Value| w.get("sessions").and_then(Value::as_u64).unwrap_or(0) >= MIN_SESSIONS;
    if !enough(last) || !enough(prev) {
        return Vec::new();
    }
    let mut moved: Vec<(&str, f64)> = AXES
        .iter()
        .filter_map(|(axis, _)| {
            let to = last.pointer(&format!("/axes/{axis}"))?.as_f64()?;
            let from = prev.pointer(&format!("/axes/{axis}"))?.as_f64()?;
            Some((*axis, (to - from).round())).filter(|(_, change)| change.abs() >= MOVE)
        })
        .collect();
    moved.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
    moved.iter().map(|(axis, change)| format!("{axis} {} {}", if *change > 0.0 { "up" } else { "down" }, change.abs())).collect()
}

fn kept_weeks(env: &Env) -> Value {
    let kept = config::load_json(&weeks_path(env));
    if kept.is_object() { kept } else { json!({}) }
}

/// Weeks kept with sessions in them, not yet on the dashboard.
fn unsent(kept: &Value) -> serde_json::Map<String, Value> {
    kept.get("weeks").and_then(Value::as_object).into_iter().flatten()
        .filter(|(k, w)| w.get("sessions").and_then(Value::as_u64).unwrap_or(0) > 0 && kept.pointer(&format!("/sent/{k}")).is_none())
        .map(|(k, w)| (k.clone(), w.clone()))
        .collect()
}

/// At session start: once last week is over, work out its numbers,
/// detached (and send any not sent), at most every `WEEKS_RETRY_S`.
pub fn spawn_weeks_if_due(env: &Env) {
    if config::get(env, "CORK_EVAL_WEEKS").trim() == "0" {
        return;
    }
    let path = weeks_path(env);
    let mut kept = kept_weeks(env);
    let at = now();
    let last = day_key(monday_of(at) - WEEK_S);
    let to_send = upload_on(env) && account(env).is_some() && !unsent(&kept).is_empty();
    if kept.pointer(&format!("/weeks/{last}")).is_some() && !to_send {
        return;
    }
    if at - kept.get("tried").and_then(Value::as_f64).unwrap_or(0.0) < WEEKS_RETRY_S {
        return;
    }
    kept["tried"] = json!(at);
    crate::report::save_json(&path, &kept);
    let Ok(exe) = std::env::current_exe() else { return };
    let mut command = Command::new(exe);
    command.arg("eval-weeks").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}

/// `cork eval-weeks`: each finished week not yet kept (the last
/// `BACKFILL_WEEKS` the first time, from the transcripts still here),
/// worked out and kept on this machine; then the ones with sessions go to
/// the person's dashboard.
pub fn weeks_command(env: &Env) -> i32 {
    let started = now();
    let path = weeks_path(env);
    let mut kept = kept_weeks(env);
    let this_monday = monday_of(started);
    let due: Vec<f64> = (1..=BACKFILL_WEEKS)
        .map(|k| this_monday - k as f64 * WEEK_S)
        .filter(|m| kept.pointer(&format!("/weeks/{}", day_key(*m))).is_none())
        .collect();
    if let Some(oldest) = due.iter().copied().reduce(f64::min) {
        let all = sessions(env, oldest);
        let emails = my_emails(env);
        for monday in &due {
            let end = monday + WEEK_S;
            let main: Vec<&Session> = all.iter().filter(|s| !s.sub && s.start >= *monday && s.start < end).collect();
            let week = if main.is_empty() {
                json!({"sessions": 0})
            } else {
                let roots = roots_of(&main);
                let set: BTreeSet<PathBuf> = roots.iter().map(|(r, _)| r.clone()).collect();
                let git = shipping(&set, *monday, Some(end), &emails);
                let cork = cork_view(env, &roots, &BTreeSet::new(), 0.0, Some((*monday, end)));
                week_numbers(&main, &git, &cork)
            };
            kept["weeks"][day_key(*monday)] = week;
        }
        crate::report::save_json(&path, &kept);
    }
    let weeks = unsent(&kept);
    if weeks.is_empty() || !upload_on(env) {
        return 0;
    }
    let Some((server, token)) = account(env) else { return 0 };
    let body = json!({"machine": machine::machine_id(env), "name": machine::machine_name(env), "weeks": weeks});
    let answer = crate::http::post(&server, "/api/me/score/week", &token, &crate::report::user_agent(), &body, Duration::from_secs(15));
    if answer.ok().and_then(|a| a.get("ok").and_then(Value::as_bool)) == Some(true) {
        for key in weeks.keys() {
            kept["sent"][key] = json!(started);
        }
        crate::report::save_json(&path, &kept);
    }
    0
}

/// What a session with a person at it hears from `cork eval`, at most
/// once: the axes that moved last week (once per week), else, once per
/// machine, the offer of a sheet. None most of the time.
pub fn session_note(env: &Env) -> Option<String> {
    let kept = kept_weeks(env);
    let path = told_path(env);
    let mut told = config::load_json(&path);
    if !told.is_object() {
        told = json!({});
    }
    let this_monday = monday_of(now());
    let (last, prev) = (day_key(this_monday - WEEK_S), day_key(this_monday - 2.0 * WEEK_S));
    if text(&told, "moves") != last {
        if let (Some(l), Some(p)) = (kept.pointer(&format!("/weeks/{last}")), kept.pointer(&format!("/weeks/{prev}"))) {
            let moved = moves(l, p);
            if !moved.is_empty() {
                told["moves"] = json!(last);
                crate::report::save_json(&path, &told);
                return Some(format!(
                    "Cork eval: last week, {} against the week before. When it fits, tell the user in one line, and that `{}` shows why.",
                    moved.join(", "),
                    machine::cork_command(env, "eval")
                ));
            }
        }
    }
    if told.get("sheet_offered").is_none() && !sheet_md_path(env).is_file() {
        let sessions: u64 = kept.get("weeks").and_then(Value::as_object).into_iter().flatten()
            .map(|(_, w)| w.get("sessions").and_then(Value::as_u64).unwrap_or(0)).sum();
        let (kind, name) = if crate::harness::current() == "codex" { ("codex", "Codex") } else { ("claude", "Claude Code") };
        if sessions >= 5 && crate::wake::find_program(kind, env).is_some() {
            told["sheet_offered"] = json!(now());
            crate::report::save_json(&path, &told);
            return Some(format!(
                "Cork eval: Cork can have the user's own agent write them one page on how they work with AI agents: what works, \
where sessions slip, and three things to try, from their eval numbers and their sessions on this machine. When it fits, offer it \
once, in one line; it takes a few minutes and runs on their own {name} plan, and later they can just say \"evaluate me\". If \
they say yes, run `{}` with a 10-minute timeout and show them the sheet it prints.",
                machine::cork_command(env, "eval --write")
            ));
        }
    }
    None
}

// ----------------------------------------------------------------- sheet

/// How long the person's agent has to write it.
const SHEET_BUDGET: Duration = Duration::from_secs(540);
/// The first prompts and turnarounds the writer is shown, at most.
const SHEET_FIRST_PROMPTS: usize = 40;
const SHEET_TURNAROUNDS: usize = 20;

const SHEET_BRIEF: &str = "You are given what Cork read on a developer's machine about how they work with AI coding agents: \
their Cork eval for a recent window (a score on five axes, each with the counts it came from, plus their sessions, models, \
prompts and shipping), a sample of what they typed (the first prompt of recent sessions, and prompts that turned an agent \
around mid-task), and `ways`: the rules they wrote for their agents (CLAUDE.md, AGENTS.md, memory notes), each time they \
corrected or stopped an agent with what it had just done, the tool calls they refused, the checks their sessions run before a \
push, how their commits look, the phrases they say most, where they asked for care, the areas where corrections and undone \
changes pile up, and their pull request review comments. Write two parts, in plain Markdown.\n\
\n\
Part one, to them, in the second person, at most 350 words, in exactly this shape:\n\
\n\
# How you work with agents\n\
Two or three sentences on how they work, from the numbers, the prompts and the corrections.\n\
## What works\n\
Three bullets, each pointing at a number or a habit you saw.\n\
## Where sessions slip\n\
Two or three bullets.\n\
## Try next\n\
Three numbered, specific changes, each tied to one of the five axes, saying how they would see it move in cork eval.\n\
\n\
In part one never quote a prompt word for word (the phrases they say most you may quote), and name no files, repositories, \
companies or people.\n\
\n\
Then a line with only --- on it, and part two: how to work the way this developer does, for anyone, person or agent, in \
any codebase. Write it as rules for them, never about the developer, and keep every rule general: it must hold in any \
repository, so name no repositories, folders, files or products; a command may appear only as an example of a kind of check \
(\"run the type checker and the test suite, e.g. `tsc`, `cargo test`, before calling a change done\"). Turn a rule written for \
one repository into what it says about working in general, or leave it out.\n\
\n\
# How to work\n\
Sections, only the ones with something to say, in this order:\n\
## Prompting: what a request to an agent says before any work starts, from their strongest first prompts and from what their \
corrections had to add afterwards (the outcome wanted, the scope, what to leave alone, how to check it).\n\
## Ask before you start: the short questions to ask the person when a request leaves those out, from what their corrections \
turned out to be about (the wrong place, a broader change than asked, a restyle no one wanted, pushing too early).\n\
## Before you call it done\n\
## Never\n\
## How the code and commits look\n\
## How to report back\n\
## Go carefully with: the kinds of actions that need a yes first (production data, pushes, deletes, secrets, anything outside \
the ask).\n\
Under each, numbered rules, one line each, in the imperative, each ending with its evidence in square brackets: [written in \
CLAUDE.md], [written in memory notes], [corrected 6 times], [before 32 of 178 pushes], [refused 3 times], [2 of 9 changes \
undone]. Take rules from the written rules first, then from what the corrections, refusals, checks, commits and review \
comments show. Never make up a rule the data does not support; merge rules that say the same; at most 30. In part two name no \
people, customers, companies, repositories, email addresses, URLs or secrets, and no rule about Cork's own protocol.\n\
\n\
Reply with the two parts only.";

fn sheet_md_path(env: &Env) -> PathBuf {
    machine::local_dir(env).join("eval-sheet.md")
}

/// Part two of what the writer wrote: how to work the way the person does,
/// as rules anyone can follow in any codebase.
fn ways_md_path(env: &Env) -> PathBuf {
    machine::local_dir(env).join("eval-ways.md")
}

/// The writer's answer as (the sheet, the rules for anyone): split at
/// part two's heading, the `---` before it dropped.
fn split_parts(answer: &str) -> (String, String) {
    match answer.find("\n# How to work").map(|at| at + 1).or_else(|| answer.find("# Working in these repos")) {
        Some(at) => {
            let sheet = answer[..at].trim_end();
            let sheet = sheet.strip_suffix("---").unwrap_or(sheet).trim_end();
            (sheet.to_string(), answer[at..].trim().to_string())
        }
        None => (answer.trim().to_string(), String::new()),
    }
}

/// What a writer with no tools is told before anything else. Claude Code
/// still describes its memory and the project to it, and a writer that went
/// looking for them answered with its tool calls written out as text and no
/// sheet (December 23: 897 of 1,195 lines).
const WRITER_RULES: &str = "This run has no tools: do not call any, and never write a tool call out as text. \
Everything you need is in the message. Answer with the document only.";

/// Whether a writer's answer is a sheet: it has a heading, and no tool call
/// written out as text.
fn is_sheet(answer: &str) -> bool {
    let called = ["<invoke", "</invoke>", "<parameter name=", "<function_calls>"].iter().any(|t| answer.contains(t));
    !called && answer.lines().any(|l| l.starts_with("# "))
}

/// One run of the writer: (exit code, its answer). `Err` when it would not
/// start.
fn run_writer(kind: &str, program: &str, brief: &str, input: &str, dir: &std::path::Path) -> Result<(i32, String), String> {
    let last_message = dir.join("last-message.md");
    let _ = std::fs::remove_file(&last_message);
    let mut command = Command::new(program);
    if kind == "codex" {
        command.args(["exec", "--sandbox", "read-only", "--skip-git-repo-check", "--ephemeral", "-o"]).arg(&last_message)
            .arg(format!("{WRITER_RULES}\n\n{brief}"));
    } else {
        command
            .arg("-p").arg(brief)
            .args(["--append-system-prompt", WRITER_RULES])
            .args(["--output-format", "json", "--tools", "", "--strict-mcp-config", "--no-session-persistence"])
            .args(["--settings", r#"{"disableAllHooks": true}"#]);
    }
    command.current_dir(dir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped()).env("CORK_HEADLESS", "1");
    let mut child = command.spawn().map_err(|e| format!("could not start {program}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    let (code, answer) = crate::wake::wait_with_budget(child, SHEET_BUDGET);
    let text_of = if kind == "codex" {
        std::fs::read_to_string(&last_message).unwrap_or_default()
    } else {
        let parsed: Value = serde_json::from_str(answer.trim()).unwrap_or(Value::Null);
        if parsed.get("is_error").and_then(Value::as_bool) == Some(true) { String::new() } else { text(&parsed, "result") }
    };
    Ok((code, text_of))
}

fn sheet_meta_path(env: &Env) -> PathBuf {
    machine::local_dir(env).join("eval-sheet.json")
}

/// What the writer is handed: the report's numbers (never teammates' names
/// or paths) and a sample of the person's own prompts, newest first.
fn sheet_input(report: &Value, main: &[&Session], ways: &Value) -> String {
    let mut numbers = report.clone();
    if let Some(map) = numbers.as_object_mut() {
        for private in ["missed", "now", "record", "weeks", "sheet", "ways"] {
            map.remove(private);
        }
    }
    let mut recent: Vec<&&Session> = main.iter().collect();
    recent.sort_by(|a, b| b.start.total_cmp(&a.start));
    let first: Vec<&str> = recent.iter().filter_map(|s| s.prompts.first()).map(|p| p.text.as_str())
        .filter(|t| !t.is_empty()).take(SHEET_FIRST_PROMPTS).collect();
    let turnarounds: Vec<String> = recent.iter().flat_map(|s| s.prompts.iter().filter(|p| p.redirect))
        .map(|p| p.text.chars().take(200).collect()).take(SHEET_TURNAROUNDS).collect();
    serde_json::to_string_pretty(&json!({"score": numbers, "first_prompts": first, "turnarounds": turnarounds, "ways": ways})).unwrap_or_default()
}

/// `cork eval --write`: the person's own agent (the one they used most
/// in the window, else the other) writes their sheet, headless, with no
/// tools, no MCP servers and no hooks, in a folder of Cork's. It is kept
/// on this machine; putting it on the dashboard is their call: `keep` when
/// they already made it (`--write --save`, `--write --share`), else asked.
fn write_sheet(report: &Value, main: &[&Session], ways: &crate::ways::Ways, roots: &[(PathBuf, f64)], keep: Option<Option<bool>>, place: &Place, env: &Env) -> i32 {
    let paint = machine::Paint::new(env);
    if main.len() < MIN_SESSIONS as usize {
        println!("Cork: {} session(s) in this window, and a sheet needs at least {MIN_SESSIONS}. Try {}.", main.len(), paint.command(&machine::cork_command(env, "eval --write --since 90d")));
        return 1;
    }
    let claude = main.iter().filter(|s| s.harness == "Claude Code").count();
    let order = if claude * 2 >= main.len() { ["claude", "codex"] } else { ["codex", "claude"] };
    let found: Vec<(&str, String)> = order.iter().filter_map(|k| crate::wake::find_program(k, env).map(|p| (*k, p))).collect();
    let Some(first) = found.first().cloned() else {
        println!("Cork: no `claude` or `codex` on this PATH to write it.");
        return 1;
    };
    let named = |kind: &str| if kind == "codex" { "Codex" } else { "Claude Code" };
    let dir = machine::local_dir(env).join("eval-sheet");
    let _ = std::fs::create_dir_all(&dir);
    let about = if place.repo.is_empty() { String::new() } else { format!(" in {}", place.repo) };
    println!("Cork: {} is writing your eval from {} sessions{about}, on your own {} plan. A few minutes.", named(first.0), main.len(), named(first.0));
    let brief = sheet_brief(place);
    // the review comments they left on pull requests, read with their own gh
    let reviews = crate::ways::review_comments(roots, env);
    let input = sheet_input(report, main, &ways.writer_json(&reviews));
    // a second try when an answer is not a sheet: the other agent, else the
    // same one again
    let tries: Vec<(&str, String)> = if found.len() > 1 { found.clone() } else { vec![first.clone(), first.clone()] };
    let mut written: Option<(&str, String, String)> = None;
    let mut failed = String::new();
    for (i, (kind, program)) in tries.iter().enumerate() {
        if i > 0 {
            println!("Cork: {failed}; {} is trying again.", named(kind));
        }
        let (code, answer) = match run_writer(kind, program, &brief, &input, &dir) {
            Ok(ran) => ran,
            Err(why) => {
                failed = why;
                continue;
            }
        };
        let (sheet, rules) = split_parts(&answer);
        if code == 0 && is_sheet(&answer) && !sheet.is_empty() {
            written = Some((kind, sheet, rules));
            break;
        }
        failed = if code == -2 {
            format!("{} ran out of time", named(kind))
        } else if code != 0 || answer.trim().is_empty() {
            format!("{} did not write it (exit {code})", named(kind))
        } else {
            format!("{} answered with something other than the sheet", named(kind))
        };
    }
    let Some((kind, sheet, rules)) = written else {
        println!("Cork: {failed}. Your last sheet is unchanged.");
        return 1;
    };
    let name = named(kind);
    let _ = std::fs::write(sheet_md_path(env), format!("{sheet}\n"));
    let _ = if rules.is_empty() { std::fs::remove_file(ways_md_path(env)) } else { std::fs::write(ways_md_path(env), format!("{rules}\n")) };
    crate::report::save_json(&sheet_meta_path(env), &json!({
        "at": now(), "agent": name, "score": report.get("score").cloned().unwrap_or(Value::Null), "sessions": main.len(),
        "days": report.get("days").cloned().unwrap_or(Value::Null), "repo": place.repo, "desc": place.desc,
    }));
    println!();
    println!("{sheet}");
    if !rules.is_empty() {
        println!();
        println!("---");
        println!();
        println!("{rules}");
    }
    println!();
    println!("Kept on this machine: {}", sheet_md_path(env).display());
    if !rules.is_empty() {
        println!("How to work the way you do, as rules anyone can follow: {}", ways_md_path(env).display());
        println!("Kept on Cork for a server (or, with --repo, one repo), your agents work by them there; once you share it, so do your teammates', and they coach each person to ask the way you do.");
    }
    if let Some(shared) = keep {
        return sheet_to_cork(env, shared, place);
    }
    use std::io::IsTerminal;
    match account(env) {
        None => println!("With an account ({}), it can be kept on a Cork server.", paint.command(&machine::cork_command(env, "login"))),
        Some(_) if std::io::stdin().is_terminal() => {
            use std::io::Write;
            print!("Keep it on Cork for your server? Everyone there can read it on the Evaluations tab. [y/N] ");
            let _ = std::io::stdout().flush();
            let mut said = String::new();
            let _ = std::io::stdin().read_line(&mut said);
            if said.trim().eq_ignore_ascii_case("y") || said.trim().eq_ignore_ascii_case("yes") {
                return sheet_to_cork(env, None, place);
            }
            println!("Kept here only. {} keeps it on Cork for your server.", paint.command(&machine::cork_command(env, "eval --save")));
        }
        Some(_) => println!(
            "To keep it on Cork for your server, where everyone there can read it (--server NAME for another; --repo . for this repo): {}",
            paint.command(&machine::cork_command(env, "eval --save"))
        ),
    }
    0
}

/// What an eval is about and where it is kept on Cork: `--server NAME`
/// (else the server this machine signs in to), `--repo [REPO]` (the repo
/// this runs in, with no value: then the eval reads only the work in it and
/// is about what works best there), `--desc "…"` (what it is for: the
/// writer weighs the eval toward it, and the dashboard shows it).
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) server: String,
    pub(crate) repo: String,
    pub(crate) desc: String,
}

fn place_of(args: &[String], env: &Env) -> Result<Place, String> {
    let at = |name: &str| args.iter().position(|a| a == name);
    let value = |i: usize| args.get(i + 1).filter(|v| !v.starts_with("--")).cloned();
    let mut place = Place::default();
    if let Some(i) = at("--server") {
        place.server = value(i).ok_or("--server needs a server's name or id")?;
    }
    if let Some(i) = at("--desc") {
        place.desc = value(i).ok_or("--desc needs what the eval is for, in quotes")?.chars().take(200).collect();
    }
    if let Some(i) = at("--repo") {
        place.repo = match value(i).filter(|v| v != ".") {
            Some(repo) => repo,
            None => {
                let cwd = std::env::current_dir().map_err(|_| "--repo needs a repo")?;
                let root = config::find_repo_root(&[Some(cwd)]).ok_or("--repo with no repo named runs inside one")?;
                Some(config::config(Some(&root), env).repo_id).filter(|r| !r.is_empty()).ok_or("this repo has no id Cork knows (no git remote?)")?
            }
        };
    }
    Ok(place)
}

/// A repo id as places compare it: `github.com/acme/api`, whatever its spelling.
fn repo_key(repo: &str) -> String {
    let r = repo.trim().to_ascii_lowercase();
    let r = r.split('#').next().unwrap_or(&r).trim_end_matches('/').trim_end_matches(".git");
    r.strip_prefix("https://").or_else(|| r.strip_prefix("http://")).unwrap_or(r).to_string()
}

/// The writer's instructions for an eval about `place`: general, or about
/// one repo; weighed toward what it is for.
fn sheet_brief(place: &Place) -> String {
    let mut focus = String::new();
    if !place.repo.is_empty() {
        focus.push_str(&format!(
            "This eval is about one repository, {repo}: the data covers only the work in it. Write part one about how they work \
in it, and part two under the heading \"# How to work in {repo}\", about what works best there: in this eval a rule may name \
the repository's folders, files and commands (\"Run `cargo test --release` in hooks/ before calling a change done\"), since it \
is for anyone working in it, and part two need not stay general. Still name no people, customers, URLs or secrets.\n\n",
            repo = place.repo
        ));
    }
    if !place.desc.is_empty() {
        focus.push_str(&format!(
            "What they want this eval to be about: \"{}\". Weigh both parts toward it, and leave out what has nothing to do with it.\n\n",
            place.desc
        ));
    }
    SHEET_BRIEF.replace("Reply with the two parts only.", &format!("{focus}Reply with the two parts only."))
}

/// `--save`, `--share`, `--unshare`: the sheet on the person's dashboard,
/// private until shared; shared, the people in their workspaces read it.
fn sheet_to_cork(env: &Env, shared: Option<bool>, place: &Place) -> i32 {
    let paint = machine::Paint::new(env);
    let Some((server, token)) = account(env) else {
        println!("Cork: a sheet goes on a dashboard with an account: {}.", paint.command(&machine::cork_command(env, "login")));
        return 1;
    };
    // where: what the flags say, else what the sheet was written about (or,
    // for one taken from Cork to edit, where it was kept)
    let meta = config::load_json(&sheet_meta_path(env));
    let repo = if place.repo.is_empty() { text(&meta, "repo") } else { place.repo.clone() };
    let desc = if place.desc.is_empty() { text(&meta, "desc") } else { place.desc.clone() };
    let server_named = if place.server.is_empty() { text(&meta, "server") } else { place.server.clone() };
    let mut body = json!({"server": server_named, "repo": repo});
    if !desc.is_empty() {
        body["description"] = json!(desc);
    }
    // saving or sharing sends this machine's sheet; unsharing needs none
    if shared != Some(false) {
        let markdown = std::fs::read_to_string(sheet_md_path(env)).unwrap_or_default();
        if markdown.trim().is_empty() {
            println!("Cork: no sheet on this machine yet: {} writes one.", paint.command(&machine::cork_command(env, "eval --write")));
            return 1;
        }
        let rules = std::fs::read_to_string(ways_md_path(env)).unwrap_or_default();
        for (k, v) in [("markdown", json!(markdown)), ("context", json!(rules.trim())), ("agent", json!(text(&meta, "agent"))),
                       ("score", meta.get("score").cloned().unwrap_or(Value::Null)), ("sessions", meta.get("sessions").cloned().unwrap_or(Value::Null))] {
            body[k] = v;
        }
    }
    if let Some(shared) = shared {
        body["shared"] = json!(shared);
    }
    // the same place again, for the next command
    let again = |sub: &str| {
        let mut cmd = format!("eval {sub}");
        if !place.server.is_empty() {
            cmd.push_str(&format!(" --server {}", place.server));
        }
        if !repo.is_empty() {
            cmd.push_str(&format!(" --repo {repo}"));
        }
        paint.command(&machine::cork_command(env, &cmd))
    };
    let answer = crate::http::post_answer(&server, "/api/me/score/sheet", &token, &crate::report::user_agent(), &body, Duration::from_secs(15));
    match answer {
        Ok((200, answer)) => {
            let scope = answer.pointer("/sheet/scope").cloned().unwrap_or(Value::Null);
            let server_name = Some(text(&scope, "workspace_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| text(&scope, "workspace"));
            let place = if text(&scope, "kind") == "repo" { format!("{} in the server {server_name}", text(&scope, "repo")) } else { format!("the server {server_name}") };
            let about = match answer.pointer("/sheet/description").and_then(Value::as_str).filter(|d| !d.is_empty()) {
                Some(d) => format!(" (\"{d}\")"),
                None => String::new(),
            };
            let readers = if text(&scope, "kind") == "repo" { "everyone there with access to the repo" } else { "everyone there" };
            if answer.pointer("/sheet/shared").and_then(Value::as_bool) == Some(true) {
                println!(
                    "Cork: your eval is kept for {place}{about}: {readers} can read it on the dashboard's Evaluations tab, and your teammates' agents there work by its rules, as yours do. {} keeps their agents off it.",
                    again("--unshare")
                );
            } else {
                println!(
                    "Cork: your eval is kept for {place}{about}: {readers} can read it on the dashboard's Evaluations tab, and your own agents work by its rules there. {} has your teammates' agents work by them too.",
                    again("--share")
                );
            }
            0
        }
        Ok((_, answer)) => {
            println!("Cork: {}", Some(text(&answer, "error")).filter(|e| !e.is_empty()).unwrap_or_else(|| "Cork's server would not keep it.".into()));
            1
        }
        Err(()) => {
            println!("Cork: the eval did not reach Cork's server; nothing changed. Try again in a minute.");
            1
        }
    }
}

// ----------------------------------------------------------------- show and edit

/// The evals this person keeps on Cork (`GET /api/me/score`): `None` with no
/// account, or no answer.
fn kept_evals(env: &Env) -> Option<Vec<Value>> {
    let (server, token) = account(env)?;
    let answer = crate::http::get(&server, "/api/me/score", &token, &crate::report::user_agent(), Duration::from_secs(10)).ok()?;
    Some(answer.get("evals").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// Which kept eval a place names: with --repo, that repo's; with --server,
/// that server's (by name or id); else the one for the server this machine
/// signs in to (`mine`), else the only one.
fn pick<'a>(evals: &'a [Value], place: &Place, mine: &str) -> Option<&'a Value> {
    let scope = |e: &Value, k: &str| e.pointer(&format!("/scope/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
    let in_server = |e: &Value| place.server.is_empty() || scope(e, "workspace") == place.server
        || scope(e, "workspace_name").eq_ignore_ascii_case(&place.server);
    if !place.repo.is_empty() {
        let want = repo_key(&place.repo);
        return evals.iter().find(|e| scope(e, "kind") == "repo" && repo_key(&scope(e, "repo")) == want && in_server(e));
    }
    let servers: Vec<&Value> = evals.iter().filter(|e| scope(e, "kind") != "repo").collect();
    if !place.server.is_empty() {
        return servers.into_iter().find(|e| in_server(e));
    }
    servers.iter().find(|e| scope(e, "workspace") == mine).copied()
        .or_else(|| (evals.len() == 1).then(|| &evals[0]))
}

/// Where a kept eval is kept: "the server Cork", "github.com/acme/api in the server Cork".
fn kept_where(e: &Value) -> String {
    let scope = |k: &str| e.pointer(&format!("/scope/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
    let server = Some(scope("workspace_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| scope("workspace"));
    if scope("kind") == "repo" { format!("{} in the server {server}", scope("repo")) } else { format!("the server {server}") }
}

/// The flags that name a kept eval's place again.
fn place_flags(e: &Value) -> String {
    let scope = |k: &str| e.pointer(&format!("/scope/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
    if scope("kind") == "repo" { format!(" --repo {}", scope("repo")) } else { String::new() }
}

/// `cork eval --show`: the whole eval kept on Cork for a place (else the one
/// on this machine), both parts, and how to change it.
fn show_sheet(env: &Env, place: &Place) -> i32 {
    let paint = machine::Paint::new(env);
    let local = (std::fs::read_to_string(sheet_md_path(env)).unwrap_or_default(), std::fs::read_to_string(ways_md_path(env)).unwrap_or_default());
    let evals = kept_evals(env);
    let mine = text(&machine::settings(env), "workspace");
    let chosen = evals.as_deref().and_then(|all| pick(all, place, &mine));
    let (sheet, rules) = match chosen {
        Some(e) => {
            let about = Some(text(e, "description")).filter(|d| !d.is_empty()).map(|d| format!(" (\"{d}\")")).unwrap_or_default();
            let from = e.get("sessions").and_then(Value::as_u64).map(|n| format!(", written from {n} sessions")).unwrap_or_default();
            let shared = if e.get("shared").and_then(Value::as_bool) == Some(true) { "your teammates' agents there work by its rules too" } else { "your own agents work by its rules there" };
            println!("{}", paint.title(&format!("Your eval, kept for {}{about}{from}: {shared}.", kept_where(e))));
            (text(e, "markdown"), text(e, "context"))
        }
        None if !local.0.trim().is_empty() => {
            println!("{}", paint.title("Your eval on this machine (not kept on Cork):"));
            local.clone()
        }
        None => {
            match &evals {
                Some(all) if !all.is_empty() => println!("Cork: none of your kept evals is for that place. You keep {}.",
                    all.iter().map(kept_where).collect::<Vec<_>>().join("; ")),
                _ => println!("Cork: no eval yet: {} writes one.", paint.command(&machine::cork_command(env, "eval --write"))),
            }
            return 1;
        }
    };
    println!();
    println!("{}", sheet.trim());
    if !rules.trim().is_empty() {
        println!();
        println!("---");
        println!();
        println!("{}", rules.trim());
    }
    println!();
    let flags = chosen.map(place_flags).unwrap_or_default();
    if let Some(e) = chosen {
        if !local.0.trim().is_empty() && (local.0.trim() != text(e, "markdown").trim() || local.1.trim() != text(e, "context").trim()) {
            println!("This machine's copy differs from the one on Cork: {} keeps this machine's.", paint.command(&machine::cork_command(env, &format!("eval --save{flags}"))));
        }
    }
    println!("To change it: {}.", paint.command(&machine::cork_command(env, &format!("eval --edit{flags}"))));
    if let Some(all) = &evals {
        let others: Vec<String> = all.iter().filter(|e| chosen.is_none_or(|c| text(c, "key") != text(e, "key"))).map(kept_where).collect();
        if !others.is_empty() {
            println!("You also keep an eval for {} (--server NAME or --repo REPO shows one).", others.join("; "));
        }
    }
    0
}

/// `cork eval --edit`: the eval kept on Cork for a place, in this machine's
/// two files, to change and keep again. In a terminal with $VISUAL or
/// $EDITOR it opens them there and asks before keeping the edit; an agent
/// is told the files and the command that keeps them.
fn edit_sheet(env: &Env, place: &Place) -> i32 {
    let paint = machine::Paint::new(env);
    let (sheet_path, ways_path) = (sheet_md_path(env), ways_md_path(env));
    let local = (std::fs::read_to_string(&sheet_path).unwrap_or_default(), std::fs::read_to_string(&ways_path).unwrap_or_default());
    let evals = kept_evals(env).unwrap_or_default();
    let mine = text(&machine::settings(env), "workspace");
    let chosen = pick(&evals, place, &mine).cloned();
    let (where_, flags) = match &chosen {
        Some(e) => {
            let (markdown, context) = (text(e, "markdown"), text(e, "context"));
            // a different copy here is kept beside them, never lost
            if (!local.0.trim().is_empty() && local.0.trim() != markdown.trim()) || (!local.1.trim().is_empty() && local.1.trim() != context.trim()) {
                let _ = std::fs::write(sheet_path.with_extension("local.md"), &local.0);
                let _ = std::fs::write(ways_path.with_extension("local.md"), &local.1);
                println!("Cork: this machine's copy differed from the one on Cork; it is kept beside it as eval-sheet.local.md and eval-ways.local.md.");
            }
            let _ = std::fs::write(&sheet_path, format!("{}\n", markdown.trim()));
            let _ = std::fs::write(&ways_path, format!("{}\n", context.trim()));
            let scope = |k: &str| e.pointer(&format!("/scope/{k}")).and_then(Value::as_str).unwrap_or("").to_string();
            crate::report::save_json(&sheet_meta_path(env), &json!({
                "at": e.get("at").cloned().unwrap_or(Value::Null), "agent": text(e, "agent"),
                "score": e.get("score").cloned().unwrap_or(Value::Null), "sessions": e.get("sessions").cloned().unwrap_or(Value::Null),
                "repo": if scope("kind") == "repo" { scope("repo") } else { String::new() }, "desc": text(e, "description"),
                "server": scope("workspace"),
            }));
            (kept_where(e), place_flags(e))
        }
        None if !local.0.trim().is_empty() => ("no server yet (it is only on this machine)".to_string(), String::new()),
        None => {
            println!("Cork: no eval to edit yet: {} writes one.", paint.command(&machine::cork_command(env, "eval --write")));
            return 1;
        }
    };
    let save = machine::cork_command(env, &format!("eval --save{flags}"));
    use std::io::IsTerminal;
    let editor = std::env::var("VISUAL").ok().or_else(|| std::env::var("EDITOR").ok()).filter(|e| !e.trim().is_empty());
    if let (true, Some(editor)) = (std::io::stdin().is_terminal() && chosen.is_some(), editor) {
        let opened = Command::new("sh").arg("-c").arg(format!("{editor} \"$@\"")).arg("sh").arg(&sheet_path).arg(&ways_path).status();
        if !opened.map(|s| s.success()).unwrap_or(false) {
            println!("Cork: {editor} did not open them. Edit {} and {}, then run {}.", sheet_path.display(), ways_path.display(), paint.command(&save));
            return 1;
        }
        let edited = (std::fs::read_to_string(&sheet_path).unwrap_or_default(), std::fs::read_to_string(&ways_path).unwrap_or_default());
        if let Some(e) = &chosen {
            if edited.0.trim() == text(e, "markdown").trim() && edited.1.trim() == text(e, "context").trim() {
                println!("Cork: nothing changed; the eval kept for {where_} is as it was.");
                return 0;
            }
        }
        use std::io::Write;
        print!("Keep your edit on Cork for {where_}? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        if answer.trim().eq_ignore_ascii_case("y") || answer.trim().eq_ignore_ascii_case("yes") {
            return sheet_to_cork(env, None, &Place::default());
        }
        println!("Cork: kept on this machine only; {} keeps it on Cork.", paint.command(&save));
        return 0;
    }
    println!("Cork: your eval for {where_} is in two files on this machine. Change them as asked: part one (how you work with agents) in");
    println!("  {}", sheet_path.display());
    println!("and part two (the rules: one numbered rule a line, each with its evidence in brackets) in");
    println!("  {}", ways_path.display());
    println!("Then {} replaces the copy on Cork.", paint.command(&save));
    0
}

/// `cork eval upload on|off`.
fn upload(arg: Option<&str>, env: &Env) -> i32 {
    let on = match arg {
        Some("on") => true,
        Some("off") => false,
        _ => {
            println!("Each finished week's numbers go to your dashboard: {}. cork eval upload on|off", if upload_on(env) { "on" } else { "off" });
            return 0;
        }
    };
    let mut settings = machine::settings(env);
    settings["eval"]["upload"] = json!(on);
    machine::save_settings(env, &settings);
    if on {
        println!("Cork: each finished week's numbers (the axes and the counts behind them, never prompts or code) go to your dashboard's You page.");
    } else {
        println!("Cork: your weeks stay on this machine; cork eval still shows them.");
    }
    0
}

// ----------------------------------------------------------------- layout

/// How the report is laid out: the terminal's width, and its colours.
struct Page {
    width: usize,
    paint: machine::Paint,
}

impl Page {
    fn new(env: &Env) -> Page {
        Page { width: columns(env), paint: machine::Paint::new(env) }
    }

    /// A section: a blank line, its title, and what it covers.
    fn heading(&self, title: &str, note: &str) {
        println!();
        if note.is_empty() {
            println!("{}", self.paint.title(&title.to_uppercase()));
        } else {
            println!("{}  {}", self.paint.title(&title.to_uppercase()), self.paint.dim(note));
        }
    }

    /// `text` wrapped to the width, each line after `indent` spaces.
    fn text(&self, text: &str, indent: usize) {
        for line in wrap(text, indent, self.width) {
            println!("{}{line}", " ".repeat(indent));
        }
    }

    fn dim_text(&self, text: &str, indent: usize) {
        for line in wrap(text, indent, self.width) {
            println!("{}{}", " ".repeat(indent), self.paint.dim(&line));
        }
    }

    /// `  label   value`, the value starting at `column` (at least two
    /// spaces after the label) and wrapped under itself; a plain label in
    /// grey, so the values stand out.
    fn row(&self, label: &str, value: &str, column: usize) {
        let shown = strip_ansi(label).chars().count();
        let pad = column.saturating_sub(2 + shown).max(2);
        let at = 2 + shown + pad;
        let mut lines = wrap(value, at, self.width).into_iter();
        let label = if strip_ansi(label) == label { self.paint.dim(label) } else { label.to_string() };
        println!("  {label}{}{}", " ".repeat(pad), lines.next().unwrap_or_default());
        for line in lines {
            println!("{}{line}", " ".repeat(at));
        }
    }
}

fn strip_ansi(text: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\x1b\[[0-9;]*m").replace_all(text, "").to_string()
}

/// The terminal's columns: `stty size` on the terminal, else `COLUMNS`,
/// else 100; kept between 60 and 120 so a line still reads as one.
fn columns(env: &Env) -> usize {
    let tty = if cfg!(unix) { std::fs::File::open("/dev/tty").ok() } else { None };
    let from_tty = tty
        .and_then(|tty| Command::new("stty").arg("size").stdin(tty).stderr(std::process::Stdio::null()).output().ok())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1).and_then(|c| c.parse::<usize>().ok()))
        .filter(|c| *c > 0);
    from_tty.or_else(|| config::get(env, "COLUMNS").trim().parse().ok()).unwrap_or(100).clamp(60, 120)
}

/// `text` in lines that fit after `indent` columns, broken between words.
fn wrap(text: &str, indent: usize, width: usize) -> Vec<String> {
    let room = width.saturating_sub(indent).max(30);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let (have, add) = (strip_ansi(&line).chars().count(), strip_ansi(word).chars().count());
        if !line.is_empty() && have + 1 + add > room {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// 266449 as "266,449".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// --------------------------------------------------------------- command

pub fn run(args: &[String], env: &Env) -> i32 {
    // the record and the bar, which were cork evals
    match args.first().map(String::as_str) {
        Some("team") => return crate::evals::run(&args[1..], env),
        Some("require" | "drop" | "watch" | "enforce") => return crate::evals::run(args, env),
        Some("upload") => return upload(args.get(1).map(String::as_str), env),
        _ => {}
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    let place = match place_of(args, env) {
        Ok(place) => place,
        Err(why) => {
            println!("Cork: {why}");
            return 1;
        }
    };
    // the eval kept on Cork, whole, and a way to change it
    if flag("--show") {
        return show_sheet(env, &place);
    }
    if flag("--edit") {
        return edit_sheet(env, &place);
    }
    // with --write, --save and --share say where the new sheet goes
    // ("evaluate me and keep it in Cork" is one command)
    let keep = if flag("--share") { Some(Some(true)) } else if flag("--save") { Some(None) } else { None };
    if !flag("--write") {
        if flag("--unshare") {
            return sheet_to_cork(env, Some(false), &place);
        }
        if let Some(shared) = keep {
            return sheet_to_cork(env, shared, &place);
        }
    }
    let started = now();
    let since = since_arg(args);
    let days = ((started - since) / 86_400.0).round();
    let stamp_path = machine::local_dir(env).join("score.json");
    let last_run = config::load_json(&stamp_path).get("last").and_then(Value::as_f64);
    let missed_since = last_run.unwrap_or(started - 86_400.0);

    let mut all = sessions(env, since);
    // an eval about one repo reads only the work in it
    if !place.repo.is_empty() {
        let want = repo_key(&place.repo);
        let mut ids: HashMap<PathBuf, String> = HashMap::new();
        all.retain(|s| {
            let Some(root) = config::find_repo_root(&[Some(PathBuf::from(&s.cwd))]).filter(|_| !s.cwd.is_empty()) else { return false };
            let id = ids.entry(root.clone()).or_insert_with(|| repo_key(&config::config(Some(&root), env).repo_id));
            *id == want
        });
    }
    let main: Vec<&Session> = all.iter().filter(|s| !s.sub).collect();
    let subagents = all.len() - main.len();

    let roots = roots_of(&main);
    let root_set: BTreeSet<PathBuf> = roots.iter().map(|(r, _)| r.clone()).collect();
    let git = shipping(&root_set, since, None, &my_emails(env));

    let my_paths: BTreeSet<String> = main.iter().flat_map(|s| s.edited.iter().cloned()).collect();
    let cork = cork_view(env, &roots, &my_paths, missed_since, None);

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
    let (total, edges) = total_and_edge(&axes);
    let asking = how_you_ask(&main);
    let cork_type = cork.habits.get("type").cloned().unwrap_or(Value::Null);
    let kept = kept_weeks(env);
    let weeks: Vec<(String, Value)> = kept.get("weeks").and_then(Value::as_object).into_iter().flatten()
        .filter(|(_, w)| w.get("sessions").and_then(Value::as_u64).unwrap_or(0) > 0)
        .map(|(k, w)| (k.clone(), w.clone()))
        .collect::<BTreeMap<_, _>>().into_iter().collect();
    let sheet_meta = config::load_json(&sheet_meta_path(env));
    let has_sheet = sheet_md_path(env).is_file();
    let ways = crate::ways::gather(&main, &roots, &git, &cork.record, env);

    let report = json!({
        "since": since, "days": days, "score": total.map(f64::round),
        "type": cork_type,
        "axes": axes.iter().map(|(a, s, why)| json!({"axis": a, "score": s.map(f64::round), "from": why})).collect::<Vec<_>>(),
        "growth_edge": edges.iter().map(|(a, t)| json!({"axis": a, "tip": t})).collect::<Vec<_>>(),
        "asks": asking,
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
        "record": cork.record,
        "weeks": weeks.iter().map(|(k, w)| { let mut w = w.clone(); w["week"] = json!(k); w }).collect::<Vec<_>>(),
        "sheet": if has_sheet { sheet_meta.clone() } else { Value::Null },
        "ways": ways.json(),
        "missed": cork.missed, "now": cork.now,
    });

    if flag("--write") {
        return write_sheet(&report, &main, &ways, &roots, keep, &place, env);
    }
    crate::report::save_json(&stamp_path, &json!({"last": started}));
    if flag("--json") {
        println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
        return 0;
    }

    let page = Page::new(env);
    let paint = &page.paint;
    let cmd = |sub: &str| paint.command(&machine::cork_command(env, sub));

    // the headline: the score, then who you are on Cork
    let window = if place.repo.is_empty() { format!("· the last {days:.0} days on this machine") } else { format!("· {} · the last {days:.0} days on this machine", place.repo) };
    match total {
        Some(t) => println!("{} {} {}", paint.title("Cork eval"), paint.bold(&paint.band(t, &format!("{t:.0}/100"))), paint.dim(&window)),
        None => println!("{} {}", paint.title("Cork eval"), paint.dim(&window)),
    }
    if let Some(name) = cork_type.get("name").and_then(Value::as_str) {
        page.text(&format!("You're {} {}", paint.bold(name), paint.dim(&format!("(your Cork type): {}", text(&cork_type, "line")))), 0);
    }
    if let Some(streak) = cork.habits.get("streak").filter(|s| s.is_object()) {
        let badges = cork.habits.get("badges").and_then(Value::as_array).cloned().unwrap_or_default();
        let earned = badges.iter().filter(|b| b.get("earned").and_then(Value::as_bool) == Some(true)).count();
        println!(
            "{}-day streak (best {}) · {earned} of {} badges",
            streak.get("current").and_then(Value::as_u64).unwrap_or(0), streak.get("best").and_then(Value::as_u64).unwrap_or(0), badges.len()
        );
    }

    page.heading("Score", &total.map(|t| format!("{t:.0}/100")).unwrap_or_default());
    for (axis, score, why) in &axes {
        match score {
            Some(s) => println!("  {axis:<13}{}  {}", paint.bold(&paint.band(*s, &format!("{:>4}", format!("{s:.0}")))), paint_bar(paint, *s)),
            None => println!("  {axis:<13} {}  {}", paint.dim("n/a"), paint.dim(&"·".repeat(10))),
        }
        page.dim_text(why, 21);
    }

    if !edges.is_empty() {
        page.heading("Growth edge", "what to try next");
        for (i, (axis, tip)) in edges.iter().enumerate() {
            let label = paint.yellow(&format!("{}. {axis}", i + 1));
            page.row(&label, tip, 19);
        }
    }

    // the kept weeks, the empty ones too, so the gaps show
    let this_monday = monday_of(started);
    let shown: Vec<(String, Option<Value>)> = (1..=8)
        .rev()
        .map(|k| day_key(this_monday - k as f64 * WEEK_S))
        .map(|key| {
            let week = kept.pointer(&format!("/weeks/{key}")).cloned();
            (key, week)
        })
        .skip_while(|(_, w)| w.as_ref().and_then(|w| w.get("sessions")).and_then(Value::as_u64).unwrap_or(0) == 0)
        .collect();
    if !shown.is_empty() {
        page.heading("Your weeks", "each finished week, scored on its own sessions");
        let cell = |w: &Option<Value>| {
            w.as_ref().and_then(|w| w.get("score")).and_then(Value::as_f64).map(|s| format!("{s:.0}")).unwrap_or_else(|| "–".into())
        };
        println!("  {}", paint.dim(&shown.iter().map(|(k, _)| format!("{:>4}", week_label(k))).collect::<Vec<_>>().join("  ")));
        println!(
            "  {}",
            shown.iter().map(|(_, w)| {
                let shown = format!("{:>4}", cell(w));
                match w.as_ref().and_then(|w| w.get("score")).and_then(Value::as_f64) {
                    Some(s) => paint.bold(&paint.band(s, &shown)),
                    None => paint.dim(&shown),
                }
            }).collect::<Vec<_>>().join("  ")
        );
        println!(
            "  {}",
            paint.dim(&format!(
                "{}  sessions",
                shown.iter().map(|(_, w)| {
                    let n = w.as_ref().and_then(|w| w.get("sessions")).and_then(Value::as_u64).unwrap_or(0);
                    format!("{:>4}", if n == 0 { String::new() } else { n.to_string() })
                }).collect::<Vec<_>>().join("  ")
            ))
        );
        let (last, prev) = (day_key(this_monday - WEEK_S), day_key(this_monday - 2.0 * WEEK_S));
        if let (Some(l), Some(p)) = (kept.pointer(&format!("/weeks/{last}")), kept.pointer(&format!("/weeks/{prev}"))) {
            let moved = moves(l, p);
            if !moved.is_empty() {
                let moved: Vec<String> = moved.iter().map(|m| if m.contains(" up ") { paint.green(&format!("▲ {m}")) } else { paint.red(&format!("▼ {m}")) }).collect();
                page.row("Last week", &moved.join(", "), 15);
            }
        }
    }

    // what your asks name, and the words you use: Steering counts the first
    let asks = asking["asks"].as_u64().unwrap_or(0);
    if asks > 0 {
        page.heading("How you ask", "what your prompts name, read on this machine");
        let exact = asking["exact"].as_u64().unwrap_or(0);
        page.row("Exact", &format!("{:.0}% of {asks} asks named the thing to look at: a file, a function, a status, an error, a command", 100.0 * exact as f64 / asks as f64), 15);
        let named: Vec<String> = asking["named"].as_array().into_iter().flatten()
            .map(|n| format!("{} {}", text(n, "what"), n["prompts"].as_u64().unwrap_or(0))).collect();
        if !named.is_empty() {
            page.row("Named", &named.join(" · "), 15);
        }
        let terms: Vec<String> = asking["terms"].as_array().into_iter().flatten().take(8)
            .map(|t| format!("{} {}", text(t, "term"), t["prompts"].as_u64().unwrap_or(0))).collect();
        if !terms.is_empty() {
            let all = asking["terms_in_all"].as_u64().unwrap_or(0);
            let more = if all as usize > terms.len() { format!(" · {all} in all") } else { String::new() };
            page.row("Code words", &format!("{}{more}", terms.join(" · ")), 15);
        }
    }

    let rows = ways.rows();
    if !rows.is_empty() {
        page.heading("How you work", "what another agent needs to work the way you do");
        for (label, value) in &rows {
            page.row(label, value, 19);
        }
        page.dim_text(
            "cork eval --write: your own agent turns this into rules anyone can follow to work the way you do, beside your sheet. \
Kept on Cork for a server or a repo, your agents work by them there; shared, your teammates' agents do too, and coach each \
person to ask the way you do.",
            2,
        );
    }

    page.heading("Right now", "");
    if cork.now.is_empty() {
        println!("  no one else is at work in your repos");
    }
    for row in cork.now.iter().take(8) {
        let who = if row["mine"].as_bool() == Some(true) { "you".to_string() } else { text(row, "user") };
        let on: String = [text(row, "repo"), text(row, "task"), text(row, "path")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        page.row(&who, &on, 15);
    }

    let since = match last_run {
        Some(_) => format!("since you last ran it, {}", ago(started - missed_since)),
        None => "in the last day".to_string(),
    };
    page.heading("What you missed", &since);
    if cork.missed.is_empty() {
        println!("  nothing: no teammate changed the files your agents work on");
    }
    for event in cork.missed.iter().take(6) {
        page.row(
            &text(event, "user"),
            &format!("changed {} ({}), {}", text(event, "path"), text(event, "repo"), ago(started - event["ts"].as_f64().unwrap_or(started))),
            15,
        );
    }
    if cork.missed.len() > 6 {
        println!("  … and {} more", cork.missed.len() - 6);
    }

    page.heading("Your agents", "");
    page.row("Sessions", &format!("{}, with {} subagents · up to {} at once", main.len(), subagents, at_once), 15);
    page.row("Agent hours", &format!("{:.1} · longest run {}", active / 3600.0, duration(longest)), 15);
    if tools.len() > 1 {
        page.row("Tools", &tools.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(" · "), 15);
    }
    if !models.is_empty() {
        let n: u64 = models.iter().map(|(_, c)| c).sum();
        page.row("Models", &models.iter().take(3).map(|(m, c)| format!("{m} {:.0}%", 100.0 * *c as f64 / n as f64)).collect::<Vec<_>>().join(" · "), 15);
    }
    if !prompts.is_empty() {
        page.row(
            "Prompts",
            &format!("{} · {:.0}% under 10 words · {} thank-you{}", thousands(prompts.len() as u64), 100.0 * short as f64 / prompts.len() as f64, thanks, if thanks == 1 { "" } else { "s" }),
            15,
        );
        page.row("Plan mode", &format!("{:.0}% of sessions", 100.0 * plan as f64 / main.len().max(1) as f64), 15);
    }
    if let (Some(day), Some(hour)) = (best_day, best_hour) {
        let owl = if prompts.is_empty() { 0.0 } else { night as f64 / prompts.len() as f64 };
        page.row("When", &format!("busiest on {day}, around {hour}:00{}", if owl >= 0.3 { format!(" · night owl: {:.0}% of prompts 10 PM–4 AM", owl * 100.0) } else { String::new() }), 15);
    }

    page.heading("Shipping", "");
    if git.repos == 0 {
        println!("  no commits of yours in the repos your agents worked in");
    } else {
        page.row("Commits", &format!("{} in {} repo{} · +{} −{} lines", thousands(git.commits), git.repos, if git.repos == 1 { "" } else { "s" }, thousands(git.added), thousands(git.removed)), 15);
        page.row(
            "Merges",
            &format!("{} · {} pull request{} merged · {} conflict fix{}", git.merges, git.prs_merged, if git.prs_merged == 1 { "" } else { "s" }, git.conflict_fixes, if git.conflict_fixes == 1 { "" } else { "es" }),
            15,
        );
    }
    if !prs.is_empty() {
        page.row("In sessions", &format!("{} pull request{}", prs.len(), if prs.len() == 1 { "" } else { "s" }), 15);
    }
    if let Some(week) = cork.habits.get("week").and_then(|w| w.get("last")) {
        let saved = week.get("tokens_saved").and_then(Value::as_f64).unwrap_or(0.0);
        let n = |k: &str| week.get(k).and_then(Value::as_u64).unwrap_or(0);
        page.row(
            "Cork",
            &format!(
                "this week: {} collision{} caught · {:.1}M tokens saved · {} handoff{}",
                n("catches"), if n("catches") == 1 { "" } else { "s" }, saved / 1e6, n("handoffs"), if n("handoffs") == 1 { "" } else { "s" }
            ),
            15,
        );
    }

    if !cork.record.is_empty() {
        page.heading("Your record", "the last 90 days; a change is undone when someone put it back within 7 days");
        for r in cork.record.iter().take(4) {
            let card = &r["card"];
            let n = |k: &str| card.get(k).and_then(Value::as_u64).unwrap_or(0);
            println!();
            println!("  {}", paint.bold(&text(r, "repo")));
            page.text(
                &format!(
                    "{} changes · {} undone ({:.0}%) · tests {} passed, {} failed · went around {} of {} blocks",
                    thousands(n("changes")), n("undone"), 100.0 * card.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0),
                    n("tests_passed"), n("tests_failed"), n("overrode"), n("blocks")
                ),
                4,
            );
            // the busiest areas and models, in one table's columns
            let top = |key: &str| -> Vec<(String, Value)> {
                let mut rows: Vec<(String, Value)> = card.get(key).and_then(Value::as_object).into_iter().flatten()
                    .filter(|(k, _)| !k.starts_with('<'))
                    .map(|(k, t)| (k.clone(), t.clone())).collect();
                rows.sort_by(|a, b| b.1.get("changes").and_then(Value::as_u64).cmp(&a.1.get("changes").and_then(Value::as_u64)));
                rows.truncate(4);
                rows
            };
            let tables = [("area", top("areas")), ("model", top("models"))];
            let wide = tables.iter().flat_map(|(_, rows)| rows.iter().map(|(k, _)| k.chars().count())).max().unwrap_or(0).clamp(5, 28);
            for (label, rows) in &tables {
                if rows.is_empty() {
                    continue;
                }
                println!("    {}", paint.dim(&format!("{label:<wide$}  {:>7}  undone", "changes")));
                for (name, t) in rows {
                    let name: String = if name.chars().count() > wide { format!("{}…", name.chars().take(wide - 1).collect::<String>()) } else { name.clone() };
                    let (c, u) = (t.get("changes").and_then(Value::as_u64).unwrap_or(0), t.get("undone").and_then(Value::as_u64).unwrap_or(0));
                    let share = t.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0);
                    let undone = if u == 0 { String::new() } else { format!("{u} ({:.0}%)", 100.0 * share) };
                    let undone = if share >= 0.03 { paint.red(&undone) } else { undone };
                    println!("    {name:<wide$}  {:>7}  {undone}", thousands(c));
                }
            }
            for (area, rule) in r.pointer("/policy/areas").and_then(Value::as_object).into_iter().flatten() {
                let mine = card.pointer(&format!("/areas/{}", area.replace('~', "~0").replace('/', "~1"))).cloned().unwrap_or(json!({}));
                let need = rule.get("min_changes").and_then(Value::as_u64).unwrap_or(0);
                let most = rule.get("max_undone").and_then(Value::as_f64).unwrap_or(1.0);
                let have = mine.get("changes").and_then(Value::as_u64).unwrap_or(0);
                let share = mine.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0);
                if have < need || share > most {
                    page.text(&format!("the bar: {area} asks for {need} change(s) there with at most {:.0}% undone; you have {have}", most * 100.0), 4);
                }
            }
        }
        println!();
        let (team, require) = (cmd("eval team"), cmd("eval require AREA"));
        let at = 4 + strip_ansi(&team).chars().count().max(strip_ansi(&require).chars().count());
        page.row(&team, "everyone's record in a repo", at);
        page.row(&require, "sets the bar an area asks for", at);
    }

    page.heading("Your sheet", "one page your own agent writes on how you work with agents");
    match sheet_meta.get("at").and_then(Value::as_f64).filter(|_| has_sheet) {
        Some(at) => {
            page.row("Written", &format!("{} by {}", ago(started - at), text(&sheet_meta, "agent")), 15);
            page.row("File", &sheet_md_path(env).display().to_string(), 15);
            page.row("Again", &format!("{} (or ask your agent to \"evaluate me\")", cmd("eval --write")), 15);
        }
        None => {
            page.text("none yet: ask your agent to \"evaluate me\", or run this (a few minutes, on your plan):", 2);
            println!("  {}", cmd("eval --write"));
        }
    }

    println!();
    println!("{}", paint.dim(&"─".repeat(page.width.min(72))));
    let (off, json) = (cmd("eval upload off"), cmd("eval --json"));
    let at = 4 + strip_ansi(&off).chars().count().max(strip_ansi(&json).chars().count());
    if account(env).is_some() && upload_on(env) {
        page.text("Read on this machine. Each finished week's numbers (never prompts or code) go to your dashboard's You page.", 0);
        page.row(&off, "stops that", at);
    } else {
        page.text("Read on this machine; nothing was sent.", 0);
    }
    page.row(&json, "has the numbers", at);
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
    fn steering_credits_asks_that_name_the_exact_thing() {
        let session = |first: &str, later: &str| {
            let mut s = Session { prompts: vec![prompt_of(first, 1.0, true), prompt_of(later, 2.0, false)], tool_calls: 4, ..Default::default() };
            s.start = 1.0;
            s.end = 9.0;
            s
        };
        let steering = |s: &Session| {
            let scored = axes(&[s], &Shipping::default(), &CorkView::default());
            scored.into_iter().find(|(a, _, _)| a == "Steering").and_then(|(_, score, why)| score.map(|v| (v, why))).unwrap()
        };
        // the same length and no turnarounds: only what the asks name differs
        let exact = session("the 409 from POST /api/claim", "now make claim_lease() retry with backoff when it sees one");
        let vague = session("the claim thing is broken", "now make it try again a bit later when that happens again");
        let (exact_score, why) = steering(&exact);
        let (vague_score, _) = steering(&vague);
        // a short first prompt that names a route and a status has enough to go on
        assert!((exact_score - 100.0).abs() < 0.01, "{exact_score}");
        assert!((vague_score - 100.0 * (0.3 * 0.0 + 0.2 * 0.0 + 0.5)).abs() < 0.01, "{vague_score}");
        assert!(why.contains("100% of 1 asks named"), "{why}");

        let asking = how_you_ask(&[&exact, &vague]);
        assert_eq!((asking["asks"].as_u64(), asking["exact"].as_u64()), (Some(2), Some(1)));
        assert_eq!(asking["terms"], json!([{"term": "backoff", "prompts": 1}, {"term": "retry", "prompts": 1}]));
        // the week sent to Cork says how many, never what was named or said
        let week = week_numbers(&[&exact], &Shipping::default(), &CorkView::default());
        assert!(!week.to_string().contains("backoff") && !week.to_string().contains("claim"), "{week}");
    }

    fn home(name: &str) -> (PathBuf, Env) {
        let home = std::env::temp_dir().join(format!("cork-score-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let env: Env = [("HOME".to_string(), home.to_string_lossy().to_string()), ("PATH".to_string(), String::new())].into_iter().collect();
        (home, env)
    }

    #[test]
    fn a_week_starts_on_monday_at_midnight_utc() {
        let wednesday = epoch_of("2026-12-23T15:30:00.000Z").unwrap();
        assert_eq!(day_key(monday_of(wednesday)), "2026-12-21");
        let monday = epoch_of("2026-12-21T00:00:00.000Z").unwrap();
        assert_eq!(monday_of(monday), monday);
        assert_eq!(day_key(monday_of(monday - 1.0)), "2026-12-14", "a second earlier is the week before");
        assert_eq!(week_label("2026-12-21"), "W52");
    }

    #[test]
    fn a_move_is_ten_points_between_two_weeks_with_enough_sessions() {
        let week = |sessions: u64, steering: f64, planning: f64| json!({"sessions": sessions, "axes": {"Steering": steering, "Planning": planning, "Execution": null}});
        assert_eq!(moves(&week(5, 70.0, 40.0), &week(4, 58.0, 55.0)), vec!["Planning down 15", "Steering up 12"]);
        assert!(moves(&week(5, 70.0, 40.0), &week(2, 20.0, 90.0)).is_empty(), "a thin week is never compared");
        assert!(moves(&week(5, 70.0, 40.0), &week(5, 65.0, 45.0)).is_empty());
    }

    #[test]
    fn a_weeks_numbers_carry_no_prompt_and_the_writer_never_sees_teammates() {
        let typed = "Add a refund endpoint to billing.py that reverses a charge and records why, with a test";
        let s = Session { prompts: vec![prompt_of(typed, 1.0, true)], tool_calls: 4, edits: 1, last_edit: 2.0, tests: vec![(3.0, true)], start: 1.0, end: 9.0, ..Default::default() };
        let week = week_numbers(&[&s], &Shipping::default(), &CorkView::default());
        assert_eq!(week["sessions"], json!(1));
        assert!(week["axes"]["Execution"].is_number());
        assert!(!week.to_string().contains("refund"), "{week}");
        let report = json!({"score": 70, "missed": [{"user": "ann@x"}], "now": [{"user": "bob@x"}], "record": [{"repo": "github.com/acme/api"}]});
        let input = sheet_input(&report, &[&s], &json!({"corrections": [{"person_said": "no, use the existing id"}]}));
        assert!(input.contains("refund"), "the writer reads the person's own prompts");
        assert!(!input.contains("ann@x") && !input.contains("bob@x") && !input.contains("acme"), "{input}");
    }

    #[test]
    fn a_session_hears_a_move_once_a_week_and_the_sheet_offer_once() {
        let (home, mut env) = home("note");
        let this = monday_of(now());
        let week = |steering: f64| json!({"sessions": 6, "score": 60, "axes": {"Steering": steering}});
        let kept = json!({"weeks": {day_key(this - WEEK_S): week(75.0), day_key(this - 2.0 * WEEK_S): week(60.0)}});
        crate::report::save_json(&weeks_path(&env), &kept);
        let note = session_note(&env).unwrap();
        assert!(note.contains("Steering up 15") && note.contains("eval"), "{note}");
        // no claude on this PATH: no offer of a sheet it could not write
        assert_eq!(session_note(&env), None, "said once for the week");
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for program in ["claude", "codex"] {
            std::fs::write(bin.join(program), "").unwrap();
        }
        env.insert("PATH".into(), bin.to_string_lossy().to_string());
        let offer = session_note(&env).unwrap();
        assert!(offer.contains("eval --write") && offer.contains("once"), "{offer}");
        assert_eq!(session_note(&env), None, "offered once per machine");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_weeks_are_worked_out_from_the_transcripts_and_kept_without_an_account() {
        let (home, env) = home("weeks");
        let folder = home.join(".claude").join("projects").join("-repo");
        std::fs::create_dir_all(&folder).unwrap();
        // a session in the middle of last week
        let at = monday_of(now()) - WEEK_S + 2.0 * DAY_S;
        let iso = |t: f64| chrono::DateTime::from_timestamp(t as i64, 0).unwrap().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        write(&folder, "s1.jsonl", &[
            json!({"type": "user", "timestamp": iso(at), "cwd": "/nowhere", "message": {"role": "user", "content": "Add a refund endpoint that reverses a charge and records the reason why"}}),
            json!({"type": "assistant", "timestamp": iso(at + 30.0), "message": {"model": "claude-opus-5-5", "content": [{"type": "tool_use", "id": "t1", "name": "Edit", "input": {"file_path": "/nowhere/a.py"}}]}}),
        ]);
        assert_eq!(weeks_command(&env), 0);
        let kept = kept_weeks(&env);
        let last = kept.pointer(&format!("/weeks/{}", day_key(monday_of(now()) - WEEK_S))).cloned().unwrap();
        assert_eq!(last["sessions"], json!(1), "{kept}");
        assert_eq!(kept.pointer(&format!("/weeks/{}", day_key(monday_of(now()) - 2.0 * WEEK_S))).unwrap()["sessions"], json!(0));
        assert!(kept.get("sent").is_none(), "no account: nothing sent");
        assert!(!kept.to_string().contains("refund"));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// `--show` and `--edit` find the eval a place names among the kept ones.
    #[test]
    fn a_place_names_one_kept_eval() {
        let kept = |kind: &str, ws: &str, name: &str, repo: &str| json!({"key": format!("{kind}:{ws}:{repo}"),
            "scope": {"kind": kind, "workspace": ws, "workspace_name": name, "repo": repo}});
        let evals = vec![kept("server", "w1", "Cork", ""), kept("server", "w2", "Acme", ""), kept("repo", "w1", "Cork", "github.com/corkcli/cork")];
        let at = |server: &str, repo: &str| Place { server: server.into(), repo: repo.into(), ..Default::default() };
        let key = |e: Option<&Value>| e.map(|e| text(e, "key")).unwrap_or_default();
        assert_eq!(key(pick(&evals, &at("", ""), "w1")), "server:w1:", "this machine's server");
        assert_eq!(key(pick(&evals, &at("acme", ""), "w1")), "server:w2:", "a server by its name, any case");
        assert_eq!(key(pick(&evals, &at("w2", ""), "w1")), "server:w2:", "or its id");
        assert_eq!(key(pick(&evals, &at("", "https://github.com/corkcli/cork.git"), "w1")), "repo:w1:github.com/corkcli/cork");
        assert!(pick(&evals, &at("", ""), "w9").is_none(), "several, none for this machine: say which");
        assert_eq!(kept_where(&evals[2]), "github.com/corkcli/cork in the server Cork");
        assert_eq!(place_flags(&evals[2]), " --repo github.com/corkcli/cork");
    }

    /// A writer that tried to look around answers with its tool calls
    /// written out as text, and no sheet: that answer is never kept.
    #[test]
    fn an_answer_that_is_tool_calls_is_not_a_sheet() {
        assert!(is_sheet("# How you work with agents\nSteady.\n\n# How to work\n## Never\n1. Never push to main."));
        assert!(!is_sheet("<invoke name=\"Bash\">\n<parameter name=\"command\">ls -la ~/.cork/local</parameter>\n</invoke>"));
        assert!(!is_sheet("# How you work with agents\n<invoke name=\"Read\">\n</invoke>"), "a heading does not excuse tool calls");
        assert!(!is_sheet("I could not find the data."), "no heading, no sheet");
    }

    #[test]
    fn a_place_says_where_an_eval_goes_and_what_it_is_about() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let env = Env::new();
        let place = place_of(&args(&["--write", "--server", "Acme", "--repo", "github.com/acme/api", "--desc", "how I do API work"]), &env).unwrap();
        assert_eq!(place, Place { server: "Acme".into(), repo: "github.com/acme/api".into(), desc: "how I do API work".into() });
        assert!(place_of(&args(&["--server"]), &env).is_err());
        assert_eq!(place_of(&args(&["--save"]), &env).unwrap(), Place::default());
        assert_eq!(repo_key("https://github.com/Acme/API.git#main"), "github.com/acme/api");
        let general = sheet_brief(&Place::default());
        assert!(general.contains("# How to work") && general.contains("keep every rule general"));
        let repo = sheet_brief(&place);
        assert!(repo.contains("# How to work in github.com/acme/api") && repo.contains("how I do API work") && repo.ends_with("Reply with the two parts only."), "{repo}");
        let (sheet, rules) = split_parts("# How you work with agents\nSteady.\n\n---\n\n# How to work in github.com/acme/api\n## Never\n1. Never push to main.");
        assert_eq!((sheet.as_str(), rules.starts_with("# How to work in")), ("# How you work with agents\nSteady.", true));
    }

    #[test]
    fn the_most_agents_at_once_counts_overlapping_sessions() {
        let s = |a: f64, b: f64| Session { start: a, end: b, ..Default::default() };
        let (one, two, three) = (s(0.0, 10.0), s(5.0, 15.0), s(12.0, 20.0));
        assert_eq!(most_at_once(&[&one, &two, &three]), 2);
        assert_eq!(most_at_once(&[]), 0);
    }
}
