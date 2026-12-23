//! Evals: what each person's agents' changes came to, area by area, and the
//! bar a repo sets before an agent may change an area. People read it in
//! `cork score` (their record) and `cork score team` (everyone's), and on
//! the dashboard's You page.
//!
//! A CTO lets a junior touch production once their record says so. Cork
//! already sees that record without asking the agent anything: every change
//! by name (the functions it touched, their hashes before and after), the
//! tests the hook saw run after it, whether anyone undid it, and whether the
//! agent went around a block. `scorecards` reads it off the ledger:
//!
//! - **changes**: writes that changed a function, by area;
//! - **undone**: those a later write put back (a function's hash returned to
//!   what it was before this change, within `UNDO_WINDOW_S`), by anyone. The
//!   later write's own "before" is not needed: the server keeps that per
//!   session, and a session that never saw the file has none;
//! - **tests**: runs the hook saw in the agent's shell, passed and failed;
//! - **blocks** and **overrode**: the times Cork stopped it, and those it
//!   went around (`block_outcome`, outcomes.rs).
//!
//! An area is the longest path prefix the repo's bar names, else the top
//! folder. Records are per person (all their agents), with each model's
//! own line beside it.
//!
//! The bar (`policy`, set by the repo's owner): per area, the changes there
//! a person's agents need, and the share of them that may have been undone.
//! `watch` (the default) holds nothing: it records each write the bar would
//! have held (`eval_would_hold`), and `scorecards` checks whether those were
//! undone more often than the rest, so the bar is shown to predict trouble
//! before it is trusted to stop anyone. `enforce` holds the write at the
//! gate and says why, with the numbers.

use std::collections::{BTreeMap, HashMap};

use serde_json::{json, Map, Value};

use crate::store::{now, Store};

/// A change put back within this long counts as undone.
pub const UNDO_WINDOW_S: f64 = 7.0 * 86_400.0;
/// How far back a record reaches.
pub const LOOKBACK_S: f64 = 90.0 * 86_400.0;
const POLICY_BUCKET: &str = "eval_policy";
/// Scorecards are read off the ledger at most this often per repo for the gate.
const CACHE_S: u64 = 300;

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Who a row's agent works for: the person, or "this machine" for the free
/// version's own agents, whose ids are per session (local.rs).
fn person(user: &str) -> String {
    if user.starts_with("agent-") { "this machine".to_string() } else { user.to_string() }
}

/// The area a path is in: the longest prefix the bar names, else its top
/// folder (`/` for a file at the root).
pub fn area_of(path: &str, named: &[String]) -> String {
    if let Some(area) = named.iter().filter(|a| path.starts_with(a.as_str())).max_by_key(|a| a.len()) {
        return area.clone();
    }
    match path.split_once('/') {
        Some((top, _)) => format!("{top}/"),
        None => "/".to_string(),
    }
}

// ------------------------------------------------------------------ policy

/// The repo's bar: `{"mode": "watch"|"enforce", "areas": {prefix: {"min_changes", "max_undone"}}}`.
pub fn policy(store: &Store, scope: &str) -> Value {
    store.kv_get(POLICY_BUCKET, scope).unwrap_or_else(|| json!({"mode": "watch", "areas": {}}))
}

fn named_areas(policy: &Value) -> Vec<String> {
    policy.get("areas").and_then(Value::as_object).map(|a| a.keys().cloned().collect()).unwrap_or_default()
}

/// Set the bar for one area (or take it off with `remove`), or the mode.
pub fn set_policy(store: &Store, scope: &str, body: &Value) -> Result<Value, String> {
    let mut current = policy(store, scope);
    if let Some(mode) = body.get("mode").and_then(Value::as_str).filter(|m| !m.is_empty()) {
        if !matches!(mode, "watch" | "enforce") {
            return Err("mode is watch or enforce".to_string());
        }
        current["mode"] = json!(mode);
    }
    let area = text(body, "area").trim().to_string();
    if !area.is_empty() {
        let area = if area == "/" || area.ends_with('/') || area.contains('.') { area } else { format!("{area}/") };
        let areas = current["areas"].as_object_mut().ok_or("a malformed bar")?;
        if body.get("remove").and_then(Value::as_bool) == Some(true) {
            areas.remove(&area);
        } else {
            let min_changes = body.get("min_changes").and_then(Value::as_u64).unwrap_or(10);
            let max_undone = body.get("max_undone").and_then(Value::as_f64).unwrap_or(0.1).clamp(0.0, 1.0);
            areas.insert(area, json!({"min_changes": min_changes, "max_undone": max_undone}));
        }
    }
    current["set"] = json!(now());
    let _ = store.kv_put(POLICY_BUCKET, scope, &current, now());
    store.eph_delete(&cache_key(scope));
    Ok(current)
}

