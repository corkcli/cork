//! Branches that will meet: open pull requests kept mergeable, and an agent
//! told when its edit meets another branch's.
//!
//! Cork's gate settles what agents change at the same moment. Work that is
//! done and waiting is another matter: a branch pushed for review, a pull
//! request open while the next one is written. Each merges cleanly into the
//! base on its own; they meet only when the second one merges, and GitHub's
//! button stops on it. Nothing in the agents' live state shows that.
//!
//! So, in the background at a prompt (at most every two minutes a repo):
//!
//! - fetch, and list the repo's open pull requests with the person's own
//!   `gh`;
//! - one that conflicts only because both sides added at one spot gets its
//!   base merged in with Cork's resolver (mergefile.rs), in memory, and
//!   pushed: a plain push, never a force, the merge GitHub's "Update
//!   branch" would make if it could. The person's own at once; a
//!   teammate's after ten minutes, so the machine of whoever opened it goes
//!   first, and a second machine's push is simply refused. A conflict that
//!   needs a person is said once, to the person whose pull request it is;
//! - the branches not merged yet (this machine's, and everyone's pushed
//!   ones) and the files each changes are kept, so a write is checked
//!   against them without a fetch.
//!
//! At each write, when another unmerged branch changed the same file, the
//! edit is merged with it in memory: lines both changed (a conflict to come)
//! are said once, with the branch and its pull request; additions at one
//! spot get a line that Cork will keep both. A teammate's work not pushed
//! yet reaches the agent from the server instead (its branches.rs), by
//! symbol and without code.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::config::{self, Env};
use crate::land::{git, git_out, lines};
use crate::mergefile::{self, Merged};

const SYNC_EVERY_S: f64 = 120.0;
const LOCK_STALE_S: f64 = 600.0;
/// A teammate's pull request is theirs to fix first, this long.
const TEAMMATE_WAIT_S: f64 = 600.0;
/// A branch untouched this long, with no open pull request, is left out.
const RECENT_S: f64 = 21.0 * 86_400.0;
const MAX_BRANCHES: usize = 40;
const MAX_FILES: usize = 600;
/// At most this many branches checked against one write.
const WARN_BRANCHES: usize = 4;
const WARNED_KEEP: usize = 500;

fn now() -> f64 {
    crate::journal::now_s()
}

/// This clone's folder in `~/.cork/branches` (its worktrees share it).
fn state_dir(root: &Path, env: &Env) -> PathBuf {
    let common = mergefile::common_dir(root);
    let key = &crate::report::sha256_hex(common.as_bytes())[..16];
    config::data_dir(env).join("branches").join(key)
}

fn load(dir: &Path, name: &str) -> Value {
    config::load_json(&dir.join(name))
}

fn save(dir: &Path, name: &str, value: &Value) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(name);
    let next = dir.join(format!("{name}.next"));
    if std::fs::write(&next, value.to_string()).is_ok() {
        let _ = std::fs::rename(&next, &path);
    }
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// One run at a time in a clone; a lock older than LOCK_STALE_S is a run
/// that died.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> Option<Lock> {
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join("lock");
        for _ in 0..2 {
            if std::fs::OpenOptions::new().write(true).create_new(true).open(&path).is_ok() {
                return Some(Lock(path));
            }
            let age = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            if age < LOCK_STALE_S {
                return None;
            }
            let _ = std::fs::remove_file(&path);
        }
        None
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A program's output, bounded; None when it failed or ran out of time.
fn run(program: &Path, args: &[&str], cwd: &Path, timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    let reader = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut out, &mut text);
            text
        })
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.and_then(|r| r.join().ok()).unwrap_or_default();
                return status.success().then_some(text);
            }
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return None,
        }
    }
}

// ------------------------------------------------------------ the background run

/// Start a background run for this clone when the last one is old enough.
pub fn spawn_if_due(root: &Path, env: &Env) {
    if matches!(config::get(env, "CORK_BRANCHWATCH"), "0" | "off") || !root.join(".git").exists() {
        return;
    }
    let dir = state_dir(root, env);
    let due = load(&dir, "due.json");
    if now() - due.get("at").and_then(Value::as_f64).unwrap_or(0.0) < SYNC_EVERY_S {
        return;
    }
    save(&dir, "due.json", &json!({"at": now()}));
    crate::harnesses::spawn_detached(env, &["prs", "--sync", &root.to_string_lossy()]);
}

