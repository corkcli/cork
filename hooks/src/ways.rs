//! How a person works, as another agent would need it to work the same
//! way, read on this machine for `cork eval` (score.rs):
//!
//! - **written rules**: their CLAUDE.md and AGENTS.md files (each repo's
//!   and their own), and their agents' memory notes, with Cork's own
//!   sections left out;
//! - **corrections**: each time they turned an agent around or stopped it,
//!   with what the agent had just done ("ran `git push`", "Edit
//!   billing.py");
//! - **refusals**: the tool calls they said no to at the permission prompt;
//! - **before a push**: the checks their sessions run before `git push` or
//!   `gh pr create`;
//! - **commits**: how big, how they're titled, how often they change tests,
//!   the languages, and how many go straight onto the default branch;
//! - **what they say most**: the short phrases that recur in their prompts;
//! - **where to go carefully**: the areas corrections keep landing in, and
//!   where their agents' changes get undone (Cork's record).
//!
//! The report shows the counts. `cork eval --write` hands all of it to the
//! person's own agent, which writes how to work the way they do as general
//! rules anyone can follow in any codebase ("Say what done looks like and
//! how to check it before any work starts"; "Run the type checker and the
//! tests before calling a change done"), each with its evidence. Saved,
//! the rules go with the sheet. Their own agents work by them in every repo;
//! shared, so do their teammates' agents, which also coach the teammate to
//! ask the way the rules say (the engine's scores.rs `ways_for`, and the
//! prompt hook's `asks_vaguely`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use crate::config::Env;
use crate::score::{command_head, command_shape, Session, Shipping};

/// What of the written rules the writer is shown: each file, and in all.
const FILE_CHARS: usize = 2_500;
const RULES_CHARS: usize = 28_000;
/// Corrections and careful prompts the writer is shown, newest first.
const CORRECTIONS: usize = 60;
const CAREFUL: usize = 15;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// A check a session runs before it calls work done: tests, a build, a
/// type check, a linter.
fn is_check(command: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    crate::score::is_test_command(command)
        || re(&R, r"(?i)\b(cargo (build|check|clippy|fmt)|(npm|pnpm|yarn|bun)( run)? (build|lint|typecheck|check)|npx (tsc|eslint|prettier|biome)|\btsc\b|eslint|ruff|mypy|pyright|go vet|golangci-lint|make (build|lint|check)|swift build|gradle\w* build|mvn (verify|package))\b")
            .is_match(command)
}

/// The check a command runs, as its habit reads ("cargo test --release (in
/// hooks)"): the part of it that runs one, with the folder a `cd` before
/// it moved to.
fn check_in(command: &str) -> Option<String> {
    let head = command_head(command);
    let mut place = String::new();
    for part in head.split([';', '\n']).flat_map(|p| p.split("&&")).flat_map(|p| p.split("||")) {
        let part = part.trim();
        if let Some(dir) = part.strip_prefix("cd ") {
            place = dir.trim().trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
            continue;
        }
        if is_check(part) {
            let shape = command_shape(part);
            if shape.is_empty() {
                return None;
            }
            return Some(if place.is_empty() || place == "." { shape } else { format!("{shape} (in {place})") });
        }
    }
    None
}

/// A command that sends work to the others: a push, a pull request.
fn is_push(command: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\b(git\s+push|gh\s+pr\s+create)\b").is_match(command)
}

/// A prompt that asks for care.
fn asks_for_care(prompt: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)\b(careful(ly)?|don'?t touch|do not touch|never\b|read[- ]only|in prod(uction)?\b|without asking|ask (me )?(first|before)|don'?t (push|merge|deploy|delete|commit|force)|do not (push|merge|deploy|delete|commit|force))")
        .is_match(prompt)
}

