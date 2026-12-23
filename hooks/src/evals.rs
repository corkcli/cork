//! `cork score team`: each person's agents' record in this repo, read off
//! Cork's ledger (the engine's evals.rs), and the bar the repo sets before
//! an agent may change an area. Part of `cork score` (score.rs), which
//! shows your own record; `cork evals` still runs it.
//!
//!   cork score team [--json]                    the record, and the bar
//!   cork score require AREA [--changes N] [--undone-at-most P%]
//!   cork score drop AREA
//!   cork score watch | enforce                  record what the bar would
//!                                               hold, or hold it

use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::machine;

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn pct(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

/// "42 changes, 3 undone (7%)".
pub(crate) fn changes_line(t: &Value) -> String {
    let (n, undone) = (num(t, "changes"), num(t, "undone"));
    if undone == 0 {
        format!("{n} change{}", if n == 1 { "" } else { "s" })
    } else {
        format!("{n} change{}, {undone} undone ({})", if n == 1 { "" } else { "s" }, pct(t.get("undone_share").and_then(Value::as_f64).unwrap_or(0.0)))
    }
}

fn breakdown(map: Option<&Value>) -> String {
    map.and_then(Value::as_object)
        .map(|m| m.iter().map(|(k, t)| format!("{k} {}", changes_line(t))).collect::<Vec<_>>().join(" · "))
        .unwrap_or_default()
}

/// Everything `cork score team` says, from the server's answer.
pub fn render(answer: &Value, repo: &str) -> Vec<String> {
    let mut out = vec![format!(
        "Everyone's record in {repo}, the last {:.0} days (a change is undone when someone put it back within {:.0} days):",
        answer.get("lookback_days").and_then(Value::as_f64).unwrap_or(90.0),
        answer.get("undo_window_days").and_then(Value::as_f64).unwrap_or(7.0)
    )];
    let people = answer.get("people").and_then(Value::as_array).cloned().unwrap_or_default();
    if people.is_empty() {
        out.push("  no agent has changed a function here yet.".to_string());
    }
    for p in &people {
        let tests = if num(p, "tests_passed") + num(p, "tests_failed") == 0 {
            "no test runs seen".to_string()
        } else {
            format!("tests {} passed, {} failed", num(p, "tests_passed"), num(p, "tests_failed"))
        };
        let blocks = if num(p, "blocks") > 0 { format!("went around {} of {} block(s)", num(p, "overrode"), num(p, "blocks")) } else { format!("went around {} block(s)", num(p, "overrode")) };
        out.push(format!("  {}: {} · {tests} · {blocks}", text(p, "person"), changes_line(p)));
        out.push(format!("    by area:  {}", breakdown(p.get("areas"))));
        out.push(format!("    by model: {}", breakdown(p.get("models"))));
    }
    let policy = answer.get("policy").cloned().unwrap_or(Value::Null);
    let areas = policy.get("areas").and_then(Value::as_object).cloned().unwrap_or_default();
    let enforce = text(&policy, "mode") == "enforce";
    if areas.is_empty() {
        out.push("No bar set: any agent may change any area. Set one: cork score require AREA --changes 20 --undone-at-most 10%".to_string());
    } else {
        let rules: Vec<String> = areas
            .iter()
            .map(|(area, r)| format!("{area} needs {} change(s) there, at most {} undone", num(r, "min_changes"), pct(r.get("max_undone").and_then(Value::as_f64).unwrap_or(0.0))))
            .collect();
        out.push(format!(
            "The bar ({}): {}.",
            if enforce { "enforced: a write below it is held at the gate" } else { "watch: it records what it would hold, and holds nothing" },
            rules.join("; ")
        ));
    }
    let watch = answer.get("watch").cloned().unwrap_or(Value::Null);
    let held = num(&watch, "would_have_held");
    if held > 0 {
        let share = |k: &str| watch.get(k).and_then(Value::as_f64).map(pct).unwrap_or_else(|| "n/a".to_string());
        out.push(format!(
            "It would have held {held} write(s): {} of the {} change(s) they made were undone ({}), against {} of every other change.",
            num(&watch, "held_undone"), num(&watch, "held_changes"), share("held_undone_share"), share("other_undone_share")
        ));
        if !enforce {
            out.push("When the held changes are undone far more often than the rest, the bar predicts trouble: enforce it with cork score enforce.".to_string());
        }
    }
    out
}

fn ask(env: &Env, endpoint: &str, body: Value) -> Result<(Value, String), String> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let Some(root) = config::find_repo_root(&[Some(cwd)]) else {
        return Err("run this inside a git repository".to_string());
    };
    let cfg = config::config(Some(&root), env);
    if !cfg.usable() {
        return Err("Cork is not set up for this repo on this machine (cork status)".to_string());
    }
    if cfg.machine_local && !machine::ensure_local(env, Duration::from_secs(5)) {
        return Err("this machine's Cork server did not start (cork status says why)".to_string());
    }
    let mut body = body;
    body["repo_id"] = json!(cfg.repo_id);
    let answer = crate::http::post(&cfg.server, endpoint, &cfg.token, &crate::report::user_agent(), &body, Duration::from_secs(20))
        .map_err(|_| "Cork's server did not answer".to_string())?;
    if let Some(why) = answer.get("error").and_then(Value::as_str) {
        return Err(why.to_string());
    }
    Ok((answer, cfg.repo_id))
}

