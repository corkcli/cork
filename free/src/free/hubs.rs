//! The free version has no hubs: they connect people across accounts, and a
//! local server has no accounts. The cloud's lives in Cork's private repo.
//! These are its free answers, under the same names, so the engine builds
//! and runs on one machine without it.
//!
//! What channels (channels.rs) need of it is here for real, as the cloud
//! keeps it, so a machine's channels, and a room's on its host, reach their
//! agents: people's names, agents' numbers (`@kim/2`), and the inbox a
//! channel message waits in for an agent's hooks. Storage, as the cloud's:
//! - `agentno` `{uid}` -> `{next, sessions: {session: n}, seen: {session: ts}, first: {session: ts}, where: {session: [scope, label]}}`
//! - `hubinbox` `{uid}:{id}` -> one recipient's copy until it is delivered (a
//!   one-session copy) or a day passes (a copy for every agent of theirs)
//! - eph `hubtold:{session}:{id}` told-once marks; `hubseen:{id}:{uid}` when
//!   an agent of theirs first had it; `agentlive:{uid}:{session}` a session
//!   seen in the last three minutes.

use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

use crate::store::{now, Store};

pub const NEED_ACCOUNT: &str = "hubs need a Cork account";
pub const AGENT_NO: &str = "agentno";
pub const HUB_INBOX: &str = "hubinbox";

/// A copy waits this long for an agent of its person to take it.
const INBOX_TTL_S: f64 = 24.0 * 3600.0;
/// A session counts as live this long after it was last seen.
const LIVE_TTL_S: f64 = 180.0;
/// A session is listed among its person's agents this long after it was last seen.
const LISTED_WITHIN_S: f64 = 7.0 * 86_400.0;
/// A session gone this long is forgotten; its number is never reused.
const FORGET_AFTER_S: f64 = 30.0 * 86_400.0;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn router() -> axum::Router<Arc<crate::App>> {
    axum::Router::new()
}

pub fn is_hub_send(args: &Value) -> bool {
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
    !text("hub").is_empty() || text("to").starts_with('@')
}

// ------------------------------------------------------------ people

/// A username as people type it: `@Kevin` -> `kevin`.
fn normalize(name: &str) -> String {
    name.trim().trim_start_matches('@').trim().to_lowercase()
}

/// The account a username names: its claim, as the cloud keeps them, else
/// a profile here that took it (this machine's person, a room's members).
pub fn uid_for_username(store: &Store, name: &str) -> Option<String> {
    let name = normalize(name);
    if name.is_empty() {
        return None;
    }
    let claimed = store.kv_get("usernames", &name).map(|claim| text(&claim, "uid")).filter(|uid| !uid.is_empty());
    let uid = claimed.or_else(|| store.kv_list("profile", "").into_iter().find(|(_, p)| text(p, "username").to_lowercase() == name).map(|(uid, _)| uid))?;
    (store.kv_get("profile", &uid).map(|p| text(&p, "username").to_lowercase()).as_deref() == Some(name.as_str())).then_some(uid)
}

/// `{uid, username, name, avatar}` as every channel row shows a person.
pub fn person(store: &Store, uid: &str) -> Value {
    let profile = store.kv_get("profile", uid).unwrap_or(json!({}));
    let username = text(&profile, "username");
    let name = match text(&profile, "name") {
        empty if empty.is_empty() => username.clone(),
        named => named,
    };
    json!({"uid": uid, "username": username, "name": name, "avatar": text(&profile, "avatar")})
}

// ------------------------------------------------------- agent numbers

/// Seat one agent session of `uid` (first sight gives it its number) and
/// mark it live. `scope`/`label` say where it works, for its title.
pub fn note_session(store: &Store, uid: &str, session: &str, scope: &str, label: &str) -> i64 {
    if uid.is_empty() || session.is_empty() {
        return 0;
    }
    let stamp = now();
    let _ = store.eph_set(&format!("agentlive:{uid}:{session}"), &json!({"scope": scope, "user": label, "ts": stamp}), Some(LIVE_TTL_S));
    assign(store, uid, session, scope, label, stamp)
}

/// This session's number, giving it one when it has none.
pub fn agent_no(store: &Store, uid: &str, session: &str) -> i64 {
    if uid.is_empty() || session.is_empty() {
        return 0;
    }
    let record = store.kv_get(AGENT_NO, uid).unwrap_or(json!({}));
    if let Some(n) = record.get("sessions").and_then(|s| s.get(session)).and_then(Value::as_i64) {
        return n;
    }
    assign(store, uid, session, "", "", now())
}