/// Claude Code's folder for a project: every character of its path that is
/// not a letter or a digit as `-`.
fn project_folder(root: &Path) -> String {
    root.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// A rules file without Cork's own section (between Cork's markers, or
/// under a "Cork:" heading) and without a memory note's front matter.
pub(crate) fn without_cork(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    // a memory note's front matter
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let (mut marked, mut under): (bool, Option<usize>) = (false, None);
    for line in lines {
        let t = line.trim();
        if t.starts_with("<!-- cork:start") || t.starts_with("<!-- collide:start") {
            marked = true;
            continue;
        }
        if t.starts_with("<!-- cork:end") || t.starts_with("<!-- collide:end") {
            marked = false;
            continue;
        }
        if marked {
            continue;
        }
        let level = t.chars().take_while(|c| *c == '#').count();
        if level > 0 && t[level..].starts_with(' ') {
            if under.is_some_and(|l| level <= l) {
                under = None;
            }
            if under.is_none() && level <= 3 && (t.contains("Cork:") || t.contains("Collide:")) {
                under = Some(level);
                continue;
            }
        }
        if under.is_none() {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

/// A memory note's kind (`type:` in its front matter): what the person
/// asked of their agents first, then who they are, then the work.
fn note_rank(text: &str) -> u8 {
    let head: String = text.lines().take(12).collect::<Vec<_>>().join("\n");
    if head.contains("type: feedback") {
        0
    } else if head.contains("type: user") {
        1
    } else if head.contains("type: project") {
        2
    } else {
        3
    }
}

/// The rules the person wrote down, as (where, text): their own
/// CLAUDE.md, each repo's CLAUDE.md and AGENTS.md (and a folder's under
/// it), and their agents' memory notes for those repos, the asks first.
fn rule_files(roots: &[(PathBuf, f64)], env: &Env) -> Vec<(String, String)> {
    let home = PathBuf::from(crate::check::home(env));
    let mut found: Vec<(u8, String, String)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add = |rank: u8, label: String, path: &Path| {
        let Ok(raw) = std::fs::read_to_string(path) else { return };
        let rank = if rank == 9 { note_rank(&raw) + 1 } else { rank };
        let text = without_cork(&raw);
        // an import of AGENTS.md, or only Cork's section: nothing of theirs
        if text.chars().count() < 60 || !seen.insert(text.clone()) {
            return;
        }
        found.push((rank, label, text));
    };
    add(0, "~/.claude/CLAUDE.md".into(), &home.join(".claude").join("CLAUDE.md"));
    add(0, "~/.codex/AGENTS.md".into(), &home.join(".codex").join("AGENTS.md"));
    for (root, _) in roots.iter().take(6) {
        let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        for file in ["CLAUDE.md", "AGENTS.md", ".claude/CLAUDE.md"] {
            add(0, format!("{name}/{file}"), &root.join(file));
        }
        // a folder's own (an app inside the repo)
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten().filter(|e| e.path().is_dir()) {
                let folder = entry.file_name().to_string_lossy().to_string();
                if folder.starts_with('.') || folder == "node_modules" || folder == "target" {
                    continue;
                }
                for file in ["CLAUDE.md", "AGENTS.md"] {
                    add(0, format!("{name}/{folder}/{file}"), &entry.path().join(file));
                }
            }
        }
        let memory = home.join(".claude").join("projects").join(project_folder(root)).join("memory");
        if let Ok(entries) = std::fs::read_dir(&memory) {
            let mut notes: Vec<PathBuf> = entries.flatten().map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "md") && p.file_name().is_some_and(|n| n != "MEMORY.md"))
                .collect();
            notes.sort();
            for note in notes {
                let file = note.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                add(9, format!("memory note ({name}): {file}"), &note);
            }
        }
    }
    found.sort_by_key(|(rank, _, _)| *rank);
    found.into_iter().map(|(_, label, text)| (label, text)).collect()
}

/// A correction's kind: "ran `git push`", "Edit nextjs-app/", "replied".
fn kind_of(after: &str, path: &str, roots: &[(PathBuf, f64)]) -> String {
    if let Some(command) = after.strip_prefix("ran `") {
        let words: Vec<&str> = command.trim_end_matches('`').split_whitespace().take(2).collect();
        return if words.is_empty() || words[0].is_empty() { "ran a command".to_string() } else { format!("ran `{}`", words.join(" ")) };
    }
    if !path.is_empty() {
        let tool = after.split_whitespace().next().unwrap_or("Edit");
        return format!("{tool} {}", area_of(path, roots));
    }
    after.to_string()
}

/// A file's area: its top folder under its repo ("nextjs-app/"), or its
/// name outside any.
fn area_of(path: &str, roots: &[(PathBuf, f64)]) -> String {
    let p = Path::new(path);
    for (root, _) in roots {
        if let Ok(rest) = p.strip_prefix(root) {
            let mut parts = rest.components();
            let first = parts.next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
            return if parts.next().is_some() { format!("{first}/") } else { first };
        }
    }
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string())
}