// -------------------------------------------------------------- scorecards

#[derive(Default, Clone)]
struct Tally {
    changes: u64,
    undone: u64,
    tests_passed: u64,
    tests_failed: u64,
    overrode: u64,
    blocks: u64,
}

impl Tally {
    fn json(&self) -> Value {
        let kept = self.changes.saturating_sub(self.undone);
        json!({
            "changes": self.changes, "undone": self.undone, "kept": kept,
            "undone_share": if self.changes == 0 { 0.0 } else { self.undone as f64 / self.changes as f64 },
            "tests_passed": self.tests_passed, "tests_failed": self.tests_failed, "overrode": self.overrode, "blocks": self.blocks,
        })
    }
}

/// One function's change on a row: (symbol, before, after).
fn changed(row: &Value) -> Vec<(String, String, String)> {
    row.get("symbols_changed")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(s, d)| {
                    let h = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    (s.clone(), h("before"), h("after"))
                })
                .collect()
        })
        .unwrap_or_default()
}

struct Edit {
    ts: f64,
    user: String,
    session: String,
    model: String,
    path: String,
    changes: Vec<(String, String, String)>,
    undone: bool,
}

/// Every write that changed a function, with whether a later write put any
/// of those functions back within the window.
fn edits(store: &Store, scope: &str, since: f64) -> Vec<Edit> {
    let rows = store.ledger_since_kinds(scope, since, &["edit_reported"]);
    let mut out: Vec<Edit> = rows
        .iter()
        .filter_map(|row| {
            let p = &row.payload;
            // a write with no change events is the map learning the file
            // (a first sight), not a change
            let has_events = p.get("events").and_then(Value::as_array).is_some_and(|e| !e.is_empty());
            let real: Vec<_> = changed(p).into_iter().filter(|(_, before, after)| before != after).collect();
            (has_events && !real.is_empty()).then(|| Edit {
                ts: row.ts,
                user: text(p, "user"),
                session: text(p, "session"),
                model: text(p, "model"),
                path: text(p, "path"),
                changes: real,
                undone: false,
            })
        })
        .collect();
    out.sort_by(|a, b| a.ts.total_cmp(&b.ts));
    let mut by_path: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in out.iter().enumerate() {
        by_path.entry(e.path.clone()).or_default().push(i);
    }
    for indexes in by_path.values() {
        for (n, &i) in indexes.iter().enumerate() {
            let (ts, changes) = (out[i].ts, out[i].changes.clone());
            // undone: a later write returned one of these functions to the
            // hash it had before this change
            let undone = indexes[n + 1..].iter().take_while(|&&j| out[j].ts - ts <= UNDO_WINDOW_S).any(|&j| {
                out[j].changes.iter().any(|(s, _, after)| changes.iter().any(|(s0, b0, _)| s == s0 && !b0.is_empty() && after == b0))
            });
            out[i].undone = undone;
        }
    }
    out
}

/// Each person's record in this repo, overall, by area and by model; the
/// bar, and what watch mode would have held, with how that went.
pub fn scorecards(store: &Store, scope: &str) -> Value {
    let to = now();
    scorecards_between(store, scope, to - LOOKBACK_S, to)
}

