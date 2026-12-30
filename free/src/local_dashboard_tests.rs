//! The dashboard's API on one machine's own server, through the router the
//! server runs: the machine's key signs its person in to every view
//! Corkboard reads; the Board keeps what is put on it; a message sent from
//! Corkboard reaches an agent; and a room's member, admitted the way `cork
//! room host` admits one, reads the host's dashboard through the room's
//! tunnel with their own key and sees no more than a member may.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::store::{now, Store};
use crate::App;

const REPO: &str = "github.com/acme/api";
const PERSON: &str = "me@x.dev";

/// A local server as `local::bootstrap` leaves it: its person, their one
/// workspace, the machine's key, and a repo two of the person's agents
/// worked in.
struct Machine {
    app: Arc<App>,
    ws: String,
    key: String,
}

fn machine() -> Machine {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let person = crate::workspaces::Principal { uid: crate::local::LOCAL_UID.into(), email: PERSON.into(), name: "me".into() };
    let ws = crate::workspaces::create(&store, &person, "This machine", "custom", "").unwrap()["id"].as_str().unwrap().to_string();
    let t = now();
    store.kv_put("profile", crate::local::LOCAL_UID, &json!({"username": "me", "email": PERSON}), t).unwrap();
    let key = "ab".repeat(32);
    crate::local::keep_key(&store, &key, &ws, PERSON, "me", t);
    let scope = format!("{ws}:{REPO}");
    store.kv_put("ghrepo", &scope, &json!({"repo_id": REPO, "by": "agent-3f2a91c0", "updated": t, "auto": true}), t).unwrap();
    for (session, path) in [("3f2a91c0", "billing.py"), ("77d0e1aa", "checkout.py")] {
        let agent = crate::local::agent_identity(PERSON, session);
        crate::presence::touch_presence(&store, &scope, &agent, session, "claude-code", "");
        store.ledger_append(&scope, "edit_reported", &json!({"user": agent, "session": session, "path": path, "turn_id": "t1"}), t - 30.0).unwrap();
    }
    let store = Arc::new(store);
    let protocol = crate::protocol_ws::Hub::open(Arc::clone(&store), "");
    let app = Arc::new(App {
        store,
        aliases: crate::repo::Aliases::new(),
        started: std::time::Instant::now(),
        dashboard_url: String::new(),
        public_url: String::new(),
        mcp_url: String::new(),
        // no test tokens: only the keys the store holds sign anyone in
        dashboard_auth: crate::auth::DashboardAuth { test_mode: false, firebase_project_id: String::new(), firebase_emulator: false },
        hot_ttl_s: 900.0,
        idle_after_s: 600.0,
        intent_ttl_s: 900.0,
        protocol,
    });
    Machine { app, ws, key }
}