/// A path as the writer sees it: under its repo, else its last parts.
fn shown_path(path: &str, roots: &[(PathBuf, f64)]) -> String {
    let p = Path::new(path);
    for (root, _) in roots {
        if let Ok(rest) = p.strip_prefix(root) {
            let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            return format!("{name}/{}", rest.to_string_lossy());
        }
    }
    let parts: Vec<_> = p.components().rev().take(2).collect();
    parts.into_iter().rev().map(|c| c.as_os_str().to_string_lossy().to_string()).collect::<Vec<_>>().join("/")
}

const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "to", "of", "in", "on", "for", "is", "it", "that", "this", "i", "you", "we", "be", "with", "as",
    "at", "by", "so", "if", "do", "can", "are", "was", "my", "me", "your", "our", "its", "it's", "not", "but", "from", "have", "has",
    "will", "would", "should", "what", "how", "they", "them", "there", "then", "also", "just", "all", "any", "one", "up", "out",
    "into", "about", "like", "im", "i'm", "ok", "okay", "yes", "yeah", "pls", "please", "now", "here", "these", "those",
];

/// The short phrases that recur in what the person typed: two or three
/// words within one clause, neither end a small word, in five prompts or
/// more. A three-word phrase whose two-word core is as common is that core.
fn phrases(main: &[&Session]) -> Vec<(String, u64)> {
    static WORD: OnceLock<Regex> = OnceLock::new();
    let word = re(&WORD, r"[a-zA-Z][a-zA-Z']*");
    let small = |w: &str| STOP.contains(&w);
    let mut counts: HashMap<String, u64> = HashMap::new();
    for prompt in main.iter().flat_map(|s| s.prompts.iter()) {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        // a path, a file name, an address or a number is not something they
        // say: it breaks the phrase
        let said: String = prompt.text.split_whitespace()
            .map(|t| {
                let inner = t.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'']);
                let odd = inner.contains(['/', '\\', '@', '_', '<', '>', '=', '`', '#']) || inner.chars().any(|c| c.is_ascii_digit()) || inner.contains('.');
                if odd { "|" } else { t }
            })
            .collect::<Vec<_>>()
            .join(" ");
        for clause in said.split(['.', ',', ';', ':', '!', '?', '(', ')', '|', '\n']) {
            let words: Vec<String> = word.find_iter(clause).map(|m| m.as_str().to_lowercase()).filter(|w| w.chars().count() >= 2 || w == "i").collect();
            for n in [2usize, 3] {
                for w in words.windows(n) {
                    if small(&w[0]) || small(&w[n - 1]) {
                        continue;
                    }
                    // once per prompt: a phrase repeated in one long prompt is not a habit
                    let phrase = w.join(" ");
                    if seen.insert(phrase.clone()) {
                        *counts.entry(phrase).or_default() += 1;
                    }
                }
            }
        }
    }
    let mut out: Vec<(String, u64)> = counts.into_iter().filter(|(_, n)| *n >= 5).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let core = |long: &str, n: u64| out.iter().any(|(p, m)| p.split(' ').count() == 2 && *m >= n && long.split(' ').count() == 3 && long.contains(p.as_str()));
    out.iter().filter(|(p, n)| !core(p, *n)).take(10).cloned().collect()
}