/// An open pull request, as `gh pr list` gives it.
#[derive(Clone, Debug)]
struct Pr {
    number: u64,
    url: String,
    head: String,
    base: String,
    mergeable: String,
    author: String,
    fork: bool,
}

fn open_prs(root: &Path, env: &Env, state: &mut Value) -> Option<Vec<Pr>> {
    let gh = crate::prbadge::find_gh(env)?;
    let fields = "number,url,headRefName,baseRefName,mergeable,isCrossRepository,author";
    let listed = run(&gh, &["pr", "list", "--state", "open", "--limit", "100", "--json", fields], root, Duration::from_secs(30))?;
    let rows: Vec<Value> = serde_json::from_str(&listed).ok()?;
    // who `gh` is signed in as, once a day: whose pull requests are "yours"
    if now() - state.get("viewer_at").and_then(Value::as_f64).unwrap_or(0.0) > 86_400.0 {
        if let Some(login) = run(&gh, &["api", "user", "--jq", ".login"], root, Duration::from_secs(15)) {
            state["viewer"] = json!(login.trim());
            state["viewer_at"] = json!(now());
        }
    }
    Some(
        rows.iter()
            .map(|r| Pr {
                number: r.get("number").and_then(Value::as_u64).unwrap_or(0),
                url: text(r, "url"),
                head: text(r, "headRefName"),
                base: text(r, "baseRefName"),
                mergeable: text(r, "mergeable"),
                author: r.get("author").map(|a| text(a, "login")).unwrap_or_default(),
                fork: r.get("isCrossRepository").and_then(Value::as_bool).unwrap_or(false),
            })
            .filter(|p| p.number > 0 && !p.head.is_empty())
            .collect(),
    )
}

/// The branch origin's HEAD names (main, master, trunk…).
fn default_branch(root: &Path) -> String {
    let named = git_out(root, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]);
    if let Some(name) = named.strip_prefix("origin/") {
        return name.to_string();
    }
    for name in ["main", "master"] {
        if git(root, &["rev-parse", "--verify", "-q", &format!("refs/remotes/origin/{name}")], 10).0 {
            return name.to_string();
        }
    }
    String::new()
}

/// The branches not merged into the base yet, newest first: this machine's
/// own, and everyone's on origin (a name on both is this machine's copy),
/// each with the files it changes since it left the base.
fn inventory(root: &Path, default: &str, prs: &[Pr], before: &Value) -> Vec<Value> {
    let upstream = format!("refs/remotes/origin/{default}");
    let merged: std::collections::BTreeSet<String> = [&["branch", "--format=%(refname)", "--merged", &upstream][..], &["branch", "-r", "--format=%(refname)", "--merged", &upstream][..]]
        .iter()
        .flat_map(|args| lines(&git_out(root, args)))
        .collect();
    let listed = git_out(root, &["for-each-ref", "--format=%(refname) %(objectname) %(committerdate:unix)", "refs/heads", "refs/remotes/origin"]);
    let mut by_name: Map<String, Value> = Map::new();
    for row in lines(&listed) {
        let parts: Vec<&str> = row.split_whitespace().collect();
        let [refname, tip, when] = parts[..] else { continue };
        let (name, local) = match (refname.strip_prefix("refs/heads/"), refname.strip_prefix("refs/remotes/origin/")) {
            (Some(name), _) => (name, true),
            (_, Some(name)) => (name, false),
            _ => continue,
        };
        if name == "HEAD" || name == default || merged.contains(refname) {
            continue;
        }
        let pr = prs.iter().find(|p| p.head == name && !p.fork);
        let when: f64 = when.parse().unwrap_or(0.0);
        if pr.is_none() && now() - when > RECENT_S {
            continue;
        }
        if by_name.get(name).is_some_and(|kept| kept.get("local").and_then(Value::as_bool) == Some(true)) {
            continue;
        }
        let mut entry = json!({"name": name, "ref": refname, "tip": tip, "local": local, "at": when});
        if let Some(pr) = pr {
            entry["pr"] = json!(pr.number);
            entry["url"] = json!(pr.url);
            entry["author"] = json!(pr.author);
            entry["mergeable"] = json!(pr.mergeable);
            entry["base"] = json!(pr.base);
        }
        by_name.insert(name.to_string(), entry);
    }
    let mut rows: Vec<Value> = by_name.into_values().collect();
    rows.sort_by(|a, b| b["at"].as_f64().unwrap_or(0.0).total_cmp(&a["at"].as_f64().unwrap_or(0.0)));
    rows.truncate(MAX_BRANCHES);
    let known: Vec<Value> = before.get("branches").and_then(Value::as_array).cloned().unwrap_or_default();
    for row in &mut rows {
        let tip = text(row, "tip");
        let files = match known.iter().find(|k| text(k, "tip") == tip && k.get("files").is_some()) {
            Some(k) => k["files"].clone(),
            None => {
                let changed = lines(&git_out(root, &["diff", "--name-only", &format!("{upstream}...{tip}")]));
                json!(changed.into_iter().take(MAX_FILES).collect::<Vec<_>>())
            }
        };
        row["files"] = files;
    }
    rows
}

