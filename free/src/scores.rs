//! A person's Cork eval over time, and the sheet their own agent wrote
//! about how they work. The dashboard's alone, beside habits.rs.
//!
//! `cork eval` reads a machine's Claude Code and Codex transcripts and
//! scores each finished ISO week on five axes (hooks' score.rs `AXES`). A
//! machine sends each week's numbers once it is over (`POST
//! /api/me/score/week`): the axes, the session count and the counts each
//! axis came from, never a prompt, a path or code. A person on several
//! machines gets one line per week, each axis averaged over the machines by
//! their sessions.
//!
//! The sheet is what `cork eval --write` had the person's own agent write
//! from their score and transcripts, on their machine. It reaches Cork only
//! when they put it there (`PUT /api/me/score/sheet`), and only they see it
//! until they share it; a shared sheet is read by the people in their
//! workspaces (`GET /api/workspaces/{id}/score-sheets`).
//!
//! With the sheet comes how to work the way the person does: general rules
//! anyone can follow in any codebase, in the imperative, each with its
//! evidence ("Say what done looks like and how to check it before any work
//! starts [corrected 6 times]"). Cork hands them to the person's own
//! sessions, and to their teammates' once shared, at every session start,
//! with what to do with them: work by them, and coach the person to ask the
//! way they say ([`ways_for`]).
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
/// The axes, in the order `cork eval` shows them.
pub const AXES: [&str; 5] = ["Steering", "Execution", "Engineering", "Planning", "Coordination"];
/// Points an axis moves, week to week, to count as a move.
pub const MOVE: f64 = 10.0;
/// A week with fewer sessions than this is shown, never compared.
pub const MIN_SESSIONS: u64 = 3;
/// Weeks kept per machine, and shown.
const KEEP_WEEKS: i64 = 53;
const SHOW_WEEKS: i64 = 12;
/// A sheet is a page, not a document; so are its rules.
const SHEET_MAX: usize = 16_000;
/// The rules a session start hears, at most, from everyone together.
const WAYS_LINES: usize = 30;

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

/// A person's score for the You page: the last weeks, oldest first; the
/// last finished week with its moves against the week before; their saved
/// evals, newest first (`sheet`: the newest).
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
        "evals": evals_of(&rec).iter().map(|(key, e)| eval_json(store, key, e)).collect::<Vec<_>>(),
        "sheet": evals_of(&rec).first().map(|(key, e)| eval_json(store, key, e)).unwrap_or(Value::Null),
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
    Some(format!("Your Cork eval: {score}{change}{moved}."))
}

/// Where a saved eval holds: one `server`, or one `repo` in a server. One
/// eval per place: saving there again replaces it (and keeps whether it was
/// shared and what it is for).
fn scope_key(kind: &str, workspace: &str, repo: &str) -> String {
    match kind {
        "repo" => format!("repo:{workspace}:{}", repo_key(repo)),
        _ => format!("server:{workspace}"),
    }
}

/// A repo as evals compare it: `github.com/acme/api`, whatever its spelling.
fn repo_key(repo: &str) -> String {
    let r = repo.trim().to_ascii_lowercase();
    let r = r.split('#').next().unwrap_or(&r).trim_end_matches('/').trim_end_matches(".git");
    r.strip_prefix("https://").or_else(|| r.strip_prefix("http://")).unwrap_or(r).to_string()
}

/// A person's saved evals, by place, newest first.
fn evals_of(rec: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = rec.get("evals").and_then(Value::as_object).into_iter().flatten()
        .filter(|(_, e)| !text(e, "markdown").is_empty())
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect();
    out.sort_by(|a, b| b.1.get("at").and_then(Value::as_f64).unwrap_or(0.0).total_cmp(&a.1.get("at").and_then(Value::as_f64).unwrap_or(0.0)));
    out
}

/// A saved eval as the dashboard shows it, with where it holds.
fn eval_json(store: &Store, key: &str, e: &Value) -> Value {
    let kind = if text(e, "kind") == "repo" { "repo" } else { "server" };
    let workspace = text(e, "workspace");
    let workspace_name = crate::workspaces::get(store, workspace).map(|w| crate::text(&w, "name")).unwrap_or_default();
    json!({
        "key": key,
        "markdown": text(e, "markdown"), "context": text(e, "context"), "description": text(e, "description"),
        "at": e.get("at").cloned().unwrap_or(Value::Null), "agent": text(e, "agent"),
        "score": e.get("score").cloned().unwrap_or(Value::Null), "sessions": e.get("sessions").cloned().unwrap_or(Value::Null),
        "shared": e.get("shared").and_then(Value::as_bool).unwrap_or(false),
        "scope": {"kind": kind, "workspace": workspace, "workspace_name": workspace_name, "repo": text(e, "repo")},
    })
}

