//! Pushes to a workspace's repos, as Cork's GitHub App hears them, for the
//! push summary (notify.rs `Trigger::Pushes`): GitHub stopped emailing
//! pushes, so Cork tells the team, at most once a day.
//!
//! Off until the workspace's owner picks daily or weekly, and only on a
//! paid plan (a comp counts). A push is kept only for a workspace that
//! wants the summary, so every other workspace costs nothing: no row, no
//! sweep work. Each push keeps what the email says and no more: the repo,
//! the branch, who pushed, how many commits, the first line of the newest
//! three, GitHub's compare link, and whether it was forced or made the
//! branch. Never a diff, a file or a commit's body. Kept eight days: a
//! weekly summary's week and a day.
//!
//!   gh_pushes  `<workspace>|<ts>|<sha>` -> {repo, branch, by, by_id, by_email, commits, heads,
//!                                          compare, forced, created, ts}
//!   email_ws   `<workspace>`             -> {pushes: "daily" | "weekly", ...} (the owner's choice)

use serde_json::{json, Value};

use crate::store::Store;

pub const BUCKET: &str = "gh_pushes";
/// How long a push is kept.
pub const KEEP_S: f64 = 8.0 * 86_400.0;
/// Commit headlines kept per push, newest first, and how long each may run.
const HEADS: usize = 3;
const HEAD_CHARS: usize = 90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cadence {
    Off,
    /// yesterday's pushes, each day
    Daily,
    /// the week's pushes, on Mondays
    Weekly,
}

impl Cadence {
    pub fn key(self) -> &'static str {
        match self {
            Cadence::Off => "off",
            Cadence::Daily => "daily",
            Cadence::Weekly => "weekly",
        }
    }

    pub fn from_key(key: &str) -> Option<Cadence> {
        [Cadence::Off, Cadence::Daily, Cadence::Weekly].into_iter().find(|c| c.key() == key.trim())
    }
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn text_at(value: &Value, pointer: &str) -> String {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or("").to_string()
}

/// What the owner chose, as stored: a free workspace may still have a
/// choice from a lapsed plan, which `cadence` ignores.
pub fn chosen(store: &Store, workspace: &str) -> Cadence {
    Cadence::from_key(&text(&crate::notify::ws_settings(store, workspace), "pushes")).unwrap_or(Cadence::Off)
}

/// The summary this workspace gets: the owner's choice, off on Free.
pub fn cadence(store: &Store, workspace: &str) -> Cadence {
    match chosen(store, workspace) {
        Cadence::Off => Cadence::Off,
        _ if !crate::billing::is_paid(store, workspace) => Cadence::Off,
        chosen => chosen,
    }
}

/// The owner's switch. Turning it on needs a paid plan; off always works.
pub fn set_cadence(store: &Store, workspace: &str, cadence: Cadence) -> Result<(), &'static str> {
    if cadence != Cadence::Off && !crate::billing::is_paid(store, workspace) {
        return Err("The push summary comes with a paid plan.");
    }
    crate::notify::set_ws_setting(store, workspace, "pushes", json!(cadence.key()));
    Ok(())
}

