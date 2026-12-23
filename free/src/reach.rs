//! What a write reaches beyond its own file.
//!
//! The gate guards the file being written. A rename, a removal or a new
//! signature reaches further: every caller of the symbol, in every other
//! file, was written against the old interface. Git merges such a change
//! and a teammate's new call to the old name without a conflict, and the
//! merged code does not run. So both sides hear it, and nobody is stopped:
//!
//! - the agent making the change, before its write lands (the pre-edit
//!   gate): where the callers are, file and line, and which of them a
//!   teammate is writing right now and has not pushed, with the two ways
//!   through (keep the old interface working, or tell them).
//! - the teammate whose code calls it, before their next edit of that file
//!   and when they read it: what changed and what to write against, unless
//!   a Δ line already said so.
//!
//! These are warnings, never holds: a hold costs a stop and a retry every
//! time it fires, right or wrong (Study 8: 589k of the 802k tokens agents
//! spent at 16 agents went to stalls at the gate). Whether a warning is
//! enough is measured, not assumed: each one opens a pending record that
//! the next writes settle (`reach_outcome` rows, `stats`): the changer kept
//! the old name, updated the callers or left them; the teammate adapted or
//! wrote against the old name.
//!
//! Nothing reaches an agent's context unless something calls what the
//! write changes: the graph is read on the server, and only a finding is
//! said. Most writes touch no interface, or one nothing else calls, and
//! cost nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::graphview::{self, Snapshot};
use crate::store::{now, Store};

/// A teammate's write older than this is history, not work in progress
/// (freshness.rs keeps the same window for a live collision).
const LIVE_S: f64 = 1_800.0;
/// Callers a warning names before it counts the rest.
const NAMED: usize = 3;
/// How long one warning is remembered, so the same change is said once.
const ONCE_TTL_S: f64 = 7_200.0;
/// Where the pending outcomes wait for the writes that settle them.
pub const PENDING: &str = "reach_pending";
/// No settling write this long after a warning: settled by the time.
pub const SETTLE_AFTER_S: f64 = 3_600.0;
const KINDS: [&str; 3] = ["renamed", "removed", "signature"];

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn bare(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name).rsplit('.').next().unwrap_or(name)
}

/// One interface change a write makes, as the hook described it (hooks v133+).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Break {
    pub symbol: String,
    /// renamed | removed | signature
    pub kind: String,
    pub new_name: String,
    pub signature: String,
}

/// The `breaks` the hook sent with a write, at most 20.
pub fn breaks_of(write: Option<&Value>) -> Vec<Break> {
    write
        .and_then(|w| w.get("breaks"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let brk = Break { symbol: text(b, "symbol"), kind: text(b, "kind"), new_name: text(b, "new_name"), signature: text(b, "signature") };
            (!brk.symbol.is_empty() && KINDS.contains(&brk.kind.as_str())).then_some(brk)
        })
        .take(20)
        .collect()
}

/// A place in another file that uses a symbol.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub path: String,
    /// the symbol it is in ("" for the module itself: an import)
    pub symbol: String,
    /// the line of its first call, 0 when it only imports or names it
    pub line: i64,
    pub test: bool,
}

impl Caller {
    pub fn place(&self) -> String {
        let at = if self.line > 0 { format!("{}:{}", self.path, self.line) } else { self.path.clone() };
        if self.symbol.is_empty() { at } else { format!("{at} (`{}`)", self.symbol) }
    }

    pub fn anchor(&self) -> String {
        if self.symbol.is_empty() { self.path.clone() } else { format!("{}::{}", self.path, self.symbol) }
    }
}

/// What uses `symbol` of `path` from another file, by the graph: callers
/// first, tests after, each in file order. An edge the resolver could only
/// guess between several same-named symbols is no evidence and is left out.
pub fn callers(graph: &Snapshot, path: &str, symbol: &str) -> Vec<Caller> {
    let Some(node) = graphview::find_node(graph, path, symbol) else { return Vec::new() };
    let mut out: Vec<Caller> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for row in graphview::blast_radius(graph, &node, 1).into_iter().next().unwrap_or_default() {
        let (at, inside) = (text(&row, "path"), text(&row, "symbol"));
        if at.is_empty() || at == path || text(&row, "confidence") == cork_core::graph::AMBIGUOUS {
            continue;
        }
        if !seen.insert((at.clone(), inside.clone())) {
            continue;
        }
        let line = row.get("calls").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|c| c.get("line").and_then(Value::as_i64)).find(|l| *l > 0).unwrap_or(0);
        let test = graphview::is_test_path(&at);
        out.push(Caller { path: at, symbol: inside, line, test });
    }
    // an import of the module alone is said only for a file nothing in it
    // calls by name: the call is the better place to point at
    let named: BTreeSet<String> = out.iter().filter(|c| !c.symbol.is_empty()).map(|c| c.path.clone()).collect();
    out.retain(|c| !c.symbol.is_empty() || !named.contains(&c.path));
    out.sort_by(|a, b| a.test.cmp(&b.test).then(a.path.cmp(&b.path)).then(a.line.cmp(&b.line)));
    out
}

