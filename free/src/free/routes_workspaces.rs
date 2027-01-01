//! The free version has no dashboard or admin routes; the cloud's lives in Cork's private
//! repo. These are its free answers, under the same names, so the engine
//! builds and runs on one machine without it.

use std::sync::Arc;

pub fn router() -> axum::Router<Arc<crate::App>> {
    axum::Router::new()
}

/// Where this server is reached from outside: files' links would start
/// with it, and there are no files here.
pub fn public_url_of(_app: &crate::App, _headers: &axum::http::HeaderMap) -> String {
    String::new()
}
