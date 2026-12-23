//! A person's Cork score over time, and the sheet their own agent wrote
//! about how they work. The dashboard's alone, beside habits.rs.
//!
//! `cork score` reads a machine's Claude Code and Codex transcripts and
//! scores each finished ISO week on five axes (hooks' score.rs `AXES`). A
//! machine sends each week's numbers once it is over (`POST
//! /api/me/score/week`): the axes, the session count and the counts each
//! axis came from, never a prompt, a path or code. A person on several
//! machines gets one line per week, each axis averaged over the machines by
//! their sessions.
//!
//! The sheet is what `cork score --write` had the person's own agent write
//! from their score and transcripts, on their machine. It reaches Cork only
//! when they put it there (`PUT /api/me/score/sheet`), and only they see it
//! until they share it; a shared sheet is read by the people in their
//! workspaces (`GET /api/workspaces/{id}/score-sheets`).
//!
//! A move is an axis that went up or down by [`MOVE`] points from one week
//! to the next, both weeks with at least [`MIN_SESSIONS`] sessions: the
//! You page shows it and the Monday report card says it.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde_json::{json, Map, Value};

use crate::store::Store;
use crate::waste::{week_label, week_start};
use crate::App;

/// uid -> `{machines: {id: {name, at, weeks: {monday: week}}}, sheet}`.
pub const BUCKET: &str = "score";
/// The axes, in the order `cork score` shows them.
pub const AXES: [&str; 5] = ["Steering", "Execution", "Engineering", "Planning", "Coordination"];
/// Points an axis moves, week to week, to count as a move.
pub const MOVE: f64 = 10.0;
/// A week with fewer sessions than this is shown, never compared.
pub const MIN_SESSIONS: u64 = 3;
/// Weeks kept per machine, and shown.
const KEEP_WEEKS: i64 = 53;
const SHOW_WEEKS: i64 = 12;
/// A sheet is a page, not a document.
const SHEET_MAX: usize = 16_000;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn record(store: &Store, uid: &str) -> Value {
    store.kv_get(BUCKET, uid).unwrap_or_else(|| json!({"machines": {}}))
}

fn monday_of(key: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(key, "%Y-%m-%d").ok()
}

/// One week as a machine sends it, kept to the numbers: the score, the
/// sessions, each axis's score (null when it had no inputs), the counts it
/// came from, and the growth edge's tips.
fn clean_week(week: &Value) -> Value {
    let score = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 100.0).round());
    let mut axes = Map::new();
    let mut from = Map::new();
    for axis in AXES {
        axes.insert(axis.into(), json!(score(week.pointer(&format!("/axes/{axis}")))));
        let said: String = week.pointer(&format!("/from/{axis}")).and_then(Value::as_str).unwrap_or("").chars().take(300).collect();
        if !said.is_empty() {
            from.insert(axis.into(), json!(said));
        }
    }
    let edge: Vec<Value> = week.get("edge").and_then(Value::as_array).into_iter().flatten().take(3)
        .filter(|e| AXES.contains(&text(e, "axis")))
        .map(|e| json!({"axis": text(e, "axis"), "tip": text(e, "tip").chars().take(300).collect::<String>()}))
        .collect();
    json!({
        "score": score(week.get("score")),
        "sessions": week.get("sessions").and_then(Value::as_u64).unwrap_or(0),
        "axes": axes, "from": from, "edge": edge,
    })
}

/// Keep a machine's weeks: `{monday: week}` for finished weeks within the
/// last year. Returns how many were kept.
pub fn save_weeks(store: &Store, uid: &str, body: &Value, now: f64) -> Result<usize, String> {
    let machine: String = text(body, "machine").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    if machine.is_empty() {
        return Err("send the machine's id".into());
    }
    let weeks = body.get("weeks").and_then(Value::as_object).ok_or("send weeks: {monday: week}")?;
    let current = week_start(now);
    let oldest = current - Duration::weeks(KEEP_WEEKS);
    let mut rec = record(store, uid);
    let entry = &mut rec["machines"][&machine];
    if !entry.is_object() {
        *entry = json!({"weeks": {}});
    }
    entry["name"] = json!(text(body, "name").chars().take(80).collect::<String>());
    entry["at"] = json!(now);
    let mut kept = 0;
    for (key, week) in weeks {
        // a monday, finished, within the year
        let Some(monday) = monday_of(key) else { continue };
        if monday >= current || monday < oldest || monday.weekday() != Weekday::Mon {
            continue;
        }
        entry["weeks"][key] = clean_week(week);
        kept += 1;
    }
    if let Some(map) = entry["weeks"].as_object_mut() {
        map.retain(|k, _| monday_of(k).is_some_and(|m| m >= oldest));
    }
    let _ = store.kv_put(BUCKET, uid, &rec, now);
    Ok(kept)
}