/// A teammate writing `file` right now: the latest write of it is theirs,
/// recent, from another working copy on this branch, in a session still
/// open, and not landed since. (user, session, when).
fn live_writer(store: &Store, scope: &str, user_id: &str, me: &str, branch: &str, file: &str) -> Option<(String, String, f64)> {
    let (user, session, ts) = crate::freshness::latest_writer(store, scope, file)?;
    if session.is_empty() || now() - ts > LIVE_S || (user == user_id && session == me) {
        return None;
    }
    if crate::freshness::same_copy(store, scope, (user_id, me), (&user, &session))
        || store.eph_get(&format!("sessended:{scope}:{session}")).is_some()
        || crate::branches::apart(store, scope, branch, (&user, &session)).is_some()
        || crate::freshness::landed_since(store, scope, &user, &session, ts)
    {
        return None;
    }
    Some((user, session, ts))
}

/// The gate's say about where a write's interface changes reach.
#[derive(Debug, Default)]
pub struct Reach {
    /// the warning, said once per change
    pub notice: Option<String>,
    /// what it warned about, for the ledger and the dashboard
    pub warned: Vec<Value>,
}

fn what(brk: &Break) -> String {
    match brk.kind.as_str() {
        "renamed" if !brk.new_name.is_empty() => format!("Renaming `{}` to `{}`", brk.symbol, brk.new_name),
        "renamed" => format!("Renaming `{}`", brk.symbol),
        "removed" => format!("Removing `{}`", brk.symbol),
        _ if !brk.signature.is_empty() => format!("Changing `{}` to `{}`", brk.symbol, brk.signature),
        _ => format!("Changing the signature of `{}`", brk.symbol),
    }
}

/// How the old interface keeps working while a teammate still calls it.
fn keep_working(brk: &Break) -> String {
    match brk.kind.as_str() {
        "renamed" if !brk.new_name.is_empty() => format!("keep `{}` as an alias of `{}` until they land", brk.symbol, brk.new_name),
        "removed" => format!("keep `{}` until they land", brk.symbol),
        _ => "give the new parameters defaults, so the calls they are writing still fit".to_string(),
    }
}

