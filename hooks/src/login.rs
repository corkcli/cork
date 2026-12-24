//! `cork login`: link this machine to a Cork account from the
//! terminal, no agent in the loop. The Claude Code plugin's front door.
//!
//! The browser signs in (the same OAuth the MCP clients use: dynamic
//! registration, PKCE, a loopback redirect to a port this process holds),
//! and the machine's login (machine.rs) turns that into the machine's
//! credential, merged into `~/.collide/credentials.json` the way
//! `add-credentials` merges one (other servers' and workspaces' keys stay).
//!
//! Nothing here is sent to a model, and the token never touches the repo.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::{self, Env};

const WAIT: Duration = Duration::from_secs(300);

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    let filled = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok();
    if !filled {
        // no /dev/urandom (Windows): the clock, the process and a stack
        // address, hashed. The verifier only has to outlive this one sign-in.
        let seed = format!("{:?}{}{:p}", std::time::SystemTime::now(), std::process::id(), &bytes);
        bytes.copy_from_slice(&Sha256::digest(seed.as_bytes()));
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> String {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| decode(v))
        .unwrap_or_default()
}

pub(crate) fn open_browser(url: &str) {
    let tried = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).status()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).status()
    } else {
        std::process::Command::new("xdg-open").arg(url).status()
    };
    let _ = tried;
}

/// Text for an HTML page.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The page the browser lands on when it comes back (assets/login.html):
/// "You're corked in." with the pin pressed in, or why the sign-in did not
/// finish. `dashboard` is the dashboard's address ("" for a server with
/// none); `error` what the browser said when it did not finish.
fn callback_page(ok: bool, dashboard: &str, error: &str) -> String {
    const PAGE: &str = include_str!("../assets/login.html");
    let close = "Close this tab with <kbd>⌘</kbd> <kbd>W</kbd> and switch back to your terminal.";
    let (state, title, head, line, next) = if ok {
        let next = if dashboard.is_empty() {
            close.to_string()
        } else {
            format!("Your agents' work shows up on <a href=\"{}/dashboard\">your dashboard</a>.", escape_html(dashboard.trim_end_matches('/')))
        };
        ("ok", "Cork \u{b7} you're corked in", "You're <em>corked in</em>.".to_string(),
         "This browser signed you in. Your terminal is finishing up: switch back to it, and close this tab.".to_string(), next)
    } else {
        let said = if error.is_empty() { close.to_string() } else { format!("The browser said: {}.", escape_html(error)) };
        ("failed", "Cork \u{b7} sign-in didn't finish", "Sign-in didn't finish.".to_string(),
         "Nothing changed on this machine. Go back to your terminal and run <kbd>cork login</kbd> again.".to_string(), said)
    };
    PAGE.replace("{{STATE}}", state).replace("{{TITLE}}", title).replace("{{HEAD}}", &head).replace("{{LINE}}", &line).replace("{{NEXT}}", &next)
}

/// Wait for the browser's redirect; answer it with a page that says what
/// happened. Returns the query string of the callback.
fn wait_for_callback(listener: &TcpListener, dashboard: &str) -> Option<String> {
    let deadline = Instant::now() + WAIT;
    listener.set_nonblocking(true).ok()?;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buffer = [0u8; 8192];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).to_string();
                let target = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let Some((path, query)) = target.split_once('?') else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
                    continue;
                };
                if path != "/callback" {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n");
                    continue;
                }
                let ok = !query_param(query, "code").is_empty();
                let body = callback_page(ok, dashboard, &query_param(query, "error"));
                let _ = stream.write_all(
                    format!("HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
                        .as_bytes(),
                );
                return Some(query.to_string());
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
    None
}

fn http() -> ureq::Agent {
    crate::http::builder().timeout(Duration::from_secs(30)).build()
}

/// The browser sign-in, the same OAuth the MCP clients use (dynamic
/// registration, PKCE, a loopback redirect to a port this process holds).
/// Returns the access token.
pub fn sign_in(server: &str, env: &Env) -> Result<String, String> {
    sign_in_as(server, env, "Cork for Claude Code")
}