/// The record of the changes made from `since` until `until` (a week, for
/// `cork score`'s weekly numbers). A change still counts as undone when
/// the write that put it back came after `until`.
pub fn scorecards_between(store: &Store, scope: &str, since: f64, until: f64) -> Value {
    let policy = policy(store, scope);
    let named = named_areas(&policy);
    let mut edits = edits(store, scope, since);
    edits.retain(|e| e.ts < until);
    // the model a session ran, from its writes
    let mut session_model: HashMap<String, String> = HashMap::new();
    for e in &edits {
        if !e.model.is_empty() {
            session_model.insert(e.session.clone(), e.model.clone());
        }
    }
    let mut people: BTreeMap<String, (Tally, BTreeMap<String, Tally>, BTreeMap<String, Tally>)> = BTreeMap::new();
    for e in &edits {
        let entry = people.entry(person(&e.user)).or_default();
        for tally in [&mut entry.0, entry.1.entry(area_of(&e.path, &named)).or_default(), entry.2.entry(if e.model.is_empty() { "unknown".into() } else { e.model.clone() }).or_default()] {
            tally.changes += 1;
            tally.undone += u64::from(e.undone);
        }
    }
    for row in store.ledger_since_kinds(scope, since, &["tests_run", "block_outcome"]) {
        if row.ts >= until {
            continue;
        }
        let p = &row.payload;
        let entry = people.entry(person(&text(p, "user"))).or_default();
        let model = session_model.get(&text(p, "session")).cloned().unwrap_or_else(|| "unknown".into());
        let (passed, failed, overrode, blocks) = match row.kind.as_str() {
            "tests_run" if p.get("ok").and_then(Value::as_bool) == Some(true) => (1, 0, 0, 0),
            "tests_run" => (0, 1, 0, 0),
            _ => (0, 0, u64::from(text(p, "outcome") == "overrode"), 1),
        };
        for tally in [&mut entry.0, entry.2.entry(model.clone()).or_default()] {
            tally.tests_passed += passed;
            tally.tests_failed += failed;
            tally.overrode += overrode;
            tally.blocks += blocks;
        }
    }
    let cards: Vec<Value> = people
        .iter()
        .map(|(who, (all, areas, models))| {
            let mut card = all.json();
            card["person"] = json!(who);
            card["areas"] = Value::Object(areas.iter().map(|(a, t)| (a.clone(), t.json())).collect::<Map<_, _>>());
            card["models"] = Value::Object(models.iter().map(|(m, t)| (m.clone(), t.json())).collect::<Map<_, _>>());
            card
        })
        .collect();
    json!({
        "people": cards, "policy": policy, "lookback_days": ((until - since) / 86_400.0).round(), "undo_window_days": UNDO_WINDOW_S / 86_400.0,
        "watch": watch_check(store, scope, since, &edits),
    })
}

/// Did the bar pick out trouble? Of the writes watch mode would have held,
/// how many of the changes they made were undone, against every other change.
fn watch_check(store: &Store, scope: &str, since: f64, edits: &[Edit]) -> Value {
    let holds = store.ledger_since_kinds(scope, since, &["eval_would_hold"]);
    let held: Vec<(String, String, f64)> = holds.iter().map(|r| (text(&r.payload, "session"), text(&r.payload, "path"), r.ts)).collect();
    let is_held = |e: &Edit| held.iter().any(|(s, p, ts)| *s == e.session && *p == e.path && e.ts >= *ts && e.ts - ts < 600.0);
    let (mut h_n, mut h_undone, mut o_n, mut o_undone) = (0u64, 0u64, 0u64, 0u64);
    for e in edits {
        if is_held(e) {
            h_n += 1;
            h_undone += u64::from(e.undone);
        } else {
            o_n += 1;
            o_undone += u64::from(e.undone);
        }
    }
    let share = |u: u64, n: u64| if n == 0 { Value::Null } else { json!(u as f64 / n as f64) };
    json!({
        "would_have_held": holds.len(), "held_changes": h_n, "held_undone": h_undone, "held_undone_share": share(h_undone, h_n),
        "other_changes": o_n, "other_undone_share": share(o_undone, o_n),
        "recent": holds.iter().rev().take(10).map(|r| json!({"ts": r.ts, "person": person(&text(&r.payload, "user")), "path": text(&r.payload, "path"), "area": text(&r.payload, "area"), "why": text(&r.payload, "why")})).collect::<Vec<_>>(),
    })
}