fn list(callers: &[Caller]) -> String {
    let mut named: Vec<String> = callers.iter().take(NAMED).map(Caller::place).collect();
    let rest = callers.len().saturating_sub(NAMED);
    if rest > 0 {
        named.push(format!("{rest} more"));
    }
    match named.len() {
        0 => String::new(),
        1 => named.remove(0),
        _ => {
            let last = named.pop().unwrap_or_default();
            format!("{} and {last}", named.join(", "))
        }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// Where this write's interface changes reach, before it lands: a warning
/// naming the callers, the ones a teammate is writing right now first;
/// nothing when nothing else uses what it changes. `with` are the other
/// files the same tool call writes: callers there are being updated in this
/// very step, and are not said.
pub fn check(store: &Store, scope: &str, user_id: &str, me: &str, path: &str, breaks: &[Break], with: &[String]) -> Reach {
    let mut reach = Reach::default();
    if breaks.is_empty() || me.is_empty() {
        return reach;
    }
    let graph = graphview::snapshot(store, scope);
    let branch = crate::branches::of(store, scope, user_id, me);
    let agent = crate::presence::agent_id(user_id, me);
    let partial = graph.partial.is_some();
    let stamp = now();
    let mut lines: Vec<String> = Vec::new();
    // one teammate file is looked up once however many changes reach it
    let mut writers: BTreeMap<String, Option<(String, String, f64)>> = BTreeMap::new();
    for brk in breaks {
        let callers: Vec<Caller> = callers(&graph, path, &brk.symbol).into_iter().filter(|c| !with.contains(&c.path)).collect();
        if callers.is_empty() {
            continue;
        }
        let said = format!("reachsaid:{scope}:{agent}:{}:{}:{}", crate::codegraph::path_key(path), brk.symbol, brk.kind);
        if store.eph_get(&said).is_some() {
            continue;
        }
        let _ = store.eph_set(&said, &json!({"ts": stamp}), Some(ONCE_TTL_S));
        // work in progress: each caller file a live teammate is writing
        let mut live: Vec<(Caller, String, String)> = Vec::new();
        for caller in &callers {
            let writer = writers
                .entry(caller.path.clone())
                .or_insert_with(|| live_writer(store, scope, user_id, me, &branch, &caller.path))
                .clone();
            if let Some((their_user, their_session, _)) = writer {
                if !live.iter().any(|(c, u, s)| c.path == caller.path && *u == their_user && *s == their_session) {
                    live.push((caller.clone(), their_user, their_session));
                }
            }
        }
        let line = match live.first() {
            Some((caller, their_user, their_session)) => {
                let who = crate::inflight::author_label(store, user_id, their_user);
                let work = crate::freshness::session_label(store, scope, their_user, their_session);
                let who = if work.is_empty() { format!("{who}'s agent") } else { format!("{who}'s agent {work}") };
                let others = callers.iter().filter(|c| c.path != caller.path).cloned().collect::<Vec<_>>();
                let also = if others.is_empty() { String::new() } else {
                    format!(" {} too: {}.", plural(others.len(), "other place calls it", "other places call it"), list(&others))
                };
                format!(
                    "Cork: {} in {path} breaks work in progress. {who} is writing {}, which calls it at {}, and has not pushed.{also} \
Either {}, or tell them: send_agent_message with anchor=\"{}\".",
                    what(brk), caller.path, caller.place(), keep_working(brk), caller.anchor())
            }
            None => {
                let places = if callers.len() == 1 { "1 place in another file calls it".to_string() } else {
                    format!("{}{} places in other files call it", if partial { "at least " } else { "" }, callers.len())
                };
                let ask = if brk.kind == "signature" { "Check each still fits the new signature" } else { "Update them in this change" };
                format!("Cork: {} reaches past {path}: {places}: {}. {ask}.", what(brk), list(&callers))
            }
        };
        lines.push(line);
        let warned = json!({
            "path": path, "symbol": brk.symbol, "kind": brk.kind, "new_name": brk.new_name, "signature": brk.signature,
            "callers": callers.iter().map(Caller::anchor).collect::<Vec<_>>(),
            "live": live.iter().map(|(c, u, s)| json!({"caller": c.anchor(), "user": u, "session": s})).collect::<Vec<_>>(),
        });
        open_pending(store, scope, user_id, me, brk, path, &callers, &live, stamp);
        reach.warned.push(warned);
    }
    if !lines.is_empty() {
        reach.notice = Some(lines.join("\n"));
        let _ = store.ledger_append(scope, "reach_warned", &json!({
            "user": user_id, "session": me, "path": path, "side": "writer", "changes": reach.warned,
        }), stamp);
    }
    reach
}

// ------------------------------------------------------------ the teammate's side

/// The teammates' renames, removals and new signatures that code in `path`
/// calls: before this agent's next edit of it, and when it reads it. Once
/// per change, and not when a Δ line already said it. Returns the lines and
/// the fact ids they state.
pub fn inbound(store: &Store, scope: &str, user_id: &str, me: &str, path: &str) -> (Vec<String>, Vec<String>) {
    let mut lines: Vec<String> = Vec::new();
    let mut facts: Vec<String> = Vec::new();
    if me.is_empty() || path.is_empty() {
        return (lines, facts);
    }
    // the live breaking changes of the repo: few, and none most of the time
    let markers: Vec<Value> = store
        .eph_scan(&format!("hot:{scope}:"))
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| text(m, "path") != path && !text(m, "path").is_empty())
        .take(200)
        .collect();
    if markers.is_empty() {
        return (lines, facts);
    }
    let mine = crate::branches::of(store, scope, user_id, me);
    let graph = graphview::snapshot(store, scope);
    let stamp = now();
    for marker in markers {
        let (their_user, their_session, def) = (text(&marker, "user"), text(&marker, "session"), text(&marker, "path"));
        if (their_user == user_id && their_session == me)
            || crate::freshness::same_copy(store, scope, (user_id, me), (&their_user, &their_session))
            || crate::branches::apart(store, scope, &mine, (&their_user, &their_session)).is_some()
        {
            continue;
        }
        let pushed = crate::freshness::landed_since(store, scope, &their_user, &their_session, marker.get("ts").and_then(Value::as_f64).unwrap_or(0.0));
        for event in marker.get("events").and_then(Value::as_array).into_iter().flatten() {
            let kind = text(event, "kind");
            if !KINDS.contains(&kind.as_str()) || text(event, "confidence") != "certain" {
                continue;
            }
            let symbol = text(event, "symbol");
            let detail = event.get("detail").cloned().unwrap_or(Value::Null);
            let or_detail = |own: String, key: &str| if own.is_empty() { text(&detail, key) } else { own };
            let new_name = or_detail(text(event, "new_name"), "new_name");
            let after = or_detail(text(event, "signature_after"), "signature");
            let before = text(event, "signature_before");
            let fact_kind = if kind == "signature" { "modified" } else { kind.as_str() };
            let Some(fact) = crate::deltas::fact_id(&def, &symbol, fact_kind, &before, &after, &new_name) else { continue };
            if crate::deltas::was_told(store, scope, me, &fact) {
                continue;
            }
            // the place in this file, by the graph: the stale name's callers
            let Some(caller) = callers(&graph, &def, &symbol).into_iter().find(|c| c.path == path) else { continue };
            let who = crate::inflight::author_label(store, user_id, &their_user);
            let state = if pushed { "and pushed it" } else { "(not pushed yet)" };
            let line = match kind.as_str() {
                "renamed" if !new_name.is_empty() => format!(
                    "Cork: {who} renamed `{symbol}` to `{new_name}` in {def} {state}; {path} calls it at {}: write against `{new_name}`.",
                    caller.place()),
                "removed" => format!(
                    "Cork: {who} removed `{symbol}` from {def} {state}; {path} calls it at {}: replace that call, and add no new use of it.",
                    caller.place()),
                _ if !after.is_empty() => format!(
                    "Cork: {who} changed `{symbol}` in {def} to `{after}` {state}; {path} calls it at {}: write the call against it.",
                    caller.place()),
                _ => continue,
            };
            crate::deltas::mark_told(store, scope, me, &fact);
            lines.push(line);
            facts.push(fact.clone());
            let brk = Break { symbol: symbol.clone(), kind: kind.clone(), new_name: new_name.clone(), signature: after.clone() };
            open_teammate(store, scope, user_id, me, &brk, &def, &caller, &their_user, stamp);
            let _ = store.ledger_append(scope, "reach_warned", &json!({
                "user": user_id, "session": me, "path": path, "side": "teammate",
                "changes": [{"path": def, "symbol": symbol, "kind": kind, "new_name": new_name, "by": their_user, "caller": caller.anchor()}],
            }), stamp);
        }
    }
    (lines, facts)
}

// ------------------------------------------------------------ what happened next

fn pending_key(scope: &str, user: &str, session: &str, side: &str, path: &str, symbol: &str) -> String {
    format!("{scope}|{}|{side}|{}|{symbol}", crate::presence::agent_id(user, session), crate::codegraph::path_key(path))
}

#[allow(clippy::too_many_arguments)]
fn open_pending(
    store: &Store, scope: &str, user: &str, session: &str, brk: &Break, path: &str, callers: &[Caller],
    live: &[(Caller, String, String)], at: f64,
) {
    // the changer's own callers: every one but those a live teammate writes
    let theirs: BTreeSet<&str> = live.iter().map(|(c, _, _)| c.path.as_str()).collect();
    let own: Vec<String> = callers.iter().filter(|c| !theirs.contains(c.path.as_str())).map(|c| c.path.clone())
        .collect::<BTreeSet<_>>().into_iter().collect();
    let key = pending_key(scope, user, session, "writer", path, &brk.symbol);
    let _ = store.kv_put(PENDING, &key, &json!({
        "side": "writer", "user": user, "session": session, "path": path, "symbol": brk.symbol, "kind": brk.kind,
        "new_name": brk.new_name, "callers": own, "updated": [], "live": live.len(), "opened": at,
    }), at);
    // each live teammate is told before their next edit of that file
    // (`inbound`), and their side opens then
}

#[allow(clippy::too_many_arguments)]
fn open_teammate(store: &Store, scope: &str, user: &str, session: &str, brk: &Break, def: &str, caller: &Caller, by: &str, at: f64) {
    let key = pending_key(scope, user, session, "teammate", &caller.path, &brk.symbol);
    if store.kv_get(PENDING, &key).is_some() {
        return;
    }
    let _ = store.kv_put(PENDING, &key, &json!({
        "side": "teammate", "user": user, "session": session, "path": caller.path, "caller": caller.anchor(),
        "def": def, "symbol": brk.symbol, "kind": brk.kind, "new_name": brk.new_name, "by": by, "opened": at,
    }), at);
}

/// Whether written code still names `name`: a call, a reference, an edge.
pub fn names(symbols: &Map<String, Value>, name: &str) -> bool {
    let name = bare(name);
    symbols.values().any(|entry| {
        let refs = entry.get("refs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).any(|r| bare(r) == name);
        let edges = entry.get("edges").and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_array).any(|e| e.first().and_then(Value::as_str).is_some_and(|t| bare(t) == name)
                || e.get(1).and_then(Value::as_str) == Some(name));
        let sites = entry.get("sites").and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_array).any(|s| s.first().and_then(Value::as_str).is_some_and(|t| bare(t) == name));
        refs || edges || sites
    })
}