/// Where a save goes, from `{server?, repo?}`: a server by its id or its
/// name among the person's, else the one their credential is for (else
/// their only one); with a repo, that repo in the server named, else in
/// theirs that has it (the credential's own first).
fn resolve_scope(store: &Store, uid: &str, bound: &str, body: &Value) -> Result<(String, String, String), String> {
    let (server, repo) = (text(body, "server").trim(), text(body, "repo").trim());
    let mine = crate::workspaces::list_for(store, uid);
    let names = || mine.iter().map(|w| crate::text(w, "name")).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", ");
    if server.is_empty() && repo.is_empty() {
        let only = (mine.len() == 1).then(|| crate::text(&mine[0], "id"));
        let workspace = Some(bound.to_string()).filter(|b| !b.is_empty()).or(only)
            .ok_or_else(|| format!("say which server it is for with --server (yours: {})", names()))?;
        return Ok(("server".into(), workspace, String::new()));
    }
    let named = |w: &Value| crate::text(w, "id") == server || crate::text(w, "name").eq_ignore_ascii_case(server);
    let workspace = if server.is_empty() {
        None
    } else {
        match mine.iter().find(|w| named(w)) {
            Some(w) => Some(crate::text(w, "id")),
            None => return Err(format!("no server of yours is called {server} (yours: {})", names())),
        }
    };
    if repo.is_empty() {
        return Ok(("server".into(), workspace.unwrap_or_default(), String::new()));
    }
    let has = |ws: &str| crate::workspaces::repos(store, ws, false).iter().any(|r| repo_key(r) == repo_key(repo));
    let workspace = match workspace {
        Some(ws) => ws,
        None => {
            let mut ids: Vec<String> = mine.iter().map(|w| crate::text(w, "id")).collect();
            ids.sort_by_key(|id| id != bound);
            ids.iter().find(|ws| has(ws)).cloned().or_else(|| Some(bound.to_string()).filter(|b| !b.is_empty()))
                .ok_or_else(|| format!("{repo} is in none of your servers: name one with --server"))?
        }
    };
    Ok(("repo".into(), workspace, repo_key(repo)))
}

/// Save an eval to Cork (`{markdown, context?, agent?, score?, sessions?,
/// description?, server?, repo?}`), or change one's description or whether
/// it is shared (`{shared?, description?, server?, repo?}` or `{key, …}`).
/// Private until shared.
pub fn save_sheet(store: &Store, uid: &str, bound: &str, body: &Value, now: f64) -> Result<Value, String> {
    let mut rec = record(store, uid);
    let key = match text(body, "key") {
        "" => {
            let (kind, workspace, repo) = resolve_scope(store, uid, bound, body)?;
            scope_key(&kind, &workspace, &repo)
        }
        key => key.to_string(),
    };
    let mut entry = evals_of(&rec).into_iter().find(|(k, _)| *k == key).map(|(_, e)| e);
    let markdown = text(body, "markdown").trim();
    if !markdown.is_empty() {
        let context = text(body, "context").trim();
        if markdown.len() > SHEET_MAX || context.len() > SHEET_MAX {
            return Err(format!("a sheet and its rules are at most {SHEET_MAX} characters each"));
        }
        let (kind, workspace, repo) = match key.split(':').collect::<Vec<_>>().as_slice() {
            ["repo", ws, repo @ ..] => ("repo".to_string(), ws.to_string(), repo.join(":")),
            [_, ws, ..] => ("server".to_string(), ws.to_string(), String::new()),
            _ => return Err("an eval is saved to a server".into()),
        };
        let shared = entry.as_ref().and_then(|e| e.get("shared")).and_then(Value::as_bool).unwrap_or(false);
        let description = entry.as_ref().map(|e| text(e, "description").to_string()).unwrap_or_default();
        entry = Some(json!({
            "markdown": markdown, "context": context, "at": now, "agent": text(body, "agent").chars().take(40).collect::<String>(),
            "score": body.get("score").and_then(Value::as_f64), "sessions": body.get("sessions").and_then(Value::as_u64),
            "shared": shared, "description": description, "kind": kind, "workspace": workspace, "repo": repo,
        }));
    }
    let Some(mut entry) = entry else {
        return Err("no eval saved there yet: cork eval --write --save writes one and saves it".into());
    };
    if let Some(description) = body.get("description").and_then(Value::as_str) {
        entry["description"] = json!(description.trim().chars().take(200).collect::<String>());
    }
    if let Some(shared) = body.get("shared").and_then(Value::as_bool) {
        entry["shared"] = json!(shared);
    }
    if !rec.get("evals").is_some_and(Value::is_object) {
        rec["evals"] = json!({});
    }
    rec["evals"][&key] = entry.clone();
    let _ = store.kv_put(BUCKET, uid, &rec, now);
    Ok(eval_json(store, &key, &entry))
}