/// The person's weeks, every machine's together: each axis averaged over
/// the machines that scored it, by their sessions.
fn combined(rec: &Value) -> BTreeMap<NaiveDate, Value> {
    let mut by_week: BTreeMap<NaiveDate, Vec<&Value>> = BTreeMap::new();
    for machine in rec.get("machines").and_then(Value::as_object).into_iter().flat_map(|m| m.values()) {
        for (key, week) in machine.get("weeks").and_then(Value::as_object).into_iter().flatten() {
            if let Some(monday) = monday_of(key) {
                by_week.entry(monday).or_default().push(week);
            }
        }
    }
    by_week
        .into_iter()
        .map(|(monday, weeks)| {
            let sessions: u64 = weeks.iter().map(|w| w.get("sessions").and_then(Value::as_u64).unwrap_or(0)).sum();
            let mut axes = Map::new();
            for axis in AXES {
                let (mut sum, mut weight) = (0.0, 0.0);
                for w in &weeks {
                    if let Some(s) = w.pointer(&format!("/axes/{axis}")).and_then(Value::as_f64) {
                        let n = w.get("sessions").and_then(Value::as_u64).unwrap_or(0).max(1) as f64;
                        sum += s * n;
                        weight += n;
                    }
                }
                axes.insert(axis.into(), if weight > 0.0 { json!((sum / weight).round()) } else { Value::Null });
            }
            let scored: Vec<f64> = axes.values().filter_map(Value::as_f64).collect();
            let score = (!scored.is_empty()).then(|| (scored.iter().sum::<f64>() / scored.len() as f64).round());
            // the counts and tips of the machine with the most sessions
            let busiest = weeks.iter().max_by_key(|w| w.get("sessions").and_then(Value::as_u64).unwrap_or(0));
            let week = json!({
                "week": monday.format("%Y-%m-%d").to_string(), "label": week_label(monday),
                "score": score, "sessions": sessions, "axes": axes,
                "from": busiest.and_then(|w| w.get("from")).cloned().unwrap_or(json!({})),
                "edge": busiest.and_then(|w| w.get("edge")).cloned().unwrap_or(json!([])),
            });
            (monday, week)
        })
        .collect()
}

/// The axes that moved by [`MOVE`] or more from `prev` to `last`, biggest
/// first; none unless both weeks had [`MIN_SESSIONS`].
pub fn moves(last: &Value, prev: &Value) -> Vec<Value> {
    let enough = |w: &Value| w.get("sessions").and_then(Value::as_u64).unwrap_or(0) >= MIN_SESSIONS;
    if !enough(last) || !enough(prev) {
        return Vec::new();
    }
    let mut out: Vec<Value> = AXES
        .iter()
        .filter_map(|axis| {
            let to = last.pointer(&format!("/axes/{axis}"))?.as_f64()?;
            let from = prev.pointer(&format!("/axes/{axis}"))?.as_f64()?;
            let change = (to - from).round();
            (change.abs() >= MOVE).then(|| {
                json!({"axis": axis, "from": from, "to": to, "change": change,
                       "line": format!("{axis} {} {}", if change > 0.0 { "up" } else { "down" }, change.abs()),
                       "why": text(&last["from"], axis)})
            })
        })
        .collect();
    out.sort_by(|a, b| b["change"].as_f64().unwrap_or(0.0).abs().total_cmp(&a["change"].as_f64().unwrap_or(0.0).abs()));
    out
}