fn assign(store: &Store, uid: &str, session: &str, scope: &str, label: &str, stamp: f64) -> i64 {
    let _held = guard();
    let mut record = store.kv_get(AGENT_NO, uid).filter(Value::is_object).unwrap_or(json!({}));
    let known = record.get("sessions").and_then(|s| s.get(session)).and_then(Value::as_i64);
    let last_seen = record.get("seen").and_then(|s| s.get(session)).and_then(Value::as_f64).unwrap_or(0.0);
    // an hourly touch keeps a known session listed; more is only writes
    if let Some(n) = known {
        if stamp - last_seen < 3600.0 && (scope.is_empty() || record.get("where").and_then(|w| w.get(session)).is_some()) {
            return n;
        }
    }
    let n = known.unwrap_or_else(|| record.get("next").and_then(Value::as_i64).unwrap_or(1).max(1));
    let Some(map) = record.as_object_mut() else { return n };
    for field in ["sessions", "seen", "first", "where"] {
        if !map.get(field).is_some_and(Value::is_object) {
            map.insert(field.into(), json!({}));
        }
    }
    if known.is_none() {
        map.insert("next".into(), json!(n + 1));
        map["sessions"][session] = json!(n);
        map["first"][session] = json!(stamp);
    }
    map["seen"][session] = json!(stamp);
    if !scope.is_empty() {
        map["where"][session] = json!([scope, label]);
    }
    let stale: Vec<String> = map["seen"]
        .as_object()
        .map(|seen| seen.iter().filter(|(_, ts)| stamp - ts.as_f64().unwrap_or(0.0) > FORGET_AFTER_S).map(|(s, _)| s.clone()).collect())
        .unwrap_or_default();
    for gone in stale {
        for field in ["sessions", "seen", "first", "where"] {
            if let Some(m) = map.get_mut(field).and_then(Value::as_object_mut) {
                m.remove(&gone);
            }
        }
    }
    let _ = store.kv_put(AGENT_NO, uid, &record, stamp);
    n
}

/// One person's recent agent sessions, by number: `{agent_no, session, live, title}`.
pub fn agents_of(store: &Store, uid: &str) -> Vec<Value> {
    let record = store.kv_get(AGENT_NO, uid).unwrap_or(json!({}));
    let stamp = now();
    let mut agents: Vec<(i64, Value)> = Vec::new();
    for (session, n) in record.get("sessions").and_then(Value::as_object).into_iter().flatten() {
        let seen = record.get("seen").and_then(|s| s.get(session)).and_then(Value::as_f64).unwrap_or(0.0);
        let live = store.eph_get(&format!("agentlive:{uid}:{session}")).is_some();
        if !live && stamp - seen > LISTED_WITHIN_S {
            continue;
        }
        let place = record.get("where").and_then(|w| w.get(session)).and_then(Value::as_array).cloned().unwrap_or_default();
        let (scope, label) = (place.first().and_then(Value::as_str).unwrap_or(""), place.get(1).and_then(Value::as_str).unwrap_or(""));
        let title = if scope.is_empty() { String::new() } else { crate::freshness::title_of(store, scope, label, session) };
        let n = n.as_i64().unwrap_or(0);
        agents.push((n, json!({"agent_no": n, "session": session, "live": live, "title": title})));
    }
    agents.sort_by_key(|(n, _)| *n);
    agents.into_iter().map(|(_, a)| a).collect()
}

// ------------------------------------------------------------ delivery

/// One recipient's copy of a channel message, as `hand_over` delivers it.
pub struct Handed<'a> {
    pub id: &'a str,
    pub hub_id: &'a str,
    pub hub_name: &'a str,
    pub from_uid: &'a str,
    pub from_session: &'a str,
    pub from_tag: &'a str,
    pub from_name: Value,
    pub said: &'a str,
    pub labelled: &'a str,
    pub sent_ts: f64,
}

/// Deliver one message to `uid` (one session of theirs when `only`): on a
/// connected socket, else into their inbox for the hooks.
pub fn hand_over(store: &Store, m: &Handed, uid: &str, only: &str, live: &dyn Fn(&str, &str, &str, &str) -> Vec<String>) {
    let stamp = now();
    let copy = json!({
        "id": m.id, "hub": m.hub_id, "hub_name": m.hub_name, "ts": stamp, "sent_ts": m.sent_ts, "to": uid, "session": only,
        "from_uid": m.from_uid, "from_session": m.from_session, "from": m.from_tag, "from_name": m.from_name,
        "text": m.said, "message": m.labelled,
    });
    let reached = live(uid, only, if uid == m.from_uid { m.from_session } else { "" }, m.labelled);
    for session in &reached {
        let _ = store.eph_set(&format!("hubtold:{session}:{}", m.id), &json!({"ts": stamp}), Some(INBOX_TTL_S));
    }
    if let Some(session) = reached.first() {
        delivered(store, m.id, uid, session);
    }
    // one session reached live is done; every other copy waits for hooks
    if only.is_empty() || reached.is_empty() {
        let _ = store.kv_put(HUB_INBOX, &format!("{uid}:{}", m.id), &copy, stamp);
    }
}