fn median(values: &[u64]) -> u64 {
    let mut v = values.to_vec();
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

/// Everything above, worked out.
#[derive(Default, Debug)]
pub(crate) struct Ways {
    pub(crate) rule_files: Vec<(String, String)>,
    /// (what the agent had just done, its kind, what they said, interrupted)
    corrections: Vec<(String, String, String, bool)>,
    turnarounds: u64,
    stops: u64,
    refused: Vec<(String, u64)>,
    pushes: u64,
    before_push: Vec<(String, u64)>,
    careful_prompts: Vec<String>,
    careful_count: u64,
    phrases: Vec<(String, u64)>,
    commits: u64,
    median_files: u64,
    median_lines: u64,
    median_words: u64,
    with_tests: u64,
    on_main: u64,
    languages: Vec<(String, u64)>,
    /// (area, why)
    careful_areas: Vec<(String, String)>,
}

pub(crate) fn gather(main: &[&Session], roots: &[(PathBuf, f64)], git: &Shipping, record: &[Value], env: &Env) -> Ways {
    let mut w = Ways { rule_files: rule_files(roots, env), ..Default::default() };

    let mut all: Vec<(f64, String, String, String, bool)> = Vec::new();
    let mut by_area: BTreeMap<String, u64> = BTreeMap::new();
    for s in main {
        for c in &s.corrections {
            let kind = kind_of(&c.after, &c.path, roots);
            let after = if c.path.is_empty() { c.after.clone() } else { format!("{} {}", c.after.split_whitespace().next().unwrap_or(""), shown_path(&c.path, roots)) };
            if !c.path.is_empty() {
                *by_area.entry(area_of(&c.path, roots)).or_default() += 1;
            }
            if c.interrupt {
                w.stops += 1;
            } else {
                w.turnarounds += 1;
            }
            all.push((c.ts, after, kind, c.said.clone(), c.interrupt));
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    w.corrections = all.into_iter().take(CORRECTIONS * 4).map(|(_, a, k, s, i)| (a, k, s, i)).collect();

    let mut refused: BTreeMap<String, u64> = BTreeMap::new();
    for s in main {
        for (after, path) in &s.refused {
            *refused.entry(kind_of(after, path, roots)).or_default() += 1;
        }
    }
    let mut refused: Vec<(String, u64)> = refused.into_iter().collect();
    refused.sort_by(|a, b| b.1.cmp(&a.1));
    w.refused = refused;

    let mut before: BTreeMap<String, u64> = BTreeMap::new();
    for s in main {
        let mut since: BTreeSet<String> = BTreeSet::new();
        for (_, command) in &s.commands {
            if is_push(&command_head(command)) {
                w.pushes += 1;
                for shape in &since {
                    *before.entry(shape.clone()).or_default() += 1;
                }
                since.clear();
            } else if let Some(shape) = check_in(command) {
                since.insert(shape);
            }
        }
    }
    let mut before: Vec<(String, u64)> = before.into_iter().filter(|(shape, _)| !shape.is_empty()).collect();
    before.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    w.before_push = before;

    let mut careful: Vec<(f64, String)> = main.iter().flat_map(|s| s.prompts.iter()).filter(|p| asks_for_care(&p.text)).map(|p| (p.ts, p.text.chars().take(200).collect())).collect();
    w.careful_count = careful.len() as u64;
    careful.sort_by(|a, b| b.0.total_cmp(&a.0));
    w.careful_prompts = careful.into_iter().take(CAREFUL).map(|(_, t)| t).collect();
    w.phrases = phrases(main);

    w.commits = git.commits;
    w.median_files = median(&git.commit_files);
    w.median_lines = median(&git.commit_lines);
    w.median_words = median(&git.subject_words);
    w.with_tests = git.with_tests;
    w.on_main = git.on_main;
    let total: u64 = git.languages.values().sum();
    let mut languages: Vec<(String, u64)> = git.languages.iter().map(|(l, n)| (l.clone(), if total == 0 { 0 } else { n * 100 / total })).collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1));
    w.languages = languages.into_iter().filter(|(_, p)| *p >= 2).take(6).collect();

    // where corrections keep landing, and where changes get undone
    let mut areas: Vec<(String, u64)> = by_area.into_iter().filter(|(_, n)| *n >= 3).collect();
    areas.sort_by(|a, b| b.1.cmp(&a.1));
    for (area, n) in areas.into_iter().take(4) {
        w.careful_areas.push((area, format!("corrected {n} times")));
    }
    for r in record {
        let repo = r.get("repo").and_then(Value::as_str).unwrap_or("");
        for (area, t) in r.pointer("/card/areas").and_then(Value::as_object).into_iter().flatten() {
            let changes = t.get("changes").and_then(Value::as_u64).unwrap_or(0);
            let undone = t.get("undone").and_then(Value::as_u64).unwrap_or(0);
            let share = t.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0);
            if changes >= 10 && undone >= 2 && share >= 0.03 {
                w.careful_areas.push((format!("{area} in {repo}"), format!("{:.0}% of changes undone", share * 100.0)));
            }
        }
    }
    w
}

