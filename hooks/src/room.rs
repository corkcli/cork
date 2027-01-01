//! `cork room ...` and `cork comms ...`: Cork between machines on one
//! network, run from the command line (the engine's room.rs does the work,
//! on this machine's local server).
//!
//!   cork room host [name]          open a room here; prints its code
//!   cork room join CODE [--host A] [--via lan|relay|auto]
//!                                  join one: on this network, or through
//!                                  Cork's relay from anywhere (signed in)
//!   cork room status | leave | close | code
//!   cork comms lan|relay|auto      how this member reaches its room
//!   cork comms cloud | room        report to the cloud for now (the room is
//!                                  kept, and its history synced), or back
//!
//! In a room the hooks report to it: the host's own server, or a member's
//! loopback tunnel into it (`room_endpoint`, read from `room.json`). The
//! tunnel takes each connection over the LAN or the relay as `via` says,
//! so leaving the office needs no new code: `auto` turns to the relay when
//! the host stops answering on the network.

use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{self, Env};
use crate::machine;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The room file the local server keeps: `{"role": "host"}` or a member's
/// record (its tunnel's `port`, its `token`).
fn room_file(env: &Env) -> Value {
    config::load_json(&machine::local_dir(env).join("room.json"))
}

/// Where this machine's agents report while it is in a room and its person
/// has not switched to the cloud (`cork comms cloud`): the local server when
/// it hosts the room, the tunnel when it is a member. None otherwise.
pub fn room_endpoint(env: &Env) -> Option<(String, String)> {
    if text(&machine::settings(env), "comms") == "cloud" {
        return None;
    }
    let room = room_file(env);
    match text(&room, "role").as_str() {
        "host" => Some(machine::local_endpoint(env)),
        "member" => {
            let port = room.get("port").and_then(Value::as_u64).filter(|p| *p > 0)?;
            let token = text(&room, "token");
            (!token.is_empty()).then(|| (format!("http://127.0.0.1:{port}"), token))
        }
        _ => None,
    }
}

/// Ask this machine's local server to do a room action.
fn ask(env: &Env, action: &str, body: Value, wait: Duration) -> Result<Value, String> {
    if !machine::ensure_local(env, Duration::from_secs(5)) {
        return Err("this machine's Cork server did not start (cork status says why)".to_string());
    }
    let (base, token) = machine::local_endpoint(env);
    crate::http::post(&base, &format!("/local/room/{action}"), &token, &crate::report::user_agent(), &body, wait)
        .map_err(|_| "this machine's Cork server did not answer".to_string())
        .and_then(|answer| {
            if answer.get("ok").and_then(Value::as_bool) == Some(true) {
                Ok(answer)
            } else {
                Err(text(&answer, "error"))
            }
        })
}