/// The sheet as the dashboard shows it.
fn sheet_json(rec: &Value) -> Value {
    match rec.get("sheet").filter(|s| !text(s, "markdown").is_empty()) {
        Some(sheet) => json!({
            "markdown": text(sheet, "markdown"), "at": sheet.get("at").cloned().unwrap_or(Value::Null),
            "agent": text(sheet, "agent"), "score": sheet.get("score").cloned().unwrap_or(Value::Null),
            "sessions": sheet.get("sessions").cloned().unwrap_or(Value::Null),
            "shared": sheet.get("shared").and_then(Value::as_bool).unwrap_or(false),
        }),
        None => Value::Null,
    }
}

/// A person's score for the You page: the last weeks, oldest first; the
/// last finished week with its moves against the week before; their sheet.
pub fn view(store: &Store, uid: &str, now: f64) -> Value {
    let rec = record(store, uid);
    let weeks = combined(&rec);
    let current = week_start(now);
    let shown: Vec<Value> = weeks.range(current - Duration::weeks(SHOW_WEEKS)..current).map(|(_, w)| w.clone()).collect();
    let last = weeks.get(&(current - Duration::weeks(1))).cloned();
    let prev = weeks.get(&(current - Duration::weeks(2))).cloned();
    let moved = match (&last, &prev) {
        (Some(l), Some(p)) => moves(l, p),
        _ => Vec::new(),
    };
    json!({
        "weeks": shown,
        "last": last,
        "prev": prev,
        "moves": moved,
        "latest": weeks.values().next_back().cloned(),
        "machines": rec.get("machines").and_then(Value::as_object).map(|m| m.len()).unwrap_or(0),
        "sheet": sheet_json(&rec),
        "min_sessions": MIN_SESSIONS,
        "move": MOVE,
    })
}

/// The Monday report card's line on the score: last week's, against the
/// week before, and what moved. None when last week was not scored.
pub fn digest_line(store: &Store, uid: &str, at: f64) -> Option<String> {
    let v = view(store, uid, at);
    let score = v.pointer("/last/score").and_then(Value::as_f64)?;
    let before = v.pointer("/prev/score").and_then(Value::as_f64)
        .filter(|_| v.pointer("/prev/sessions").and_then(Value::as_u64).unwrap_or(0) >= MIN_SESSIONS);
    let change = match before {
        Some(b) if (score - b).round() != 0.0 => format!(" ({}{})", if score > b { "+" } else { "-" }, (score - b).abs().round()),
        _ => String::new(),
    };
    let moved: Vec<String> = v["moves"].as_array().into_iter().flatten().take(3).map(|m| text(m, "line").to_string()).collect();
    let moved = if moved.is_empty() { String::new() } else { format!(": {}", moved.join(", ")) };
    Some(format!("Your Cork score: {score}{change}{moved}."))
}

/// Put the sheet on Cork, replace it, or share it or not: `{markdown?,
/// agent?, score?, sessions?, shared?}`. A new sheet keeps whether the
/// last one was shared.
pub fn save_sheet(store: &Store, uid: &str, body: &Value, now: f64) -> Result<Value, String> {
    let mut rec = record(store, uid);
    let markdown = text(body, "markdown").trim();
    if !markdown.is_empty() {
        if markdown.len() > SHEET_MAX {
            return Err(format!("a sheet is at most {SHEET_MAX} characters"));
        }
        let shared = rec.pointer("/sheet/shared").and_then(Value::as_bool).unwrap_or(false);
        rec["sheet"] = json!({
            "markdown": markdown, "at": now, "agent": text(body, "agent").chars().take(40).collect::<String>(),
            "score": body.get("score").and_then(Value::as_f64), "sessions": body.get("sessions").and_then(Value::as_u64),
            "shared": shared,
        });
    } else if sheet_json(&rec).is_null() {
        return Err("no sheet yet: cork score --write writes one".into());
    }
    if let Some(shared) = body.get("shared").and_then(Value::as_bool) {
        rec["sheet"]["shared"] = json!(shared);
    }
    let _ = store.kv_put(BUCKET, uid, &rec, now);
    Ok(sheet_json(&rec))
}

