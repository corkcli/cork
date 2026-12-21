//! Cork's merge resolver and pull request keeper, end to end: the real
//! program registered in a real clone, git's own `merge`, `merge-tree` and
//! `rebase` running it, and a stand-in `gh` for GitHub's side.
//!
//! The case from corkcli/cork-cloud #163 and #164 (2026-12-21): two pull
//! requests each added a changelog entry at the top of one list; the first
//! merged, and the second conflicted on GitHub until someone kept both by
//! hand.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

const LIST: &str = "export const ENTRIES = [\n  {\n    id: \"2026-12-19-rooms\",\n  },\n];\n";

fn with(ids: &[&str]) -> String {
    let added: String = ids.iter().map(|id| format!("  {{\n    id: \"{id}\",\n  }},\n")).collect();
    LIST.replacen("export const ENTRIES = [\n", &format!("export const ENTRIES = [\n{added}"), 1)
}

fn unique() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct World {
    base: PathBuf,
    clone: PathBuf,
}

impl World {
    /// A bare origin with the list on main, and a clone of it.
    fn new(name: &str) -> World {
        let base = std::env::temp_dir().join(format!("cork-merge-e2e-{name}-{}-{}", std::process::id(), unique()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("home")).unwrap();
        let world = World { clone: base.join("a"), base };
        world.git(&world.base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        world.git(&world.base, &["clone", "-q", "origin.git", "a"]);
        for (k, v) in [("user.email", "kevin@x"), ("user.name", "kevin")] {
            world.git(&world.clone, &["config", k, v]);
        }
        std::fs::write(world.clone.join("entries.ts"), LIST).unwrap();
        world.git(&world.clone, &["add", "."]);
        world.git(&world.clone, &["commit", "-qm", "seed"]);
        world.git(&world.clone, &["push", "-q", "-u", "origin", "main"]);
        world.git(&world.clone, &["remote", "set-head", "origin", "main"]);
        world
    }

    fn env(&self, command: &mut Command) {
        command
            .env("HOME", self.base.join("home"))
            .env("XDG_CONFIG_HOME", self.base.join("home").join(".config"))
            .env("CORK_HOME", self.base.join("home"))
            .env("CORK_GH", self.base.join("bin").join("gh"))
            .env("GIT_CONFIG_NOSYSTEM", "1");
    }

    fn run_git(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        let mut command = Command::new("git");
        command.args(args).current_dir(dir);
        self.env(&mut command);
        let out = command.output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let (ok, out) = self.run_git(dir, args);
        assert!(ok, "git {args:?}: {out}");
        out
    }

    fn cork(&self, args: &[&str]) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cork-hook"));
        command.args(args).current_dir(&self.clone);
        self.env(&mut command);
        let out = command.output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    /// Commit `body` as entries.ts on a new branch from main.
    fn branch(&self, name: &str, body: &str) {
        self.git(&self.clone, &["checkout", "-q", "main"]);
        self.git(&self.clone, &["checkout", "-q", "-b", name]);
        std::fs::write(self.clone.join("entries.ts"), body).unwrap();
        self.git(&self.clone, &["commit", "-qam", name]);
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.clone.join("entries.ts")).unwrap()
    }

    /// A `gh` that lists `prs` (JSON) and is signed in as `login`.
    fn gh(&self, prs: &str, login: &str) {
        let bin = self.base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("prs.json"), prs).unwrap();
        let script = format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  \"pr list\") cat '{}' ;;\n  \"api user\") echo '{login}' ;;\nesac\nexit 0\n",
            bin.join("prs.json").display()
        );
        let gh = bin.join("gh");
        std::fs::write(&gh, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn pr(number: u64, head: &str, author: &str, mergeable: &str) -> String {
    format!(
        r#"{{"number":{number},"url":"https://github.com/acme/app/pull/{number}","headRefName":"{head}","baseRefName":"main","mergeable":"{mergeable}","isCrossRepository":false,"author":{{"login":"{author}"}}}}"#
    )
}

#[test]
fn two_entries_added_at_the_top_merge_with_both_kept_in_every_kind_of_merge() {
    let w = World::new("kinds");
    let said = w.cork(&["merge", "on"]);
    assert!(said.contains("Cork's merge resolver: on in this repo"), "{said}");
    let driver = w.git(&w.clone, &["config", "--get", "merge.cork.driver"]);
    assert!(driver.contains("cork-hook' merge-file %O %A %B %L %P %S %X %Y"), "{driver}");
    w.branch("pq", &with(&["2026-12-20-pq"]));
    w.branch("score", &with(&["2026-12-21-score"]));
    let both = with(&["2026-12-21-score", "2026-12-20-pq"]);

    // merge-tree, what GitHub-side tools and Cork's own runs use
    let (ok, out) = w.run_git(&w.clone, &["merge-tree", "--write-tree", "score", "pq"]);
    assert!(ok, "{out}");
    let tree = out.lines().next().unwrap().to_string();
    assert_eq!(w.git(&w.clone, &["show", &format!("{tree}:entries.ts")]), both);

    // a plain merge
    let (ok, out) = w.run_git(&w.clone, &["merge", "--no-edit", "pq"]);
    assert!(ok, "{out}");
    assert_eq!(w.file(), both);

    // a rebase of one onto the other
    w.git(&w.clone, &["checkout", "-q", "-b", "score2", "main"]);
    std::fs::write(w.clone.join("entries.ts"), with(&["2026-12-21-score"])).unwrap();
    w.git(&w.clone, &["commit", "-qam", "score again"]);
    let (ok, out) = w.run_git(&w.clone, &["rebase", "pq"]);
    assert!(ok, "{out}");
    assert_eq!(w.file(), both);

    let said = w.cork(&["merge"]);
    assert!(said.contains("Settled lately:") && said.contains("entries.ts (score with pq)"), "{said}");
}

#[test]
fn lines_both_sides_changed_stay_a_conflict_with_the_branch_names() {
    let w = World::new("conflict");
    w.cork(&["merge", "on"]);
    w.branch("left", &LIST.replace("2026-12-19-rooms", "2026-12-19-left"));
    w.branch("right", &LIST.replace("2026-12-19-rooms", "2026-12-19-right"));
    let (ok, _) = w.run_git(&w.clone, &["merge", "--no-edit", "left"]);
    assert!(!ok);
    let body = w.file();
    assert!(body.contains("<<<<<<< ") && body.contains("=======\n") && body.contains(">>>>>>> left"), "{body}");
}

#[test]
fn the_repos_own_merge_setting_wins_and_cork_merge_off_takes_it_out() {
    let w = World::new("off");
    w.cork(&["merge", "on"]);
    w.branch("pq", &with(&["2026-12-20-pq"]));
    w.branch("score", &with(&["2026-12-21-score"]));
    // a repo that says how entries.ts merges: its word, not Cork's
    std::fs::write(w.clone.join(".git").join("info").join("attributes"), "entries.ts merge=text\n").unwrap();
    let (ok, _) = w.run_git(&w.clone, &["merge-tree", "--write-tree", "score", "pq"]);
    assert!(!ok, "the repo's own setting stops the merge");
    std::fs::remove_file(w.clone.join(".git").join("info").join("attributes")).unwrap();

    let said = w.cork(&["merge", "off"]);
    assert!(said.contains("off on this machine"), "{said}");
    assert!(w.run_git(&w.clone, &["config", "--get", "merge.cork.driver"]).1.trim().is_empty());
    assert!(w.run_git(&w.clone, &["config", "--get", "core.attributesFile"]).1.trim().is_empty());
    let (ok, _) = w.run_git(&w.clone, &["merge-tree", "--write-tree", "score", "pq"]);
    assert!(!ok, "off: git's own merge stops again");
}

#[test]
fn a_pull_request_that_conflicts_only_because_both_added_is_merged_and_pushed() {
    let w = World::new("keeper");
    // #163 merged: main has pq's entry
    w.branch("pq", &with(&["2026-12-20-pq"]));
    w.git(&w.clone, &["checkout", "-q", "main"]);
    w.git(&w.clone, &["merge", "-q", "--ff-only", "pq"]);
    w.git(&w.clone, &["push", "-q", "origin", "main"]);
    // #164, branched before it, adds its own entry at the same spot
    w.git(&w.clone, &["checkout", "-q", "-b", "score", "main~1"]);
    std::fs::write(w.clone.join("entries.ts"), with(&["2026-12-21-score"])).unwrap();
    w.git(&w.clone, &["commit", "-qam", "score"]);
    w.git(&w.clone, &["push", "-q", "-u", "origin", "score"]);
    let before = w.git(&w.clone, &["rev-parse", "origin/score"]);
    w.gh(&format!("[{}]", pr(164, "score", "kevin", "CONFLICTING")), "kevin");

    let said = w.cork(&["prs"]);
    assert!(said.contains("Cork merged main into your pull request #164 (score) and pushed it"), "{said}");
    assert!(said.contains("in entries.ts, and Cork kept both"), "{said}");
    // origin's branch: a merge of main into it, with both entries
    w.git(&w.clone, &["fetch", "-q", "origin"]);
    let after = w.git(&w.clone, &["rev-parse", "origin/score"]);
    assert_ne!(before, after);
    let parents = w.git(&w.clone, &["log", "-1", "--format=%P", "origin/score"]);
    assert_eq!(parents.split_whitespace().count(), 2, "a merge commit: {parents}");
    assert_eq!(w.git(&w.clone, &["show", "origin/score:entries.ts"]), with(&["2026-12-21-score", "2026-12-20-pq"]));
    // a plain push: the old tip is in the new one's history
    assert!(w.run_git(&w.clone, &["merge-base", "--is-ancestor", before.trim(), after.trim()]).0);
    // the checkout on that branch, clean, followed it
    assert_eq!(w.git(&w.clone, &["rev-parse", "HEAD"]), after);
}

#[test]
fn a_teammates_pull_request_waits_for_their_machine_and_a_real_conflict_is_said_to_its_owner() {
    let w = World::new("owners");
    w.branch("theirs", &with(&["2026-12-21-theirs"]));
    w.git(&w.clone, &["push", "-q", "-u", "origin", "theirs"]);
    w.branch("mine", &LIST.replace("2026-12-19-rooms", "2026-12-19-mine"));
    w.git(&w.clone, &["push", "-q", "-u", "origin", "mine"]);
    // main moves under both
    w.git(&w.clone, &["checkout", "-q", "main"]);
    std::fs::write(w.clone.join("entries.ts"), with(&["2026-12-20-main"]).replace("2026-12-19-rooms", "2026-12-19-main")).unwrap();
    w.git(&w.clone, &["commit", "-qam", "main"]);
    w.git(&w.clone, &["push", "-q", "origin", "main"]);
    let theirs_before = w.git(&w.clone, &["rev-parse", "origin/theirs"]);
    w.gh(&format!("[{},{}]", pr(170, "theirs", "alice", "CONFLICTING"), pr(171, "mine", "kevin", "CONFLICTING")), "kevin");

    let said = w.cork(&["prs"]);
    // alice's machine goes first
    assert!(!said.contains("into @alice's pull request #170"), "{said}");
    w.git(&w.clone, &["fetch", "-q", "origin"]);
    assert_eq!(w.git(&w.clone, &["rev-parse", "origin/theirs"]), theirs_before);
    // mine changed the line main changed: mine to settle, said once
    assert!(said.contains("Your pull request #171 (mine) conflicts with main in entries.ts"), "{said}");
    let again = w.cork(&["prs"]);
    assert!(!again.contains("#171 (mine) conflicts"), "said once: {again}");
    assert!(again.contains("#171 mine → main: conflicts with its base"), "{again}");
}

impl World {
    /// One hook event, the way Claude Code runs the hook (a server that is
    /// not there: the hook fails open and still speaks).
    fn hook(&self, input: serde_json::Value) -> String {
        use std::io::Write;
        let mut command = Command::new(env!("CARGO_BIN_EXE_cork-hook"));
        command.arg("report").current_dir(&self.clone);
        self.env(&mut command);
        let mut child = command
            .env("CORK_SERVER_URL", "http://127.0.0.1:9")
            .env("CORK_TOKEN", "cat_test_token_0123456789abcdef")
            .env("CORK_REPO_ID", "github.com/acme/app")
            .env("CORK_PROTOCOL", "0")
            .env("CORK_LISTEN", "0")
            .env("CORK_NATIVE_INSTALL", "0")
            .env("CORK_AUTO_PULL", "0")
            .env("CORK_BRANCHWATCH", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }
}

#[test]
fn the_agent_hears_in_its_tool_result_and_at_its_next_prompt() {
    let w = World::new("hooks");
    w.branch("pq", &with(&["2026-12-20-pq"]));
    w.git(&w.clone, &["push", "-q", "-u", "origin", "pq"]);
    w.git(&w.clone, &["checkout", "-q", "main"]);
    w.git(&w.clone, &["checkout", "-q", "-b", "score"]);
    w.gh(&format!("[{}]", pr(163, "pq", "kevin", "MERGEABLE")), "kevin");
    w.cork(&["prs"]);
    let file = w.clone.join("entries.ts");
    std::fs::write(&file, with(&["2026-12-21-score"])).unwrap();
    let edit = serde_json::json!({
        "hook_event_name": "PostToolUse", "session_id": "s-hooks", "tool_use_id": "toolu_1", "tool_name": "Edit",
        "tool_input": {"file_path": file, "old_string": "[\n", "new_string": "[\n  {\n"},
        "tool_response": {"filePath": file, "originalFile": LIST}, "cwd": w.clone, "transcript_path": "",
    });
    let said = w.hook(edit.clone());
    assert!(said.contains("branch `pq` (pull request #163, not merged) also adds to entries.ts at the spot you just added to"), "{said}");
    assert!(!w.hook(edit).contains("also adds to entries.ts"), "once a session");

    // what a background run found reaches the next prompt
    let mut notes = std::fs::read_dir(w.base.join("home").join(".cork").join("branches")).unwrap();
    let dir = notes.next().unwrap().unwrap().path();
    std::fs::write(dir.join("notes.jsonl"), "{\"text\": \"Cork merged main into your pull request #164 (score) and pushed it.\"}\n").unwrap();
    let prompt = serde_json::json!({"hook_event_name": "UserPromptSubmit", "session_id": "s-hooks", "prompt": "go on", "cwd": w.clone, "transcript_path": ""});
    let said = w.hook(prompt);
    assert!(said.contains("Cork pull requests: Cork merged main into your pull request #164 (score)"), "{said}");
}
