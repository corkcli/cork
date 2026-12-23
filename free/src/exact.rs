//! Compiler-exact links.
//!
//! The graph links code by name: a call to `compute_tax` reaches the
//! `compute_tax` the imports and the name index point at. That is right
//! nearly always and needs nothing from anyone, but two same-named
//! functions, a method called through a variable, or a re-export can send a
//! guess to the wrong place, or nowhere. A compiler knows. Every major
//! language has an indexer that writes what the compiler knows as SCIP
//! (`scip-typescript`, `scip-python`, `rust-analyzer scip`, `scip-java`,
//! `scip-go`, `scip-clang`, `scip-ruby`, `scip-dotnet`), and the hook reads
//! that index on the person's machine and sends only names: for each symbol
//! of each file, the symbols it references, by path and name.
//!
//! Kept in the file's own graph record (`exact`, symbol to references), so
//! every part of Cork that reads the graph gets it with no change of its
//! own: a symbol the compiler indexed has its links from the compiler, the
//! name guesses it does not confirm go, and the ones it does are marked
//! `exact`. A rewrite of the file keeps the links of every symbol whose code
//! did not change (`carried`): what unchanged code references is the same.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::codegraph::{path_key, GRAPH_BUCKET};
use crate::store::Store;

pub const EXACT: &str = "exact";
/// Files one upload may carry, and references per symbol.
const MAX_FILES: usize = 500;
const MAX_REFS: usize = 400;

/// A record's exact links, symbol to (path, symbol) referenced.
pub fn of_record(record: &Value) -> BTreeMap<String, Vec<(String, String)>> {
    let mut out = BTreeMap::new();
    for (symbol, refs) in record.get("exact").and_then(Value::as_object).into_iter().flatten() {
        let list: Vec<(String, String)> = refs
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let pair = r.as_array()?;
                Some((pair.first()?.as_str()?.to_string(), pair.get(1)?.as_str()?.to_string()))
            })
            .take(MAX_REFS)
            .collect();
        out.insert(symbol.clone(), list);
    }
    out
}

/// What a rewrite of a file keeps of the old record's exact links: those of
/// every symbol whose code hashes the same in both. `None` when there is
/// nothing to carry.
pub fn carried(old: &Value, new: &Value) -> Option<Value> {
    let links = old.get("exact").and_then(Value::as_object)?;
    let hash = |record: &Value, symbol: &str| {
        record.pointer(&format!("/symbols/{}", symbol.replace('~', "~0").replace('/', "~1")))
            .and_then(|s| s.get("hash")).and_then(Value::as_str).unwrap_or("").to_string()
    };
    let kept: Map<String, Value> = links
        .iter()
        .filter(|(symbol, _)| {
            let before = hash(old, symbol);
            !before.is_empty() && before == hash(new, symbol)
        })
        .map(|(symbol, refs)| (symbol.clone(), refs.clone()))
        .collect();
    (!kept.is_empty()).then_some(Value::Object(kept))
}

/// A file's edges with the compiler's links folded in. `name_edges` are the
/// name resolver's; `links` the file's exact ones. A symbol the compiler
/// indexed keeps the name edges it confirms (marked exact) and those the
/// resolver took from an import (a link the compiler missed is likelier a
/// gap in the index than a wrong import), and gains the ones the names
/// missed; its other guesses go. Edges out of the repo, and the file's own
/// imports, are the resolver's alone. A link to a file or symbol the graph
/// does not have is dropped: the index can be older than the map.
pub fn fold(
    path: &str, name_edges: Vec<(String, String, String, String)>, links: &BTreeMap<String, Vec<(String, String)>>,
    known: &BTreeSet<String>, names: &BTreeMap<String, Vec<String>>,
) -> Vec<(String, String, String, String)> {
    if links.is_empty() {
        return name_edges;
    }
    let exists = |to_path: &str, to_symbol: &str| {
        known.contains(to_path) && (to_symbol.is_empty() || names.get(to_symbol).is_some_and(|paths| paths.iter().any(|p| p == to_path)))
    };
    let wanted: BTreeSet<(String, String)> = links
        .iter()
        .flat_map(|(from, refs)| refs.iter().map(move |(p, s)| (crate::graphview::node_id(path, from), crate::graphview::node_id(p, s))))
        .collect();
    let mut out: Vec<(String, String, String, String)> = Vec::new();
    let mut have: BTreeSet<(String, String)> = BTreeSet::new();
    for (from, to, kind, confidence) in name_edges {
        let (_, from_symbol) = crate::graphview::split_node(&from);
        let covered = !from_symbol.is_empty() && links.contains_key(from_symbol);
        if !covered || to.starts_with("ext:") {
            out.push((from, to, kind, confidence));
            continue;
        }
        let pair = (from.clone(), to.clone());
        if wanted.contains(&pair) {
            have.insert(pair);
            out.push((from, to, kind, EXACT.to_string()));
        } else if confidence == cork_core::graph::EXTRACTED {
            out.push((from, to, kind, confidence));
        }
    }
    for (from_symbol, refs) in links {
        for (to_path, to_symbol) in refs {
            let pair = (crate::graphview::node_id(path, from_symbol), crate::graphview::node_id(to_path, to_symbol));
            if pair.0 == pair.1 || have.contains(&pair) || !exists(to_path, to_symbol) {
                continue;
            }
            have.insert(pair.clone());
            out.push((pair.0, pair.1, "references".to_string(), EXACT.to_string()));
        }
    }
    out
}