/// Who this machine says it is when it joins: the email its account or git
/// uses, a name, and the machine, by name and by its id (which names it to
/// the host when it has no email, the same on every join).
fn hello(env: &Env) -> Value {
    let account = machine::settings(env).get("account").cloned().unwrap_or(Value::Null);
    let git = |key: &str| {
        std::process::Command::new("git")
            .args(["config", "--global", key])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    // the account's email is kept as its `user`
    let email = match [text(&account, "email"), text(&account, "user")].into_iter().find(|e| e.contains('@')) {
        Some(e) => e,
        None => git("user.email"),
    };
    let host = std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    json!({"email": email, "name": git("user.name"), "machine": host, "machine_id": machine::machine_id(env)})
}

/// This machine's Cork sign-in, for the relay: its account's server and
/// credential. `CORK_RELAY_URL` and `CORK_RELAY_TOKEN` name another relay
/// (a self-hosted Cork server). Null when there is none.
fn relay(env: &Env) -> Value {
    let (url, token) = (config::get(env, "CORK_RELAY_URL"), config::get(env, "CORK_RELAY_TOKEN"));
    if !url.is_empty() && !token.is_empty() {
        return json!({"server": url, "token": token});
    }
    let account = machine::settings(env).get("account").cloned().unwrap_or(Value::Null);
    let server = config::canonical_server(&text(&account, "server_url"));
    if server.is_empty() {
        return Value::Null;
    }
    let creds = config::load_json(&config::credentials_path(env));
    let token = config::resolve_token(&creds, &server, &text(&account, "workspace"));
    if token.is_empty() { Value::Null } else { json!({"server": server, "token": token}) }
}

/// Report to the room again (the default), or to the cloud.
fn set_comms(env: &Env, to: &str) -> bool {
    let mut settings = machine::settings(env);
    if let Some(map) = settings.as_object_mut() {
        if to == "room" {
            map.remove("comms");
        } else {
            map.insert("comms".into(), json!(to));
        }
    }
    machine::save_settings(env, &settings)
}

pub fn run(args: &[String], env: &Env) -> i32 {
    let paint = machine::Paint::new(env);
    let cmd = |rest: &str| paint.command(&machine::cork_command(env, rest));
    let action = args.first().map(String::as_str).unwrap_or("status");
    match action {
        "host" => {
            let name = args[1..].iter().filter(|a| !a.starts_with("--")).cloned().collect::<Vec<_>>().join(" ");
            match ask(env, "host", json!({"name": name, "relay": relay(env)}), Duration::from_secs(20)) {
                Ok(room) => {
                    set_comms(env, "room");
                    let code = text(&room, "code");
                    let already = room.get("already").and_then(Value::as_bool) == Some(true);
                    println!("Room \"{}\" is {} on this machine.", text(&room, "room"), if already { "already open" } else { "open" });
                    println!("  code:    {code}");
                    println!("  join it: {} (on any computer on this network)", cmd(&format!("room join {code}")));
                    let address = text(&room, "address");
                    if !address.is_empty() {
                        println!("  if the search finds nothing: {}", cmd(&format!("room join {code} --host {address}")));
                    }
                    if room.get("relay").and_then(Value::as_bool) == Some(true) {
                        println!("  from anywhere else: {} (through Cork's relay; they need a Cork sign-in)", cmd(&format!("room join {code} --via relay")));
                    } else if relay(env).is_null() {
                        println!("  members away from this network: sign this machine in ({}), then open the room again, and they join through Cork's relay", cmd("login"));
                    } else if let Some(why) = room.get("relay_error").and_then(Value::as_str) {
                        println!("  Cork's relay is not holding this room ({why}); members on this network can still join.");
                    }
                    println!("This machine is the room: its agents and every member's report here, sealed end to end (post-quantum).");
                    println!("If your computer asks whether cork may accept incoming connections, allow it, or members cannot reach the room.");
                    println!("Close it with {}; send its history to the cloud with {}.", cmd("room close"), cmd("sync"));
                    0
                }
                Err(why) => {
                    println!("Cork room: {why}");
                    1
                }
            }
        }
        "join" => {
            let Some(code) = args.get(1).filter(|a| !a.starts_with("--")) else {
                println!("Cork room: join takes the room's code, like {}", cmd("room join 42-violet-anchor-river"));
                return 1;
            };
            let host = args.iter().position(|a| a == "--host").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
            let via = args.iter().position(|a| a == "--via").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "auto".to_string());
            let body = json!({"room_code": code, "host": host, "via": via, "relay": relay(env), "hello": hello(env)});
            match ask(env, "join", body, Duration::from_secs(30)) {
                Ok(joined) => {
                    set_comms(env, "room");
                    let reached = if text(&joined, "address").starts_with("0.0.0.0") { "through Cork's relay".to_string() } else { format!("at {}", text(&joined, "address")) };
                    println!("Joined room \"{}\", hosted by {}, {reached}.", text(&joined, "room"), text(&joined, "host"));
                    println!("This machine's agents report to it now, sealed end to end (post-quantum); start or restart your agent sessions.");
                    println!("Leaving the office? Nothing to do: the room is reached through Cork's relay when the host is not on your network ({} to choose). {} reports to the cloud instead; {} leaves the room.", cmd("comms lan|relay|auto"), cmd("comms cloud"), cmd("room leave"));
                    0
                }
                Err(why) => {
                    println!("Cork room: {why}");
                    1
                }
            }
        }
        "leave" | "close" | "code" => match ask(env, action, json!({}), Duration::from_secs(5)) {
            Ok(done) => {
                match action {
                    "leave" => println!("Left room \"{}\". This machine's agents report as they did before it.", text(&done, "room")),
                    "close" => println!("Closed room \"{}\". Its history stays on this machine ({} sends it to the cloud).", text(&done, "room"), cmd("sync")),
                    _ => println!("New code for room \"{}\": {} (the old one no longer works).", text(&done, "room"), text(&done, "code")),
                }
                0
            }
            Err(why) => {
                println!("Cork room: {why}");
                1
            }
        },
        "status" => match ask(env, "status", json!({}), Duration::from_secs(5)) {
            Ok(status) => {
                print_status(&status, env);
                0
            }
            Err(why) => {
                println!("Cork room: {why}");
                1
            }
        },
        _ => {
            println!("cork room host [name] | join CODE [--host ADDRESS] | status | leave | close | code");
            1
        }
    }
}

