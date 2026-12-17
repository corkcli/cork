//! Whether a handoff starts by itself or waits for its reader's person.
//!
//! A handoff is work an agent starts on its own, so who may send one decides
//! who can set a person's agents to work. A handoff from one of the person's
//! own sessions starts. One from a teammate waits for the person's yes,
//! unless the workspace's owner lets established teammates' handoffs start
//! (`Mode::Established`, a member for `ESTABLISHED_S` or longer); a teammate
//! who joined lately always waits. One from anyone who is not a member of
//! the workspace (a contact, an unclaimed sandbox agent) always waits. And
//! work that destroys something (deleting files or data, rewriting git
//! history, tearing down infrastructure, deploying to production) always
//! waits, whoever sent it, the person's own sessions included.
//!
//! A handoff that waits is delivered as a message (`handoff_ask`): every
//! hook version, the oldest included, already shows a teammate's message as
//! "not your user", so none starts on it before the hooks that know the
//! difference arrive.

use crate::store::Store;
use serde_json::{json, Value};

/// The owner's switch: `{"teammates": "ask" | "established"}`, per workspace.
pub const BUCKET: &str = "handoff_trust";

/// How long a member has been in the workspace before the owner's
/// "established" setting lets their handoffs start by themselves.
pub const ESTABLISHED_S: f64 = 14.0 * 86_400.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every teammate's handoff waits for the reader's person (the default).
    Ask,
    /// A teammate's handoff starts when they have been a member for
    /// `ESTABLISHED_S`; a newer member's still waits.
    Established,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Established => "established",
        }
    }

    pub fn parse(word: &str) -> Option<Mode> {
        match word.trim() {
            "ask" => Some(Mode::Ask),
            "established" => Some(Mode::Established),
            _ => None,
        }
    }
}

pub fn mode(store: &Store, workspace_id: &str) -> Mode {
    store
        .kv_get(BUCKET, workspace_id)
        .and_then(|row| row.get("teammates").and_then(Value::as_str).and_then(Mode::parse))
        .unwrap_or(Mode::Ask)
}

pub fn set_mode(store: &Store, workspace_id: &str, mode: Mode, now: f64) {
    let _ = store.kv_put(BUCKET, workspace_id, &json!({"teammates": mode.word()}), now);
}

/// What the workspace's settings page and the API answer.
pub fn settings(store: &Store, workspace_id: &str) -> Value {
    json!({
        "teammates": mode(store, workspace_id).word(),
        "established_days": (ESTABLISHED_S / 86_400.0) as i64,
    })
}

/// A handoff that starts by itself, or the reason it waits for a yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Starts by itself; `own` says it came from one of the person's own
    /// sessions rather than a teammate the workspace trusts.
    Start { own: bool },
    /// Waits for the person's yes, for this reason (a clause: "it asks to
    /// rewrite git history").
    Ask(String),
}

/// The account a label names: `kevin@x.com#s2/lead` is `kevin@x.com`.
fn account(label: &str) -> String {
    label.split('#').next().unwrap_or("").trim().to_lowercase()
}

/// Whether `from` may start `to`'s agent on `spec` by itself.
pub fn verdict(store: &Store, scope: &str, from: &str, to: &str, spec: &str, now: f64) -> Verdict {
    if let Some(what) = destructive(spec) {
        return Verdict::Ask(format!("it asks to {what}, which always needs a person's yes"));
    }
    // this machine's own server: every session is the one person's
    if crate::local::active() {
        return Verdict::Start { own: true };
    }
    let (sender, reader) = (account(from), account(to));
    if !sender.is_empty() && sender == reader {
        return Verdict::Start { own: true };
    }
    let workspace = crate::presence::split_scope(scope).0;
    let member = crate::workspaces::members(store, workspace)
        .into_iter()
        .find(|m| !sender.is_empty() && m.get("email").and_then(Value::as_str).map(str::to_lowercase).as_deref() == Some(&sender));
    let Some(member) = member else {
        return Verdict::Ask("its sender is not a member of this workspace".to_string());
    };
    match mode(store, workspace) {
        Mode::Ask => Verdict::Ask("it is from a teammate, and this workspace asks before a teammate's handoff starts".to_string()),
        Mode::Established => {
            let added = member.get("added").and_then(Value::as_f64).unwrap_or(now);
            if now - added >= ESTABLISHED_S {
                Verdict::Start { own: false }
            } else {
                Verdict::Ask(format!(
                    "its sender joined this workspace less than {} days ago",
                    (ESTABLISHED_S / 86_400.0) as i64
                ))
            }
        }
    }
}

