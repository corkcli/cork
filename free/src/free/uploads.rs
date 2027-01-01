//! The free version keeps no files: a channel file lives in object
//! storage, which only the cloud has, so uploading one here is refused. The
//! cloud's module (`src/uploads.rs`) is public but needs that storage.
//! These are its answers under the same names, so channels build and run
//! on one machine: a message carries only files already on record, and
//! none get there.

use serde_json::{json, Value};

use crate::store::Store;

pub const KV_BUCKET: &str = "uploads";

/// 32 hex characters, as the cloud's ids are (its `new_id`).
pub fn new_id() -> String {
    crate::blocks::random_bytes(16).iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 lowercase hex characters: an upload's id.
pub fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// No file is taken here, whatever the plan.
pub fn file_cap(_plan: &str) -> usize {
    0
}

/// Who uploaded a channel file and where it may be posted.
pub struct FileFor<'a> {
    pub workspace: &'a str,
    pub channel: &'a str,
    pub by: &'a str,
    pub by_uid: &'a str,
}

pub fn save_file(
    _store: &Store, _objects: &crate::s3::Bucket, _owner: &FileFor, _name: &str, _declared: &str, _bytes: &[u8], _cap: usize,
    _public_url: &str,
) -> (u16, Value) {
    (503, json!({"ok": false, "error": "file sharing needs Cork's cloud: this server keeps no files"}))
}

/// An upload as a message carries it.
pub fn attachment_of(id: &str, record: &Value) -> Value {
    let field = |k: &str| record.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "id": id, "url": field("url"), "name": field("name"), "kind": field("kind"), "mime": field("shown"),
        "size": field("size"), "width": field("width"), "height": field("height"),
    })
}

/// Forget an upload's record (there is no object to delete here).
pub fn forget(store: &Store, _objects: &crate::s3::Bucket, id: &str) -> Result<(), String> {
    let _ = store.kv_delete(KV_BUCKET, id);
    Ok(())
}