pub fn delete_sheet(store: &Store, uid: &str, now: f64) {
    let mut rec = record(store, uid);
    if let Some(map) = rec.as_object_mut() {
        map.remove("sheet");
    }
    let _ = store.kv_put(BUCKET, uid, &rec, now);
}

/// The sheets a workspace's members shared, newest first.
pub fn shared_sheets(store: &Store, workspace: &str) -> Vec<Value> {
    let mut out: Vec<Value> = crate::workspaces::members(store, workspace)
        .iter()
        .filter_map(|m| {
            let uid = crate::text(m, "uid");
            let sheet = sheet_json(&record(store, &uid));
            (sheet.get("shared").and_then(Value::as_bool) == Some(true)).then(|| {
                let email = crate::text(m, "email");
                let label = if email.is_empty() { uid.clone() } else { email };
                json!({"who": {"uid": uid, "label": label, "name": crate::text(m, "name")}, "sheet": sheet})
            })
        })
        .collect();
    out.sort_by(|a, b| b.pointer("/sheet/at").and_then(Value::as_f64).unwrap_or(0.0).total_cmp(&a.pointer("/sheet/at").and_then(Value::as_f64).unwrap_or(0.0)));
    out
}

// ----------------------------------------------------------------- routes

fn refuse(status: StatusCode, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": error})))
}

fn uid_of(app: &App, headers: &HeaderMap, now: f64) -> Option<String> {
    app.dashboard_auth.principal_of(&app.store, headers, "", now).map(|p| p.uid).filter(|u| !u.is_empty())
}

/// GET /api/me/score: the caller's weeks, moves and sheet.
pub async fn api_score(State(app): State<Arc<App>>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some(uid) = uid_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    (StatusCode::OK, Json(view(&app.store, &uid, now)))
}

/// POST /api/me/score/week {machine, name, weeks: {monday: week}}: a
/// machine's finished weeks, numbers only.
pub async fn api_save_weeks(State(app): State<Arc<App>>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some(uid) = uid_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    match save_weeks(&app.store, &uid, &body, now) {
        Ok(kept) => (StatusCode::OK, Json(json!({"ok": true, "kept": kept}))),
        Err(why) => refuse(StatusCode::BAD_REQUEST, &why),
    }
}

/// PUT /api/me/score/sheet {markdown?, agent?, score?, sessions?, shared?};
/// DELETE takes it off Cork.
pub async fn api_save_sheet(State(app): State<Arc<App>>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some(uid) = uid_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    match save_sheet(&app.store, &uid, &body, now) {
        Ok(sheet) => (StatusCode::OK, Json(json!({"ok": true, "sheet": sheet}))),
        Err(why) => refuse(StatusCode::BAD_REQUEST, &why),
    }
}

pub async fn api_delete_sheet(State(app): State<Arc<App>>, headers: HeaderMap) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some(uid) = uid_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    delete_sheet(&app.store, &uid, now);
    (StatusCode::OK, Json(json!({"ok": true})))
}

/// GET /api/workspaces/{id}/score-sheets: the sheets its members shared.
pub async fn api_shared_sheets(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let principal = app.dashboard_auth.principal_of(&app.store, &headers, "", now);
    let auth = match crate::auth::workspace_auth(&app.store, principal, &workspace_id) {
        Ok(auth) => auth,
        Err((status, body)) => return (StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN), Json(body)),
    };
    (StatusCode::OK, Json(json!({"sheets": shared_sheets(&app.store, &auth.workspace)})))
}