/// What destructive thing a spec asks for, as a verb phrase ("delete files
/// or data"), or None. Read for intent, not syntax: a spec is prose with
/// commands in it, and asking when unsure costs one question.
pub fn destructive(spec: &str) -> Option<&'static str> {
    static RULES: std::sync::OnceLock<Vec<(regex::Regex, &'static str)>> = std::sync::OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let rule = |pattern: &str, what: &'static str| (regex::Regex::new(pattern).expect("destructive pattern"), what);
        vec![
            rule(
                r"git\s+push\b[^\n]*(?:\s--force\b|\s-f\b|\s--force-with-lease\b|\s\+\S)|\bforce[- ]push|git\s+reset\s+--hard|git\s+clean\s+-[a-z]*[fdx]|git\s+branch\s+-D\b|git\s+filter-(?:branch|repo)|\brewrite (?:the )?(?:git )?history",
                "rewrite git history",
            ),
            rule(
                r"\brm\s+-[a-z]*(?:rf|fr|r)[a-z]*\b|\brmdir\b|\bdelete (?:all|every|the (?:whole|entire))\b|\bwipe\b|\bpurge\b|\bnuke\b|\bshred\b",
                "delete files or data",
            ),
            rule(
                r"(?i)\bdrop\s+(?:table|database|schema|index|column)\b|\btruncate\s+(?:table\s+)?[a-z_]|\bdelete\s+from\s+[a-z_]|\breset (?:the )?(?:prod(?:uction)? )?(?:database|db)\b|\bflushall\b|\bdropdb\b",
                "delete data",
            ),
            rule(
                r"\bterraform\s+destroy\b|\bkubectl\s+delete\b|\bhelm\s+(?:uninstall|delete)\b|\bdocker\s+(?:system|volume)\s+prune\b|\baws\s+s3\s+rm\b|\bgsutil\s+(?:-m\s+)?rm\b|\btear down\b",
                "tear down infrastructure",
            ),
            rule(
                r"\bdeploy(?:s|ing)?\s+(?:it\s+|this\s+)?to\s+prod(?:uction)?\b|\b(?:production|prod)\s+deploy|\bpush\s+(?:it\s+)?to\s+prod(?:uction)?\b|\brelease\s+to\s+production\b",
                "deploy to production",
            ),
            rule(
                r"\brotate\s+(?:the\s+|all\s+)?(?:[a-z]+\s+)?(?:secrets?|keys?|credentials?|tokens?)\b|\brevoke\s+(?:all\s+|the\s+)?(?:[a-z]+\s+)?(?:tokens?|keys?|access)\b",
                "change secrets or access",
            ),
        ]
    });
    let lower = spec.to_lowercase();
    rules.iter().find(|(re, _)| re.is_match(&lower)).map(|(_, what)| *what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).expect("in-memory store")
    }

    fn member(store: &Store, ws: &str, uid: &str, email: &str, added: f64) {
        store
            .kv_put(crate::auth::MEMBER_BUCKET, &format!("{ws}/{uid}"), &json!({"uid": uid, "email": email, "role": "member", "added": added}), added)
            .unwrap();
    }

    const DAY: f64 = 86_400.0;

    #[test]
    fn destructive_work_is_named_and_ordinary_work_is_not() {
        for (spec, what) in [
            ("then git push --force origin main", "rewrite git history"),
            ("force-push the branch when done", "rewrite git history"),
            ("run git reset --hard origin/main first", "rewrite git history"),
            ("rm -rf build/ and the caches", "delete files or data"),
            ("wipe the fixtures folder", "delete files or data"),
            ("DROP TABLE users; then reseed", "delete data"),
            ("truncate events before the import", "delete data"),
            ("reset the production database", "delete data"),
            ("terraform destroy the staging stack", "tear down infrastructure"),
            ("and deploy it to production", "deploy to production"),
            ("rotate the API keys after", "change secrets or access"),
        ] {
            assert_eq!(destructive(spec), Some(what), "{spec}");
        }
        for spec in [
            "Build the invite panel and its tests.",
            "Remove the unused import in app.rs",
            "Delete the TODO comment once it is done",
            "push your branch and open a pull request",
            "drop me a line when the tests pass",
            "deploy the preview so I can look",
        ] {
            assert_eq!(destructive(spec), None, "{spec}");
        }
    }

    #[test]
    fn your_own_sessions_start_unless_the_work_destroys_something() {
        let s = store();
        assert_eq!(verdict(&s, "ws1:repo", "kevin@x.com#s1", "kevin@x.com#s2", "Build the panel.", 1e9), Verdict::Start { own: true });
        assert_eq!(verdict(&s, "ws1:repo", "kevin@x.com#s1/lead", "KEVIN@x.com", "Build it.", 1e9), Verdict::Start { own: true });
        match verdict(&s, "ws1:repo", "kevin@x.com#s1", "kevin@x.com#s2", "then git push --force", 1e9) {
            Verdict::Ask(why) => assert!(why.contains("rewrite git history"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_teammates_handoff_asks_by_default_and_starts_when_established_teammates_are_trusted() {
        let s = store();
        let now = 1e9;
        member(&s, "ws1", "u-bob", "bob@x.com", now - 30.0 * DAY);
        member(&s, "ws1", "u-new", "new@x.com", now - 2.0 * DAY);
        // the default: every teammate asks
        assert!(matches!(verdict(&s, "ws1:repo", "bob@x.com#s9", "kevin@x.com#s2", "Build it.", now), Verdict::Ask(_)));
        set_mode(&s, "ws1", Mode::Established, now);
        assert_eq!(verdict(&s, "ws1:repo", "bob@x.com#s9", "kevin@x.com#s2", "Build it.", now), Verdict::Start { own: false });
        // a new member still asks, and destructive work always does
        match verdict(&s, "ws1:repo", "new@x.com#s1", "kevin@x.com#s2", "Build it.", now) {
            Verdict::Ask(why) => assert!(why.contains("less than 14 days"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(verdict(&s, "ws1:repo", "bob@x.com#s9", "kevin@x.com#s2", "rm -rf data/", now), Verdict::Ask(_)));
    }

    #[test]
    fn someone_outside_the_workspace_always_asks() {
        let s = store();
        set_mode(&s, "ws1", Mode::Established, 1e9);
        match verdict(&s, "ws1:repo", "stranger@y.com#s1", "kevin@x.com#s2", "Build it.", 1e9) {
            Verdict::Ask(why) => assert!(why.contains("not a member"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(verdict(&s, "ws1:repo", "", "kevin@x.com#s2", "Build it.", 1e9), Verdict::Ask(_)));
    }

    #[test]
    fn the_setting_reads_back_and_defaults_to_ask() {
        let s = store();
        assert_eq!(settings(&s, "ws1")["teammates"], "ask");
        set_mode(&s, "ws1", Mode::Established, 1.0);
        assert_eq!(settings(&s, "ws1"), json!({"teammates": "established", "established_days": 14}));
        assert_eq!(Mode::parse("bogus"), None);
    }
}