/// A commit message's first line, cut to fit a line of the email.
fn headline(message: &str) -> String {
    let line = message.lines().next().unwrap_or("").trim();
    if line.chars().count() <= HEAD_CHARS {
        return line.to_string();
    }
    let cut: String = line.chars().take(HEAD_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Keep one `push` delivery, when its repo's workspace wants the summary.
/// A tag, a deleted branch, a repo the App did not put in a workspace, or
/// a workspace without the summary keeps nothing. True when kept.
pub fn record(store: &Store, body: &Value, at: f64) -> bool {
    let Some(branch) = text(body, "ref").strip_prefix("refs/heads/").map(str::to_string) else { return false };
    if body.get("deleted").and_then(Value::as_bool).unwrap_or(false) {
        return false;
    }
    let full = text_at(body, "/repository/full_name").to_lowercase();
    if full.is_empty() {
        return false;
    }
    let Some(workspace) = crate::github_app::workspace_for_repo(store, &format!("github.com/{full}")) else { return false };
    if cadence(store, &workspace) == Cadence::Off {
        return false;
    }
    let commits = body.get("commits").and_then(Value::as_array).cloned().unwrap_or_default();
    // a commit already on another branch (merged in, fast-forwarded) is not
    // news of this push
    let fresh: Vec<&Value> = commits.iter().filter(|c| c.get("distinct").and_then(Value::as_bool).unwrap_or(true)).collect();
    let heads: Vec<String> = fresh.iter().rev().map(|c| headline(&text(c, "message"))).filter(|h| !h.is_empty()).take(HEADS).collect();
    let after = text(body, "after");
    let sha: String = after.chars().take(12).collect();
    let row = json!({
        "repo": full,
        "branch": branch,
        "by": text_at(body, "/sender/login"),
        "by_id": body.pointer("/sender/id").map(|v| v.to_string().trim_matches('"').to_string()).unwrap_or_default(),
        "by_email": text_at(body, "/pusher/email").to_lowercase(),
        "commits": fresh.len(),
        "heads": heads,
        "compare": text(body, "compare"),
        "forced": body.get("forced").and_then(Value::as_bool).unwrap_or(false),
        "created": body.get("created").and_then(Value::as_bool).unwrap_or(false),
        "ts": at,
    });
    store.kv_put(BUCKET, &format!("{workspace}|{at:017.3}|{sha}"), &row, at).is_ok()
}

/// The workspace's pushes in `[from, to)`, oldest first.
pub fn between(store: &Store, workspace: &str, from: f64, to: f64) -> Vec<Value> {
    let mut rows: Vec<(String, Value)> = store
        .kv_list(BUCKET, &format!("{workspace}|"))
        .into_iter()
        .filter(|(_, row)| {
            let ts = row.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
            ts >= from && ts < to
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Drop pushes past their eight days.
pub fn prune(store: &Store, at: f64) {
    for (key, row) in store.kv_list(BUCKET, "") {
        if at - row.get("ts").and_then(Value::as_f64).unwrap_or(0.0) > KEEP_S {
            let _ = store.kv_delete(BUCKET, &key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "w1";

    fn store(paid: bool) -> Store {
        let s = Store::open(std::path::Path::new(":memory:")).unwrap();
        s.kv_put("ws", WS, &json!({"id": WS, "name": "acme", "owner": "alice"}), 0.0).unwrap();
        if paid {
            s.kv_put(crate::billing::BILLING_BUCKET, WS, &json!({"plan": "team", "status": "active"}), 0.0).unwrap();
        }
        // the App, installed on acme and linked to w1
        s.kv_put(crate::github_app::BUCKET, "77", &json!({"installation_id": "77", "account": "acme", "workspace_id": WS}), 0.0).unwrap();
        s.kv_put(crate::github_app::ACCOUNT_INDEX, "acme", &json!({"installation_id": "77"}), 0.0).unwrap();
        s
    }

    fn push(branch: &str, by: &str, messages: &[&str]) -> Value {
        json!({
            "ref": format!("refs/heads/{branch}"), "after": "0123456789abcdef", "deleted": false, "forced": false, "created": false,
            "repository": {"full_name": "Acme/API"},
            "sender": {"login": by, "id": 42}, "pusher": {"name": by, "email": format!("{by}@x.dev")},
            "compare": "https://github.com/acme/api/compare/a...b",
            "commits": messages.iter().map(|m| json!({"message": m, "distinct": true})).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn nothing_is_kept_until_the_owner_turns_it_on_and_never_on_free() {
        let s = store(true);
        assert!(!record(&s, &push("main", "bob", &["Fix"]), 10.0), "off by default");
        set_cadence(&s, WS, Cadence::Daily).unwrap();
        assert!(record(&s, &push("main", "bob", &["Fix"]), 10.0));
        let free = store(false);
        assert_eq!(set_cadence(&free, WS, Cadence::Daily), Err("The push summary comes with a paid plan."));
        assert!(set_cadence(&free, WS, Cadence::Off).is_ok(), "off always works");
        // a choice left from a lapsed plan reads as off
        crate::notify::set_ws_setting(&free, WS, "pushes", json!("daily"));
        assert_eq!((chosen(&free, WS), cadence(&free, WS)), (Cadence::Daily, Cadence::Off));
        assert!(!record(&free, &push("main", "bob", &["Fix"]), 10.0));
    }

    #[test]
    fn a_push_keeps_the_newest_headlines_and_no_more() {
        let s = store(true);
        set_cadence(&s, WS, Cadence::Weekly).unwrap();
        let long = "x".repeat(200);
        let mut body = push("feature/cart", "bob", &["one\n\nthe body stays out", "two", "three", &long]);
        body["commits"].as_array_mut().unwrap().push(json!({"message": "merged from main", "distinct": false}));
        assert!(record(&s, &body, 10.0));
        let row = &between(&s, WS, 0.0, 20.0)[0];
        assert_eq!(row["repo"], json!("acme/api"));
        assert_eq!(row["branch"], json!("feature/cart"));
        assert_eq!(row["commits"], json!(4), "a commit already on another branch is not counted");
        let heads: Vec<String> = row["heads"].as_array().unwrap().iter().map(|h| h.as_str().unwrap().to_string()).collect();
        assert_eq!(heads.len(), 3);
        assert!(heads[0].ends_with('…') && heads[0].chars().count() == 90 && heads[1] == "three" && heads[2] == "two", "{heads:?}");
        assert!(!row.to_string().contains("the body stays out"));
    }

    #[test]
    fn tags_deleted_branches_and_strangers_repos_are_not_pushes() {
        let s = store(true);
        set_cadence(&s, WS, Cadence::Daily).unwrap();
        let mut tag = push("main", "bob", &["v1"]);
        tag["ref"] = json!("refs/tags/v1");
        let mut gone = push("old", "bob", &[]);
        gone["deleted"] = json!(true);
        let mut elsewhere = push("main", "bob", &["Fix"]);
        elsewhere["repository"]["full_name"] = json!("someone/else");
        assert!(!record(&s, &tag, 10.0) && !record(&s, &gone, 10.0) && !record(&s, &elsewhere, 10.0));
        assert!(between(&s, WS, 0.0, 20.0).is_empty());
    }

    #[test]
    fn pushes_go_after_eight_days() {
        let s = store(true);
        set_cadence(&s, WS, Cadence::Daily).unwrap();
        record(&s, &push("main", "bob", &["Fix"]), 10.0);
        prune(&s, 10.0 + KEEP_S - 1.0);
        assert_eq!(between(&s, WS, 0.0, 20.0).len(), 1);
        prune(&s, 10.0 + KEEP_S + 1.0);
        assert!(between(&s, WS, 0.0, 20.0).is_empty());
    }
}
