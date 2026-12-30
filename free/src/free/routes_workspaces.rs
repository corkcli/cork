//! The free version's workspace routes. The cloud's (invites, seats,
//! settings, renames, icons, many workspaces per account) live in Cork's
//! private repo; these are what one machine's own server answers under the
//! same paths and in the same shapes, for Corkboard and for a room's
//! members reading the host's server through the room's tunnel:
//!
//! - the person's workspaces (a local server has one, "This machine"), its
//!   members (the machine's person, and a room's members once they join),
//!   and its repos;
//! - the Board (`/board`), kept as the cloud keeps it: the kv bucket
//!   `board`, one item a key, `{workspace}/{id}` (boardview.rs is how
//!   agents read it);
//! - the repos' messages (`/messages`), the dashboard's sender (dashmsg.rs):
//!   the thread, sending to agents, the log, taking one back;
//! - a repo's standing decisions (`/decisions`, decisions.rs): listed,
//!   recorded by the person, withdrawn.
//!
//! Every route answers the dashboard's sign-in (routes_account.rs) for a
//! member of the workspace; a repo's routes, for one with the repo.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post, put};
use axum::Json;
use serde_json::{json, Map, Value};

use crate::routes_account::{member_of, ok, person, refuse, repo_member, text, username_of, Answer};
use crate::store::now;
use crate::App;

/// The Board's bucket, the one boardview.rs reads for agents.
pub const BOARD_BUCKET: &str = crate::boardview::BUCKET;
/// What an item on the Board can be (the dashboard's `BoardItem.kind`).
const BOARD_KINDS: [&str; 7] = ["feed", "note", "handoff", "chart", "messages", "shape", "link"];
/// The most items one workspace's Board holds.
const BOARD_MAX_ITEMS: usize = 2_000;
/// The largest one item may be, as JSON: a note's words and its place.
const BOARD_MAX_BYTES: usize = 32 * 1024;
/// The longest an item's id may be.
const BOARD_MAX_ID: usize = 120;

pub fn router() -> axum::Router<Arc<App>> {
    axum::Router::new()
        .route("/api/workspaces", get(api_workspaces))
        .route("/api/workspaces/:workspace_id/members", get(api_members))
        .route("/api/workspaces/:workspace_id/repos", get(api_repos))
        .route("/api/workspaces/:workspace_id/board", get(api_board))
        .route("/api/workspaces/:workspace_id/board/:item_id", put(api_board_put).delete(api_board_delete))
        .route("/api/workspaces/:workspace_id/messages", get(api_thread).post(api_send))
        .route("/api/workspaces/:workspace_id/messages/log", get(api_message_log))
        .route("/api/workspaces/:workspace_id/messages/:message_id/retract", post(api_retract))
        .route("/api/workspaces/:workspace_id/decisions", get(api_decisions).post(api_decide))
        .route("/api/workspaces/:workspace_id/decisions/:decision_id", axum::routing::delete(api_withdraw))
}