fn cache_key(scope: &str) -> String {
    format!("evals:{scope}")
}

/// Scorecards for the gate: read off the ledger at most every `CACHE_S`.
fn cached(store: &Store, scope: &str) -> Value {
    if let Some(hit) = store.eph_get(&cache_key(scope)) {
        return hit;
    }
    let fresh = scorecards(store, scope);
    let _ = store.eph_set(&cache_key(scope), &fresh, Some(CACHE_S as f64));
    fresh
}

// -------------------------------------------------------------------- gate

/// The bar's word on a write: None when the repo sets none for the path's
/// area, or this person's agents meet it. Below it: in `watch`, the write
/// is recorded as one the bar would have held, once per session and area,
/// and goes ahead (None); in `enforce`, the reason it is held.
pub fn gate_check(store: &Store, scope: &str, user: &str, session: &str, path: &str) -> Option<String> {
    let policy = store.kv_get(POLICY_BUCKET, scope)?;
    let named = named_areas(&policy);
    let area = area_of(path, &named);
    let rule = policy.get("areas")?.get(&area)?;
    let min_changes = rule.get("min_changes").and_then(Value::as_u64).unwrap_or(0);
    let max_undone = rule.get("max_undone").and_then(Value::as_f64).unwrap_or(1.0);
    let who = person(user);
    let cards = cached(store, scope);
    let record = cards
        .get("people")
        .and_then(Value::as_array)
        .and_then(|people| people.iter().find(|c| text(c, "person") == who))
        .and_then(|c| c.get("areas").and_then(|a| a.get(&area)).cloned())
        .unwrap_or_else(|| Tally::default().json());
    let changes = record.get("changes").and_then(Value::as_u64).unwrap_or(0);
    let undone = record.get("undone").and_then(Value::as_u64).unwrap_or(0);
    let share = record.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0);
    if changes >= min_changes && share <= max_undone {
        return None;
    }
    let why = format!(
        "this repo asks for a record in {area} before an agent changes it: at least {min_changes} change(s) there with at most {:.0}% undone. \
{who}'s agents have {changes} there, {undone} undone ({:.0}%).",
        max_undone * 100.0, share * 100.0
    );
    if text(&policy, "mode") == "enforce" {
        return Some(format!(
            "Cork score: {why} Leave {path} as it is and tell the person: they can make this change themselves, or the repo's owner can lower the bar (cork score require)."
        ));
    }
    let once = format!("evalhold:{scope}:{session}:{area}");
    if store.eph_get(&once).is_none() {
        let _ = store.eph_set(&once, &json!(1), Some(86_400.0));
        let _ = store.ledger_append(scope, "eval_would_hold", &json!({"user": user, "session": session, "path": path, "area": area, "why": why}), now());
    }
    None
}

