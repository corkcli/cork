//! The free version has no channels: they are a workspace's rooms for its
//! people, kept with the cloud's hubs and file storage. The cloud's lives in
//! Cork's private repo. This is its free answer, under the same name, so the
//! engine builds and runs on one machine without it: the channel list reads
//! empty (Corkboard asks for it on a local server too), and nothing else is
//! served.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::get;
use serde_json::json;

use crate::routes_account::{member_of, ok, Answer};

pub fn router() -> axum::Router<Arc<crate::App>> {
    axum::Router::new().route("/api/workspaces/:workspace_id/channels", get(api_list))
}

/// `GET /api/workspaces/:id/channels`: none, for a member of the workspace.
async fn api_list(State(app): State<Arc<crate::App>>, Path(workspace_id): Path<String>, headers: HeaderMap) -> Answer {
    match member_of(&app, &headers, &workspace_id) {
        Ok(auth) => ok(json!({"channels": [], "categories": [], "me": {"uid": auth.uid, "perms": []}, "local": true})),
        Err(refused) => refused,
    }
}

/// The free build keeps no channels: nothing for a briefing to say.
pub fn brief_part(_store: &crate::store::Store, _uid: &str, _session: &str) -> Option<String> {
    None
}

/// The free build keeps no channels: `recall` with source="channels" says so.
pub fn agent_read(
    _store: &crate::store::Store, _ws: &str, _viewer: &str, _channel: &str, _query: &str, _limit: usize,
) -> Result<serde_json::Value, (u16, String)> {
    Err((404, "this server keeps no channels: they are Cork's cloud's".into()))
}