/// One background run: what it did, as `cork prs` prints it.
pub fn sync(root: &Path, env: &Env) -> Vec<String> {
    let dir = state_dir(root, env);
    let Some(_lock) = Lock::take(&dir) else {
        return vec!["Another Cork run is checking this repo's branches right now.".into()];
    };
    // the resolver first: every merge below (and the person's own) uses it
    mergefile::ensure(root, env);
    let _ = crate::git::background_fetch_with("git", root, Duration::from_secs(60));
    let default = default_branch(root);
    if default.is_empty() {
        return vec!["This repo has no origin branch to merge into (no origin/HEAD, main or master).".into()];
    }
    let mut state = load(&dir, "state.json");
    let prs = open_prs(root, env, &mut state);
    state["branches"] = json!(inventory(root, &default, prs.as_deref().unwrap_or(&[]), &state));
    state["default"] = json!(default);
    state["at"] = json!(now());
    state["gh"] = json!(prs.is_some());
    let said = match &prs {
        Some(prs) => keep_mergeable(root, prs, &mut state, &dir),
        None => Vec::new(),
    };
    save(&dir, "state.json", &state);
    said
}

fn rev(root: &Path, name: &str) -> String {
    git_out(root, &["rev-parse", "--verify", "-q", name])
}

/// Each conflicting pull request Cork can settle gets its base merged in.
fn keep_mergeable(root: &Path, prs: &[Pr], state: &mut Value, dir: &Path) -> Vec<String> {
    let viewer = text(state, "viewer");
    let mut said = Vec::new();
    let mut seen: Map<String, Value> = Map::new();
    for pr in prs.iter().filter(|p| !p.fork && p.mergeable == "CONFLICTING") {
        let (head_ref, base_ref) = (format!("refs/remotes/origin/{}", pr.head), format!("refs/remotes/origin/{}", pr.base));
        let (head_tip, base_tip) = (rev(root, &head_ref), rev(root, &base_ref));
        if head_tip.is_empty() || base_tip.is_empty() {
            continue;
        }
        let mine = !viewer.is_empty() && pr.author == viewer;
        let number = pr.number.to_string();
        // since when this machine has seen it conflicting: a teammate's
        // machine gets the first ten minutes
        let first = state.pointer(&format!("/conflicting/{number}")).and_then(Value::as_f64).unwrap_or(now());
        seen.insert(number.clone(), json!(first));
        let key = format!("{number}:{base_tip}:{head_tip}");
        if state.pointer(&format!("/told/{key}")).is_some() || (!mine && now() - first < TEAMMATE_WAIT_S) {
            continue;
        }
        // a copy here with commits not pushed yet: the agent on it is still
        // at work, and its push lands through Cork (which merges too)
        let local = rev(root, &format!("refs/heads/{}", pr.head));
        if !local.is_empty() && local != head_tip && !git(root, &["merge-base", "--is-ancestor", &local, &head_tip], 10).0 {
            continue;
        }
        let log = dir.join(format!("merge-{number}.log"));
        let _ = std::fs::remove_file(&log);
        let merged = Command::new("git")
            .args(["merge-tree", "--write-tree", "--name-only", "--no-messages", &head_ref, &base_ref])
            .current_dir(root)
            .env("CORK_MERGE_LOG", &log)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        let Ok(merged) = merged else { continue };
        let out = String::from_utf8_lossy(&merged.stdout).to_string();
        let mut kept: Vec<String> = std::fs::read_to_string(&log).map(|t| lines(&t)).unwrap_or_default();
        kept.dedup();
        let _ = std::fs::remove_file(&log);
        let files = |list: &[String]| -> String {
            let shown = list.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            if list.len() > 3 { format!("{shown} and {} more", list.len() - 3) } else { shown }
        };
        let whose = if mine { "your pull request".to_string() } else if pr.author.is_empty() { "the pull request".to_string() } else { format!("@{}'s pull request", pr.author) };
        match merged.status.code() {
            Some(0) if !kept.is_empty() => {
                let tree = out.lines().next().unwrap_or("").trim().to_string();
                let message = format!(
                    "Merge {base} into {head}\n\nBoth sides added at the same spot in {files}; Cork's merge resolver kept both (cork merge).",
                    base = pr.base,
                    head = pr.head,
                    files = kept.join(", ")
                );
                let commit = git_out(root, &["commit-tree", &tree, "-p", &head_tip, "-p", &base_tip, "-m", &message]);
                if commit.is_empty() {
                    continue;
                }
                let (pushed, _, _) = git(root, &["push", "--quiet", "origin", &format!("{commit}:refs/heads/{}", pr.head)], 120);
                if !pushed {
                    // someone pushed first (the owner's machine, a teammate's): the next run looks again
                    continue;
                }
                catch_up_local(root, &pr.head, &head_tip, &commit);
                let line = format!(
                    "Cork merged {base} into {whose} #{n} ({head}) and pushed it: both sides had added at the same spot in {files}, \
and Cork kept both. It merges cleanly again.{theirs}",
                    base = pr.base,
                    n = pr.number,
                    head = pr.head,
                    files = files(&kept),
                    theirs = if mine { "" } else { " Their next push takes the merge in." }
                );
                add_note(dir, &line);
                said.push(line);
                state["told"][&key] = json!(now());
                crate::audit::record("git", "push", &pr.url, Some(&json!({"merged": pr.base, "into": pr.head, "kept": kept, "commit": commit})), 0);
            }
            Some(1) if mine => {
                // lines both sides changed: the person's, said once
                let conflicted: Vec<String> = out.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                let line = format!(
                    "Your pull request #{n} ({head}) conflicts with {base} in {files}: both sides changed the same lines, so Cork \
left it for you. To settle it, merge origin/{base} into {head}, keep both sides' work, and push. Tell the user before you switch to it.",
                    n = pr.number,
                    head = pr.head,
                    base = pr.base,
                    files = files(&conflicted)
                );
                add_note(dir, &line);
                said.push(line);
                state["told"][&key] = json!(now());
            }
            _ => {}
        }
    }
    state["conflicting"] = Value::Object(seen);
    // what was told about pull requests that changed since is not kept
    if let Some(told) = state.get_mut("told").and_then(Value::as_object_mut) {
        let cutoff = now() - 30.0 * 86_400.0;
        told.retain(|_, at| at.as_f64().unwrap_or(0.0) > cutoff);
    }
    said
}