/// `GET /api/workspaces`: every workspace the person is a member of, oldest
/// first. A key bound to one workspace lists that one alone.
async fn api_workspaces(State(app): State<Arc<App>>, headers: HeaderMap) -> Answer {
    let principal = match person(&app, &headers) {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    let workspaces: Vec<Value> = crate::workspaces::list_for(&app.store, &principal.uid)
        .into_iter()
        .filter(|ws| principal.workspaces.is_empty() || principal.workspaces.contains(&text(ws, "id")))
        .collect();
    ok(json!({"workspaces": workspaces}))
}

/// `GET /api/workspaces/:id/members?repo=`: who is in the workspace, each
/// with what they may do and, with a repo, whether they have it and how
/// current their agents are on their teammates' changes there.
async fn api_members(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Query(query): Query<Value>,
) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let store = &app.store;
    let repo = text(&query, "repo");
    let scope = (!repo.is_empty()).then(|| app.aliases.scope_for(&auth.workspace, &repo));
    let events = scope.as_ref().map(|scope| crate::knows::events(store, scope)).unwrap_or_default();
    let plan = crate::billing::plan_of(store, &auth.workspace);
    let mut viewers = 0;
    let members: Vec<Value> = crate::workspaces::members(store, &auth.workspace)
        .into_iter()
        .map(|member| {
            let (uid, name) = (text(&member, "uid"), text(&member, "name"));
            let label = crate::access::member_label(&member);
            let access = crate::billing::effective_access(&plan, &member);
            if access == "read" {
                viewers += 1;
            }
            let mut row = json!({
                "uid": uid, "email": text(&member, "email"), "name": name, "role": text(&member, "role"),
                "access": access, "added": member.get("added").cloned().unwrap_or(json!(0)),
                "username": username_of(&app, &uid, &name),
                "nickname": crate::access::own_nickname(store, &label),
                "repos": member.get("repos").cloned().unwrap_or(json!("*")),
            });
            if let Some(scope) = &scope {
                row["has_repo"] = json!(crate::access::has_repo_access(Some(&member), &repo));
                // the machine's own person works through agents that each
                // report as an identity of their own and hear one another on
                // every call: there is no one cursor of theirs to read
                row["knows"] = if uid == crate::local::LOCAL_UID {
                    Value::Null
                } else {
                    crate::knows::of(&events, &[label.clone(), uid.clone()], crate::knows::cursor(store, scope, &label))
                };
            }
            row
        })
        .collect();
    let players = members.len() - viewers;
    ok(json!({
        "members": members,
        "my_nicknames": crate::access::nicknames_of(store, &auth.user_id),
        "seats": {"used": players, "limit": Value::Null, "plan": text(&plan, "plan")},
        "viewers": viewers,
        "blocked_joins": [],
    }))
}

/// `GET /api/workspaces/:id/repos`: the workspace's repos the person may
/// work in, and who brought each in.
async fn api_repos(State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let member = crate::auth::member(&app.store, &auth.workspace, &auth.uid);
    let repos: Vec<String> = crate::workspaces::repos(&app.store, &auth.workspace, true)
        .into_iter()
        .filter(|repo| crate::access::has_repo_access(member.as_ref(), repo))
        .collect();
    let mut added = Map::new();
    for (_, binding) in app.store.kv_list("ghrepo", &format!("{}:", auth.workspace)) {
        let repo = text(&binding, "repo_id");
        if repos.contains(&repo) {
            added.insert(repo, json!({
                "by": text(&binding, "by"),
                "auto": binding.get("auto").and_then(Value::as_bool).unwrap_or(false),
                "ts": binding.get("updated").cloned().unwrap_or(json!(0)),
            }));
        }
    }
    ok(json!({"repos": repos, "added": added}))
}

// ------------------------------------------------------------------ the Board

fn board_key(workspace: &str, id: &str) -> String {
    format!("{workspace}/{id}")
}

/// An item as it is kept: the one the person sent, under its id, with who
/// put it there and when (`author`, `created`, from the item it replaces)
/// and who changed it last. `Err` says why it cannot go on the Board.
fn board_item(body: &Value, id: &str, before: Option<&Value>, who: &str, at: f64) -> Result<Value, String> {
    let Some(sent) = body.as_object() else { return Err("an item is a JSON object".into()) };
    let kind = text(body, "kind");
    if !BOARD_KINDS.contains(&kind.as_str()) {
        return Err(format!("an item's kind is one of {}", BOARD_KINDS.join(", ")));
    }
    for key in ["x", "y", "w", "h"] {
        if sent.get(key).is_some_and(|v| !v.is_null() && !v.as_f64().is_some_and(f64::is_finite)) {
            return Err(format!("{key} is a number"));
        }
    }
    if kind == "link" && (text(body, "from").is_empty() || text(body, "to").is_empty()) {
        return Err("a link joins two items: from and to name them".into());
    }
    let mut item = sent.clone();
    item.insert("id".into(), json!(id));
    let kept = |key: &str| before.and_then(|b| b.get(key)).filter(|v| !v.is_null()).cloned();
    item.insert("author".into(), kept("author").unwrap_or_else(|| json!(who)));
    item.insert("created".into(), kept("created").unwrap_or_else(|| json!(at)));
    item.insert("updated".into(), json!(at));
    item.insert("updated_by".into(), json!(who));
    let item = Value::Object(item);
    if item.to_string().len() > BOARD_MAX_BYTES {
        return Err(format!("an item holds at most {} KB", BOARD_MAX_BYTES / 1024));
    }
    Ok(item)
}

