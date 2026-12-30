//! The Board, as agents read it: `recall` with source="board", and a
//! session's briefing.
//!
//! The Board is the workspace's, put together on the dashboard (or on
//! Corkboard, the app) and kept by the dashboard's routes in the kv bucket
//! `board`, one item a key, `{workspace}/{id}`: the cloud's
//! (cork-cloud `routes_workspaces.rs`), and on one machine's own server the
//! free version's (`free/routes_workspaces.rs`). What an item is:
//!
//! - a **note**, a **handoff**, a **shape** (words in an outline), a
//!   **chart** or the **messages** box: it belongs to a repo, every branch
//!   of it (`origin.repo`), and shows on every other repo it was shown on
//!   (`shown`);
//! - a **feed**: where an agent's feed sits (`repo`, and `session`, its
//!   `user#session`); an agent's code feed keeps to its branch on the
//!   dashboard, and is the agent here;
//! - a **link**: a line joining two items by id (`from`, `to`). A note, a
//!   handoff or a shape linked to an agent's own feed is a standing
//!   instruction to that agent, which its briefing carries at the start of
//!   each session (the dashboard sends it as a message the moment the line
//!   is drawn, and again when its words change); a feed linked to a chart
//!   is what the chart measures.
//!
//! Read only: the routes write.

use serde_json::{json, Value};

use crate::store::Store;

/// The routes' bucket (`routes_workspaces.rs` `BOARD_BUCKET`, the cloud's
/// and the free version's).
pub const BUCKET: &str = "board";

/// How much of one instruction a briefing carries, and of all of them.
const INSTRUCTION_MAX: usize = 1200;
const INSTRUCTIONS_MAX: usize = 3000;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// A repo id without a branch suffix (`github.com/a/b#main`).
fn bare(id: &str) -> &str {
    id.split('#').next().unwrap_or(id)
}

/// Every id a repo answers to, as the dashboard may have put it on an item:
/// the one asked for, the one its data is kept under (the scope's), and its
/// display name after a rename.
pub fn repo_ids(store: &Store, aliases: &crate::repo::Aliases, workspace: &str, scope: &str, repo_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in [
        repo_id.to_string(),
        crate::presence::split_scope(scope).1.to_string(),
        aliases.resolve(workspace, repo_id),
        crate::envelope::preferred_repo_id(store, aliases, workspace, repo_id),
    ] {
        let id = bare(&id).to_string();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Every item on a workspace's board, but those taken off it.
pub fn items(store: &Store, workspace: &str) -> Vec<Value> {
    if workspace.is_empty() {
        return Vec::new();
    }
    store
        .kv_list(BUCKET, &format!("{workspace}/"))
        .into_iter()
        .map(|(_, item)| item)
        .filter(|item| !item.get("hidden").and_then(Value::as_bool).unwrap_or(false))
        .collect()
}

/// Is an item one of the repo's, every branch: put on it, or shown on it.
fn in_repo(item: &Value, ids: &[String]) -> bool {
    let here = |place: &Value| ids.iter().any(|id| id == bare(text(place, "repo")));
    item.get("origin").is_some_and(here)
        || item.get("shown").and_then(Value::as_array).is_some_and(|shown| shown.iter().any(here))
}

fn has_words(item: &Value) -> bool {
    matches!(text(item, "kind"), "note" | "handoff" | "shape")
}

/// The feed an agent's session has on this repo's board.
fn feed_of<'a>(all: &'a [Value], ids: &[String], agent: &str) -> Option<&'a Value> {
    if agent.is_empty() {
        return None;
    }
    all.iter().find(|item| text(item, "kind") == "feed" && text(item, "session") == agent && ids.iter().any(|id| id == bare(text(item, "repo"))))
}

/// The other end of a link from `id`, if the link touches it.
fn other_end<'a>(link: &'a Value, id: &str) -> Option<&'a str> {
    let (from, to) = (text(link, "from"), text(link, "to"));
    if from == id { Some(to) } else if to == id { Some(from) } else { None }
}

