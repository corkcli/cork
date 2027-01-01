//! The free version has no rate limits; the cloud's lives in Cork's private
//! repo. These are its free answers, under the same names, so the engine
//! builds and runs on one machine without it.

use crate::store::Store;

pub fn allow_call(_store: &Store, _workspace: &str) -> bool {
    true
}

pub fn allow_sandbox(_workspace: &str) -> bool {
    true
}

pub fn allow_embed(_store: &Store, _scope: &str, _texts: usize) -> bool {
    true
}

/// One person's posts to channels: one machine's person, or a room's few,
/// are not held back.
pub fn allow_message(_kind: &str, _uid: &str) -> bool {
    true
}
