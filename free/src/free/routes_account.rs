//! The free version's account routes: who is signed in. The cloud's, with
//! sign-up, profiles and settings, live in Cork's private repo; these are
//! the answers one machine's own server gives under the same paths and in
//! the same shapes, for Corkboard (the app reads `cork local` by default)
//! and for a room's members, who read the host's server through the room's
//! tunnel.
//!
//! On a local server the dashboard's sign-in is the machine's key (its
//! person, uid `local`) or a room member's key (their own uid, `room-…`):
//! `auth::DashboardAuth` resolves both. The helpers here are what the free
//! version's other dashboard routes (routes_workspaces.rs,
//! routes_observe.rs) answer with.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Json;
use serde_json::{json, Value};

use crate::auth::{AuthUser, Principal};
use crate::App;

/// A route's answer: its status and JSON body.
pub type Answer = (StatusCode, Json<Value>);

pub fn router() -> axum::Router<Arc<App>> {
    axum::Router::new().route("/api/me", get(api_me))
}

pub fn ok(body: Value) -> Answer {
    (StatusCode::OK, Json(body))
}

pub fn refuse(status: u16, error: &str) -> Answer {
    (StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST), Json(json!({"ok": false, "error": error})))
}

pub fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

/// The person behind the request's sign-in, or the 401.
pub fn person(app: &App, headers: &HeaderMap) -> Result<Principal, Answer> {
    app.dashboard_auth
        .principal_of(&app.store, headers, "", crate::store::now())
        .ok_or_else(|| refuse(401, "unauthorized"))
}

/// The person, a member of `workspace` (the one their key is bound to when
/// it names none), or why not, in the dashboard's words.
pub fn member_of(app: &App, headers: &HeaderMap, workspace: &str) -> Result<AuthUser, Answer> {
    let principal = person(app, headers)?;
    crate::auth::workspace_auth(&app.store, Some(principal), workspace.trim()).map_err(|(status, body)| refusal(status, body))
}

/// `member_of`, and the repo on the person's access list too.
pub fn repo_member(app: &App, headers: &HeaderMap, workspace: &str, repo: &str) -> Result<AuthUser, Answer> {
    if repo.trim().is_empty() {
        return Err(refuse(400, "repo is required"));
    }
    let principal = person(app, headers)?;
    crate::auth::repo_auth(&app.store, Some(principal), workspace.trim(), repo.trim()).map_err(|(status, body)| refusal(status, body))
}

fn refusal(status: u16, body: Value) -> Answer {
    (StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN), Json(body))
}

/// The name a person goes by here: the username their profile keeps (the
/// machine's person: `local::bootstrap` writes it), else their name.
pub fn username_of(app: &App, uid: &str, name: &str) -> String {
    let kept = app.store.kv_get("profile", uid).map(|p| text(&p, "username")).unwrap_or_default();
    if kept.is_empty() { name.trim().to_string() } else { kept }
}

/// `GET /api/me`: who is signed in, and the workspace their key is for.
async fn api_me(State(app): State<Arc<App>>, headers: HeaderMap) -> Answer {
    let principal = match person(&app, &headers) {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    let label = principal.label();
    ok(json!({
        "uid": principal.uid,
        "email": principal.email,
        "name": principal.name,
        "username": username_of(&app, &principal.uid, &principal.name),
        "nickname": crate::access::own_nickname(&app.store, &label),
        "workspace": principal.workspace,
        "local": crate::local::active(),
    }))
}