/// `GET /api/workspaces/:id/board`: everything on the workspace's Board,
/// oldest first, taken-off feeds included (the dashboard seats them unseen).
async fn api_board(State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let mut items: Vec<Value> =
        app.store.kv_list(BOARD_BUCKET, &format!("{}/", auth.workspace)).into_iter().map(|(_, item)| item).collect();
    let created = |item: &Value| item.get("created").and_then(Value::as_f64).unwrap_or(0.0);
    items.sort_by(|a, b| created(a).partial_cmp(&created(b)).unwrap_or(std::cmp::Ordering::Equal));
    ok(json!({"items": items}))
}

/// `PUT /api/workspaces/:id/board/:item`: put an item on the Board, or move
/// or change one. Answers the item as kept.
async fn api_board_put(
    State(app): State<Arc<App>>, Path((workspace_id, item_id)): Path<(String, String)>, headers: HeaderMap,
    Json(body): Json<Value>,
) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let id = item_id.trim();
    if id.is_empty() || id.len() > BOARD_MAX_ID || id.contains('/') {
        return refuse(400, "an item's id is a short name without a slash");
    }
    let key = board_key(&auth.workspace, id);
    let before = app.store.kv_get(BOARD_BUCKET, &key);
    if before.is_none() && app.store.kv_list(BOARD_BUCKET, &format!("{}/", auth.workspace)).len() >= BOARD_MAX_ITEMS {
        return refuse(400, &format!("the Board holds at most {BOARD_MAX_ITEMS} items: take some off first"));
    }
    let at = now();
    let item = match board_item(&body, id, before.as_ref(), &auth.user_id, at) {
        Ok(item) => item,
        Err(why) => return refuse(400, &why),
    };
    if app.store.kv_put(BOARD_BUCKET, &key, &item, at).is_err() {
        return refuse(500, "the Board could not be saved");
    }
    ok(json!({"ok": true, "item": item}))
}

/// `DELETE /api/workspaces/:id/board/:item`: take an item off the Board,
/// and the lines that joined it to others (a line needs both its ends).
async fn api_board_delete(
    State(app): State<Arc<App>>, Path((workspace_id, item_id)): Path<(String, String)>, headers: HeaderMap,
) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let id = item_id.trim();
    let _ = app.store.kv_delete(BOARD_BUCKET, &board_key(&auth.workspace, id));
    for (key, item) in app.store.kv_list(BOARD_BUCKET, &format!("{}/", auth.workspace)) {
        if text(&item, "kind") == "link" && (text(&item, "from") == id || text(&item, "to") == id) {
            let _ = app.store.kv_delete(BOARD_BUCKET, &key);
        }
    }
    ok(json!({"ok": true}))
}

// --------------------------------------------------------------- the messages

