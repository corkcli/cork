//! An edit's own lines (`code` on /report), for a workspace that shares code
//! with its agents (`share_code`, off by default; privacy.rs drops `code` at
//! the door when it is off, and the server again on arrival).
//!
//! Taken from what the harness already says the write did: Claude Code's
//! `structuredPatch` (its hunks, with line numbers), else the tool's own
//! old and new text (Edit, MultiEdit), so `# temporary` → `# nottemp` reaches
//! the other agents as written. Only the removed and added lines go, never
//! the file around them.

use serde_json::{json, Value};

/// At most this many changed lines per write, and characters per line (the
/// server caps them again: sharedcode.rs).
const MAX_LINES: usize = 40;
const MAX_LINE_CHARS: usize = 240;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// `[{"at": line, "lines": ["-old", "+new"]}]` for the write to `rel`, when
/// the hook input says what it changed.
pub fn of(hook_input: &Value, rel: &str) -> Option<Value> {
    let input = hook_input.get("tool_input").cloned().unwrap_or(Value::Null);
    let response = hook_input.get("tool_response").cloned().unwrap_or(Value::Null);
    // the tool wrote this file (a shell command or a multi-file patch is not said here)
    let file = [text(&response, "filePath"), text(&input, "file_path"), text(&input, "path")]
        .into_iter()
        .find(|f| !f.is_empty())?;
    let file = file.replace('\\', "/");
    if !(file == rel || file.ends_with(&format!("/{rel}"))) {
        return None;
    }
    let mut left = MAX_LINES;
    let mut hunks: Vec<Value> = Vec::new();
    let mut push = |at: u64, lines: Vec<String>, left: &mut usize| {
        let lines: Vec<String> = lines.into_iter().take(*left).map(|l| l.chars().take(MAX_LINE_CHARS).collect()).collect();
        if !lines.is_empty() {
            *left -= lines.len();
            hunks.push(json!({"at": at, "lines": lines}));
        }
    };
    if let Some(patch) = response.get("structuredPatch").and_then(Value::as_array) {
        for hunk in patch {
            let changed: Vec<String> = hunk
                .get("lines")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|l| l.starts_with('-') || l.starts_with('+'))
                .map(str::to_string)
                .collect();
            push(hunk.get("newStart").and_then(Value::as_u64).unwrap_or(0), changed, &mut left);
        }
    } else {
        let pairs: Vec<(String, String)> = match input.get("edits").and_then(Value::as_array) {
            Some(edits) => edits.iter().map(|e| (text(e, "old_string"), text(e, "new_string"))).collect(),
            None => vec![(text(&input, "old_string"), text(&input, "new_string"))],
        };
        for (old, new) in pairs.into_iter().filter(|(o, n)| o != n) {
            let lines: Vec<String> =
                old.lines().map(|l| format!("-{l}")).chain(new.lines().map(|l| format!("+{l}"))).collect();
            push(0, lines, &mut left);
        }
    }
    (!hunks.is_empty()).then(|| json!(hunks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_is_its_removed_and_added_lines() {
        let patched = json!({"tool_input": {"file_path": "/repo/app.py", "old_string": "# temporary", "new_string": "# nottemp"},
            "tool_response": {"filePath": "/repo/app.py", "structuredPatch": [
                {"oldStart": 3, "oldLines": 3, "newStart": 3, "newLines": 3, "lines": [" x = 1", "-# temporary", "+# nottemp", " y = 2"]}]}});
        assert_eq!(of(&patched, "app.py"), Some(json!([{"at": 3, "lines": ["-# temporary", "+# nottemp"]}])));
        // no patch in the response: the tool's own old and new text
        let bare = json!({"tool_input": {"file_path": "/repo/app.py", "old_string": "# temporary", "new_string": "# nottemp"}});
        assert_eq!(of(&bare, "app.py"), Some(json!([{"at": 0, "lines": ["-# temporary", "+# nottemp"]}])));
        let multi = json!({"tool_input": {"file_path": "/repo/a.rs", "edits": [{"old_string": "a", "new_string": "b"}, {"old_string": "c", "new_string": "c"}]}});
        assert_eq!(of(&multi, "a.rs"), Some(json!([{"at": 0, "lines": ["-a", "+b"]}])));
    }

    #[test]
    fn another_file_or_a_shell_write_says_nothing() {
        let other = json!({"tool_input": {"file_path": "/repo/b.py", "old_string": "a", "new_string": "b"}});
        assert_eq!(of(&other, "app.py"), None);
        let shell = json!({"tool_input": {"command": "sed -i s/a/b/ app.py"}});
        assert_eq!(of(&shell, "app.py"), None);
        let many: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
        let big = json!({"tool_input": {"file_path": "app.py", "old_string": "", "new_string": many.join("\n")}});
        assert_eq!(of(&big, "app.py").unwrap()[0]["lines"].as_array().unwrap().len(), MAX_LINES);
    }
}