/// GET /api/workspaces/{id}/evals?repo=…: every person's record in the
/// repo, the bar and what watch mode would have held (`cork score team`).
pub async fn api_evals(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap, Query(query): Query<Value>,
) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let repo = text(&query, "repo").trim().to_string();
    if repo.is_empty() {
        return refuse(StatusCode::BAD_REQUEST, "pass ?repo=");
    }
    let principal = app.dashboard_auth.principal_of(&app.store, &headers, "", now);
    let auth = match crate::auth::repo_auth(&app.store, principal, &workspace_id, &repo) {
        Ok(auth) => auth,
        Err((status, body)) => return (StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN), Json(body)),
    };
    let scope = app.aliases.scope_for(&auth.workspace, &repo);
    let mut out = crate::evals::scorecards(&app.store, &scope);
    out["repo"] = json!(repo);
    out["me"] = json!(auth.user_id);
    (StatusCode::OK, Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn week(score: f64, sessions: u64, steering: f64) -> Value {
        json!({"score": score, "sessions": sessions,
               "axes": {"Steering": steering, "Execution": 70, "Engineering": 60, "Planning": null, "Coordination": 80},
               "from": {"Steering": "60% of first prompts had 12+ words"}, "edge": [{"axis": "Planning", "tip": "plan mode"}]})
    }

    fn monday(now: f64, back: i64) -> String {
        (week_start(now) - Duration::weeks(back)).format("%Y-%m-%d").to_string()
    }

    #[test]
    fn a_week_is_kept_once_it_is_over_and_two_machines_average_by_sessions() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = crate::store::now();
        let (last, prev, this) = (monday(now, 1), monday(now, 2), monday(now, 0));
        let body = json!({"machine": "m1", "name": "laptop", "weeks": {
            last.clone(): week(70.0, 9, 70.0), prev.clone(): week(60.0, 4, 50.0), this: week(10.0, 1, 10.0), "2026-13-99": week(1.0, 1, 1.0)}});
        assert_eq!(save_weeks(&store, "u1", &body, now), Ok(2), "this week is not over, and a bad date is no week");
        let other = json!({"machine": "m2", "weeks": {last.clone(): week(40.0, 3, 30.0)}});
        assert_eq!(save_weeks(&store, "u1", &other, now), Ok(1));
        let v = view(&store, "u1", now);
        assert_eq!(v["last"]["sessions"], json!(12));
        // (70*9 + 30*3) / 12 = 60
        assert_eq!(v["last"]["axes"]["Steering"], json!(60.0));
        assert_eq!(v["last"]["axes"]["Planning"], Value::Null, "an axis nobody scored stays unscored");
        assert_eq!(v["weeks"].as_array().unwrap().len(), 2);
        assert_eq!(v["machines"], json!(2));
        // Steering 50 -> 60: a move
        let moved = v["moves"].as_array().unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0]["line"], json!("Steering up 10"));
        let line = digest_line(&store, "u1", now).unwrap();
        assert!(line.starts_with("Your Cork score: ") && line.contains("Steering up 10"), "{line}");
        assert!(save_weeks(&store, "u1", &json!({"weeks": {}}), now).is_err(), "a machine says which it is");
    }

    #[test]
    fn a_thin_week_is_never_compared() {
        let thin = week(50.0, 2, 20.0);
        let full = week(70.0, 8, 70.0);
        assert!(moves(&full, &thin).is_empty());
        assert_eq!(moves(&full, &week(55.0, 5, 40.0)).len(), 1);
    }

    #[test]
    fn a_sheet_is_private_until_shared_and_a_new_one_keeps_the_choice() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = crate::store::now();
        assert!(save_sheet(&store, "u1", &json!({"shared": true}), now).is_err(), "nothing to share yet");
        let sheet = save_sheet(&store, "u1", &json!({"markdown": "# How Ann works", "agent": "Claude Code", "score": 71}), now).unwrap();
        assert_eq!(sheet["shared"], json!(false));
        store.kv_put("member", "ws/u1", &json!({"uid": "u1", "email": "ann@x.dev", "role": "member", "repos": "*"}), 0.0).unwrap();
        assert!(shared_sheets(&store, "ws").is_empty(), "private until shared");
        save_sheet(&store, "u1", &json!({"shared": true}), now).unwrap();
        let shared = shared_sheets(&store, "ws");
        assert_eq!((shared.len(), shared[0]["who"]["label"].clone()), (1, json!("ann@x.dev")));
        let again = save_sheet(&store, "u1", &json!({"markdown": "# How Ann works now"}), now + 1.0).unwrap();
        assert_eq!(again["shared"], json!(true), "rewriting it keeps it shared");
        assert!(save_sheet(&store, "u1", &json!({"markdown": "x".repeat(SHEET_MAX + 1)}), now).is_err());
        delete_sheet(&store, "u1", now);
        assert_eq!(view(&store, "u1", now)["sheet"], Value::Null);
    }
}