/// The branch's copy on this machine follows the merge when nothing is in
/// the way: moved when no worktree has it, fast-forwarded where one does
/// with nothing uncommitted; otherwise the agent's next push takes it in.
fn catch_up_local(root: &Path, branch: &str, old: &str, new: &str) {
    let local_ref = format!("refs/heads/{branch}");
    if rev(root, &local_ref) != old {
        return;
    }
    let listed = git_out(root, &["worktree", "list", "--porcelain"]);
    let mut path = String::new();
    let mut checked_out = None;
    for line in listed.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = p.to_string();
        } else if line == format!("branch {local_ref}") {
            checked_out = Some(PathBuf::from(&path));
        }
    }
    match checked_out {
        None => {
            git(root, &["update-ref", &local_ref, new, old], 10);
        }
        Some(tree) => {
            if git_out(&tree, &["status", "--porcelain", "--untracked-files=no"]).is_empty() {
                git(&tree, &["merge", "--ff-only", "--quiet", new], 30);
            }
        }
    }
}

fn add_note(dir: &Path, line: &str) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("notes.jsonl")) {
        use std::io::Write;
        let _ = writeln!(file, "{}", json!({"at": now(), "text": line}));
    }
}

/// What background runs found since the last prompt in this clone, taken
/// once (the next prompt in any of its sessions hears it).
pub fn take_notes(root: &Path, env: &Env) -> String {
    let dir = state_dir(root, env);
    let path = dir.join("notes.jsonl");
    if !path.is_file() {
        return String::new();
    }
    let taking = dir.join(format!("notes.{}.taking", std::process::id()));
    if std::fs::rename(&path, &taking).is_err() {
        return String::new();
    }
    let body = std::fs::read_to_string(&taking).unwrap_or_default();
    let _ = std::fs::remove_file(&taking);
    body.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| format!("Cork pull requests: {}", text(&v, "text")))
        .collect::<Vec<_>>()
        .join("\n")
}

