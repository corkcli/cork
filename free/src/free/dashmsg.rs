//! The free version has no Corkboard: it is the dashboard's page of a
//! workspace's messages, and a local server has one person and no
//! dashboard. The cloud's lives in Cork's private repo. This is its free
//! answer to an agent that asks for the board, under the same name.

use serde_json::{json, Value};

use crate::store::Store;

pub fn board(
    _store: &Store, _scopes: &std::collections::BTreeSet<String>, _workspace: &str, _reader: &str, _query: &str,
    _limit: usize, _oldest: f64,
) -> Value {
    json!({"ok": true, "found": 0, "messages": [],
           "note": "the Corkboard is on Cork's cloud dashboard; this machine's own server keeps none"})
}