/// `GET /api/workspaces/:id/messages?repo=&since=`: the repo's messages,
/// oldest first; with `since`, the new ones and those taken back since.
async fn api_thread(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Query(query): Query<Value>,
) -> Answer {
    let repo = text(&query, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let since = text(&query, "since").parse::<f64>().unwrap_or(0.0);
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    ok(crate::dashmsg::thread(&app.store, &scope, &auth.workspace, &auth.user_id, since))
}

/// `POST /api/workspaces/:id/messages {repo, text, to?, session?, anchor?}`:
/// the person messages agents: everyone with the repo, one person's agents
/// (one agent with `session`, at once on its protocol socket when it has
/// one open), or whoever is on the code `anchor` names.
async fn api_send(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Json(body): Json<Value>,
) -> Answer {
    let repo = text(&body, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    let sender = auth.user_id.clone();
    let live = |to: &str, session: &str, said: &str| app.protocol.deliver_to_session(&scope, session, to, &sender, said);
    let sent = crate::dashmsg::send_with(&app.store, &scope, &auth.workspace, &repo, &sender, &body, &app.dashboard_url, &live);
    if sent.get("ok").and_then(Value::as_bool) == Some(true) {
        ok(sent)
    } else {
        (axum::http::StatusCode::BAD_REQUEST, Json(sent))
    }
}

/// `GET /api/workspaces/:id/messages/log?days=&repo=`: every message traded
/// in the workspace's repos the person may see (or one repo), newest first.
async fn api_message_log(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Query(query): Query<Value>,
) -> Answer {
    let auth = match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let member = crate::auth::member(&app.store, &auth.workspace, &auth.uid);
    let repo = text(&query, "repo");
    let scopes: Vec<(String, String)> = if repo.is_empty() {
        let prefix = format!("{}:", auth.workspace);
        crate::access::visible_scopes(&app.store, &auth.workspace, member.as_ref())
            .into_iter()
            .map(|scope| {
                let repo = scope.strip_prefix(&prefix).unwrap_or(&scope).to_string();
                let shown = crate::envelope::preferred_repo_id(&app.store, &app.aliases, &auth.workspace, &repo);
                (scope, if shown.is_empty() { repo } else { shown })
            })
            .collect()
    } else if crate::access::has_repo_access(member.as_ref(), &repo) {
        vec![(app.aliases.scope_for(&auth.workspace, &repo), repo)]
    } else {
        return refuse(403, "no access to this repo in the workspace");
    };
    let days = text(&query, "days").parse::<f64>().unwrap_or(7.0).clamp(0.02, crate::dashmsg::LOG_MAX_DAYS);
    ok(crate::dashmsg::log(&app.store, &scopes, &auth.workspace, &auth.user_id, now() - days * 86_400.0))
}

/// `POST /api/workspaces/:id/messages/:message/retract {repo}`: take back a
/// message the person sent; whoever already has it is told to disregard it.
async fn api_retract(
    State(app): State<Arc<App>>, Path((workspace_id, message_id)): Path<(String, String)>, headers: HeaderMap,
    Json(body): Json<Value>,
) -> Answer {
    let repo = text(&body, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    ok(crate::agenttools::retract_message(&app.store, &scope, &auth.user_id, "", &message_id, "dashboard"))
}

// -------------------------------------------------------------- the decisions

/// `GET /api/workspaces/:id/decisions?repo=`: the repo's standing
/// decisions, each with what it held.
async fn api_decisions(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Query(query): Query<Value>,
) -> Answer {
    let repo = text(&query, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    ok(crate::decisions::listing(&app.store, &app.aliases.scope_for(&auth.workspace, &repo)))
}

/// `POST /api/workspaces/:id/decisions {repo, fact, path}`: the person
/// records a standing decision over `path` ("dir/", a file or
/// "path::symbol", several separated by commas).
async fn api_decide(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Json(body): Json<Value>,
) -> Answer {
    let repo = text(&body, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    let anchors: Vec<String> = text(&body, "path").split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
    let fact = text(&body, "fact");
    let recorded = crate::decisions::record(&app.store, &crate::decisions::Record {
        scope: &scope, user_id: &auth.user_id, session: "", worker: "", agent: "dashboard", fact: &fact,
        anchors: &anchors, tags: &[], supersedes: "",
    });
    if recorded.get("ok").and_then(Value::as_bool) == Some(true) {
        ok(recorded)
    } else {
        (axum::http::StatusCode::BAD_REQUEST, Json(recorded))
    }
}

/// `DELETE /api/workspaces/:id/decisions/:decision?repo=`: withdraw one.
async fn api_withdraw(
    State(app): State<Arc<App>>, Path((workspace_id, decision_id)): Path<(String, String)>, headers: HeaderMap,
    Query(query): Query<Value>,
) -> Answer {
    let repo = text(&query, "repo");
    let auth = match repo_member(&app, &headers, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err(refused) => return refused,
    };
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    ok(crate::decisions::withdraw(&app.store, &scope, &decision_id, &auth.user_id))
}
