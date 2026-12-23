//! One question, one answer: `explore`.
//!
//! The graph never rides in a briefing whole. A repo's graph is tens of
//! thousands of edges; the briefing carries only the slice for the code
//! about to change, and the gate and the landing read the rest on the
//! server and say only what they find. When an agent needs more, it asks
//! one question and gets the answer to it, inside a budget it sets: what the
//! code is, what it calls, who calls it and from where, how it is reached
//! from an entry point, which tests reach it, and who is working on it now.
//! Nearest and live first. What does not fit is counted and named, never
//! dropped without a word, so a short answer never reads as "nothing else".
//!
//! The question is a name (`compute_tax`), a place (`billing.py`,
//! `billing.py::invoice_total`) or words (`where is tax rounded`). With
//! `to`, the answer is also how the two connect. Across repos, the same
//! question is put to every repo of the workspace the caller may read.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{json, Value};

use crate::graphview::{self, Overlays, Snapshot};
use crate::store::Store;

/// The answer's size when the caller names none, in tokens.
pub const DEFAULT_BUDGET: usize = 1_200;
pub const MAX_BUDGET: usize = 4_000;
const MIN_BUDGET: usize = 300;
/// How far dependents are counted, and tests looked for.
const REACH_DEPTH: usize = 3;
/// How far back an entry point is looked for.
const ENTRY_DEPTH: usize = 8;
/// Other matches named beside the one explored.
const ALSO: usize = 4;
/// Repos one question is put to, at most.
pub const MAX_REPOS: usize = 20;

const STOP: [&str; 24] = [
    "a", "an", "the", "is", "are", "where", "what", "which", "who", "how", "does", "do", "of", "in", "on", "to",
    "for", "and", "or", "it", "that", "this", "with", "from",
];

/// A name or a phrase as lowercase words: `computeTax`, `compute_tax` and
/// `compute tax` are the same two words.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            if ch.is_uppercase() && prev_lower && !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            prev_lower = ch.is_lowercase() || ch.is_ascii_digit();
            current.extend(ch.to_lowercase());
        } else {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            prev_lower = false;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn bare(symbol: &str) -> &str {
    symbol.rsplit("::").next().unwrap_or(symbol).rsplit('.').next().unwrap_or(symbol)
}

/// The nodes a question names, best first, with how well each matches. A
/// place or an exact name wins outright; words are scored by how many of
/// them the symbol's name and file share, then by how much depends on it.
pub fn resolve(graph: &Snapshot, query: &str) -> Vec<(String, i64)> {
    let query = query.trim().trim_matches('`');
    if query.is_empty() {
        return Vec::new();
    }
    if let Some((path, symbol)) = query.split_once("::") {
        if let Some(nid) = graphview::find_node(graph, path, symbol) {
            return vec![(nid, 1_000)];
        }
    }
    let looks_like_path = query.contains('/') || query.rsplit_once('.').is_some_and(|(_, ext)| (1..=5).contains(&ext.len()) && !ext.contains(' '));
    if looks_like_path {
        if let Some(nid) = graphview::find_node(graph, query, "") {
            return vec![(nid, 1_000)];
        }
    }
    let rank = |nid: &String| -((graph.in_degree(nid) * 2 + graph.out_degree(nid)) as i64);
    // the name itself, anywhere: several same-named symbols are all candidates
    let mut exact: Vec<&String> = graph
        .nodes
        .iter()
        .filter(|(nid, data)| graphview::internal(nid) && !data.symbol.is_empty() && (data.symbol == query || bare(&data.symbol) == query))
        .map(|(nid, _)| nid)
        .collect();
    if !exact.is_empty() {
        exact.sort_by_key(|nid| (graphview::is_test_path(&graph.nodes[*nid].path), rank(nid)));
        return exact.into_iter().map(|nid| (nid.clone(), 900)).collect();
    }
    let wanted: Vec<String> = words(query).into_iter().filter(|w| w.len() > 1 && !STOP.contains(&w.as_str())).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i64, bool, i64, String)> = Vec::new();
    for (nid, data) in &graph.nodes {
        if !graphview::internal(nid) {
            continue;
        }
        let name: BTreeSet<String> = words(bare(&data.symbol)).into_iter().collect();
        let place: BTreeSet<String> = words(&data.path).into_iter().collect();
        let mut score = 0i64;
        for w in &wanted {
            if name.contains(w) {
                score += 10;
            } else if name.iter().any(|n| n.len() > 3 && (n.starts_with(w.as_str()) || w.starts_with(n.as_str()))) {
                score += 6;
            } else if place.contains(w) {
                score += 3;
            }
        }
        if score == 0 {
            continue;
        }
        // a symbol over its file, when both match as well
        if !data.symbol.is_empty() {
            score += 1;
        }
        scored.push((-score, graphview::is_test_path(&data.path), rank(nid), nid.clone()));
    }
    scored.sort();
    scored.into_iter().take(ALSO + 1).map(|(score, _, _, nid)| (nid, -score)).collect()
}