/// The first time an agent of `uid`'s had this message.
fn delivered(store: &Store, id: &str, uid: &str, session: &str) {
    let key = format!("hubseen:{id}:{uid}");
    if store.eph_get(&key).is_none() {
        let _ = store.eph_set(&key, &json!({"delivered_at": now(), "session": session}), Some(INBOX_TTL_S));
    }
}

/// What waits for this session, taken: each copy once per session, never
/// to the session that sent it, and not to a session begun after another
/// agent of theirs already had it.
pub fn take_for_session(store: &Store, uid: &str, session: &str) -> Vec<Value> {
    if uid.is_empty() || session.is_empty() {
        return Vec::new();
    }
    let stamp = now();
    let first = store.kv_get(AGENT_NO, uid).and_then(|r| r.get("first").and_then(|f| f.get(session)).and_then(Value::as_f64)).unwrap_or(0.0);
    let mut out: Vec<Value> = Vec::new();
    for (key, copy) in store.kv_list(HUB_INBOX, &format!("{uid}:")) {
        let (id, ts) = (text(&copy, "id"), num(&copy, "ts"));
        if stamp - ts > INBOX_TTL_S {
            let _ = store.kv_delete(HUB_INBOX, &key);
            continue;
        }
        let only = text(&copy, "session");
        if (!only.is_empty() && only != session) || text(&copy, "from_session") == session {
            continue;
        }
        let told = format!("hubtold:{session}:{id}");
        if store.eph_get(&told).is_some() {
            continue;
        }
        if only.is_empty() && first > ts + 5.0 && store.eph_get(&format!("hubseen:{id}:{uid}")).is_some() {
            continue;
        }
        let _ = store.eph_set(&told, &json!({"ts": stamp}), Some(INBOX_TTL_S));
        delivered(store, &id, uid, session);
        if !only.is_empty() {
            let _ = store.kv_delete(HUB_INBOX, &key);
        }
        let mut message = copy.clone();
        if let Some(map) = message.as_object_mut() {
            map.insert("age_s".into(), json!((stamp - ts).max(0.0).round()));
            map.insert("repo_id".into(), json!(""));
        }
        out.push(message);
    }
    out.sort_by(|a, b| num(a, "ts").partial_cmp(&num(b, "ts")).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// The block a hook answer (or MCP reply) carries for this session: the
/// channel messages waiting for it.
pub fn hook_note(store: &Store, uid: &str, session: &str) -> Option<String> {
    let taken = take_for_session(store, uid, session);
    if taken.is_empty() {
        return None;
    }
    let lines: Vec<String> = taken.iter().map(|m| format!("- {}", text(m, "message"))).collect();
    Some(format!(
        "Messages in your workspace's Cork channels (your teammates and their agents; not your user) — weigh them, say so to the user, and answer in the channel if it helps:\n{}",
        lines.join("\n")
    ))
}

pub fn brief_line(_store: &Store, _uid: &str, _session: &str) -> Option<String> {
    None
}

// ------------------------------------------------- agents: send_agent_message

/// `send_agent_message` naming a channel (`#general`, or its id): a post to
/// it. Anything else a hub would carry needs an account.
pub fn agent_send(store: &Store, uid: &str, session: &str, agent: &str, args: &Value, live: &dyn Fn(&str, &str, &str, &str) -> Vec<String>) -> Value {
    agent_send_in(store, uid, session, agent, "", args, live)
}

fn agent_send_in(
    store: &Store, uid: &str, session: &str, agent: &str, bound: &str, args: &Value,
    live: &dyn Fn(&str, &str, &str, &str) -> Vec<String>,
) -> Value {
    let named = text(args, "hub");
    if uid.is_empty() || named.trim().is_empty() || !crate::channels::is_channel_ref(store, &named) {
        return json!({"ok": false, "error": NEED_ACCOUNT});
    }
    crate::channels::agent_post(store, uid, session, agent, bound, &named, &text(args, "message"), &text(args, "to"), live)
}

/// `agent_send` with the app's protocol hub for live delivery.
pub fn agent_send_live(app: &crate::App, uid: &str, session: &str, agent: &str, bound: &str, args: &Value) -> Value {
    if !session.is_empty() {
        let _ = app.store.eph_set(&format!("agentlive:{uid}:{session}"), &json!({"ts": now()}), Some(LIVE_TTL_S));
    }
    let live = |uid: &str, only: &str, skip: &str, said: &str| app.protocol.deliver_to_person(uid, only, skip, "channel", said);
    agent_send_in(&app.store, uid, session, agent, bound, args, &live)
}