/// Take one saved eval off Cork (the copy on the machine stays).
pub fn delete_sheet(store: &Store, uid: &str, key: &str, now: f64) {
    let mut rec = record(store, uid);
    if let Some(map) = rec.get_mut("evals").and_then(Value::as_object_mut) {
        map.remove(key);
    }
    let _ = store.kv_put(BUCKET, uid, &rec, now);
}

/// Whether a saved eval holds for a session in `repo_id` of `workspace`.
fn holds_for(e: &Value, workspace: &str, repo_id: &str) -> bool {
    text(e, "workspace") == workspace && (text(e, "kind") != "repo" || repo_key(text(e, "repo")) == repo_key(repo_id))
}

fn place_of(store: &Store, e: &Value) -> String {
    let scope = eval_json(store, "", e)["scope"].clone();
    let server = Some(text(&scope, "workspace_name")).filter(|n| !n.is_empty()).unwrap_or(text(&scope, "workspace")).to_string();
    match text(e, "kind") {
        "repo" => format!("for {} in {server}", text(e, "repo")),
        _ => format!("for the server {server}"),
    }
}

/// How to work, at a session start in `repo_id` of `workspace`: the rules
/// from the person's own saved evals and from each teammate's shared ones,
/// those that hold here (this server, this repo; the repo's first), under their section headings, at most
/// [`WAYS_LINES`] in all, with what the agent does with them: work by them,
/// and coach the person it works with to ask the way they say (a question
/// for what a request leaves out, a sharper request offered, what a change
/// would touch said before it). "" when none.
pub fn ways_for(store: &Store, workspace: &str, uid: &str, repo_id: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut left = WAYS_LINES;
    let mut found: Vec<(bool, u8, String, Value)> = Vec::new();
    for m in crate::workspaces::members(store, workspace) {
        let who = crate::text(&m, "uid");
        let mine = who == uid;
        let name = Some(crate::text(&m, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::text(&m, "email"));
        for (_, e) in evals_of(&record(store, &who)) {
            let shared = e.get("shared").and_then(Value::as_bool) == Some(true);
            if text(&e, "context").is_empty() || !(mine || shared) || !holds_for(&e, workspace, repo_id) {
                continue;
            }
            let specific = u8::from(text(&e, "kind") != "repo");
            found.push((mine, specific, name.clone(), e));
        }
    }
    // your own first: they are how you asked your agents to work
    found.sort_by_key(|(mine, specific, _, _)| (!mine, *specific));
    for (mine, _, name, e) in found {
        let mut lines: Vec<String> = Vec::new();
        let mut heading: Option<String> = None;
        for line in text(&e, "context").lines() {
            let t = line.trim();
            if t.starts_with("# ") || t.is_empty() {
                continue;
            }
            if let Some(h) = t.strip_prefix("## ") {
                heading = Some(h.trim().to_string());
                continue;
            }
            if left == 0 {
                break;
            }
            if let Some(h) = heading.take() {
                lines.push(format!("{h}:"));
            }
            lines.push(format!("  {t}"));
            left -= 1;
        }
        if lines.iter().any(|l| l.starts_with("  ")) {
            let whose = if mine { "your own Cork eval".to_string() } else { format!("{name}'s Cork eval") };
            let about = match text(&e, "description") {
                "" => String::new(),
                d => format!(": {d}"),
            };
            blocks.push(format!("From {whose}, {}{about}:\n{}", place_of(store, &e), lines.join("\n")));
        }
    }
    if blocks.is_empty() {
        return String::new();
    }
    format!(
        "Cork: how work is done here, from the Cork evals in this server. Work by these rules unless the user says otherwise, \
and help the person you work with work this way too: when a request leaves out what the Prompting rules say a request has (the \
outcome, the scope, what to leave alone, how to check it), ask for it in one short question each before you start, and offer a \
sharper version of the request when it would help; when a change would reach further than they said (other files, callers, \
data, a push), say what it would affect and let them confirm. The evidence in brackets says where each rule comes from.\n{}",
        blocks.join("\n")
    )
}

/// Every eval saved for a server that `viewer` may read, newest first: its
/// members' server evals, and their repo evals in the repos the viewer has
/// access to (the access the rest of Cork applies: an owner every repo, a
/// member their repos), viewers too. Each says whose it is and whether it is
/// the viewer's own. Saved is readable by the server; `shared` says whether
/// teammates' agents also work by its rules.
pub fn visible_evals(store: &Store, workspace: &str, viewer: &str) -> Vec<Value> {
    let Some(me) = crate::auth::member(store, workspace, viewer) else { return Vec::new() };
    let mut out: Vec<Value> = Vec::new();
    for m in crate::workspaces::members(store, workspace) {
        let uid = crate::text(&m, "uid");
        let email = crate::text(&m, "email");
        let label = if email.is_empty() { uid.clone() } else { email };
        for (key, e) in evals_of(&record(store, &uid)) {
            if text(&e, "workspace") != workspace {
                continue;
            }
            if text(&e, "kind") == "repo" && uid != viewer && !crate::access::has_repo_access(Some(&me), text(&e, "repo")) {
                continue;
            }
            out.push(json!({
                "who": {"uid": uid, "label": label, "name": crate::text(&m, "name"), "role": crate::text(&m, "role")},
                "mine": uid == viewer,
                "sheet": eval_json(store, &key, &e),
            }));
        }
    }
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

/// The caller and the server their credential is bound to ("" for none).
fn caller_of(app: &App, headers: &HeaderMap, now: f64) -> Option<(String, String)> {
    app.dashboard_auth.principal_of(&app.store, headers, "", now).filter(|p| !p.uid.is_empty()).map(|p| (p.uid, p.workspace))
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

/// POST|PUT /api/me/score/sheet {markdown?, context?, agent?, score?,
/// sessions?, description?, shared?, server?, repo? | key?}: save an eval
/// where it holds, or change one; DELETE ?key=… takes one off Cork.
pub async fn api_save_sheet(State(app): State<Arc<App>>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some((uid, bound)) = caller_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    match save_sheet(&app.store, &uid, &bound, &body, now) {
        Ok(sheet) => (StatusCode::OK, Json(json!({"ok": true, "sheet": sheet}))),
        Err(why) => refuse(StatusCode::BAD_REQUEST, &why),
    }
}

pub async fn api_delete_sheet(State(app): State<Arc<App>>, headers: HeaderMap, Query(query): Query<Value>) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let Some(uid) = uid_of(&app, &headers, now) else { return refuse(StatusCode::UNAUTHORIZED, "unauthorized") };
    let key = text(&query, "key").to_string();
    if key.is_empty() {
        return refuse(StatusCode::BAD_REQUEST, "pass ?key= (the eval's, from /api/me/score)");
    }
    delete_sheet(&app.store, &uid, &key, now);
    (StatusCode::OK, Json(json!({"ok": true})))
}

/// GET /api/workspaces/{id}/evaluations: every eval saved for the server
/// that the caller may read ([`visible_evals`]).
pub async fn api_evaluations(
    State(app): State<Arc<App>>, Path(workspace_id): Path<String>, headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    let now = crate::store::now();
    let principal = app.dashboard_auth.principal_of(&app.store, &headers, "", now);
    let auth = match crate::auth::workspace_auth(&app.store, principal, &workspace_id) {
        Ok(auth) => auth,
        Err((status, body)) => return (StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN), Json(body)),
    };
    (StatusCode::OK, Json(json!({"evals": visible_evals(&app.store, &auth.workspace, &auth.uid)})))
}

/// GET /api/workspaces/{id}/evals?repo=…: every person's record in the
/// repo, the bar and what watch mode would have held (`cork eval team`).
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
        assert!(line.starts_with("Your Cork eval: ") && line.contains("Steering up 10"), "{line}");
        assert!(save_weeks(&store, "u1", &json!({"weeks": {}}), now).is_err(), "a machine says which it is");
    }

    #[test]
    fn a_thin_week_is_never_compared() {
        let thin = week(50.0, 2, 20.0);
        let full = week(70.0, 8, 70.0);
        assert!(moves(&full, &thin).is_empty());
        assert_eq!(moves(&full, &week(55.0, 5, 40.0)).len(), 1);
    }

    fn servers(store: &Store) {
        store.kv_put("ws", "ws", &json!({"id": "ws", "name": "Acme", "owner": "u1", "created": 1.0}), 0.0).unwrap();
        store.kv_put("ws", "ws2", &json!({"id": "ws2", "name": "Side", "owner": "u1", "created": 2.0}), 0.0).unwrap();
        for (uid, email) in [("u1", "kevin@x.dev"), ("u2", "ann@x.dev"), ("u3", "bob@x.dev")] {
            store.kv_put("member", &format!("ws/{uid}"), &json!({"uid": uid, "email": email, "role": "member", "repos": "*"}), 0.0).unwrap();
            store.kv_put("uws", &format!("{uid}/ws"), &json!({"workspace": "ws"}), 0.0).unwrap();
        }
        store.kv_put("uws", "u1/ws2", &json!({"workspace": "ws2"}), 0.0).unwrap();
        store.kv_put("member", "ws2/u1", &json!({"uid": "u1", "email": "kevin@x.dev", "role": "owner", "repos": "*"}), 0.0).unwrap();
        store.kv_put("ghrepo", "ws:github.com/acme/api", &json!({"repo_id": "github.com/acme/api"}), 0.0).unwrap();
    }

    #[test]
    fn an_eval_is_saved_where_it_holds_with_what_it_is_for() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        servers(&store);
        let now = crate::store::now();
        assert!(save_sheet(&store, "u1", "", &json!({"markdown": "# How you work"}), now).unwrap_err().contains("--server"), "two servers: say which");
        let here = save_sheet(&store, "u1", "ws2", &json!({"markdown": "# How you work", "context": "## Never\n1. Never push to main."}), now).unwrap();
        assert_eq!((here["key"].clone(), here["scope"]["kind"].clone(), here["scope"]["workspace_name"].clone()), (json!("server:ws2"), json!("server"), json!("Side")), "the credential's server");
        let server = save_sheet(&store, "u1", "", &json!({"markdown": "# How you work at Acme", "server": "acme", "description": "for the API team"}), now + 1.0).unwrap();
        assert_eq!((server["key"].clone(), server["scope"]["workspace_name"].clone(), server["description"].clone()), (json!("server:ws"), json!("Acme"), json!("for the API team")));
        let repo = save_sheet(&store, "u1", "", &json!({"markdown": "# How you work on the API", "repo": "https://github.com/Acme/api.git"}), now + 2.0).unwrap();
        assert_eq!(repo["key"], json!("repo:ws:github.com/acme/api"), "the server that has the repo");
        assert!(save_sheet(&store, "u1", "", &json!({"markdown": "x", "server": "nope"}), now).unwrap_err().contains("Acme"), "says which servers there are");
        assert!(save_sheet(&store, "u1", "", &json!({"markdown": "x", "repo": "github.com/acme/web"}), now).is_err(), "a repo no server has, with no server named");
        let again = save_sheet(&store, "u1", "", &json!({"markdown": "# Again", "server": "ws"}), now + 3.0).unwrap();
        assert_eq!(again["description"], json!("for the API team"), "saving to the same place replaces it and keeps its description");
        let v = view(&store, "u1", now + 4.0);
        assert_eq!(v["evals"].as_array().unwrap().len(), 3);
        assert_eq!(v["sheet"]["markdown"], json!("# Again"), "the newest first");
        delete_sheet(&store, "u1", "server:ws", now);
        assert_eq!(view(&store, "u1", now)["evals"].as_array().unwrap().len(), 2);
        assert!(view(&store, "u1", now)["evals"].as_array().unwrap().iter().any(|e| e["scope"]["kind"] == "repo"));
    }

    #[test]
    fn a_session_hears_the_rules_that_hold_where_it_works_with_how_to_coach() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        servers(&store);
        let now = crate::store::now();
        let rules = "# How to work\n## Prompting\n1. Say what done looks like and how to check it before any work starts. [corrected 6 times]\n";
        save_sheet(&store, "u1", "", &json!({"markdown": "# Me", "context": rules, "server": "Acme"}), now).unwrap();
        save_sheet(&store, "u1", "", &json!({"markdown": "# Me on the API", "context": "## Before you call it done\n1. Run the contract tests. [written in AGENTS.md]", "repo": "github.com/acme/api", "description": "API work"}), now).unwrap();
        save_sheet(&store, "u2", "ws", &json!({"markdown": "# Ann", "context": "## Never\n1. Never push to main. [refused 3 times]"}), now).unwrap();
        save_sheet(&store, "u3", "", &json!({"markdown": "# Bob", "context": "## Never\n1. Never force-push. [refused 2 times]", "server": "ws", "shared": true}), now).unwrap();
        save_sheet(&store, "u3", "", &json!({"server": "ws", "shared": true}), now).unwrap();
        let api = ways_for(&store, "ws", "u1", "github.com/acme/api");
        assert!(api.contains("Say what done looks like") && api.contains("Run the contract tests") && api.contains("API work"), "{api}");
        assert!(api.find("contract tests").unwrap() < api.find("Say what done").unwrap(), "the repo's eval before the general one: {api}");
        assert!(api.contains("ask for it in one short question") && api.contains("say what it would affect"), "how to coach: {api}");
        assert!(api.contains("Never force-push") && !api.contains("push to main"), "only what teammates shared: {api}");
        let web = ways_for(&store, "ws", "u1", "github.com/acme/web");
        assert!(web.contains("Say what done looks like") && !web.contains("contract tests"), "a repo's eval stays in its repo: {web}");
        save_sheet(&store, "u1", "", &json!({"markdown": "# Me on Side", "context": "## Never\n1. Never deploy on Fridays.", "server": "Side"}), now).unwrap();
        let side = ways_for(&store, "ws2", "u1", "github.com/side/app");
        assert!(side.contains("Never deploy on Fridays") && !side.contains("Say what done looks like") && !side.contains("force-push"), "each server has its own: {side}");
        assert_eq!(ways_for(&store, "other", "u1", "github.com/acme/api"), "");
        let seen = visible_evals(&store, "ws", "u2");
        assert_eq!(seen.len(), 4, "every eval saved for Acme: {seen:?}");
        // ann loses the API repo: kevin's eval for it is out of her sight, his server one is not
        store.kv_put("member", "ws/u2", &json!({"uid": "u2", "email": "ann@x.dev", "role": "member", "repos": ["github.com/acme/web"]}), 0.0).unwrap();
        let seen = visible_evals(&store, "ws", "u2");
        assert!(seen.iter().all(|e| e["sheet"]["scope"]["kind"] != "repo"), "{seen:?}");
        assert_eq!(seen.len(), 3);
        assert!(visible_evals(&store, "ws", "mallory").is_empty(), "not a member: nothing");
        assert!(visible_evals(&store, "ws2", "u1").iter().all(|e| e["sheet"]["scope"]["workspace"] == "ws2"), "only Side's in Side");
    }

    #[test]
    fn an_eval_is_private_until_shared_and_saving_again_keeps_the_choice() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        servers(&store);
        let now = crate::store::now();
        assert!(save_sheet(&store, "u1", "ws", &json!({"shared": true}), now).is_err(), "nothing to share yet");
        let sheet = save_sheet(&store, "u1", "ws", &json!({"markdown": "# How Kevin works", "agent": "Claude Code", "score": 71}), now).unwrap();
        assert_eq!(sheet["shared"], json!(false), "teammates' agents work by it only once shared");
        let seen = visible_evals(&store, "ws", "u2");
        assert_eq!((seen.len(), seen[0]["who"]["label"].clone(), seen[0]["mine"].clone()), (1, json!("kevin@x.dev"), json!(false)), "saved for Acme: Acme reads it");
        save_sheet(&store, "u1", "ws", &json!({"shared": true}), now).unwrap();
        let again = save_sheet(&store, "u1", "ws", &json!({"markdown": "# How Kevin works now"}), now + 1.0).unwrap();
        assert_eq!(again["shared"], json!(true), "rewriting it keeps it shared");
        assert!(save_sheet(&store, "u1", "ws", &json!({"markdown": "x".repeat(SHEET_MAX + 1)}), now).is_err());
        delete_sheet(&store, "u1", "server:ws", now);
        assert_eq!(view(&store, "u1", now)["sheet"], Value::Null);
    }

}
