//! The free version's read side of the dashboard: one repo's live roster,
//! its ledger, the protocol's compliance, what the agents cost and what
//! Cork saved, the graph's grid, the person's day, a session's steps, the
//! journal and search. The cloud's lives in Cork's private repo; these are
//! what one machine's own server answers under the same paths and in the
//! same shapes (`/api/<view>/<repo>?workspace=`), for Corkboard and for a
//! room's members reading the host's server through the room's tunnel.
//!
//! Each answers the dashboard's sign-in (routes_account.rs) for a member
//! who has the repo, and reads only what the engine already keeps.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::routing::get;
use serde_json::{json, Value};

use crate::auth::AuthUser;
use crate::routes_account::{ok, refuse, repo_member, text, Answer};
use crate::store::now;
use crate::App;

/// The longest window a view reads back, in days.
const MAX_DAYS: f64 = 30.0;

pub fn router() -> axum::Router<Arc<App>> {
    axum::Router::new()
        .route("/api/activity/:repo", get(api_activity))
        .route("/api/compliance/:repo", get(api_compliance))
        .route("/api/costs/:repo", get(api_costs))
        .route("/api/savings/:repo", get(api_savings))
        .route("/api/slope/:repo", get(api_slope))
        .route("/api/graph-grid/:repo", get(api_grid))
        .route("/api/today/:repo", get(api_today))
        .route("/api/ledger/:repo", get(api_ledger))
        .route("/api/journal/:repo", get(api_journal))
        .route("/api/search/:repo", get(api_search))
        .route("/api/steps/:repo", get(api_steps))
        .route("/api/replay/:repo", get(api_replay))
        .route("/api/collisions/:repo", get(api_collisions))
        .route("/api/explain/:repo", get(api_explain))
}

/// The repo a view asks about, for a member who has it: the caller and
/// the repo's scope.
struct Asked {
    auth: AuthUser,
    repo: String,
    scope: String,
}

fn asked(app: &App, headers: &HeaderMap, repo: &str, query: &Value) -> Result<Asked, Answer> {
    let auth = repo_member(app, headers, &text(query, "workspace"), repo)?;
    let scope = app.aliases.scope_for(&auth.workspace, repo);
    Ok(Asked { auth, repo: repo.trim().to_string(), scope })
}

/// The workspace's scopes this member may read, the asked repo's always
/// among them (a repo with no tree yet is in no scope table).
fn visible(app: &App, asked: &Asked) -> BTreeSet<String> {
    let member = crate::auth::member(&app.store, &asked.auth.workspace, &asked.auth.uid);
    let mut scopes = crate::access::visible_scopes(&app.store, &asked.auth.workspace, member.as_ref());
    scopes.insert(asked.scope.clone());
    scopes
}

fn number(query: &Value, key: &str) -> Option<f64> {
    text(query, key).parse::<f64>().ok().filter(|n| n.is_finite())
}

fn days(query: &Value, default: f64) -> f64 {
    number(query, "days").unwrap_or(default).clamp(0.02, MAX_DAYS)
}

macro_rules! asked_or_refused {
    ($app:expr, $headers:expr, $repo:expr, $query:expr) => {
        match asked(&$app, &$headers, &$repo, &$query) {
            Ok(asked) => asked,
            Err(refused) => return refused,
        }
    };
}

/// `GET /api/activity/:repo?workspace=`: who is at work and on what, the
/// intents open, the latest events; each actor named as the reader names
/// them.
async fn api_activity(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let store = &app.store;
    let mut view = crate::activity::list_activity(store, &asked.scope, &asked.repo, app.idle_after_s, &visible(&app, &asked));
    crate::activity::label_actors(store, &asked.auth.user_id, &mut view);
    let rows = store.ledger_count(&asked.scope);
    view["ledger_rows"] = json!(rows);
    // an agent has called about the repo: a row, or the binding its first call made
    let bound = store.kv_get("ghrepo", &asked.scope).is_some();
    view["agent_seen"] = json!(rows > 0 || bound);
    let preferred = crate::envelope::preferred_repo_id(store, &app.aliases, &asked.auth.workspace, &asked.repo);
    if !preferred.is_empty() {
        view["preferred_repo_id"] = json!(preferred);
    }
    ok(view)
}

/// `GET /api/compliance/:repo?workspace=&since=`: how the agents followed
/// the protocol, and what the briefings saved, since `since` (a week back).
async fn api_compliance(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let at = now();
    let since = number(&query, "since").unwrap_or(at - 7.0 * 86_400.0).clamp(at - MAX_DAYS * 86_400.0, at);
    ok(crate::briefing::compliance_report(&app.store, &asked.scope, &asked.repo, since))
}

/// `GET /api/costs/:repo?workspace=&days=`: the tokens the agents spent and
/// what they cost, every repo of the workspace the member may see together,
/// split by repo when there is more than one.
async fn api_costs(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let scopes: Vec<String> = visible(&app, &asked).into_iter().collect();
    ok(crate::insights::costs_across(&app.store, &scopes, days(&query, 7.0)))
}