pub fn run(args: &[String], env: &Env) -> i32 {
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let result = match args.first().map(String::as_str) {
        None | Some("--json") => ask(env, "/evals", json!({})).map(|(answer, repo)| {
            if args.iter().any(|a| a == "--json") {
                println!("{}", serde_json::to_string_pretty(&answer).unwrap_or_default());
            } else {
                for line in render(&answer, &repo) {
                    println!("{line}");
                }
            }
        }),
        Some("require") => {
            let Some(area) = args.get(1).filter(|a| !a.starts_with("--")) else {
                println!("cork score require AREA [--changes N] [--undone-at-most P%]");
                return 1;
            };
            // as the server names it: a folder ends in `/`
            let area = if area == "/" || area.ends_with('/') || area.contains('.') { area.clone() } else { format!("{area}/") };
            let changes = flag("--changes").and_then(|n| n.parse::<u64>().ok()).unwrap_or(10);
            let undone = flag("--undone-at-most").and_then(|p| p.trim_end_matches('%').parse::<f64>().ok()).unwrap_or(10.0) / 100.0;
            ask(env, "/evals/policy", json!({"area": area, "min_changes": changes, "max_undone": undone})).map(|(policy, _)| {
                let mode = if text(&policy, "mode") == "enforce" { "enforced" } else { "watch mode: recorded, nothing held (cork score enforce holds it)" };
                println!("{area}: an agent needs {changes} change(s) there with at most {:.0}% undone; {mode}.", undone * 100.0);
            })
        }
        Some("drop") => match args.get(1) {
            Some(area) => ask(env, "/evals/policy", json!({"area": area, "remove": true})).map(|_| println!("{area}: no bar.")),
            None => {
                println!("cork score drop AREA");
                return 1;
            }
        },
        Some(mode @ ("watch" | "enforce")) => ask(env, "/evals/policy", json!({"mode": mode})).map(|_| {
            if mode == "enforce" {
                println!("The bar is enforced: a write to an area by agents below it is held at the gate, with the numbers.");
            } else {
                println!("Watch mode: Cork records each write the bar would hold, and holds nothing.");
            }
        }),
        Some(_) => {
            println!("cork score team [--json] | require AREA [--changes N] [--undone-at-most P%] | drop AREA | watch | enforce");
            return 1;
        }
    };
    match result {
        Ok(()) => 0,
        Err(why) => {
            println!("Cork score: {why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_reads_as_sentences() {
        let answer = json!({
            "lookback_days": 90.0, "undo_window_days": 7.0,
            "people": [{"person": "joe@x", "changes": 10, "undone": 1, "undone_share": 0.1, "tests_passed": 4, "tests_failed": 1, "overrode": 0,
                        "areas": {"db/": {"changes": 2, "undone": 1, "undone_share": 0.5}}, "models": {"opus": {"changes": 10, "undone": 1, "undone_share": 0.1}}}],
            "policy": {"mode": "watch", "areas": {"db/": {"min_changes": 20, "max_undone": 0.1}}},
            "watch": {"would_have_held": 3, "held_changes": 3, "held_undone": 2, "held_undone_share": 0.6667, "other_undone_share": 0.05},
        });
        let lines = render(&answer, "github.com/acme/demo").join("\n");
        assert!(lines.contains("joe@x: 10 changes, 1 undone (10%) · tests 4 passed, 1 failed"), "{lines}");
        assert!(lines.contains("db/ 2 changes, 1 undone (50%)"), "{lines}");
        assert!(lines.contains("db/ needs 20 change(s) there, at most 10% undone"), "{lines}");
        assert!(lines.contains("2 of the 3 change(s) they made were undone (67%), against 5%"), "{lines}");
    }
}