impl Ways {
    /// The report's rows: (label, value).
    pub(crate) fn rows(&self) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = Vec::new();
        if !self.rule_files.is_empty() {
            let notes = self.rule_files.iter().filter(|(l, _)| l.starts_with("memory note")).count();
            let files: Vec<&str> = self.rule_files.iter().map(|(l, _)| l.as_str()).filter(|l| !l.starts_with("memory note")).collect();
            let mut said = files.join(" · ");
            if notes > 0 {
                said = if said.is_empty() { format!("{notes} memory notes") } else { format!("{said} · {notes} memory notes") };
            }
            rows.push(("Written rules".into(), said));
        }
        if self.turnarounds + self.stops > 0 {
            let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
            for (_, kind, _, _) in &self.corrections {
                *kinds.entry(kind.as_str()).or_default() += 1;
            }
            let mut kinds: Vec<(&str, u64)> = kinds.into_iter().filter(|(k, _)| !k.is_empty()).collect();
            kinds.sort_by(|a, b| b.1.cmp(&a.1));
            rows.push((
                "Corrections".into(),
                format!(
                    "{} turnarounds, {} stops; most often after: {}",
                    self.turnarounds, self.stops,
                    kinds.iter().take(5).map(|(k, n)| format!("{k} {n}")).collect::<Vec<_>>().join(" · ")
                ),
            ));
        }
        if !self.refused.is_empty() {
            let n: u64 = self.refused.iter().map(|(_, n)| n).sum();
            rows.push(("Refused".into(), format!("{n} tool calls: {}", self.refused.iter().take(5).map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(" · "))));
        }
        if self.pushes > 0 {
            let checks: Vec<String> = self.before_push.iter().take(5).map(|(c, n)| format!("{c} ({n} of {})", self.pushes)).collect();
            rows.push((
                "Before a push".into(),
                if checks.is_empty() { format!("{} pushes, no check run before them", self.pushes) } else { format!("{} pushes: {}", self.pushes, checks.join(" · ")) },
            ));
        }
        if self.commits > 0 {
            rows.push((
                "Commits".into(),
                format!(
                    "median {} files, {} lines · titles of {} words · {}% change tests · {} of {} straight on the default branch",
                    self.median_files, self.median_lines, self.median_words, self.with_tests * 100 / self.commits.max(1), self.on_main, self.commits
                ),
            ));
        }
        if !self.languages.is_empty() {
            rows.push(("Languages".into(), self.languages.iter().map(|(l, p)| format!("{l} {p}%")).collect::<Vec<_>>().join(" · ")));
        }
        if !self.phrases.is_empty() {
            rows.push(("You often say".into(), self.phrases.iter().take(8).map(|(p, n)| format!("\"{p}\" {n}")).collect::<Vec<_>>().join(" · ")));
        }
        if self.careful_count > 0 {
            rows.push(("Asked for care".into(), format!("{} prompts (never, careful, read-only, don't push…)", self.careful_count)));
        }
        if !self.careful_areas.is_empty() {
            rows.push(("Go carefully in".into(), self.careful_areas.iter().map(|(a, why)| format!("{a} ({why})")).collect::<Vec<_>>().join(" · ")));
        }
        rows
    }

    /// The counts, for `--json`.
    pub(crate) fn json(&self) -> Value {
        json!({
            "rule_files": self.rule_files.iter().map(|(l, _)| l).collect::<Vec<_>>(),
            "turnarounds": self.turnarounds, "stops": self.stops,
            "refused": self.refused, "pushes": self.pushes, "before_push": self.before_push,
            "careful_prompts": self.careful_count, "phrases": self.phrases,
            "commits": {"count": self.commits, "median_files": self.median_files, "median_lines": self.median_lines,
                        "median_title_words": self.median_words, "with_tests": self.with_tests, "on_default_branch": self.on_main},
            "languages": self.languages, "careful_areas": self.careful_areas,
        })
    }

    /// What the writer is handed: the rules as written (capped), the
    /// corrections with what came before them, and the rest.
    pub(crate) fn writer_json(&self, reviews: &[String]) -> Value {
        let mut left = RULES_CHARS;
        let mut files: Vec<Value> = Vec::new();
        for (label, text) in &self.rule_files {
            if left == 0 {
                break;
            }
            let take: String = text.chars().take(FILE_CHARS.min(left)).collect();
            left = left.saturating_sub(take.chars().count());
            files.push(json!({"file": label, "text": take}));
        }
        let corrections: Vec<Value> = self.corrections.iter().filter(|(_, _, said, _)| !said.is_empty()).take(CORRECTIONS)
            .map(|(after, _, said, stopped)| json!({"agent_had_just": after, "person_said": said, "stopped_it": stopped}))
            .collect();
        json!({
            "written_rules": files,
            "corrections": corrections,
            "refused_tool_calls": self.refused,
            "checks_before_a_push": {"pushes": self.pushes, "checks": self.before_push.iter().take(12).collect::<Vec<_>>()},
            "prompts_asking_for_care": self.careful_prompts,
            "phrases_they_say_most": self.phrases,
            "commits": self.json()["commits"],
            "languages": self.languages,
            "careful_areas": self.careful_areas,
            "their_pull_request_review_comments": reviews,
        })
    }
}

