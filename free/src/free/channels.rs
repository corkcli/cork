//! The free version has no channels: they are a workspace's rooms for its
//! people, and a local server has one person and no accounts. The cloud's
//! lives in Cork's private repo. This is its free answer, under the same
//! name, so the engine builds and runs on one machine without it.

use std::sync::Arc;

pub fn router() -> axum::Router<Arc<crate::App>> {
    axum::Router::new()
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