// ------------------------------------------------------------ at a write

/// How a branch is named to the agent: with its pull request and, when it
/// is a teammate's, whose.
fn named(branch: &Value, viewer: &str) -> String {
    let name = text(branch, "name");
    let author = text(branch, "author");
    let whose = if !author.is_empty() && author != viewer { format!("@{author}'s branch") } else { "branch".to_string() };
    match branch.get("pr").and_then(Value::as_u64) {
        Some(n) => format!("{whose} `{name}` (pull request #{n}, not merged)"),
        None => format!("{whose} `{name}` (not merged)"),
    }
}

/// After a write to `rel`: the unmerged branches that changed the same file,
/// merged with the file as it is now. Lines both changed are said once per
/// branch and file in a session; additions at one spot get one line.
pub fn write_note(root: &Path, rel: &str, session: &str, env: &Env) -> String {
    let dir = state_dir(root, env);
    let state = load(&dir, "state.json");
    let Some(branches) = state.get("branches").and_then(Value::as_array) else { return String::new() };
    let current = crate::git::branch(root);
    let touching: Vec<&Value> = branches
        .iter()
        .filter(|b| text(b, "name") != current && b.get("files").and_then(Value::as_array).is_some_and(|f| f.iter().any(|x| x.as_str() == Some(rel))))
        .take(WARN_BRANCHES)
        .collect();
    if touching.is_empty() {
        return String::new();
    }
    let Ok(ours) = std::fs::read_to_string(root.join(rel)) else { return String::new() };
    let viewer = text(&state, "viewer");
    let mut warned = load(&dir, "warned.json");
    let mut said = Vec::new();
    for branch in touching {
        let tip = text(branch, "tip");
        let key = format!("{session}|{}|{rel}|{tip}", text(branch, "name"));
        if warned.get(&key).is_some() {
            continue;
        }
        let base = git_out(root, &["merge-base", "HEAD", &tip]);
        if base.is_empty() {
            continue;
        }
        let show = |rev: &str| {
            let (ok, body, _) = git(root, &["show", &format!("{rev}:{rel}")], 10);
            ok.then_some(body)
        };
        // gone on their side: a deletion, the gate's and git's to say
        let Some(theirs) = show(&tip) else { continue };
        let base_text = show(&base).unwrap_or_default();
        let line = match mergefile::merge(rel, &base_text, &ours, &theirs) {
            Merged::Clean(_) => continue,
            Merged::Kept(_) => format!(
                "Cork: {} also adds to {rel} at the spot you just added to. Both are additions, so Cork's merge keeps both: carry on.",
                named(branch, &viewer)
            ),
            Merged::Conflict(at) => {
                let place = at.map(|(from, to)| {
                    let symbol = cork_core::local::symbols(rel, &ours)
                        .and_then(|p| p.symbols.into_iter().find(|s| (s.span.0 as usize) <= from && from <= s.span.1 as usize))
                        .map(|s| format!("`{}`, ", s.name))
                        .unwrap_or_default();
                    if from == to { format!(" ({symbol}line {from} here)") } else { format!(" ({symbol}lines {from}-{to} here)") }
                });
                format!(
                    "Cork: {who} changes the same lines of {rel} as your edit{place}. When both merge, git stops there. \
Build on it (`git merge {name}`) or keep your change to other lines, and tell the user if one of the two should give way.",
                    who = named(branch, &viewer),
                    place = place.unwrap_or_default(),
                    name = text(branch, "ref").trim_start_matches("refs/heads/").trim_start_matches("refs/remotes/"),
                )
            }
        };
        warned[&key] = json!(now());
        said.push(line);
    }
    if !said.is_empty() {
        if let Some(map) = warned.as_object_mut() {
            if map.len() > WARNED_KEEP {
                let mut by_age: Vec<(String, f64)> = map.iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap_or(0.0))).collect();
                by_age.sort_by(|a, b| a.1.total_cmp(&b.1));
                for (k, _) in by_age.into_iter().take(map.len() - WARNED_KEEP) {
                    map.remove(&k);
                }
            }
        }
        save(&dir, "warned.json", &warned);
    }
    said.join("\n")
}