fn print_status(status: &Value, env: &Env) {
    let comms = if text(&machine::settings(env), "comms") == "cloud" { "the cloud (cork comms room goes back)" } else { "the room" };
    let mut said = false;
    if let Some(h) = status.get("hosting").filter(|h| h.is_object()) {
        let relayed = if h.get("relay").and_then(Value::as_bool) == Some(true) { ", held on Cork's relay too" } else { "" };
        let code = if h.get("open_to_joins").and_then(Value::as_bool) == Some(true) {
            text(h, "code")
        } else {
            "refused after too many wrong tries (cork room code makes a new one)".to_string()
        };
        println!("Hosting room \"{}\" at {}{relayed}: {} member(s) joined; code {code}.", text(h, "room"), text(h, "address"), h.get("members").and_then(Value::as_u64).unwrap_or(0));
        said = true;
    }
    if let Some(m) = status.get("member").filter(|m| m.is_object()) {
        let route = match text(m, "via").as_str() {
            "lan" => "over this network only",
            "relay" => "through Cork's relay",
            _ => "over this network when the host answers there, else through Cork's relay",
        };
        println!("In room \"{}\", hosted by {}; reached {route}.", text(m, "room"), text(m, "host"));
        said = true;
    }
    if said {
        println!("This machine's agents report to {comms}.");
    } else {
        println!("Not in a room. Open one with cork room host, or join one with cork room join CODE.");
    }
}

/// `cork comms lan|relay|auto|room|cloud`: how this machine reaches its
/// room, and whether its agents report to the room or the cloud.
pub fn comms(args: &[String], env: &Env) -> i32 {
    let paint = machine::Paint::new(env);
    let cmd = |rest: &str| paint.command(&machine::cork_command(env, rest));
    let in_room = !text(&room_file(env), "role").is_empty();
    match args.first().map(String::as_str) {
        Some(via @ ("lan" | "relay" | "auto")) if text(&room_file(env), "role") == "member" => {
            match ask(env, "via", json!({"via": via, "relay": relay(env)}), Duration::from_secs(5)) {
                Ok(_) => {
                    set_comms(env, "room");
                    let said = match via {
                        "lan" => "over this network only",
                        "relay" => "through Cork's relay, from anywhere",
                        _ => "over this network when the host answers there, else through Cork's relay",
                    };
                    println!("This machine reaches its room {said}; its agents report to the room.");
                    0
                }
                Err(why) => {
                    println!("Cork comms: {why}");
                    1
                }
            }
        }
        Some("room" | "lan" | "relay" | "auto") => {
            if !in_room {
                println!("Cork comms: this machine is in no room; join one with {}", cmd("room join CODE"));
                return 1;
            }
            set_comms(env, "room");
            println!("This machine's agents report to the room again. Start or restart your agent sessions.");
            0
        }
        Some("cloud") => {
            let machine = machine::settings(env);
            if machine.get("account").filter(|a| a.is_object()).is_none() {
                println!("Cork comms: the cloud needs this machine signed in first: {}", cmd("login"));
                return 1;
            }
            set_comms(env, "cloud");
            println!("This machine's agents report to the cloud now; the room is kept ({} goes back).", cmd("comms room"));
            // what happened here while in the room goes with it
            if text(&room_file(env), "role") == "host" {
                println!("Sending the room's history to the cloud:");
            }
            machine::sync(env)
        }
        None | Some("status") => {
            let to = if !in_room {
                "this machine's own setup (no room)"
            } else if text(&machine::settings(env), "comms") == "cloud" {
                "the cloud (the room is kept)"
            } else {
                "the room"
            };
            println!("This machine's agents report to {to}.");
            0
        }
        Some(_) => {
            println!("cork comms lan|relay|auto (how a member reaches its room) | room|cloud (where the agents report)");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_in(home: &std::path::Path) -> Env {
        let mut env = Env::new();
        env.insert("CORK_HOME".into(), home.to_string_lossy().to_string());
        env
    }

    #[test]
    fn the_hooks_report_to_the_room_until_the_person_switches_to_the_cloud() {
        let home = std::env::temp_dir().join(format!("cork-room-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let env = env_in(&home);
        let local = machine::local_dir(&env);
        std::fs::create_dir_all(&local).unwrap();
        assert_eq!(room_endpoint(&env), None, "no room");
        std::fs::write(local.join("room.json"), r#"{"role": "member", "port": 51234, "token": "t0k"}"#).unwrap();
        assert_eq!(room_endpoint(&env), Some(("http://127.0.0.1:51234".into(), "t0k".into())));
        assert!(machine::save_settings(&env, &json!({"mode": "cloud", "comms": "cloud"})));
        assert_eq!(room_endpoint(&env), None, "switched to the cloud: the room is kept, not used");
        assert!(set_comms(&env, "room"));
        assert_eq!(room_endpoint(&env), Some(("http://127.0.0.1:51234".into(), "t0k".into())));
        std::fs::write(local.join("room.json"), r#"{"role": "host"}"#).unwrap();
        std::fs::write(local.join("port"), "47999\n").unwrap();
        std::fs::write(local.join("token"), "own\n").unwrap();
        assert_eq!(room_endpoint(&env), Some(("http://127.0.0.1:47999".into(), "own".into())), "the host reports to its own server");
        let _ = std::fs::remove_dir_all(&home);
    }
}