/// `GET /api/savings/:repo?workspace=&days=`: what Cork saved, saving by
/// saving, across the member's repos, with the asked repo's own beside it.
async fn api_savings(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let window = days(&query, 7.0);
    let scopes: Vec<String> = visible(&app, &asked).into_iter().collect();
    let mut answer = crate::briefstat::savings_across(&app.store, &scopes, window);
    if scopes.len() > 1 {
        answer["this_repo"] = crate::briefstat::savings(&app.store, &asked.scope, window);
    }
    ok(answer)
}

/// `GET /api/slope/:repo?workspace=&days=`: the repo's sessions in start
/// order, each with what discovery cost it and what coordination did.
async fn api_slope(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    ok(crate::trail::slope(&app.store, &asked.scope, days(&query, 7.0)))
}

/// `GET /api/graph-grid/:repo?workspace=`: every symbol as one square, the
/// subsystems, the edges, what is hot and what is claimed.
async fn api_grid(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    ok(crate::graphview::grid_view(&app.store, &asked.scope, &asked.repo, app.idle_after_s))
}

/// `GET /api/today/:repo?workspace=&since=`: the person's day across the
/// repos they may see since `since` (their local midnight; a day back when
/// not named), and the asked repo right now.
async fn api_today(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let at = now();
    let since = number(&query, "since").unwrap_or(at - 86_400.0).clamp(at - 2.0 * 86_400.0, at);
    let prefix = format!("{}:", asked.auth.workspace);
    let scopes: Vec<String> = visible(&app, &asked).into_iter().filter(|s| s.starts_with(&prefix)).collect();
    // the machine's own person: every agent of the machine's is theirs, each
    // reporting as an identity of its own (today.rs); a room's member, theirs
    let viewer = crate::today::Viewer { user: &asked.auth.user_id, local: asked.auth.uid == crate::local::LOCAL_UID };
    let mut answer = crate::today::day(&app.store, &scopes, viewer, since, at);
    answer["room"] = crate::today::room(&app.store, &asked.scope, &asked.repo, "", app.idle_after_s, since);
    ok(answer)
}

/// `GET /api/ledger/:repo?workspace=&limit=&before=`: the repo's ledger,
/// a page at a time (`before`, a seq, pages older history), and the hash
/// chain's verdict.
async fn api_ledger(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let limit = number(&query, "limit").unwrap_or(100.0).clamp(1.0, 500.0) as i64;
    let before = number(&query, "before").map(|seq| seq as i64).filter(|seq| *seq > 0);
    let rows = app.store.ledger_page(&asked.scope, limit, before);
    let (chain_ok, bad_seq, total) = app.store.ledger_verify();
    ok(json!({
        "rows": rows,
        "chain": {"ok": chain_ok, "rows": total, "scope_rows": app.store.ledger_count(&asked.scope), "bad_seq": bad_seq},
    }))
}

/// `GET /api/journal/:repo?workspace=&days=`: the repo's sessions in the
/// window, each with what it did and cost.
async fn api_journal(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    ok(crate::insights::journal(&app.store, &asked.scope, days(&query, 1.0)))
}

/// `GET /api/search/:repo?workspace=&q=`: the repo's history matching `q`.
async fn api_search(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let q = text(&query, "q");
    if q.is_empty() {
        return refuse(400, "q is required");
    }
    ok(crate::insights::search(&app.store, &asked.scope, &q, 50))
}

/// `GET /api/steps/:repo?workspace=&agent=&before=`: one chunk of a
/// session's step log, oldest first; `agent` is the roster row's
/// `agent_id` (`user#session`), `before` the chunk to read back from.
async fn api_steps(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let agent = text(&query, "agent");
    let Some((user, session)) = agent.split_once('#') else {
        return refuse(400, "agent is the roster row's agent_id (user#session)");
    };
    let before = number(&query, "before").map(|chunk| chunk as i64);
    let (items, chunk, next_before, total) = crate::presence::steps(&app.store, &asked.scope, user, session, before, 0.0);
    ok(json!({"agent": agent, "items": items, "chunk": chunk, "next_before": next_before, "total": total}))
}

/// `GET /api/replay/:repo?workspace=&at=`: what was known at a moment,
/// rebuilt from the ledger.
async fn api_replay(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let Some(at) = number(&query, "at") else {
        return refuse(400, "at is required");
    };
    ok(crate::replay::replay(&app.store, &asked.scope, at))
}

/// `GET /api/collisions/:repo?workspace=&days=`: the Collisions list, each
/// writer's burst one group, every item explained, for the last `days` (one).
async fn api_collisions(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let since = now() - days(&query, 1.0) * 86_400.0;
    ok(crate::explain::collisions(&app.store, &asked.scope, &asked.repo, &asked.auth.user_id, since))
}

/// `GET /api/explain/:repo?workspace=&seq=`: one ledger row explained, a
/// collision or a change.
async fn api_explain(State(app): State<Arc<App>>, Path(repo): Path<String>, headers: HeaderMap, Query(query): Query<Value>) -> Answer {
    let asked = asked_or_refused!(app, headers, repo, query);
    let Some(seq) = number(&query, "seq") else {
        return refuse(400, "seq is required");
    };
    match crate::explain::explain(&app.store, &asked.scope, &asked.repo, &asked.auth.user_id, seq as i64) {
        Some(explained) => ok(explained),
        None => refuse(404, "no such row in this repo's ledger"),
    }
}
