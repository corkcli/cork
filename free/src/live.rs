//! The live room behind Cork's app (cork-app/): `GET /live/<repo>`, one
//! WebSocket per open app, one room per workspace and repo. Each app says
//! where its person is (the file and line, the page and pointer), what its
//! agents are doing as they do it (every streamed token, every edit as it
//! is typed), and passes messages from one agent to another; the room hands
//! each frame to everyone else in it.
//!
//! - **Identity** is the server's, never the sender's: every frame goes out
//!   stamped `from` with the connection and the credential's person, the
//!   same check the dashboard's feed (`/ws/<repo>`) makes: a member of the
//!   workspace with access to the repo.
//! - **Nothing is stored.** A room is memory: who is in it and the last
//!   `hello`, `presence` and `agents` frame of each, so someone who joins
//!   sees everyone as they are now (the `welcome`). Rooms are per process;
//!   during a deploy's handover two apps can sit in different rooms until
//!   they reconnect.
//! - **A viewer seat** sees who is here and where, never the code: it may
//!   say hello and where it is, and gets agents' status, not their text.
//! - **Bounded:** a frame is at most [`MAX_FRAME`] bytes, a connection sends
//!   at most [`RATE`] a second (bursts to [`BURST`]), and a reader that falls
//!   [`QUEUE`] frames behind loses frames rather than slowing the room.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::{access, auth, billing, store, App};

pub const MAX_FRAME: usize = 256 * 1024;
pub const QUEUE: usize = 512;
pub const RATE: f64 = 120.0;
pub const BURST: f64 = 240.0;
const KINDS: [&str; 5] = ["hello", "presence", "agents", "agent", "message"];

struct Member {
    peer: Value,
    viewer: bool,
    tx: mpsc::Sender<String>,
    hello: Option<Value>,
    presence: Option<Value>,
    agents: Option<Value>,
    tokens: f64,
    refilled: Instant,
}

#[derive(Default)]
pub struct Rooms {
    rooms: Mutex<HashMap<String, HashMap<u64, Member>>>,
    next: AtomicU64,
}

pub fn rooms() -> &'static Rooms {
    static ROOMS: OnceLock<Rooms> = OnceLock::new();
    ROOMS.get_or_init(Rooms::default)
}

pub struct Joined {
    pub conn: u64,
    pub rx: mpsc::Receiver<String>,
    pub welcome: String,
}

#[derive(Debug, PartialEq)]
pub enum Sent {
    Delivered(usize),
    Dropped(&'static str),
}

/// An agent as a viewer sees it: its name and state, not what it was asked.
fn without_task(agent: &Value) -> Value {
    let mut agent = agent.clone();
    if let Some(map) = agent.as_object_mut() {
        map.remove("task");
        map.remove("file");
    }
    agent
}

/// What a viewer seat receives of a frame: who and where, never the code.
fn viewer_copy(frame: &Value) -> Option<Value> {
    match frame.get("t")?.as_str()? {
        "hello" => Some(frame.clone()),
        "presence" => {
            let mut frame = frame.clone();
            if let Some(presence) = frame.get_mut("presence").and_then(Value::as_object_mut) {
                presence.remove("line");
            }
            Some(frame)
        }
        "agents" => {
            let mut frame = frame.clone();
            let agents: Vec<Value> = frame["agents"].as_array().map(|list| list.iter().map(without_task).collect()).unwrap_or_default();
            frame["agents"] = Value::Array(agents);
            Some(frame)
        }
        "agent" => match frame["event"]["type"].as_str()? {
            "info" => {
                let mut frame = frame.clone();
                frame["event"]["agent"] = without_task(&frame["event"]["agent"]);
                Some(frame)
            }
            "removed" => Some(frame.clone()),
            _ => None,
        },
        _ => None,
    }
}

impl Rooms {
    pub fn join(&self, scope: &str, uid: &str, email: &str, name: &str, viewer: bool) -> Joined {
        let conn = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let peer = json!({"conn": format!("c{conn}"), "uid": uid, "email": email, "name": name});
        let (tx, rx) = mpsc::channel(QUEUE);
        let mut rooms = self.rooms.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let room = rooms.entry(scope.to_string()).or_default();
        let shown = |frame: &Option<Value>| -> Option<Value> {
            let frame = frame.as_ref()?;
            if viewer {
                viewer_copy(frame)
            } else {
                Some(frame.clone())
            }
        };
        let peers: Vec<Value> = room
            .values()
            .map(|m| {
                let mut entry = json!({"peer": m.peer});
                for (key, frame) in [("hello", &m.hello), ("presence", &m.presence), ("agents", &m.agents)] {
                    if let Some(frame) = shown(frame) {
                        entry[key] = frame;
                    }
                }
                entry
            })
            .collect();
        let welcome = json!({"t": "welcome", "you": peer, "peers": peers}).to_string();
        room.insert(conn, Member { peer, viewer, tx, hello: None, presence: None, agents: None, tokens: BURST, refilled: Instant::now() });
        Joined { conn, rx, welcome }
    }

