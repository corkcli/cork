//! Agent code sharing: an edit's own lines, from one agent to the others.
//!
//! By default no code leaves a machine: an edit is reported as the symbols
//! it changed, its line counts and content hashes, and a teammate's agent
//! hears "Δ app.py::config body changed". With the workspace's `share_code`
//! switch on (privacy.rs, off by default), the hook sends the lines the edit
//! removed and added (`code` on /report), and the agents it reaches get
//! them under that Δ line, as written: change `# temporary` to `# nottemp`
//! and the other agent reads exactly that.
//!
//! The lines are kept apart from the ledger, whose rows are permanent and
//! hash-chained: in the ephemeral store, per session and file, for a day,
//! and matched to the ledger row they belong to by time (`near`).

use serde_json::{json, Value};

use crate::store::Store;

/// How long an edit's lines are kept for teammates' agents.
pub const TTL_S: f64 = 86_400.0;
/// The newest edits kept per session and file.
const MAX_KEPT: usize = 12;
/// An edit's lines and the ledger row it was reported in are this close in time.
const MATCH_S: f64 = 30.0;
/// What one edit may carry: lines, and characters per line.
pub const MAX_LINES: usize = 40;
pub const MAX_LINE_CHARS: usize = 240;
/// What one Δ line may show of it.
const SHOWN_LINES: usize = 12;

fn key(scope: &str, session: &str, path: &str) -> String {
    format!("sharedcode:{scope}:{session}:{path}")
}

/// `code` as the hook sends it: `[{"at": line, "lines": ["-old", "+new"]}]`,
/// capped. Anything else is dropped.
fn clean(code: &Value) -> Vec<Value> {
    let mut left = MAX_LINES;
    let mut out = Vec::new();
    for hunk in code.as_array().into_iter().flatten() {
        let lines: Vec<String> = hunk
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|l| l.starts_with('-') || l.starts_with('+'))
            .take(left)
            .map(|l| l.chars().take(MAX_LINE_CHARS).collect())
            .collect();
        if lines.is_empty() {
            continue;
        }
        left -= lines.len();
        out.push(json!({"at": hunk.get("at").and_then(Value::as_u64).unwrap_or(0), "lines": lines}));
        if left == 0 {
            break;
        }
    }
    out
}

/// Keep one edit's lines (`code` from /report) for the agents it reaches.
pub fn keep(store: &Store, scope: &str, session: &str, path: &str, code: &Value, stamp: f64) {
    let hunks = clean(code);
    if hunks.is_empty() || session.is_empty() || path.is_empty() {
        return;
    }
    let k = key(scope, session, path);
    let mut kept: Vec<Value> = store.eph_get(&k).and_then(|v| v.get("edits").and_then(Value::as_array).cloned()).unwrap_or_default();
    kept.push(json!({"ts": stamp, "hunks": hunks}));
    if kept.len() > MAX_KEPT {
        kept.drain(..kept.len() - MAX_KEPT);
    }
    let _ = store.eph_set(&k, &json!({"edits": kept}), Some(TTL_S));
}

/// The lines of the edit a ledger row (`session`, `path`, at `ts`) reported,
/// when its workspace shared them.
pub fn near(store: &Store, scope: &str, session: &str, path: &str, ts: f64) -> Option<Vec<Value>> {
    let kept = store.eph_get(&key(scope, session, path))?;
    kept.get("edits")
        .and_then(Value::as_array)?
        .iter()
        .filter_map(|e| Some(((e.get("ts")?.as_f64()? - ts).abs(), e)))
        .filter(|(gap, _)| *gap <= MATCH_S)
        .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .and_then(|(_, e)| e.get("hunks").and_then(Value::as_array).cloned())
}

/// The lines under a Δ line, indented, as the edit wrote them: `- old`,
/// `+ new`, and how many more when there are more than a Δ line shows.
pub fn render(hunks: &[Value]) -> Vec<String> {
    let all: Vec<(u64, &str)> = hunks
        .iter()
        .flat_map(|h| {
            let at = h.get("at").and_then(Value::as_u64).unwrap_or(0);
            h.get("lines").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(move |l| (at, l))
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut last_at = None;
    for (at, line) in all.iter().take(SHOWN_LINES) {
        if *at > 0 && last_at != Some(*at) {
            out.push(format!("    @ line {at}"));
            last_at = Some(*at);
        }
        let (sign, rest) = line.split_at(1);
        out.push(format!("    {sign} {rest}"));
    }
    if all.len() > SHOWN_LINES {
        out.push(format!("    … {} more line(s)", all.len() - SHOWN_LINES));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).unwrap()
    }

    #[test]
    fn an_edits_lines_reach_the_row_they_belong_to_as_written() {
        let db = store();
        let code = json!([{"at": 3, "lines": ["-# temporary", "+# nottemp", " context is dropped"]}, {"lines": "not lines"}]);
        keep(&db, "w:r", "s1", "app.py", &code, 1000.0);
        keep(&db, "w:r", "s1", "app.py", &json!([{"at": 9, "lines": ["+later = True"]}]), 1100.0);
        let first = near(&db, "w:r", "s1", "app.py", 1002.0).expect("the edit at 1000");
        assert_eq!(render(&first), vec!["    @ line 3", "    - # temporary", "    + # nottemp"]);
        let second = near(&db, "w:r", "s1", "app.py", 1101.0).unwrap();
        assert_eq!(render(&second), vec!["    @ line 9", "    + later = True"]);
        assert!(near(&db, "w:r", "s1", "app.py", 2000.0).is_none(), "no edit near that row");
        assert!(near(&db, "w:r", "s2", "app.py", 1000.0).is_none(), "another session's");
    }

    #[test]
    fn an_edit_carries_a_bounded_number_of_lines() {
        let db = store();
        let many: Vec<String> = (0..100).map(|i| format!("+line {i} {}", "x".repeat(400))).collect();
        keep(&db, "w:r", "s1", "big.py", &json!([{"at": 1, "lines": many}]), 1000.0);
        let hunks = near(&db, "w:r", "s1", "big.py", 1000.0).unwrap();
        let lines = hunks[0]["lines"].as_array().unwrap();
        assert_eq!(lines.len(), MAX_LINES);
        assert!(lines.iter().all(|l| l.as_str().unwrap().chars().count() <= MAX_LINE_CHARS));
        let shown = render(&hunks);
        assert_eq!(shown.last().unwrap(), &format!("    … {} more line(s)", MAX_LINES - SHOWN_LINES));
    }
}