fn settle(store: &Store, scope: &str, key: &str, record: &Value, outcome: &str, by: &str, at: f64) {
    let _ = store.kv_delete(PENDING, key);
    let _ = store.ledger_append(scope, "reach_outcome", &json!({
        "side": text(record, "side"), "outcome": outcome, "settled_by": by,
        "user": text(record, "user"), "session": text(record, "session"),
        "path": text(record, "path"), "symbol": text(record, "symbol"), "kind": text(record, "kind"),
        "opened": record.get("opened").cloned().unwrap_or(json!(0)), "settled_at": at,
    }), now());
}

/// A write of `path` by this agent, with the written file's symbols: what
/// it did about the warnings it was given.
///
/// - the changer, writing the changed file: the old name still there is
///   `kept_old_name`. Writing a caller: once every caller it was told of no
///   longer names the old symbol, `updated_callers`.
/// - the teammate, writing the file that called it: still naming the old
///   symbol is `wrote_against_old`; not, `adapted`. When the change never
///   happened (the old name is still in the changed file), `not_needed`.
pub fn on_write(store: &Store, scope: &str, user: &str, session: &str, path: &str, symbols: &Map<String, Value>) {
    if session.is_empty() {
        return;
    }
    let stamp = now();
    let prefix = format!("{scope}|{}|", crate::presence::agent_id(user, session));
    for (key, mut record) in store.kv_list(PENDING, &prefix) {
        let (symbol, kind) = (text(&record, "symbol"), text(&record, "kind"));
        match text(&record, "side").as_str() {
            "writer" => {
                if text(&record, "path") == path {
                    if kind != "signature" && symbols.contains_key(&symbol) {
                        settle(store, scope, &key, &record, "kept_old_name", "write", stamp);
                    }
                    continue;
                }
                let callers: Vec<String> = record.get("callers").and_then(Value::as_array).into_iter().flatten()
                    .filter_map(Value::as_str).map(str::to_string).collect();
                if !callers.iter().any(|c| c == path) {
                    continue;
                }
                let mut updated: BTreeSet<String> = record.get("updated").and_then(Value::as_array).into_iter().flatten()
                    .filter_map(Value::as_str).map(str::to_string).collect();
                if kind == "signature" || !names(symbols, &symbol) {
                    updated.insert(path.to_string());
                }
                if callers.iter().all(|c| updated.contains(c)) {
                    settle(store, scope, &key, &record, "updated_callers", "write", stamp);
                } else {
                    record["updated"] = json!(updated);
                    let _ = store.kv_put(PENDING, &key, &record, stamp);
                }
            }
            "teammate" => {
                if text(&record, "path") != path {
                    continue;
                }
                let def = text(&record, "def");
                let still = crate::codegraph::symbols_of(store, scope, &def).contains_key(&symbol);
                let outcome = if kind != "signature" && still {
                    "not_needed"
                } else if kind != "signature" && names(symbols, &symbol) {
                    "wrote_against_old"
                } else {
                    "adapted"
                };
                settle(store, scope, &key, &record, outcome, "write", stamp);
            }
            _ => {}
        }
    }
}