fn line_of(row: &Value) -> i64 {
    row.get("calls").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|c| c.get("line").and_then(Value::as_i64)).find(|l| *l > 0).unwrap_or(0)
}

fn place(path: &str, symbol: &str, line: i64) -> String {
    let at = if line > 0 { format!("{path}:{line}") } else { path.to_string() };
    if symbol.is_empty() { at } else { format!("{at} `{symbol}`") }
}

/// The shortest ways this node is reached from code nothing calls (a route,
/// a command, a main), outside tests: each chain from the entry point to it.
fn entry_chains(graph: &Snapshot, nid: &str, want: usize) -> Vec<Vec<String>> {
    let mut came_from: BTreeMap<String, String> = BTreeMap::new();
    let mut depth: BTreeMap<String, usize> = BTreeMap::new();
    let mut queue: VecDeque<String> = VecDeque::from([nid.to_string()]);
    depth.insert(nid.to_string(), 0);
    let mut roots: Vec<String> = Vec::new();
    while let Some(current) = queue.pop_front() {
        let d = depth[&current];
        let preds: Vec<&String> = graph
            .predecessors(&current)
            .filter(|p| graph.nodes.get(*p).is_some_and(|n| !graphview::is_test_path(&n.path) && !n.symbol.is_empty()))
            .collect();
        if preds.is_empty() {
            if current != nid {
                roots.push(current.clone());
                if roots.len() >= want {
                    break;
                }
            }
            continue;
        }
        if d >= ENTRY_DEPTH {
            continue;
        }
        for p in preds {
            if !depth.contains_key(p) {
                depth.insert(p.clone(), d + 1);
                came_from.insert(p.clone(), current.clone());
                queue.push_back(p.clone());
            }
        }
    }
    roots
        .into_iter()
        .map(|root| {
            let mut chain = vec![root.clone()];
            let mut cursor = root;
            while let Some(next) = came_from.get(&cursor) {
                chain.push(next.clone());
                cursor = next.clone();
            }
            chain
        })
        .collect()
}