// ------------------------------------------------------------ cork prs

/// `cork prs`: check now, and say where each open pull request stands.
/// (`cork prs --sync DIR` is the background run.)
pub fn command(args: &[String], env: &Env) -> i32 {
    if args.first().map(String::as_str) == Some("--sync") {
        if let Some(root) = args.get(1) {
            sync(Path::new(root), env);
        }
        return 0;
    }
    let Some(root) = mergefile::repo_here() else {
        eprintln!("cork prs: run it in a repo.");
        return 1;
    };
    let said = sync(&root, env);
    let state = load(&state_dir(&root, env), "state.json");
    for line in &said {
        println!("{line}\n");
    }
    if state.get("gh").and_then(Value::as_bool) != Some(true) {
        println!("Cork reads pull requests with GitHub's `gh`, signed in (`gh auth login`). Without it, branches are still checked as agents write.");
    }
    let branches: Vec<Value> = state.get("branches").and_then(Value::as_array).cloned().unwrap_or_default();
    let viewer = text(&state, "viewer");
    let open: Vec<&Value> = branches.iter().filter(|b| b.get("pr").is_some()).collect();
    if !open.is_empty() {
        println!("Open pull requests:");
        for b in &open {
            let standing = match text(b, "mergeable").as_str() {
                "MERGEABLE" => "merges cleanly",
                "CONFLICTING" => "conflicts with its base",
                _ => "GitHub is still checking",
            };
            let author = text(b, "author");
            let whose = if !author.is_empty() && author != viewer { format!(" (@{author})") } else { String::new() };
            println!("  #{} {} → {}{whose}: {standing}", b["pr"], text(b, "name"), text(b, "base"));
        }
    }
    let others = branches.len() - open.len();
    if others > 0 {
        println!("{others} other branch(es) not merged yet; an agent hears when its edit meets one of them.");
    }
    if open.is_empty() && others == 0 {
        println!("No open pull requests or unmerged branches here.");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let (ok, out, err) = git(dir, args, 60);
        assert!(ok, "git {args:?}: {err}");
        out
    }

    fn unique() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    const LIST: &str = "export const ENTRIES = [\n  {\n    id: \"2026-12-19-rooms\",\n  },\n];\n";

    fn with(id: &str, rest: &str) -> String {
        rest.replacen("export const ENTRIES = [\n", &format!("export const ENTRIES = [\n  {{\n    id: \"{id}\",\n  }},\n"), 1)
    }

    /// A bare origin whose main has a list, and a clone with two branches
    /// that each add an entry at its top: `pq` pushed, `score` checked out.
    fn repo(name: &str) -> (PathBuf, PathBuf, Env) {
        let base = std::env::temp_dir().join(format!("cork-branchwatch-{name}-{}-{}", std::process::id(), unique()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        sh(&base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        sh(&base, &["clone", "-q", "origin.git", "a"]);
        let a = base.join("a");
        for (k, v) in [("user.email", "a@x"), ("user.name", "alice")] {
            sh(&a, &["config", k, v]);
        }
        std::fs::write(a.join("entries.ts"), LIST).unwrap();
        sh(&a, &["add", "."]);
        sh(&a, &["commit", "-qm", "seed"]);
        sh(&a, &["push", "-q", "-u", "origin", "main"]);
        sh(&a, &["remote", "set-head", "origin", "main"]);
        sh(&a, &["checkout", "-q", "-b", "pq"]);
        std::fs::write(a.join("entries.ts"), with("2026-12-20-pq", LIST)).unwrap();
        sh(&a, &["commit", "-qam", "pq"]);
        sh(&a, &["push", "-q", "-u", "origin", "pq"]);
        sh(&a, &["checkout", "-q", "main"]);
        sh(&a, &["checkout", "-q", "-b", "score"]);
        let mut env = Env::new();
        env.insert("HOME".into(), base.join("home").to_string_lossy().to_string());
        env.insert("CORK_GH".into(), base.join("no-gh").to_string_lossy().to_string());
        (base, a, env)
    }

    #[test]
    fn an_edit_that_adds_where_another_branch_added_hears_cork_keeps_both_once() {
        let (_base, a, env) = repo("adds");
        let said = sync(&a, &env);
        assert!(said.is_empty(), "{said:?}");
        std::fs::write(a.join("entries.ts"), with("2026-12-21-score", LIST)).unwrap();
        let note = write_note(&a, "entries.ts", "s1", &env);
        assert!(note.contains("branch `pq` (not merged) also adds to entries.ts at the spot you just added to"), "{note}");
        assert!(write_note(&a, "entries.ts", "s1", &env).is_empty(), "said once");
    }

    #[test]
    fn an_edit_to_the_same_lines_as_another_branch_is_warned_with_where() {
        let (_base, a, env) = repo("same");
        sync(&a, &env);
        // the entry pq kept below its own changes, rewritten here
        std::fs::write(a.join("entries.ts"), LIST.replace("2026-12-19-rooms", "2026-12-19-rooms-and-evals")).unwrap();
        sh(&a, &["commit", "-qam", "rename"]);
        sh(&a, &["checkout", "-q", "pq"]);
        std::fs::write(a.join("entries.ts"), with("2026-12-20-pq", LIST).replace("2026-12-19-rooms", "2026-12-19-rooms-old")).unwrap();
        sh(&a, &["commit", "-qam", "pq rename"]);
        sh(&a, &["push", "-q"]);
        sh(&a, &["checkout", "-q", "score"]);
        sync(&a, &env);
        std::fs::write(a.join("entries.ts"), LIST.replace("2026-12-19-rooms", "2026-12-19-rooms-now")).unwrap();
        let note = write_note(&a, "entries.ts", "s2", &env);
        assert!(note.contains("changes the same lines of entries.ts as your edit"), "{note}");
        assert!(note.contains("line 3 here"), "{note}");
    }

    #[test]
    fn a_file_no_other_branch_changed_says_nothing() {
        let (_base, a, env) = repo("apart");
        sync(&a, &env);
        std::fs::write(a.join("other.ts"), "export const X = 1;\n").unwrap();
        assert!(write_note(&a, "other.ts", "s3", &env).is_empty());
    }

    #[test]
    fn notes_are_taken_once() {
        let (_base, a, env) = repo("notes");
        let dir = state_dir(&a, &env);
        add_note(&dir, "one");
        add_note(&dir, "two");
        assert_eq!(take_notes(&a, &env), "Cork pull requests: one\nCork pull requests: two");
        assert!(take_notes(&a, &env).is_empty());
    }

    #[test]
    fn a_second_run_waits_for_the_first() {
        let (_base, a, env) = repo("lock");
        let dir = state_dir(&a, &env);
        let held = Lock::take(&dir).unwrap();
        assert_eq!(sync(&a, &env), vec!["Another Cork run is checking this repo's branches right now.".to_string()]);
        drop(held);
        assert!(sync(&a, &env).is_empty());
    }
}