/// Every pending outcome of the repo with no settling write in
/// [`SETTLE_AFTER_S`]: the changer `partly_updated` or `left_callers`, the
/// teammate `no_write`.
pub fn sweep(store: &Store, scope: &str, at: f64) -> usize {
    let mut settled = 0;
    for (key, record) in store.kv_list(PENDING, &format!("{scope}|")) {
        let opened = record.get("opened").and_then(Value::as_f64).unwrap_or(0.0);
        if at - opened < SETTLE_AFTER_S {
            continue;
        }
        let outcome = match text(&record, "side").as_str() {
            "writer" if record.get("updated").and_then(Value::as_array).is_some_and(|u| !u.is_empty()) => "partly_updated",
            "writer" if record.get("callers").and_then(Value::as_array).is_some_and(|c| c.is_empty()) => "told_teammate_only",
            "writer" => "left_callers",
            _ => "no_write",
        };
        settle(store, scope, &key, &record, outcome, "timeout", opened + SETTLE_AFTER_S);
        settled += 1;
    }
    settled
}

/// What the warnings did, since `since`: how many, and how each side
/// settled. The numbers that decide whether a warning is enough.
pub fn stats(store: &Store, scope: &str, since: f64, mine: &dyn Fn(&str) -> bool) -> Value {
    sweep(store, scope, now());
    let (mut writer, mut teammate) = (0usize, 0usize);
    let mut live = 0usize;
    for row in store.ledger_since_kinds(scope, since, &["reach_warned"]) {
        if !mine(&text(&row.payload, "user")) {
            continue;
        }
        let changes = row.payload.get("changes").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
        if text(&row.payload, "side") == "teammate" {
            teammate += changes;
        } else {
            writer += changes;
            live += row.payload.get("changes").and_then(Value::as_array).into_iter().flatten()
                .filter(|c| c.get("live").and_then(Value::as_array).is_some_and(|l| !l.is_empty())).count();
        }
    }
    let mut outcomes: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for row in store.ledger_since_kinds(scope, since, &["reach_outcome"]) {
        if mine(&text(&row.payload, "user")) {
            *outcomes.entry(text(&row.payload, "side")).or_default().entry(text(&row.payload, "outcome")).or_default() += 1;
        }
    }
    json!({"writer": writer, "with_live_teammate": live, "teammate": teammate, "outcomes": outcomes})
}