/// The review comments the person left on pull requests in their busiest
/// GitHub repos, read with their own `gh` (only when the sheet is written).
pub(crate) fn review_comments(roots: &[(PathBuf, f64)], env: &Env) -> Vec<String> {
    let Some(gh) = crate::wake::find_program("gh", env) else { return Vec::new() };
    let run = |args: &[&str]| -> String {
        let Ok(child) = Command::new(&gh).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return String::new() };
        let (code, out) = crate::wake::wait_with_budget(child, Duration::from_secs(10));
        if code == 0 { out } else { String::new() }
    };
    let login = run(&["api", "user", "--jq", ".login"]).trim().to_string();
    if login.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    let mut repos: BTreeSet<String> = BTreeSet::new();
    for (root, _) in roots.iter().take(6) {
        let remote = crate::score::git_remote(root);
        let Some(slug) = remote.split("github.com").nth(1).map(|r| r.trim_start_matches([':', '/']).trim_end_matches(".git").to_string()) else { continue };
        if slug.split('/').count() != 2 || !repos.insert(slug.clone()) || repos.len() > 3 {
            continue;
        }
        let jq = format!(".[] | select(.user.login == \"{login}\") | .body | gsub(\"\\\\s+\"; \" \")");
        let answer = run(&["api", &format!("repos/{slug}/pulls/comments?per_page=100&sort=created&direction=desc"), "--jq", &jq]);
        out.extend(answer.lines().filter(|l| !l.trim().is_empty()).map(|l| l.chars().take(300).collect::<String>()));
    }
    out.truncate(30);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::Correction;

    #[test]
    fn a_rules_file_keeps_its_own_rules_and_drops_corks() {
        let text = "# House rules\n- Run the full suite before calling it green.\n<!-- cork:start -->\n## Cork: the agents in this repo\nuse cork\n<!-- cork:end -->\n## Cork: cross-agent collision awareness (v27)\nCork's protocol\n### a sub-heading of it\nmore\n## Deploys\n- Never push to main.\n";
        let kept = without_cork(text);
        assert!(kept.contains("Run the full suite") && kept.contains("Never push to main"), "{kept}");
        assert!(!kept.contains("protocol") && !kept.contains("use cork") && !kept.contains("more"), "{kept}");
        let note = "---\nname: ci\nmetadata:\n  type: feedback\n---\nMac minutes cost 10x.";
        assert_eq!(without_cork(note), "Mac minutes cost 10x.");
        assert_eq!(note_rank(note), 0);
    }

    #[test]
    fn a_command_reads_as_its_habit_and_leaves_its_secrets() {
        assert_eq!(command_shape("cd hooks && cargo test --release --no-fail-fast 2>&1 | tail -5"), "cargo test --release --no-fail-fast (in hooks)");
        assert_eq!(command_shape("CORK_TOKEN=abc123 npm test"), "npm test");
        assert_eq!(command_shape("git commit -m \"fix the thing\""), "git commit -m");
        assert!(is_push("git push -u origin score") && is_push("gh pr create --base main") && !is_push("git pull"));
        assert!(is_check("npx tsc --noEmit -p .") && is_check("cargo test") && !is_check("git status"));
        // what a heredoc or a message says is not what runs
        assert!(!is_check(&command_head("cat > notes.md <<'EOF'\nrun cargo test first\nEOF")));
        assert!(!is_check(&command_head("git commit -m \"cargo test passes now\"")));
        assert!(is_check(&command_head("cd hooks && cargo test --release 2>&1 | tail -3")));
        assert_eq!(command_shape("\"$HOME/.cork/bin/cork\" eval --json"), "cork eval --json");
        assert_eq!(check_in("sed -i '' 's/a/b/' x.rs && cd hooks && cargo test --release 2>&1 | tail"), Some("cargo test --release (in hooks)".to_string()));
        assert_eq!(check_in("git status && git log -3"), None);
    }

    #[test]
    fn corrections_and_checks_add_up_to_what_comes_before_a_push() {
        let root = PathBuf::from("/repo");
        let mut s = Session { start: 1.0, ..Default::default() };
        s.corrections = vec![
            Correction { ts: 3.0, after: "ran `git push -u origin x`".into(), path: String::new(), said: "wait, don't push yet".into(), interrupt: false },
            Correction { ts: 4.0, after: "Edit /repo/web/app.ts".into(), path: "/repo/web/app.ts".into(), said: String::new(), interrupt: true },
        ];
        s.refused = vec![("ran `git push --force`".into(), String::new())];
        s.commands = vec![(1.0, "cargo test".into()), (2.0, "npm run lint".into()), (3.0, "git push".into()), (4.0, "cargo test".into()), (5.0, "gh pr create".into())];
        let w = gather(&[&s], &[(root, 1.0)], &Shipping::default(), &[], &Env::new());
        assert_eq!((w.turnarounds, w.stops, w.pushes), (1, 1, 2));
        assert_eq!(w.before_push, vec![("cargo test".to_string(), 2), ("npm run lint".to_string(), 1)]);
        assert_eq!(w.refused, vec![("ran `git push`".to_string(), 1)]);
        let rows = w.rows();
        let corrections = &rows.iter().find(|(l, _)| l == "Corrections").unwrap().1;
        assert!(corrections.contains("ran `git push` 1") && corrections.contains("Edit web/ 1"), "{corrections}");
        let writer = w.writer_json(&[]);
        assert_eq!(writer["corrections"][0]["person_said"], json!("wait, don't push yet"));
        assert_eq!(writer["corrections"].as_array().unwrap().len(), 1, "a bare stop says nothing to learn from");
    }

    #[test]
    fn a_phrase_is_a_habit_when_it_recurs_across_prompts() {
        let mut s = Session::default();
        for area in ["auth", "billing", "the hero", "docs", "login", "search"] {
            s.prompts.push(crate::score::Prompt { text: format!("ok keep going on {area}, make sure the tests pass"), ..Default::default() });
        }
        let found = phrases(&[&s]);
        assert!(found.iter().any(|(p, n)| p == "keep going" && *n == 6), "{found:?}");
        assert!(found.iter().any(|(p, n)| p == "make sure" && *n == 6), "{found:?}");
        assert!(found.iter().any(|(p, n)| p == "tests pass" && *n == 6), "{found:?}");
        assert!(!found.iter().any(|(p, _)| p == "ok keep going" || p.contains("going on")), "{found:?}");
        let mut pasted = Session::default();
        for i in 0..6 {
            pasted.prompts.push(crate::score::Prompt { text: format!("look at /var/folders/vl/bc{i}/T/TemporaryItems/NSIRD_screencaptureui_{i}/Screen Shot.png"), ..Default::default() });
        }
        assert!(phrases(&[&pasted]).iter().all(|(p, _)| !p.contains("temporaryitems") && !p.contains("folders")), "{:?}", phrases(&[&pasted]));
    }
}