/// Store an upload's links in each file's graph record. A file the map does
/// not hold yet, and a symbol its record does not have, are skipped: the
/// next session start indexes the file, and the next upload links it.
/// Returns (files linked, references kept, files skipped).
pub fn store_links(store: &Store, scope: &str, files: &[Value], tool: &str, now: f64) -> (usize, usize, usize) {
    let (mut linked, mut refs, mut skipped) = (0usize, 0usize, 0usize);
    let mut writes: Vec<(String, String, Value)> = Vec::new();
    for file in files.iter().take(MAX_FILES) {
        let path = file.get("path").and_then(Value::as_str).unwrap_or("");
        let Some(given) = file.get("exact").and_then(Value::as_object) else { continue };
        let key = format!("{scope}:{}", path_key(path));
        let Some(mut record) = store.kv_get(GRAPH_BUCKET, &key) else {
            skipped += 1;
            continue;
        };
        let symbols: BTreeSet<String> = record.get("symbols").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let mut kept = Map::new();
        for (symbol, list) in given {
            if !symbol.is_empty() && !symbols.contains(symbol) {
                continue;
            }
            let pairs: Vec<Value> = list.as_array().into_iter().flatten()
                .filter(|r| r.as_array().is_some_and(|p| p.len() == 2 && p.iter().all(Value::is_string)))
                .take(MAX_REFS).cloned().collect();
            refs += pairs.len();
            kept.insert(symbol.clone(), json!(pairs));
        }
        if kept.is_empty() || record.get("exact").and_then(Value::as_object) == Some(&kept) {
            continue;
        }
        if let Some(map) = record.as_object_mut() {
            map.insert("exact".into(), Value::Object(kept));
            map.insert("exact_tool".into(), json!(tool.chars().take(80).collect::<String>()));
        }
        linked += 1;
        writes.push((GRAPH_BUCKET.to_string(), key, record));
    }
    if !writes.is_empty() {
        let _ = store.kv_put_many(writes, now);
        crate::graphview::invalidate(store, scope);
    }
    (linked, refs, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &str, symbols: Value, imports: Value) -> Value {
        json!({"path": path, "language": "python", "symbols": symbols, "imports": imports, "ts": 1.0})
    }

    /// Two `save`s: models.py's and cache.py's. views.py calls `obj.save()`
    /// through a variable, which no name resolver can place.
    fn repo() -> (Store, &'static str) {
        let db = Store::open(std::path::Path::new(":memory:")).unwrap();
        let scope = "w:r";
        let put = |path: &str, symbols: Value, imports: Value| {
            crate::codegraph::update_file(&db, scope, path, record(path, symbols, imports), 1.0);
        };
        put("models.py", json!({"save": {"kind": "function", "edges": [], "span": [1, 3], "hash": "m1"}}), json!([]));
        put("cache.py", json!({"save": {"kind": "function", "edges": [], "span": [1, 3], "hash": "c1"}}), json!([]));
        put("views.py", json!({"submit": {"kind": "function", "edges": [["save", "", "calls"]], "span": [1, 4],
            "sites": [["obj.save", 3, ""]], "hash": "v1"}}), json!([]));
        (db, scope)
    }

    fn dependents(db: &Store, scope: &str, nid: &str) -> Vec<String> {
        let graph = crate::graphview::snapshot(db, scope);
        graph.predecessors(nid).cloned().collect()
    }

    #[test]
    fn the_compiler_places_a_call_the_names_could_not() {
        let (db, scope) = repo();
        // two candidates: the resolver's guess is ambiguous at best
        let before = crate::graphview::snapshot(&db, scope);
        let guessed: Vec<String> = before.out.get("views.py::submit").map(|m| {
            m.iter().map(|(to, e)| format!("{to}={}", e.confidence)).collect()
        }).unwrap_or_default();
        assert!(!guessed.iter().any(|g| g.ends_with("=exact")), "{guessed:?}");
        drop(before);
        let files = vec![json!({"path": "views.py", "exact": {"submit": [["models.py", "save"]]}})];
        assert_eq!(store_links(&db, scope, &files, "scip-python 0.6", 2.0), (1, 1, 0));
        let graph = crate::graphview::snapshot(&db, scope);
        let out = graph.out.get("views.py::submit").cloned().unwrap_or_default();
        assert_eq!(out.get("models.py::save").map(|e| e.confidence.as_str()), Some(EXACT), "{:?}", out.keys().collect::<Vec<_>>());
        assert!(!out.contains_key("cache.py::save"), "the guess the compiler does not confirm goes");
        drop(graph);
        assert_eq!(dependents(&db, scope, "models.py::save"), vec!["views.py::submit"]);
        assert!(dependents(&db, scope, "cache.py::save").is_empty());
    }

    #[test]
    fn a_link_to_code_the_map_does_not_have_and_a_file_it_never_saw_are_skipped() {
        let (db, scope) = repo();
        let files = vec![
            json!({"path": "views.py", "exact": {"submit": [["gone.py", "save"]], "missing_symbol": [["models.py", "save"]]}}),
            json!({"path": "never_seen.py", "exact": {"f": [["models.py", "save"]]}}),
        ];
        let (linked, _, skipped) = store_links(&db, scope, &files, "scip", 2.0);
        assert_eq!((linked, skipped), (1, 1));
        let graph = crate::graphview::snapshot(&db, scope);
        assert!(!graph.has_node("gone.py::save"), "no placeholder for a link the map cannot place");
    }

    #[test]
    fn a_rewrite_keeps_the_links_of_unchanged_symbols() {
        let old = json!({"symbols": {"a": {"hash": "1"}, "b": {"hash": "2"}}, "exact": {"a": [["x.py", "f"]], "b": [["y.py", "g"]]}});
        let new = json!({"symbols": {"a": {"hash": "1"}, "b": {"hash": "3"}}});
        assert_eq!(carried(&old, &new), Some(json!({"a": [["x.py", "f"]]})));
        assert_eq!(carried(&new, &old), None);
    }
}