/// A test run the hook saw in an agent's shell, kept for its record.
pub fn note_tests(store: &Store, scope: &str, user: &str, session: &str, ok: bool) {
    let _ = store.ledger_append(scope, "tests_run", &json!({"user": user, "session": session, "ok": ok}), now());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(store: &Store, user: &str, session: &str, path: &str, sym: &str, before: &str, after: &str, ts: f64) {
        let _ = store.ledger_append_raw(
            "w:r", "edit_reported",
            &json!({"user": user, "session": session, "path": path, "model": "opus",
                    "symbols_changed": {sym: {"before": if before.is_empty() { Value::Null } else { json!(before) }, "after": after}},
                    "events": if before.is_empty() && sym == "render" { json!([]) } else { json!([{"kind": "modified", "symbol": sym}]) }}),
            ts,
        );
    }

    #[test]
    fn a_change_put_back_is_undone_and_areas_follow_the_bar() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let t = now() - 3600.0;
        edit(&store, "joe@x", "s1", "db/migrations/001.sql", "up", "h0", "h1", t);
        edit(&store, "ann@x", "s2", "db/migrations/001.sql", "up", "", "h0", t + 60.0); // ann puts it back, from a session that never saw it
        edit(&store, "joe@x", "s1", "web/app.ts", "render", "r0", "r1", t + 120.0);
        edit(&store, "joe@x", "s1", "web/app.ts", "render", "", "r1", t + 130.0); // first sight: not a change
        note_tests(&store, "w:r", "joe@x", "s1", true);
        for outcome in ["adapted", "overrode", "waited"] {
            let _ = store.ledger_append_raw("w:r", "block_outcome", &json!({"user": "joe@x", "session": "s1", "outcome": outcome}), t + 200.0);
        }
        let _ = set_policy(&store, "w:r", &json!({"area": "db/migrations", "min_changes": 3, "max_undone": 0.2}));
        let cards = scorecards(&store, "w:r");
        let joe = cards["people"].as_array().unwrap().iter().find(|c| c["person"] == "joe@x").unwrap().clone();
        assert_eq!((joe["changes"].as_u64(), joe["undone"].as_u64(), joe["tests_passed"].as_u64()), (Some(2), Some(1), Some(1)));
        assert_eq!((joe["blocks"].as_u64(), joe["overrode"].as_u64()), (Some(3), Some(1)), "every block, and the one gone around");
        assert_eq!(joe["areas"]["db/migrations/"]["undone"], json!(1), "the bar's prefix is the area");
        assert_eq!(joe["areas"]["web/"]["changes"], json!(1), "else the top folder");
        assert_eq!(joe["models"]["opus"]["changes"], json!(2));
        let ann = cards["people"].as_array().unwrap().iter().find(|c| c["person"] == "ann@x").unwrap().clone();
        assert_eq!((ann["changes"].as_u64(), ann["undone"].as_u64()), (Some(1), Some(0)), "putting a change back is a change, not having one's own undone");
    }

    #[test]
    fn a_week_counts_its_own_changes_and_an_undo_that_came_after_it() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let t = now() - 10.0 * 86_400.0;
        edit(&store, "joe@x", "s1", "api/a.rs", "f", "h0", "h1", t);
        edit(&store, "joe@x", "s1", "api/a.rs", "g", "g0", "g1", t + 3.0 * 86_400.0);
        // ann puts joe's first change back after the week ends
        edit(&store, "ann@x", "s2", "api/a.rs", "f", "", "h0", t + 2.0 * 86_400.0);
        let week = scorecards_between(&store, "w:r", t - 1.0, t + 86_400.0);
        let joe = week["people"].as_array().unwrap().iter().find(|c| c["person"] == "joe@x").unwrap().clone();
        assert_eq!((joe["changes"].as_u64(), joe["undone"].as_u64()), (Some(1), Some(1)), "{week}");
        assert!(week["people"].as_array().unwrap().iter().all(|c| c["person"] != "ann@x"), "ann's change came after the week");
        assert_eq!(week["lookback_days"], json!(1.0));
    }

    #[test]
    fn watch_records_what_the_bar_would_hold_and_enforce_holds_it() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        assert_eq!(gate_check(&store, "w:r", "joe@x", "s1", "db/migrations/002.sql"), None, "no bar, no word");
        let _ = set_policy(&store, "w:r", &json!({"area": "db/migrations/", "min_changes": 5}));
        assert_eq!(gate_check(&store, "w:r", "joe@x", "s1", "db/migrations/002.sql"), None, "watch holds nothing");
        assert_eq!(gate_check(&store, "w:r", "joe@x", "s1", "db/migrations/003.sql"), None);
        let held = store.ledger_since_kinds("w:r", 0.0, &["eval_would_hold"]);
        assert_eq!(held.len(), 1, "once per session and area");
        assert!(text(&held[0].payload, "why").contains("0 there"));
        assert_eq!(gate_check(&store, "w:r", "joe@x", "s1", "web/app.ts"), None, "an area with no bar");
        let _ = set_policy(&store, "w:r", &json!({"mode": "enforce"}));
        let reason = gate_check(&store, "w:r", "joe@x", "s1", "db/migrations/002.sql").unwrap();
        assert!(reason.starts_with("Cork score:") && reason.contains("at least 5"), "{reason}");
        assert!(set_policy(&store, "w:r", &json!({"mode": "yolo"})).is_err());
    }
}