/// The words of every note, handoff or shape linked to an agent's own feed:
/// its standing instructions, newest first.
pub fn instructions(all: &[Value], ids: &[String], agent: &str) -> Vec<String> {
    let Some(feed) = feed_of(all, ids, agent) else { return Vec::new() };
    let feed_id = text(feed, "id");
    let mut linked: Vec<&Value> = all
        .iter()
        .filter(|item| text(item, "kind") == "link")
        .filter_map(|link| other_end(link, feed_id))
        .filter_map(|id| all.iter().find(|item| text(item, "id") == id))
        .filter(|item| has_words(item) && !text(item, "text").trim().is_empty())
        .collect();
    linked.sort_by(|a, b| num(b, "updated").partial_cmp(&num(a, "updated")).unwrap_or(std::cmp::Ordering::Equal));
    linked.into_iter().map(|item| text(item, "text").trim().to_string()).collect()
}

fn num(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// What a link's far end is, said for an agent: `you` for its own feed,
/// an agent by its session for another feed, else the item's kind and words.
fn describe(all: &[Value], id: &str, agent: &str) -> String {
    let Some(item) = all.iter().find(|item| text(item, "id") == id) else { return "something no longer on the board".into() };
    match text(item, "kind") {
        "feed" if text(item, "session") == agent && !agent.is_empty() => "you (your feed)".into(),
        "feed" => format!("the agent {}", text(item, "session")),
        "chart" => format!("the chart \"{}\"", text(item, "label")),
        "messages" => "the repo's messages".into(),
        kind => {
            let words: String = text(item, "text").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
            format!("the {kind} \"{words}\"")
        }
    }
}

/// `recall` with source="board": the repo's board, newest first, each item
/// with what its lines join and what they mean; `query` matches words. And
/// the instructions linked to the caller.
pub fn read(store: &Store, workspace: &str, ids: &[String], agent: &str, query: &str, limit: usize) -> Value {
    let all = items(store, workspace);
    let query = query.trim().to_lowercase();
    let mut shown: Vec<&Value> = all
        .iter()
        .filter(|item| !matches!(text(item, "kind"), "feed" | "link") && in_repo(item, ids))
        .filter(|item| query.is_empty() || format!("{} {}", text(item, "text"), text(item, "label")).to_lowercase().contains(&query))
        .collect();
    shown.sort_by(|a, b| num(b, "updated").partial_cmp(&num(a, "updated")).unwrap_or(std::cmp::Ordering::Equal));
    let total = shown.len();
    let links: Vec<&Value> = all.iter().filter(|item| text(item, "kind") == "link").collect();
    let items: Vec<Value> = shown
        .into_iter()
        .take(limit.clamp(1, 100))
        .map(|item| {
            let id = text(item, "id");
            let joined: Vec<Value> = links
                .iter()
                .filter_map(|link| other_end(link, id))
                .map(|other| {
                    let far = all.iter().find(|i| text(i, "id") == other);
                    let means = match (text(item, "kind"), far.map(|f| text(f, "kind"))) {
                        (k, Some("feed")) if has_words(item) && !k.is_empty() => "instructs",
                        ("chart", Some("feed")) => "measures",
                        _ => "joins",
                    };
                    json!({"to": describe(&all, other, agent), "means": means})
                })
                .collect();
            let mut out = json!({
                "id": id,
                "kind": text(item, "kind"),
                "by": text(item, "author"),
                "updated": num(item, "updated"),
            });
            match text(item, "kind") {
                "chart" => {
                    out["label"] = json!(text(item, "label"));
                    out["measure"] = json!(text(item, "metric"));
                    if text(item, "metric") == "custom" {
                        out["value"] = item.get("value").cloned().unwrap_or(Value::Null);
                        out["max"] = item.get("max").cloned().unwrap_or(Value::Null);
                    }
                }
                "messages" => out["text"] = json!("The repo's messages, as the dashboard shows them: recall them with source=\"corkboard\"."),
                _ => {
                    out["text"] = json!(text(item, "text"));
                    if text(item, "kind") == "shape" {
                        out["shape"] = json!(text(item, "shape"));
                    }
                }
            }
            if !joined.is_empty() {
                out["lines"] = json!(joined);
            }
            out
        })
        .collect();
    let mut answer = json!({
        "board": items,
        "total": total,
        "about": "This repo's Board on the dashboard: notes, handoffs, shapes and charts people put on it, for every branch. A note linked to an agent's feed instructs that agent.",
    });
    let mine = instructions(&all, ids, agent);
    if !mine.is_empty() {
        answer["instructions_for_you"] = json!(mine);
    }
    answer
}

/// The briefing's lines about the Board at a session's start: the
/// instructions linked to this agent, in full (to a ceiling), and how much
/// else is on the repo's board. None when there is nothing to say.
pub fn brief_part(store: &Store, workspace: &str, ids: &[String], agent: &str) -> Option<String> {
    let all = items(store, workspace);
    let mine = instructions(&all, ids, agent);
    let count = all.iter().filter(|item| !matches!(text(item, "kind"), "feed" | "link") && in_repo(item, ids)).count();
    let mut lines: Vec<String> = Vec::new();
    if !mine.is_empty() {
        lines.push("Standing instructions linked to you on the Board (follow them for this session):".into());
        let mut used = 0;
        for words in &mine {
            let cut: String = words.chars().take(INSTRUCTION_MAX).collect();
            if used + cut.len() > INSTRUCTIONS_MAX {
                lines.push(format!("- … {} more: recall(source=\"board\") has them all.", mine.len() - (lines.len() - 1)));
                break;
            }
            used += cut.len();
            lines.push(format!("- {}{}", cut, if cut.len() < words.len() { " …" } else { "" }));
        }
    }
    if count > mine.len() {
        lines.push(format!("This repo's Board holds {count} note(s), handoff(s), shape(s) or chart(s): read them with recall(source=\"board\")."));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Vec<Value> {
        vec![
            json!({"id": "note-a", "kind": "note", "text": "Ship after the cork.rev bump", "origin": {"repo": "github.com/a/cloud", "branch": "main"}, "shown": [], "updated": 2.0}),
            json!({"id": "note-b", "kind": "note", "text": "Only on the other repo", "origin": {"repo": "github.com/a/other", "branch": ""}, "shown": [{"repo": "github.com/a/cloud", "branch": ""}], "updated": 1.0}),
            json!({"id": "note-c", "kind": "note", "text": "Never here", "origin": {"repo": "github.com/a/other", "branch": ""}, "shown": [], "updated": 3.0}),
            json!({"id": "feed-1", "kind": "feed", "repo": "github.com/a/cloud", "session": "kim@x.dev#s1", "origin": {"repo": "github.com/a/cloud", "branch": ""}}),
            json!({"id": "link-1", "kind": "link", "from": "note-a", "to": "feed-1"}),
            json!({"id": "shape-1", "kind": "shape", "shape": "diamond", "text": "deploy?", "origin": {"repo": "github.com/a/cloud", "branch": ""}, "updated": 0.5}),
            json!({"id": "link-2", "kind": "link", "from": "feed-1", "to": "shape-1"}),
            json!({"id": "gone", "kind": "note", "text": "taken off", "hidden": true, "origin": {"repo": "github.com/a/cloud", "branch": ""}}),
        ]
    }

    #[test]
    fn an_item_is_its_repos_on_every_branch_and_wherever_it_was_shown() {
        let ids = vec!["github.com/a/cloud".to_string()];
        let all = board();
        let here: Vec<&str> = all.iter().filter(|i| !matches!(text(i, "kind"), "feed" | "link") && in_repo(i, &ids)).map(|i| text(i, "id")).collect();
        assert_eq!(here, vec!["note-a", "note-b", "shape-1", "gone"], "items() is what leaves the hidden ones out");
        // a branch suffix on either side is the same repo
        assert!(in_repo(&all[0], &["github.com/a/cloud#dev".split('#').next().unwrap().to_string()]));
    }

    #[test]
    fn the_notes_and_shapes_linked_to_an_agents_feed_are_its_instructions_newest_first() {
        let ids = vec!["github.com/a/cloud".to_string()];
        let all = board();
        assert_eq!(instructions(&all, &ids, "kim@x.dev#s1"), vec!["Ship after the cork.rev bump", "deploy?"]);
        assert!(instructions(&all, &ids, "kim@x.dev#s2").is_empty(), "another session has no feed linked");
        assert!(instructions(&all, &["github.com/a/other".to_string()], "kim@x.dev#s1").is_empty(), "the feed is this repo's");
    }

    #[test]
    fn a_link_says_what_it_joins_and_what_it_means() {
        let ids = vec!["github.com/a/cloud".to_string()];
        let all = board();
        let note = all.iter().find(|i| text(i, "id") == "note-a").unwrap();
        let link = all.iter().find(|i| text(i, "id") == "link-1").unwrap();
        assert_eq!(other_end(link, "note-a"), Some("feed-1"));
        assert_eq!(describe(&all, "feed-1", "kim@x.dev#s1"), "you (your feed)");
        assert_eq!(describe(&all, "feed-1", "lee@x.dev#s9"), "the agent kim@x.dev#s1");
        assert!(has_words(note));
        let _ = ids;
    }
}