/// The same, registering as `client_name`: Cork's server tells a
/// `cork upgrade` from a `cork login` from the plugin by it.
pub fn sign_in_as(server: &str, env: &Env, client_name: &str) -> Result<String, String> {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return Err("could not open a local port for the browser to return to".into());
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let redirect = format!("http://127.0.0.1:{port}/callback");
    // registered portless: a native client arrives on whatever port it got (RFC 8252 s7.3)
    let registration = json!({"client_name": client_name, "redirect_uris": ["http://127.0.0.1/callback"],
                              "grant_types": ["authorization_code"], "token_endpoint_auth_method": "none"});
    crate::http::audit_raw("POST", &format!("{server}/register"), &registration.to_string());
    let registered = http().post(&format!("{server}/register")).send_json(registration);
    let Some(client_id) = registered.ok().and_then(|r| r.into_json::<Value>().ok())
        .and_then(|v| v.get("client_id").and_then(Value::as_str).map(str::to_string))
    else {
        return Err(format!("could not reach {server}. Check the address, or your connection, and try again"));
    };
    let verifier = random_token();
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_token();
    let url = format!(
        "{server}/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        encode(&client_id), encode(&redirect)
    );
    // from an install, whose heading already says a browser opens
    let paint = crate::machine::Paint::new(env);
    if config::get(env, "CORK_STYLE") == "1" {
        println!("  {}\n  {url}", paint.dim("if your browser does not open, visit:"));
    } else {
        println!("{} {}", paint.title("Cork"), paint.dim("\u{b7} sign in"));
        println!("Opening your browser. If it does not open, visit:\n  {url}");
    }
    if config::get(env, "CORK_NO_BROWSER") != "1" {
        open_browser(&url);
    }
    let dashboard = crate::report::dashboard_url(server, env);
    let Some(query) = wait_for_callback(&listener, &dashboard) else {
        return Err("no answer from the browser within five minutes. Run it again when you are ready".into());
    };
    if query_param(&query, "state") != state {
        return Err("the browser's answer did not match this sign-in, so it was ignored. Run it again".into());
    }
    let code = query_param(&query, "code");
    if code.is_empty() {
        return Err(format!("sign-in was cancelled ({})", query_param(&query, "error")));
    }
    let form = [
        ("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", redirect.as_str()),
        ("client_id", client_id.as_str()), ("code_verifier", verifier.as_str()),
    ];
    // the log masks the code and the verifier
    crate::http::audit_raw("POST", &format!("{server}/token"),
        &form.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"));
    let exchanged = http().post(&format!("{server}/token")).send_form(&form);
    let Some(access) = exchanged.ok().and_then(|r| r.into_json::<Value>().ok())
        .and_then(|v| v.get("access_token").and_then(Value::as_str).map(str::to_string))
    else {
        return Err("the sign-in could not be completed. Run it again".into());
    };
    Ok(access)
}

/// `cork login`: link this machine to a Cork account. Cork is
/// installed per machine, so the sign-in is the machine's, from any folder;
/// a repo is never set up on its own any more (no `.collide/config.json` is
/// written).
pub fn run(args: &[String], env: &Env) -> i32 {
    if crate::machine::installed(env) {
        return crate::machine::login(args, env);
    }
    println!(
        "Cork login: Cork is not installed on this machine yet. Install it once for every repo with: \
curl -fsSL https://corkcli.com/install.sh | sh  (or call Cork's setup tool from your agent), then run cork login."
    );
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_round_trip_through_the_encoder() {
        let value = "http://127.0.0.1:5555/callback?x=a b&y=é";
        assert_eq!(decode(&encode(value)), value);
        assert_eq!(query_param("code=abc%2Fd&state=s%20t", "code"), "abc/d");
        assert_eq!(query_param("code=abc&state=s+t", "state"), "s t");
        assert_eq!(query_param("code=abc", "state"), "");
    }

    /// The page the browser comes back to: corked in, or why not, with
    /// nothing left unfilled and the browser's words escaped.
    #[test]
    fn the_page_says_corked_in_or_why_not() {
        let ok = callback_page(true, "https://corkcli.com", "");
        assert!(ok.contains("data-state=\"ok\"") && ok.contains("You're <em>corked in</em>."), "{ok}");
        assert!(ok.contains("href=\"https://corkcli.com/dashboard\""));
        assert!(!ok.contains("{{"));
        assert!(callback_page(true, "", "").contains("<kbd>W</kbd>"), "no dashboard: how to close the tab");
        let failed = callback_page(false, "https://corkcli.com", "access_denied<script>");
        assert!(failed.contains("data-state=\"failed\"") && failed.contains("Sign-in didn't finish."));
        assert!(failed.contains("access_denied&lt;script&gt;") && !failed.contains("<script>"), "{failed}");
    }

    #[test]
    fn verifiers_are_long_and_different() {
        let (a, b) = (random_token(), random_token());
        assert!(a.len() >= 43 && a != b);
    }
}