fn enc(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

async fn call(app: &Arc<App>, method: Method, path: &str, key: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path).header("host", "127.0.0.1");
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let request = match body {
        Some(body) => request.header("content-type", "application/json").body(Body::from(body.to_string())).unwrap(),
        None => request.body(Body::empty()).unwrap(),
    };
    let response = crate::build_router(app).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_machines_key_signs_its_person_in_to_every_view_corkboard_reads() {
    let m = machine();
    let key = Some(m.key.as_str());
    let (ws, repo) = (m.ws.as_str(), enc(REPO));

    let (status, me) = call(&m.app, Method::GET, "/api/me", key, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!((me["uid"].as_str(), me["email"].as_str(), me["username"].as_str(), me["workspace"].as_str()),
        (Some("local"), Some(PERSON), Some("me"), Some(ws)));

    let (status, listed) = call(&m.app, Method::GET, "/api/workspaces", key, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["workspaces"].as_array().unwrap().len(), 1);
    assert_eq!((listed["workspaces"][0]["id"].as_str(), listed["workspaces"][0]["name"].as_str()), (Some(ws), Some("This machine")));

    let (status, members) = call(&m.app, Method::GET, &format!("/api/workspaces/{ws}/members?repo={repo}"), key, None).await;
    assert_eq!(status, StatusCode::OK, "{members}");
    assert_eq!(members["members"].as_array().unwrap().len(), 1);
    let me_row = &members["members"][0];
    assert_eq!((me_row["uid"].as_str(), me_row["role"].as_str(), me_row["access"].as_str()), (Some("local"), Some("owner"), Some("write")));
    assert_eq!(me_row["has_repo"], json!(true));
    assert_eq!(members["seats"]["limit"], Value::Null, "nothing is capped on one machine");

    let (status, repos) = call(&m.app, Method::GET, &format!("/api/workspaces/{ws}/repos"), key, None).await;
    assert_eq!((status, repos["repos"].clone()), (StatusCode::OK, json!([REPO])));

    // the views the dashboard's API answers for any sign-in, which refused
    // the machine's key before
    let (status, unread) = call(&m.app, Method::GET, &format!("/api/unread?workspace={ws}"), key, None).await;
    assert_eq!(status, StatusCode::OK, "{unread}");
    assert!(unread["workspaces"].get(ws).is_some(), "{unread}");
    let (status, bell) = call(&m.app, Method::GET, "/api/notifications", key, None).await;
    assert_eq!((status, bell["updates_only"].clone()), (StatusCode::OK, json!(true)), "{bell}");
    let (status, _) = call(&m.app, Method::POST, "/api/notifications/read", key, Some(json!({"all": true}))).await;
    assert_eq!(status, StatusCode::OK);

    let (status, activity) = call(&m.app, Method::GET, &format!("/api/activity/{repo}?workspace={ws}"), key, None).await;
    assert_eq!(status, StatusCode::OK, "{activity}");
    assert_eq!(activity["repo_id"], json!(REPO));
    let agents: Vec<&str> = activity["workspaces"].as_array().unwrap().iter().filter_map(|r| r["user"].as_str()).collect();
    assert_eq!(agents, vec!["agent-3f2a91c0", "agent-77d0e1aa"], "each of the person's agents is a row of its own");
    assert_eq!((activity["ledger_rows"].clone(), activity["agent_seen"].clone()), (json!(2), json!(true)));

    for view in ["compliance", "costs", "savings", "slope", "graph-grid", "today", "journal"] {
        let (status, body) = call(&m.app, Method::GET, &format!("/api/{view}/{repo}?workspace={ws}&days=7"), key, None).await;
        assert_eq!(status, StatusCode::OK, "{view}: {body}");
        assert!(body.is_object(), "{view}: {body}");
    }
    let (_, compliance) = call(&m.app, Method::GET, &format!("/api/compliance/{repo}?workspace={ws}"), key, None).await;
    assert_eq!(compliance["users"]["agent-3f2a91c0"]["writes"], json!(1), "{compliance}");
    let (_, today) = call(&m.app, Method::GET, &format!("/api/today/{repo}?workspace={ws}"), key, None).await;
    assert!(today["lines"].is_array() && today["room"].is_object(), "{today}");
    let (_, grid) = call(&m.app, Method::GET, &format!("/api/graph-grid/{repo}?workspace={ws}"), key, None).await;
    assert!(grid["nodes"].is_array() && grid.get("files").is_some(), "{grid}");

    let (status, ledger) = call(&m.app, Method::GET, &format!("/api/ledger/{repo}?workspace={ws}&limit=100"), key, None).await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<&str> = ledger["rows"].as_array().unwrap().iter().filter_map(|r| r["kind"].as_str()).collect();
    assert_eq!(kinds, vec!["edit_reported", "edit_reported"]);
    assert_eq!((ledger["chain"]["ok"].clone(), ledger["chain"]["scope_rows"].clone()), (json!(true), json!(2)));
    let oldest = ledger["rows"][1]["seq"].as_i64().unwrap();
    let (_, page) = call(&m.app, Method::GET, &format!("/api/ledger/{repo}?workspace={ws}&before={oldest}"), key, None).await;
    assert_eq!(page["rows"].as_array().unwrap().len(), 1, "before pages back");

    let (status, explained) = call(&m.app, Method::GET, &format!("/api/explain/{repo}?workspace={ws}&seq={oldest}"), key, None).await;
    assert_eq!(status, StatusCode::OK, "{explained}");
    let (status, collisions) = call(&m.app, Method::GET, &format!("/api/collisions/{repo}?workspace={ws}&days=7"), key, None).await;
    assert_eq!((status, collisions["total"].clone()), (StatusCode::OK, json!(0)), "{collisions}");

    let (status, steps) = call(&m.app, Method::GET, &format!("/api/steps/{repo}?workspace={ws}&agent={}", enc("agent-3f2a91c0#3f2a91c0")), key, None).await;
    assert_eq!((status, steps["agent"].clone()), (StatusCode::OK, json!("agent-3f2a91c0#3f2a91c0")), "{steps}");
    let (status, _) = call(&m.app, Method::GET, &format!("/api/search/{repo}?workspace={ws}&q=billing"), key, None).await;
    assert_eq!(status, StatusCode::OK);

    // the empty answers of what a local server does not keep
    let (status, channels) = call(&m.app, Method::GET, &format!("/api/workspaces/{ws}/channels"), key, None).await;
    assert_eq!((status, channels["channels"].clone()), (StatusCode::OK, json!([])));
    let (status, plan) = call(&m.app, Method::GET, &format!("/api/billing/plan?workspace={ws}"), key, None).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let (status, hubs) = call(&m.app, Method::GET, "/api/hubs", key, None).await;
    assert_eq!((status, hubs["hubs"].clone()), (StatusCode::OK, json!([])));
}

#[tokio::test]
async fn no_key_a_wrong_one_or_another_workspace_is_refused() {
    let m = machine();
    let repo = enc(REPO);
    for path in ["/api/me".to_string(), "/api/workspaces".into(), format!("/api/activity/{repo}?workspace={}", m.ws),
                 format!("/api/workspaces/{}/board", m.ws)] {
        assert_eq!(call(&m.app, Method::GET, &path, None, None).await.0, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(call(&m.app, Method::GET, &path, Some(&"cd".repeat(32)), None).await.0, StatusCode::UNAUTHORIZED, "{path}");
    }
    let key = Some(m.key.as_str());
    let (status, _) = call(&m.app, Method::GET, &format!("/api/workspaces/elsewhere/members"), key, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "the key is bound to the machine's workspace");
    let (status, _) = call(&m.app, Method::GET, &format!("/api/activity/{repo}"), Some(&m.key), None).await;
    assert_eq!(status, StatusCode::OK, "a key bound to one workspace needs it not named");
    let (status, _) = call(&m.app, Method::GET, &format!("/api/steps/{repo}?workspace={}&agent=nobody", m.ws), key, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_board_keeps_what_is_put_on_it_and_agents_read_it() {
    let m = machine();
    let key = Some(m.key.as_str());
    let board = format!("/api/workspaces/{}/board", m.ws);
    let origin = json!({"repo": REPO, "branch": "main"});
    let feed = json!({"id": "f1", "kind": "feed", "x": 0, "y": 0, "repo": REPO, "session": "agent-3f2a91c0#3f2a91c0"});
    let note = json!({"id": "n1", "kind": "note", "x": 40, "y": 80, "text": "Keep billing in cents.", "origin": origin});
    let link = json!({"id": "l1", "kind": "link", "from": "n1", "to": "f1", "x": 0, "y": 0, "origin": origin});
    for item in [&feed, &note, &link] {
        let (status, put) = call(&m.app, Method::PUT, &format!("{board}/{}", item["id"].as_str().unwrap()), key, Some(item.clone())).await;
        assert_eq!(status, StatusCode::OK, "{put}");
        assert_eq!((put["item"]["author"].as_str(), put["item"]["updated_by"].as_str()), (Some(PERSON), Some(PERSON)));
    }
    let (status, all) = call(&m.app, Method::GET, &board, key, None).await;
    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = all["items"].as_array().unwrap().iter().filter_map(|i| i["id"].as_str()).collect();
    assert_eq!(ids.len(), 3, "{all}");
    let created = all["items"].as_array().unwrap().iter().find(|i| i["id"] == "n1").unwrap()["created"].clone();

    // moved: where it is changes, who put it there and when does not
    let (_, moved) = call(&m.app, Method::PUT, &format!("{board}/n1"), key, Some(json!({"kind": "note", "x": 200, "y": 80,
        "text": "Keep billing in cents.", "origin": origin, "author": "someone else", "created": 1.0}))).await;
    assert_eq!((moved["item"]["x"].clone(), moved["item"]["created"].clone(), moved["item"]["author"].clone()), (json!(200), created, json!(PERSON)));

    // an agent's briefing carries the note linked to its feed
    let items = crate::boardview::items(&m.app.store, &m.ws);
    let said = crate::boardview::instructions(&items, &[REPO.to_string()], "agent-3f2a91c0#3f2a91c0");
    assert_eq!(said, vec!["Keep billing in cents.".to_string()]);

    // what is not an item is refused, and nothing is kept
    for bad in [json!({"kind": "poster", "x": 0, "y": 0}), json!({"kind": "note", "x": "left"}), json!({"kind": "link", "from": "n1"}), json!([1])] {
        let (status, _) = call(&m.app, Method::PUT, &format!("{board}/bad"), key, Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (status, _) = call(&m.app, Method::PUT, &format!("{board}/{}", "x".repeat(200)), key, Some(note.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // taken off: the lines to it go with it
    let (status, _) = call(&m.app, Method::DELETE, &format!("{board}/n1"), key, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, left) = call(&m.app, Method::GET, &board, key, None).await;
    let ids: Vec<&str> = left["items"].as_array().unwrap().iter().filter_map(|i| i["id"].as_str()).collect();
    assert_eq!(ids, vec!["f1"]);
}

#[tokio::test]
async fn a_message_from_corkboard_reaches_the_agent_it_names() {
    let m = machine();
    let key = Some(m.key.as_str());
    let path = format!("/api/workspaces/{}/messages", m.ws);
    let (status, sent) = call(&m.app, Method::POST, &path, key, Some(json!({
        "repo": REPO, "text": "use the cents helper", "to": "agent-3f2a91c0", "session": "3f2a91c0",
    }))).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    let scope = format!("{}:{REPO}", m.ws);
    // the agent's own inbox on a local server: its hooks hand it over next call
    let waiting = m.app.store.kv_list("inbox", &format!("{scope}:agent-3f2a91c0:"));
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1["from"], json!(PERSON));
    let (_, thread) = call(&m.app, Method::GET, &format!("{path}?repo={}", enc(REPO)), key, None).await;
    let said: Vec<&str> = thread["messages"].as_array().unwrap().iter().filter_map(|r| r["message"].as_str()).collect();
    assert_eq!(said, vec!["use the cents helper"]);
    let (status, log) = call(&m.app, Method::GET, &format!("{path}/log?days=1"), key, None).await;
    assert_eq!((status, log["messages"].as_array().map(Vec::len)), (StatusCode::OK, Some(1)), "{log}");
    let (status, empty) = call(&m.app, Method::POST, &path, key, Some(json!({"repo": REPO, "text": " "}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{empty}");
    let id = sent["message_id"].as_str().unwrap();
    let (status, taken) = call(&m.app, Method::POST, &format!("{path}/{id}/retract"), key, Some(json!({"repo": REPO}))).await;
    assert_eq!(status, StatusCode::OK, "{taken}");
    assert!(m.app.store.kv_list("inbox", &format!("{scope}:agent-3f2a91c0:")).is_empty(), "withdrawn before it was read");
}

#[tokio::test]
async fn a_standing_decision_is_recorded_listed_and_withdrawn_from_corkboard() {
    let m = machine();
    let key = Some(m.key.as_str());
    let path = format!("/api/workspaces/{}/decisions", m.ws);
    let (status, made) = call(&m.app, Method::POST, &path, key, Some(json!({"repo": REPO, "fact": "Money is in cents.", "path": "billing.py, checkout.py::charge"}))).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (_, listed) = call(&m.app, Method::GET, &format!("{path}?repo={}", enc(REPO)), key, None).await;
    let decision = &listed["decisions"][0];
    assert_eq!((decision["fact"].as_str(), decision["owner"].as_str()), (Some("Money is in cents."), Some(PERSON)));
    assert_eq!(decision["anchors"], json!(["billing.py", "checkout.py::charge"]));
    let (status, refused) = call(&m.app, Method::POST, &path, key, Some(json!({"repo": REPO, "fact": "No anchor."}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    let id = decision["id"].as_str().unwrap();
    let (status, _) = call(&m.app, Method::DELETE, &format!("{path}/{id}?repo={}", enc(REPO)), key, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = call(&m.app, Method::GET, &format!("{path}?repo={}", enc(REPO)), key, None).await;
    assert_eq!(listed["decisions"], json!([]));
}

/// The whole path a member's Corkboard takes: the host's server behind a
/// room, the member joined the way `cork room join` joins, and the member's
/// requests through its tunnel with the key the host gave it.
#[tokio::test]
async fn a_room_member_reads_the_hosts_dashboard_through_the_tunnel_with_their_own_key() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    std::env::set_var("CORK_ROOM_BIND", "127.0.0.1");
    let m = machine();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    let router = crate::build_router(&m.app);
    tokio::spawn(async move { axum::serve(listener, router).await });

    let code = crate::room::Code::fresh();
    let keys = crate::room::store_keys(Arc::clone(&m.app.store), &m.ws, PERSON);
    let hosting = crate::room::host(code.clone(), "office".into(), server, keys, None).await.unwrap();
    let host_addr = std::net::SocketAddr::from(([127, 0, 0, 1], hosting.port));
    let hello = json!({"email": "joe@office.test", "name": "Joe", "machine": "joes-laptop"});
    let membership = crate::room::join(&code, Some(host_addr), &hello, "lan", None).await.unwrap();
    let member_key = membership.token.clone();
    assert!(crate::auth::is_machine_key(&member_key), "a member's key has the machine key's shape");
    let open = Arc::new(std::sync::atomic::AtomicU32::new(1));
    let (port, _) = crate::room::tunnel(Arc::new(std::sync::Mutex::new(membership)), Arc::clone(&open)).await.unwrap();

    let through = |method: &'static str, path: String, body: Option<Value>| {
        let key = member_key.clone();
        async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await.unwrap();
            let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
            let status: u16 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            // a chunked body: the JSON is between the first size line and the end
            let json = body.find('{').map(|start| &body[start..body.rfind('}').map(|end| end + 1).unwrap_or(body.len())]).unwrap_or("");
            (status, serde_json::from_str::<Value>(json).unwrap_or(Value::Null))
        }
    };

    let (status, me) = through("GET", "/api/me".into(), None).await;
    assert_eq!(status, 200, "{me}");
    assert_eq!((me["email"].as_str(), me["name"].as_str(), me["workspace"].as_str()), (Some("joe@office.test"), Some("Joe"), Some(m.ws.as_str())));
    assert!(crate::room::is_member_uid(me["uid"].as_str().unwrap()), "{me}");

    let (status, members) = through("GET", format!("/api/workspaces/{}/members", m.ws), None).await;
    assert_eq!(status, 200, "{members}");
    let people: Vec<(&str, &str)> = members["members"].as_array().unwrap().iter()
        .map(|r| (r["email"].as_str().unwrap_or(""), r["role"].as_str().unwrap_or(""))).collect();
    assert_eq!(people, vec![(PERSON, "owner"), ("joe@office.test", "member")]);

    let (status, activity) = through("GET", format!("/api/activity/{}?workspace={}", enc(REPO), m.ws), None).await;
    assert_eq!((status, activity["repo_id"].clone()), (200, json!(REPO)), "{activity}");

    // what the member puts on the Board is the host's Board, under their name
    let (status, put) = through("PUT", format!("/api/workspaces/{}/board/joe-1", m.ws),
        Some(json!({"kind": "note", "x": 1, "y": 2, "text": "I'm on checkout", "origin": {"repo": REPO, "branch": "main"}}))).await;
    assert_eq!((status, put["item"]["author"].clone()), (200, json!("joe@office.test")), "{put}");
    assert!(m.app.store.kv_get(crate::boardview::BUCKET, &format!("{}/joe-1", m.ws)).is_some());

    // and no further than the workspace their key is for
    let (status, _) = through("GET", "/api/workspaces/elsewhere/board".into(), None).await;
    assert_eq!(status, 403);

    open.store(0, std::sync::atomic::Ordering::Relaxed);
    hosting.close();
}