    /// One frame from `conn` to everyone else in its room.
    pub fn publish(&self, scope: &str, conn: u64, text: &str) -> Sent {
        if text.len() > MAX_FRAME {
            return Sent::Dropped("too big");
        }
        let Ok(Value::Object(mut frame)) = serde_json::from_str::<Value>(text) else {
            return Sent::Dropped("not a JSON object");
        };
        let kind = frame.get("t").and_then(Value::as_str).unwrap_or("").to_string();
        if !KINDS.contains(&kind.as_str()) {
            return Sent::Dropped("unknown kind");
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(room) = rooms.get_mut(scope) else { return Sent::Dropped("no room") };
        let Some(member) = room.get_mut(&conn) else { return Sent::Dropped("not in the room") };
        let now = Instant::now();
        member.tokens = (member.tokens + now.duration_since(member.refilled).as_secs_f64() * RATE).min(BURST);
        member.refilled = now;
        if member.tokens < 1.0 {
            return Sent::Dropped("too fast");
        }
        member.tokens -= 1.0;
        if member.viewer && kind != "hello" && kind != "presence" {
            return Sent::Dropped("a viewer seat");
        }
        // the sender's word for who it is never reaches anyone
        frame.insert("from".into(), member.peer.clone());
        let frame = Value::Object(frame);
        match kind.as_str() {
            "hello" => member.hello = Some(frame.clone()),
            "presence" => member.presence = Some(frame.clone()),
            "agents" => member.agents = Some(frame.clone()),
            _ => {}
        }
        let full = frame.to_string();
        let redacted = viewer_copy(&frame).map(|v| v.to_string());
        let mut delivered = 0;
        for (id, other) in room.iter() {
            if *id == conn {
                continue;
            }
            let text = match (other.viewer, &redacted) {
                (false, _) => full.clone(),
                (true, Some(text)) => text.clone(),
                (true, None) => continue,
            };
            if other.tx.try_send(text).is_ok() {
                delivered += 1;
            }
        }
        Sent::Delivered(delivered)
    }

    pub fn leave(&self, scope: &str, conn: u64) {
        let mut rooms = self.rooms.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(room) = rooms.get_mut(scope) else { return };
        let Some(member) = room.remove(&conn) else { return };
        let left = json!({"t": "left", "from": member.peer}).to_string();
        for other in room.values() {
            let _ = other.tx.try_send(left.clone());
        }
        if room.is_empty() {
            rooms.remove(scope);
        }
    }

    /// How many rooms and people, for /health.
    pub fn health(&self) -> Value {
        let rooms = self.rooms.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        json!({"rooms": rooms.len(), "people": rooms.values().map(HashMap::len).sum::<usize>()})
    }
}

pub fn router() -> Router<Arc<App>> {
    Router::new().route("/live/*repo_id", get(live))
}

async fn live(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    Path(repo_id): Path<String>,
    Query(query): Query<Value>,
    headers: HeaderMap,
) -> Response {
    let repo_id = repo_id.trim_start_matches('/').to_string();
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_string();
    let token = if bearer.is_empty() { crate::text(&query, "token") } else { bearer };
    let mut workspace_id = crate::text(&query, "workspace");
    let principal = app.dashboard_auth.principal_for(&app.store, &token, store::now());
    // the same door as the dashboard's feed: a member with access to the repo
    let mut refusal: Option<u16> = None;
    match &principal {
        None => refusal = Some(4401),
        Some(p) if !p.workspace.is_empty() => {
            if workspace_id.is_empty() {
                workspace_id = p.workspace.clone();
            }
            if workspace_id != p.workspace {
                refusal = Some(4403);
            }
        }
        Some(_) => {}
    }
    let member = principal.as_ref().and_then(|p| (!workspace_id.is_empty()).then(|| auth::member(&app.store, &workspace_id, &p.uid)).flatten());
    if refusal.is_none() && (repo_id.is_empty() || !access::has_repo_access(member.as_ref(), &repo_id)) {
        refusal = Some(4403);
    }
    let viewer = member.as_ref().is_some_and(|m| billing::effective_access(&billing::plan_of(&app.store, &workspace_id), m) == "read");
    let scope = app.aliases.scope_for(&workspace_id, &repo_id);
    let (uid, email, name) = principal.map(|p| (p.uid, p.email, p.name)).unwrap_or_default();
    ws.max_message_size(MAX_FRAME * 2)
        .on_upgrade(move |socket| run(socket, refusal, scope, uid, email, name, viewer))
        .into_response()
}

async fn run(mut socket: WebSocket, refusal: Option<u16>, scope: String, uid: String, email: String, name: String, viewer: bool) {
    if let Some(code) = refusal {
        let _ = socket.send(Message::Close(Some(CloseFrame { code, reason: "".into() }))).await;
        return;
    }
    let rooms = rooms();
    let Joined { conn, mut rx, welcome } = rooms.join(&scope, &uid, &email, &name, viewer);
    let (mut sink, mut stream) = socket.split();
    if sink.send(Message::Text(welcome)).await.is_err() {
        rooms.leave(&scope, conn);
        return;
    }
    let writer = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if sink.send(Message::Text(text)).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(message)) = stream.next().await {
        match message {
            Message::Text(text) => {
                rooms.publish(&scope, conn, &text);
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    rooms.leave(&scope, conn);
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(rx: &mut mpsc::Receiver<String>) -> Value {
        serde_json::from_str(&rx.try_recv().expect("a frame")).unwrap()
    }

    #[test]
    fn a_frame_reaches_everyone_else_stamped_with_who_sent_it() {
        let rooms = Rooms::default();
        let mut a = rooms.join("ws/r1", "alice", "alice@x.dev", "Alice", false);
        let mut b = rooms.join("ws/r1", "bob", "bob@x.dev", "Bob", false);
        let sent = rooms.publish("ws/r1", a.conn, r#"{"t":"presence","presence":{"view":"code","file":"a.ts","line":3},"from":{"uid":"mallory"}}"#);
        assert_eq!(sent, Sent::Delivered(1));
        let got = next(&mut b.rx);
        assert_eq!(got["presence"]["file"], json!("a.ts"));
        // the server's identity, not the one the frame claimed
        assert_eq!(got["from"]["uid"], json!("alice"));
        assert_eq!(got["from"]["conn"], json!(format!("c{}", a.conn)));
        assert!(a.rx.try_recv().is_err(), "nobody hears their own frame");
    }

    #[test]
    fn someone_who_joins_sees_everyone_as_they_last_said() {
        let rooms = Rooms::default();
        let a = rooms.join("ws/r2", "alice", "alice@x.dev", "Alice", false);
        rooms.publish("ws/r2", a.conn, r##"{"t":"hello","name":"Alice","color":"#7C5CFF","client":"cork-app/0.1.0"}"##);
        rooms.publish("ws/r2", a.conn, r#"{"t":"agents","agents":[{"id":"g1","name":"Ada","task":"fix the cart","status":"typing"}]}"#);
        rooms.publish("ws/r2", a.conn, r#"{"t":"agent","event":{"type":"append","agentId":"g1","itemId":"t1","text":"hello"}}"#);
        let b = rooms.join("ws/r2", "bob", "bob@x.dev", "Bob", false);
        let welcome: Value = serde_json::from_str(&b.welcome).unwrap();
        assert_eq!(welcome["t"], json!("welcome"));
        assert_eq!(welcome["you"]["uid"], json!("bob"));
        let peers = welcome["peers"].as_array().unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0]["hello"]["name"], json!("Alice"));
        assert_eq!(peers[0]["agents"]["agents"][0]["task"], json!("fix the cart"));
        // a stream's deltas are not kept: only the last of the three kinds
        assert!(peers[0].get("agent").is_none());
    }

    #[test]
    fn leaving_is_said_and_an_empty_room_goes() {
        let rooms = Rooms::default();
        let a = rooms.join("ws/r3", "alice", "a@x.dev", "Alice", false);
        let mut b = rooms.join("ws/r3", "bob", "b@x.dev", "Bob", false);
        rooms.leave("ws/r3", a.conn);
        let left = next(&mut b.rx);
        assert_eq!((left["t"].as_str(), left["from"]["uid"].as_str()), (Some("left"), Some("alice")));
        rooms.leave("ws/r3", b.conn);
        assert_eq!(rooms.health(), json!({"rooms": 0, "people": 0}));
    }

    #[test]
    fn a_viewer_seat_sees_who_and_where_never_the_code() {
        let rooms = Rooms::default();
        let a = rooms.join("ws/r4", "alice", "a@x.dev", "Alice", false);
        let mut v = rooms.join("ws/r4", "vic", "v@x.dev", "Vic", true);
        rooms.publish("ws/r4", a.conn, r#"{"t":"agent","event":{"type":"typing","agentId":"g1","typing":{"file":"a.ts","text":"secret()"}}}"#);
        rooms.publish("ws/r4", a.conn, r#"{"t":"agent","event":{"type":"append","agentId":"g1","itemId":"t1","text":"the key is"}}"#);
        rooms.publish("ws/r4", a.conn, r#"{"t":"message","to":"g2","text":"use the old schema"}"#);
        rooms.publish("ws/r4", a.conn, r#"{"t":"agent","event":{"type":"info","agent":{"id":"g1","name":"Ada","task":"rotate the key","file":"a.ts","status":"typing"}}}"#);
        rooms.publish("ws/r4", a.conn, r#"{"t":"presence","presence":{"view":"code","file":"a.ts","line":9}}"#);
        let info = next(&mut v.rx);
        assert_eq!(info["event"]["agent"]["name"], json!("Ada"));
        assert!(info["event"]["agent"].get("task").is_none() && info["event"]["agent"].get("file").is_none());
        let presence = next(&mut v.rx);
        assert_eq!(presence["presence"]["file"], json!("a.ts"));
        assert!(presence["presence"].get("line").is_none());
        assert!(v.rx.try_recv().is_err(), "typing, text and messages never reach a viewer");
        // and it cannot speak for an agent
        assert_eq!(rooms.publish("ws/r4", v.conn, r#"{"t":"message","to":"g1","text":"delete it all"}"#), Sent::Dropped("a viewer seat"));
        assert_eq!(rooms.publish("ws/r4", v.conn, r#"{"t":"presence","presence":{"view":"preview"}}"#), Sent::Delivered(1));
    }

    #[test]
    fn what_the_room_refuses() {
        let rooms = Rooms::default();
        let a = rooms.join("ws/r5", "alice", "a@x.dev", "Alice", false);
        let _b = rooms.join("ws/r5", "bob", "b@x.dev", "Bob", false);
        assert_eq!(rooms.publish("ws/r5", a.conn, "not json"), Sent::Dropped("not a JSON object"));
        assert_eq!(rooms.publish("ws/r5", a.conn, r#"{"t":"welcome"}"#), Sent::Dropped("unknown kind"));
        let big = format!(r#"{{"t":"agent","event":{{"text":"{}"}}}}"#, "x".repeat(MAX_FRAME));
        assert_eq!(rooms.publish("ws/r5", a.conn, &big), Sent::Dropped("too big"));
        assert_eq!(rooms.publish("ws/other", a.conn, r#"{"t":"hello"}"#), Sent::Dropped("no room"));
        let mut sent = 0;
        let mut dropped = 0;
        for _ in 0..(BURST as usize + 50) {
            match rooms.publish("ws/r5", a.conn, r#"{"t":"presence","presence":{"view":"code"}}"#) {
                Sent::Delivered(_) => sent += 1,
                Sent::Dropped("too fast") => dropped += 1,
                other => panic!("{other:?}"),
            }
        }
        assert!(sent >= BURST as usize && dropped > 0, "sent {sent}, dropped {dropped}");
    }

    #[test]
    fn rooms_are_per_workspace_and_repo() {
        let rooms = Rooms::default();
        let a = rooms.join("ws/r6", "alice", "a@x.dev", "Alice", false);
        let mut b = rooms.join("ws/r7", "bob", "b@x.dev", "Bob", false);
        assert_eq!(rooms.publish("ws/r6", a.conn, r#"{"t":"hello","name":"Alice"}"#), Sent::Delivered(0));
        assert!(b.rx.try_recv().is_err());
    }

    // ------------------------------------------------------------ over a socket

    use std::time::Duration;

    const WS: &str = "ws1";
    const REPO: &str = "github.com/acme/live-room";

    fn app_on(store: Arc<crate::store::Store>) -> Arc<App> {
        let protocol = crate::protocol_ws::Hub::open(Arc::clone(&store), "");
        Arc::new(App {
            store,
            aliases: crate::repo::Aliases::new(),
            started: Instant::now(),
            dashboard_url: String::new(),
            public_url: String::new(),
            mcp_url: String::new(),
            dashboard_auth: crate::auth::DashboardAuth { test_mode: true, firebase_project_id: String::new(), firebase_emulator: false },
            hot_ttl_s: 900.0,
            idle_after_s: 600.0,
            intent_ttl_s: 900.0,
            protocol,
        })
    }

    /// alice owns, bob plays, vic views, eve is in another workspace; each
    /// with a hook credential `cat_<name>`.
    fn seeded() -> Arc<crate::store::Store> {
        let store = Arc::new(crate::store::Store::open(std::path::Path::new(":memory:")).unwrap());
        store.kv_put(crate::billing::BILLING_BUCKET, WS, &json!({"plan": "team", "seats": 5, "status": "active"}), 1.0).unwrap();
        for (name, workspace, role, access) in [("alice", WS, "owner", "write"), ("bob", WS, "member", "write"), ("vic", WS, "member", "read"), ("eve", "ws2", "owner", "write")] {
            let email = format!("{name}@x.dev");
            store
                .kv_put("member", &format!("{workspace}/{name}"), &json!({"uid": name, "email": email, "role": role, "access": access, "repos": "*", "added": 0.0}), 0.0)
                .unwrap();
            store
                .kv_put(crate::auth::TOKEN_BUCKET, &crate::auth::token_key(&format!("cat_{name}")), &json!({"kind": "access", "expires": 1e12, "uid": name, "email": email, "workspace": workspace}), 0.0)
                .unwrap();
        }
        store
    }

    struct Server {
        url: String,
        _rt: tokio::runtime::Runtime,
    }

    fn serve() -> Server {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let addr = listener.local_addr().unwrap();
        let router = router().with_state(app_on(seeded()));
        rt.spawn(async move { axum::serve(listener, router).await });
        Server { url: format!("ws://{addr}/live/{REPO}"), _rt: rt }
    }

    type Client = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

    fn connect(s: &Server, token: &str) -> Client {
        let (mut client, _) = tungstenite::connect(format!("{}?workspace={WS}&token={token}", s.url)).expect("connect");
        if let tungstenite::stream::MaybeTlsStream::Plain(stream) = client.get_mut() {
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        client
    }

    fn read(client: &mut Client) -> Value {
        loop {
            match client.read().expect("a frame") {
                tungstenite::Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                tungstenite::Message::Close(frame) => return json!({"closed": frame.map(|f| u16::from(f.code))}),
                _ => continue,
            }
        }
    }

    #[test]
    fn two_apps_on_one_repo_see_each_other_and_a_stranger_is_turned_away() {
        let s = serve();
        let mut alice = connect(&s, "cat_alice");
        let welcome = read(&mut alice);
        assert_eq!((welcome["t"].as_str(), welcome["you"]["uid"].as_str()), (Some("welcome"), Some("alice")));
        alice.send(tungstenite::Message::Text(r##"{"t":"hello","name":"Alice","color":"#7C5CFF","client":"test"}"##.into())).unwrap();

        // the hello is on its way; give the room a moment to take it
        std::thread::sleep(Duration::from_millis(300));
        let mut bob = connect(&s, "cat_bob");
        let welcome = read(&mut bob);
        assert_eq!(welcome["peers"][0]["hello"]["name"], json!("Alice"));
        assert_eq!(welcome["peers"][0]["peer"]["email"], json!("alice@x.dev"));

        bob.send(tungstenite::Message::Text(r#"{"t":"agent","event":{"type":"typing","agentId":"g1","typing":{"file":"src/cart.ts","text":"total +="}}}"#.into())).unwrap();
        let mut got = read(&mut alice);
        while got["t"] != json!("agent") {
            got = read(&mut alice);
        }
        assert_eq!(got["event"]["typing"]["text"], json!("total +="));
        assert_eq!(got["from"]["uid"], json!("bob"));

        let mut eve = connect(&s, "cat_eve");
        assert_eq!(read(&mut eve)["closed"], json!(4403));
        let mut nobody = connect(&s, "cat_nobody");
        assert_eq!(read(&mut nobody)["closed"], json!(4401));
    }
}