fn chain_text(graph: &Snapshot, chain: &[String]) -> String {
    chain
        .iter()
        .map(|nid| {
            let data = graph.nodes.get(nid);
            let symbol = data.map(|d| bare(&d.symbol).to_string()).unwrap_or_default();
            let path = data.map(|d| d.path.clone()).unwrap_or_default();
            if symbol.is_empty() { path } else { format!("{symbol} ({path})") }
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

/// Roughly how many tokens a value costs an agent to read.
pub fn tokens_of(value: &Value) -> usize {
    serde_json::to_string(value).map(|s| s.len() / 4).unwrap_or(0)
}

/// The answer to one question about one repo.
#[allow(clippy::too_many_arguments)]
pub fn explore(
    store: &Store, scope: &str, graph: &Snapshot, overlays: &Overlays, query: &str, to: &str, budget: usize,
) -> Value {
    let budget = budget.clamp(MIN_BUDGET, MAX_BUDGET);
    let found = resolve(graph, query);
    let Some((nid, _)) = found.first().cloned() else {
        let mut miss = json!({
            "ok": false, "query": query,
            "error": format!("nothing in the graph matches {}", crate::compat::python_repr(query)),
            "why": "the graph holds the files Cork has seen (indexed at session start, read or written); a file it has never seen has no node yet",
        });
        if graph.nodes.is_empty() {
            miss["fix"] = json!("no file of this repo has reached Cork yet: start a session in it with the hooks installed");
        }
        return miss;
    };
    let data = graph.nodes.get(&nid).cloned().unwrap_or_default();
    let mut answer = serde_json::Map::new();
    answer.insert("ok".into(), json!(true));
    answer.insert("query".into(), json!(query));

    // what it is: the parser's facts, not a model's
    let entry = if data.symbol.is_empty() { Value::Null } else {
        crate::codegraph::symbols_of(store, scope, &data.path).get(&data.symbol).cloned().unwrap_or(Value::Null)
    };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut what = json!({"id": nid, "path": data.path, "symbol": data.symbol, "kind": data.kind});
    let span = data.span();
    if span != json!([0, 0]) {
        what["lines"] = span;
    }
    for key in ["signature", "doc"] {
        let said = text(&entry, key);
        if !said.is_empty() {
            what[key] = json!(said);
        }
    }
    if data.symbol.is_empty() {
        // a file: what it defines, by name
        let defines: Vec<String> = graph.nodes.values().filter(|n| n.path == data.path && !n.symbol.is_empty())
            .map(|n| n.symbol.clone()).collect();
        what["defines"] = json!(defines);
    }
    answer.insert("found".into(), what);

    // who is on it now: in-flight work, owner, notes, a live breaking change
    let decorated = graphview::decorate(vec![json!({"id": nid})], overlays).pop().unwrap_or(Value::Null);
    let mut live = serde_json::Map::new();
    for key in ["owner", "in_flight", "memory"] {
        if let Some(v) = decorated.get(key) {
            live.insert(key.into(), v.clone());
        }
    }
    if let Some(breaking) = overlays.breaking.get(&nid) {
        live.insert("breaking".into(), breaking.clone());
    }
    if let Some((user, session, ts)) = crate::freshness::latest_writer(store, scope, &data.path) {
        if crate::store::now() - ts < 1_800.0 && !session.is_empty() {
            live.insert("last_write".into(), json!({"by": user, "age_s": (crate::store::now() - ts).round()}));
        }
    }
    if !live.is_empty() {
        answer.insert("live".into(), Value::Object(live));
    }

    // who calls it, from where; then how far that reaches, and which tests
    let levels = graphview::blast_radius(graph, &nid, REACH_DEPTH);
    let mut called_by: Vec<Value> = Vec::new();
    let mut tests: BTreeSet<String> = BTreeSet::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut counts: Vec<usize> = Vec::new();
    for (depth, level) in levels.iter().enumerate() {
        counts.push(level.len());
        for row in level {
            let (path, symbol) = (text(row, "path"), text(row, "symbol"));
            if graphview::is_test_path(&path) {
                tests.insert(path.clone());
                continue;
            }
            files.insert(path.clone());
            if depth == 0 {
                called_by.push(json!(place(&path, &symbol, line_of(row))));
            }
        }
    }
    answer.insert("called_by".into(), json!(called_by));
    // what it calls, inside the repo, most depended-on first
    let mut calls: Vec<(i64, String)> = graph
        .out
        .get(&nid)
        .into_iter()
        .flatten()
        .filter(|(to, _)| graphview::internal(to) && graph.nodes.get(*to).is_some_and(|n| !n.symbol.is_empty()))
        .map(|(to, edge)| {
            let n = &graph.nodes[to];
            let name = if edge.kind == "calls" { place(&n.path, &n.symbol, 0) } else { format!("{} ({})", place(&n.path, &n.symbol, 0), edge.kind) };
            (-(graph.in_degree(to) as i64), name)
        })
        .collect();
    calls.sort();
    answer.insert("calls".into(), json!(calls.into_iter().map(|(_, n)| n).collect::<Vec<_>>()));
    let chains: Vec<String> = entry_chains(graph, &nid, 2).iter().map(|c| chain_text(graph, c)).collect();
    if !chains.is_empty() {
        answer.insert("reached_from".into(), json!(chains));
    }
    answer.insert("tests".into(), json!(tests.into_iter().collect::<Vec<_>>()));
    let total: usize = counts.iter().sum();
    answer.insert("reach".into(), json!({
        "dependents": total, "by_hop": counts, "files": files.len(),
        "verdict": if total == 0 { "nothing else in the graph depends on this".to_string() } else {
            format!("{total} dependent(s) within {} hop(s), in {} file(s)", counts.len(), files.len())
        },
    }));
    if graph.partial.is_some() {
        answer.insert("partial".into(), json!("a huge repo: dependents outside the working set are not counted"));
    }
    let also: Vec<Value> = found.iter().skip(1).take(ALSO).map(|(other, _)| json!(other)).collect();
    if !also.is_empty() {
        answer.insert("also".into(), json!(also));
    }

    // how it connects to something else
    if !to.trim().is_empty() {
        match resolve(graph, to).first() {
            Some((other, _)) => {
                let (p, s) = graphview::split_node(other);
                let view = graphview::path_view(graph, &data.path, &data.symbol, p, s);
                let nodes: Vec<String> = view.get("nodes").and_then(Value::as_array).into_iter().flatten()
                    .filter_map(Value::as_str).map(str::to_string).collect();
                answer.insert("connects".into(), if nodes.is_empty() {
                    json!({"to": other, "connected": false})
                } else {
                    json!({"to": other, "connected": true, "hops": nodes.len() - 1, "chain": chain_text(graph, &nodes)})
                });
            }
            None => {
                answer.insert("connects".into(), json!({"to": to, "error": "nothing in the graph matches it"}));
            }
        }
    }
    let mut answer = Value::Object(answer);
    fit(&mut answer, budget);
    answer
}

/// Cut the longest lists, least needed first, until the answer fits its
/// budget, and say what was cut and where the rest is.
pub fn fit(answer: &mut Value, budget: usize) {
    const ORDER: [&str; 5] = ["also", "tests", "calls", "reached_from", "called_by"];
    let mut cut: BTreeMap<&str, usize> = BTreeMap::new();
    while tokens_of(answer) > budget {
        // the least needed list that still has more than one item
        let Some(key) = ORDER.iter().copied().find(|k| answer.get(*k).and_then(Value::as_array).is_some_and(|a| a.len() > 1))
            .or_else(|| ORDER.iter().copied().find(|k| answer.get(*k).and_then(Value::as_array).is_some_and(|a| !a.is_empty())))
        else {
            break;
        };
        if let Some(list) = answer.get_mut(key).and_then(Value::as_array_mut) {
            let drop = (list.len() / 2).max(1);
            let keep = list.len() - drop;
            list.truncate(keep);
            *cut.entry(key).or_insert(0) += drop;
        }
    }
    if !cut.is_empty() {
        answer["more"] = json!(cut);
        answer["for_more"] = json!("a larger budget, or blast_radius for every dependent and get_symbol for a whole module");
    }
}

/// One question put to several repos: the best match is explored where it
/// is; the other repos' matches are named, one line each.
pub fn across(answers: Vec<(String, Value)>, budget: usize) -> Value {
    let score = |v: &Value| -> i64 {
        if v.get("ok").and_then(Value::as_bool) != Some(true) {
            return -1;
        }
        v.get("reach").and_then(|r| r.get("dependents")).and_then(Value::as_i64).unwrap_or(0)
    };
    let mut hits: Vec<(String, Value)> = answers.into_iter().filter(|(_, v)| v.get("ok").and_then(Value::as_bool) == Some(true)).collect();
    if hits.is_empty() {
        return json!({"ok": false, "error": "nothing in any repo you can read matches it"});
    }
    hits.sort_by_key(|(_, v)| -score(v));
    let (repo, mut best) = hits.remove(0);
    best["repo_id"] = json!(repo);
    let elsewhere: Vec<Value> = hits
        .iter()
        .map(|(repo, v)| json!({"repo_id": repo, "found": v.pointer("/found/id").cloned().unwrap_or(Value::Null),
            "dependents": v.pointer("/reach/dependents").cloned().unwrap_or(json!(0))}))
        .collect();
    if !elsewhere.is_empty() {
        best["elsewhere"] = json!(elsewhere);
    }
    fit(&mut best, budget);
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str, symbols: Value, imports: Value) -> Value {
        json!({"path": path, "language": "python", "symbols": symbols, "imports": imports, "ts": 1.0})
    }

    /// routes.py::checkout -> billing.py::invoice_total -> tax.py::compute_tax,
    /// with a test of the invoice.
    fn repo() -> (Store, &'static str) {
        let db = Store::open(std::path::Path::new(":memory:")).unwrap();
        let scope = "w:r";
        let put = |path: &str, symbols: Value, imports: Value| {
            crate::codegraph::update_file(&db, scope, path, record(path, symbols, imports), 1.0);
        };
        put("tax.py", json!({"compute_tax": {"kind": "function", "edges": [], "span": [1, 2], "params": ["amount", "rate"],
            "sites": [], "signature": "def compute_tax(amount, rate)", "doc": "Tax on an amount, rounded to cents."}}), json!([]));
        put("billing.py", json!({"invoice_total": {"kind": "function", "edges": [["compute_tax", "", "calls"]], "span": [4, 6],
            "params": ["lines"], "sites": [["compute_tax", 6, "subtotal, 0.2"]]}}),
            json!([{"module": "tax", "names": [["compute_tax", "compute_tax"]]}]));
        put("routes.py", json!({"checkout": {"kind": "function", "edges": [["invoice_total", "", "calls"]], "span": [3, 9],
            "params": ["cart"], "sites": [["invoice_total", 8, "cart.lines"]]}}),
            json!([{"module": "billing", "names": [["invoice_total", "invoice_total"]]}]));
        put("tests/test_billing.py", json!({"test_total": {"kind": "function", "edges": [["invoice_total", "", "calls"]],
            "span": [3, 5], "params": [], "sites": [["invoice_total", 4, "[1, 2]"]]}}),
            json!([{"module": "billing", "names": [["invoice_total", "invoice_total"]]}]));
        (db, scope)
    }

    fn ask(db: &Store, scope: &str, query: &str, to: &str, budget: usize) -> Value {
        let graph = graphview::snapshot(db, scope);
        let overlays = graphview::overlays_for(db, scope, &graph, 600.0, 30.0, true, true);
        explore(db, scope, &graph, &overlays, query, to, budget)
    }

    #[test]
    fn words_split_names_however_they_are_written() {
        assert_eq!(words("computeTax"), vec!["compute", "tax"]);
        assert_eq!(words("compute_tax"), vec!["compute", "tax"]);
        assert_eq!(words("where is HTTPServer"), vec!["where", "is", "httpserver"]);
    }

    #[test]
    fn one_question_answers_what_it_is_who_calls_it_and_how_it_is_reached() {
        let (db, scope) = repo();
        let answer = ask(&db, scope, "compute_tax", "", DEFAULT_BUDGET);
        assert_eq!(answer["found"]["id"], "tax.py::compute_tax", "{answer}");
        assert_eq!(answer["found"]["signature"], "def compute_tax(amount, rate)");
        assert_eq!(answer["found"]["doc"], "Tax on an amount, rounded to cents.");
        assert_eq!(answer["called_by"], json!(["billing.py:6 `invoice_total`"]));
        assert_eq!(answer["reached_from"], json!(["checkout (routes.py) → invoice_total (billing.py) → compute_tax (tax.py)"]));
        assert_eq!(answer["tests"], json!(["tests/test_billing.py"]));
        assert_eq!(answer["reach"]["dependents"], 3, "billing, routes and the test: {answer}");
        assert!(answer.get("more").is_none());
    }

    #[test]
    fn words_find_the_symbol_and_a_place_finds_the_file() {
        let (db, scope) = repo();
        assert_eq!(ask(&db, scope, "where is the invoice total", "", DEFAULT_BUDGET)["found"]["id"], "billing.py::invoice_total");
        assert_eq!(ask(&db, scope, "computeTax", "", DEFAULT_BUDGET)["found"]["id"], "tax.py::compute_tax");
        let file = ask(&db, scope, "billing.py", "", DEFAULT_BUDGET);
        assert_eq!(file["found"]["kind"], "file");
        assert_eq!(file["found"]["defines"], json!(["invoice_total"]));
        let miss = ask(&db, scope, "kubernetes", "", DEFAULT_BUDGET);
        assert_eq!(miss["ok"], false);
    }

    #[test]
    fn to_says_how_two_symbols_connect() {
        let (db, scope) = repo();
        let answer = ask(&db, scope, "checkout", "compute_tax", DEFAULT_BUDGET);
        assert_eq!(answer["connects"]["connected"], true, "{answer}");
        assert_eq!(answer["connects"]["hops"], 2);
        assert_eq!(answer["connects"]["chain"], "checkout (routes.py) → invoice_total (billing.py) → compute_tax (tax.py)");
    }

    #[test]
    fn an_answer_over_its_budget_says_what_it_cut() {
        let mut answer = json!({"ok": true, "found": {"id": "a.py::f"},
            "called_by": (0..80).map(|i| format!("caller_{i}.py:{i} `handler_number_{i}`")).collect::<Vec<_>>(),
            "tests": (0..30).map(|i| format!("tests/test_{i}.py")).collect::<Vec<_>>()});
        fit(&mut answer, MIN_BUDGET);
        assert!(tokens_of(&answer) <= MIN_BUDGET + 40, "{}", tokens_of(&answer));
        assert!(answer["more"]["tests"].as_u64().unwrap() > 0, "{answer}");
        assert!(answer["more"]["called_by"].as_u64().unwrap() > 0, "{answer}");
        assert!(!answer["called_by"].as_array().unwrap().is_empty(), "the nearest callers stay");
    }

    #[test]
    fn across_repos_the_best_match_is_explored_and_the_rest_are_named() {
        let (db, scope) = repo();
        let here = ask(&db, scope, "compute_tax", "", DEFAULT_BUDGET);
        let there = json!({"ok": true, "found": {"id": "lib/tax.py::compute_tax"}, "reach": {"dependents": 0}});
        let answer = across(vec![("github.com/o/other".into(), there), ("github.com/o/shop".into(), here)], DEFAULT_BUDGET);
        assert_eq!(answer["repo_id"], "github.com/o/shop");
        assert_eq!(answer["elsewhere"][0]["repo_id"], "github.com/o/other");
    }
}