/// `stats` as a line for the day, "" when no warning was given.
pub fn day_line(stats: &[Value]) -> String {
    let sum = |key: &str| stats.iter().filter_map(|s| s.get(key).and_then(Value::as_u64)).sum::<u64>() as usize;
    let (writer, teammate) = (sum("writer"), sum("teammate"));
    if writer + teammate == 0 {
        return String::new();
    }
    let count = |side: &str, outcome: &str| stats.iter()
        .filter_map(|s| s.pointer(&format!("/outcomes/{side}/{outcome}")).and_then(Value::as_u64)).sum::<u64>() as usize;
    let mut parts: Vec<String> = Vec::new();
    let acted = count("writer", "kept_old_name") + count("writer", "updated_callers");
    if writer > 0 {
        parts.push(format!("{} reached code in other files ({acted} handled)", plural(writer, "change of your agents'", "changes of your agents'")));
    }
    if teammate > 0 {
        parts.push(format!("{} of a teammate's change to code they call ({} adapted, {} wrote against the old name)",
            plural(teammate, "agent of yours was told", "times your agents were told"), count("teammate", "adapted"), count("teammate", "wrote_against_old")));
    }
    format!("Cork warned that {}.", parts.join("; "))
}

/// The landing's interface changes that work other sessions have not landed
/// calls: their unpushed files that name a symbol this landing renames or
/// removes, where the old name is gone from the changed file (a change that
/// kept it as an alias breaks nobody). `changed` is the landing's `{path,
/// symbol, kind}` list, as `merge::preview_landing` takes it. Advice only.
pub fn landing_reach(store: &Store, scope: &str, user: &str, session: &str, changed: &[Value]) -> Vec<Value> {
    let breaking: Vec<(String, String, String)> = changed
        .iter()
        .map(|c| (text(c, "path"), text(c, "symbol"), text(c, "kind")))
        .filter(|(p, s, k)| !p.is_empty() && !s.is_empty() && matches!(k.as_str(), "renamed" | "removed"))
        .take(50)
        .collect();
    if breaking.is_empty() || session.is_empty() {
        return Vec::new();
    }
    let graph = graphview::snapshot(store, scope);
    let branch = crate::branches::of(store, scope, user, session);
    let mut writers: BTreeMap<String, Option<(String, String, f64)>> = BTreeMap::new();
    let mut out: Vec<Value> = Vec::new();
    for (path, symbol, kind) in breaking {
        // still defined where it was: the old name works, nothing breaks
        if crate::codegraph::symbols_of(store, scope, &path).contains_key(&symbol) {
            continue;
        }
        for caller in callers(&graph, &path, &symbol) {
            let writer = writers
                .entry(caller.path.clone())
                .or_insert_with(|| live_writer(store, scope, user, session, &branch, &caller.path))
                .clone();
            let Some((their_user, their_session, _)) = writer else { continue };
            out.push(json!({
                "path": path, "symbol": symbol, "kind": kind,
                "caller": caller.anchor(), "at": caller.place(),
                "who": crate::inflight::author_label(store, user, &their_user),
                "by_session": their_session,
            }));
            break; // one caller per change: the rest are in the same work
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str, symbols: Value, imports: Value) -> Value {
        json!({"path": path, "language": "python", "symbols": symbols, "imports": imports, "ts": 1.0})
    }

    /// tax.py's compute_tax, called from billing.py (Ana's) and quote.py.
    fn repo() -> (Store, &'static str) {
        let db = Store::open(std::path::Path::new(":memory:")).unwrap();
        let scope = "w:r";
        let import = json!([{"module": "tax", "names": [["compute_tax", "compute_tax"]]}]);
        crate::codegraph::update_file(&db, scope, "tax.py", record("tax.py", json!({"compute_tax": {"kind": "function",
            "edges": [], "span": [1, 2], "params": ["amount", "rate"], "sites": []}}), json!([])), 1.0);
        crate::codegraph::update_file(&db, scope, "billing.py", record("billing.py", json!({"invoice_total": {"kind": "function",
            "edges": [["compute_tax", "", "calls"]], "span": [4, 6], "params": ["lines"],
            "sites": [["sum", 5, "lines"], ["compute_tax", 6, "subtotal, 0.2"]]}}), import.clone()), 1.0);
        crate::codegraph::update_file(&db, scope, "quote.py", record("quote.py", json!({"quote": {"kind": "function",
            "edges": [["compute_tax", "", "calls"]], "span": [4, 5], "params": ["amount"],
            "sites": [["compute_tax", 5, "amount, 0.1"]]}}), import), 1.0);
        (db, scope)
    }

    const BILLING: &str = "from tax import compute_tax\n";

    fn rename() -> Vec<Break> {
        vec![Break { symbol: "compute_tax".into(), kind: "renamed".into(), new_name: "tax_for".into(), signature: String::new() }]
    }

    fn ana_is_writing_billing(db: &Store, scope: &str) {
        crate::freshness::saw(db, scope, "ana@x.com", "a1", "billing.py", &crate::freshness::fingerprint_content(BILLING), true);
    }

    fn outcomes(db: &Store, scope: &str) -> Vec<(String, String)> {
        db.ledger_since_kinds(scope, 0.0, &["reach_outcome"]).into_iter()
            .map(|r| (text(&r.payload, "side"), text(&r.payload, "outcome"))).collect()
    }

    fn symbols(entries: Value) -> Map<String, Value> {
        entries.as_object().cloned().unwrap()
    }

    #[test]
    fn the_callers_of_a_symbol_are_found_in_other_files_with_their_lines() {
        let (db, scope) = repo();
        let graph = graphview::snapshot(&db, scope);
        let found = callers(&graph, "tax.py", "compute_tax");
        let places: Vec<String> = found.iter().map(Caller::place).collect();
        assert_eq!(places, vec!["billing.py:6 (`invoice_total`)", "quote.py:5 (`quote`)"], "{found:?}");
        assert!(callers(&graph, "tax.py", "nothing_here").is_empty());
    }

    #[test]
    fn a_rename_nobody_is_writing_against_names_its_callers_once() {
        let (db, scope) = repo();
        let reach = check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]);
        let notice = reach.notice.unwrap();
        assert!(notice.contains("Renaming `compute_tax` to `tax_for` reaches past tax.py: 2 places in other files call it: \
billing.py:6 (`invoice_total`) and quote.py:5 (`quote`). Update them in this change."), "{notice}");
        // the same change again: already said
        assert!(check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]).notice.is_none());
        // nothing calls it: nothing said
        let lone = vec![Break { symbol: "unused".into(), kind: "removed".into(), ..Default::default() }];
        assert!(check(&db, scope, "kevin@x.com", "k1", "tax.py", &lone, &[]).notice.is_none());
    }

    #[test]
    fn callers_the_same_step_writes_are_not_said() {
        let (db, scope) = repo();
        let with = vec!["billing.py".to_string(), "quote.py".to_string()];
        assert!(check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &with).notice.is_none());
    }

    #[test]
    fn a_rename_a_teammate_is_writing_against_is_a_warning_with_who_and_where() {
        let (db, scope) = repo();
        ana_is_writing_billing(&db, scope);
        let reach = check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]);
        let line = reach.notice.expect("warned");
        assert!(line.contains("Renaming `compute_tax` to `tax_for` in tax.py breaks work in progress."), "{line}");
        assert!(line.contains("is writing billing.py, which calls it at billing.py:6 (`invoice_total`), and has not pushed. \
1 other place calls it too: quote.py:5 (`quote`)."), "{line}");
        assert!(line.contains("keep `compute_tax` as an alias of `tax_for` until they land"), "{line}");
        assert!(line.contains("anchor=\"billing.py::invoice_total\""), "{line}");
        assert!(!line.contains("retry"), "a warning, never a hold: {line}");
        assert_eq!(reach.warned[0]["live"][0]["user"], "ana@x.com");
        assert_eq!(db.ledger_since_kinds(scope, 0.0, &["reach_warned"]).len(), 1);
    }

    #[test]
    fn a_teammate_who_landed_or_works_on_another_branch_is_not_work_in_progress() {
        let (db, scope) = repo();
        ana_is_writing_billing(&db, scope);
        db.ledger_append(scope, "landed", &json!({"user": "ana@x.com", "session": "a1"}), now() + 1.0).unwrap();
        let line = check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]).notice.unwrap();
        assert!(line.contains("reaches past") && !line.contains("in progress"), "landed: a caller like any other: {line}");

        let (db, scope) = repo();
        ana_is_writing_billing(&db, scope);
        crate::branches::note(&db, scope, "kevin@x.com", "k1", "main", "");
        crate::branches::note(&db, scope, "ana@x.com", "a1", "feat/invoices", "");
        let line = check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]).notice.unwrap();
        assert!(!line.contains("in progress"), "another branch meets it at the merge: {line}");
    }

    #[test]
    fn what_the_changer_did_next_is_recorded() {
        // it kept the old name as an alias
        let (db, scope) = repo();
        check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]);
        on_write(&db, scope, "kevin@x.com", "k1", "tax.py", &symbols(json!({"tax_for": {}, "compute_tax": {}})));
        assert_eq!(outcomes(&db, scope), vec![("writer".into(), "kept_old_name".into())]);

        // it updated every caller it was told of
        let (db, scope) = repo();
        check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]);
        on_write(&db, scope, "kevin@x.com", "k1", "tax.py", &symbols(json!({"tax_for": {}})));
        on_write(&db, scope, "kevin@x.com", "k1", "billing.py", &symbols(json!({"invoice_total": {"edges": [["tax_for", "", "calls"]]}})));
        assert!(outcomes(&db, scope).is_empty(), "one of two callers");
        on_write(&db, scope, "kevin@x.com", "k1", "quote.py", &symbols(json!({"quote": {"sites": [["tax_for", 5, "amount"]]}})));
        assert_eq!(outcomes(&db, scope), vec![("writer".into(), "updated_callers".into())]);

        // it left them: the time settles it
        let (db, scope) = repo();
        check(&db, scope, "kevin@x.com", "k1", "tax.py", &rename(), &[]);
        assert_eq!(sweep(&db, scope, now() + SETTLE_AFTER_S + 1.0), 1);
        assert_eq!(outcomes(&db, scope), vec![("writer".into(), "left_callers".into())]);
    }

    fn hot_rename(db: &Store, scope: &str) {
        let event = json!({"symbol": "compute_tax", "kind": "renamed", "confidence": "certain", "new_name": "tax_for"});
        let _ = db.eph_set(&format!("hot:{scope}:{}:kevin@x.com#k1", crate::repo::path_key("tax.py")),
            &json!({"path": "tax.py", "user": "kevin@x.com", "session": "k1", "ts": now(), "events": [event]}), Some(600.0));
    }

    #[test]
    fn the_teammate_hears_it_before_their_next_edit_of_the_caller_once() {
        let (db, scope) = repo();
        hot_rename(&db, scope);
        let (lines, facts) = inbound(&db, scope, "ana@x.com", "a1", "billing.py");
        assert_eq!(lines, vec!["Cork: kevin@x.com renamed `compute_tax` to `tax_for` in tax.py (not pushed yet); \
billing.py calls it at billing.py:6 (`invoice_total`): write against `tax_for`.".to_string()], "{lines:?}");
        assert_eq!(facts, vec!["tax.py::compute_tax|ren|tax_for".to_string()]);
        // said once, and the Δ lines count it as said
        assert!(inbound(&db, scope, "ana@x.com", "a1", "billing.py").0.is_empty());
        assert!(crate::deltas::was_told(&db, scope, "a1", &facts[0]));
        // a file that does not call it hears nothing; nor does the changer
        assert!(inbound(&db, scope, "bob@x.com", "b1", "notes.py").0.is_empty());
        assert!(inbound(&db, scope, "kevin@x.com", "k1", "quote.py").0.is_empty());
    }

    #[test]
    fn what_the_teammate_wrote_next_is_recorded() {
        let (db, scope) = repo();
        hot_rename(&db, scope);
        // the rename landed in the map: tax.py has tax_for, not compute_tax
        crate::codegraph::update_file(&db, scope, "tax.py", record("tax.py", json!({"tax_for": {"kind": "function",
            "edges": [], "span": [1, 2], "params": ["amount", "rate"], "sites": []}}), json!([])), 2.0);
        inbound(&db, scope, "ana@x.com", "a1", "billing.py");
        on_write(&db, scope, "ana@x.com", "a1", "billing.py", &symbols(json!({"invoice_total": {"sites": [["compute_tax", 6, ""]]}})));
        assert_eq!(outcomes(&db, scope), vec![("teammate".into(), "wrote_against_old".into())]);

        let (db, scope) = repo();
        hot_rename(&db, scope);
        crate::codegraph::update_file(&db, scope, "tax.py", record("tax.py", json!({"tax_for": {"kind": "function",
            "edges": [], "span": [1, 2], "params": [], "sites": []}}), json!([])), 2.0);
        inbound(&db, scope, "ana@x.com", "a1", "billing.py");
        on_write(&db, scope, "ana@x.com", "a1", "billing.py", &symbols(json!({"invoice_total": {"sites": [["tax_for", 6, ""]]}})));
        assert_eq!(outcomes(&db, scope), vec![("teammate".into(), "adapted".into())]);
        let all = |_: &str| true;
        let stats = stats(&db, scope, 0.0, &all);
        assert_eq!(stats["teammate"], 1);
        assert_eq!(stats["outcomes"]["teammate"]["adapted"], 1);
        assert!(day_line(&[stats]).contains("1 adapted, 0 wrote against the old name"));
    }

    #[test]
    fn a_landing_hears_which_unpushed_work_calls_what_it_renames() {
        let (db, scope) = repo();
        ana_is_writing_billing(&db, scope);
        let changed = vec![json!({"path": "tax.py", "symbol": "compute_tax", "kind": "renamed"}),
                           json!({"path": "tax.py", "symbol": "compute_tax", "kind": "body"})];
        // the old name is still in tax.py: an alias, nothing breaks
        assert!(landing_reach(&db, scope, "kevin@x.com", "k1", &changed).is_empty());
        crate::codegraph::update_file(&db, scope, "tax.py", record("tax.py", json!({"tax_for": {"kind": "function",
            "edges": [], "span": [1, 2], "params": [], "sites": []}}), json!([])), 2.0);
        // billing.py's call to compute_tax now points nowhere the graph knows:
        // the stale name is read from the landing's own list
        let found = landing_reach(&db, scope, "kevin@x.com", "k1", &changed);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["caller"], "billing.py::invoice_total");
        assert_eq!(found[0]["at"], "billing.py:6 (`invoice_total`)");
        // a body edit reaches no caller
        assert!(landing_reach(&db, scope, "kevin@x.com", "k1", &changed[1..]).is_empty());
    }
}
