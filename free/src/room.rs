//! Rooms: Cork between machines on one network, with no cloud in the loop.
//!
//! `cork room host` opens one on this machine's local server, which is then
//! the room's authority: every member's agents report to it, its gate
//! decides between them, its ledger is the room's history (and `cork sync`
//! sends that history to the cloud, as it does a machine's own). It prints a
//! code, `42-violet-anchor-river`; `cork room join 42-violet-anchor-river` on
//! another machine on the same network finds the room by its number alone
//! (a UDP broadcast, the nameplate) and joins it.
//!
//! The words are a password that never crosses the network. Joining runs
//! SPAKE2 over them, so someone listening learns nothing to guess at offline
//! and an attacker gets one guess per try: the host takes `JOIN_TRIES`
//! failed joins, then refuses the code. Beside it runs ML-KEM-768 (FIPS
//! 203), and the keys come from both: traffic recorded today stays sealed
//! against a quantum computer later, as Cork's TLS is (cork_protocol::tls),
//! and the code still decides who gets in. A member is given a secret of its
//! own and a token for the host's server; every later connection proves the
//! secret and runs a fresh ML-KEM exchange, so each has keys of its own.
//! Frames are ChaCha20-Poly1305 with a counter per direction.
//!
//! On a member's machine a loopback port carries the hooks' plain HTTP and
//! WebSocket traffic into the room: each connection to it becomes one sealed
//! stream to the host, which hands it to its own server. The hooks know only
//! the address and the token they were given.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::{aead, hkdf, hmac, kem, rand};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

/// Where a host answers "who has room 42?".
pub const DISCOVERY_PORT: u16 = 47_610;
/// Failed joins a code survives; then it is refused until a new one.
pub const JOIN_TRIES: u32 = 5;
/// The largest frame either side accepts (a sealed chunk is far smaller).
const MAX_FRAME: usize = 1 << 20;
/// Plain bytes per sealed frame.
const CHUNK: usize = 16 * 1024;
const LABEL: &[u8] = b"cork-room-v1";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The member file on a joiner's machine, beside the local server's data.
const MEMBERSHIP: &str = "room.json";

// ------------------------------------------------------------------ codes

/// 256 short words, one byte each: three make the password.
const WORDS: [&str; 256] = [
    "acid", "acorn", "actor", "adobe", "agent", "alarm", "album", "alder", "alley", "alpha", "amber", "anchor", "angle", "ankle", "apple", "april",
    "apron", "arbor", "arena", "argon", "arrow", "aspen", "atlas", "attic", "audio", "aunt", "autumn", "avenue", "badge", "bagel", "baker", "balmy",
    "bamboo", "banjo", "barley", "basil", "basin", "beach", "beacon", "beard", "beetle", "bench", "berry", "bison", "blade", "blank", "blaze", "bloom",
    "board", "bonus", "boot", "brass", "bread", "brick", "bridge", "brook", "brush", "bubble", "bucket", "buffalo", "bugle", "cabin", "cable", "cactus",
    "camel", "canal", "candle", "canoe", "canyon", "cargo", "carrot", "castle", "cedar", "cello", "chalk", "charm", "cherry", "chess", "chief", "cider",
    "cinema", "circle", "citrus", "civic", "clay", "cliff", "clock", "cloud", "clover", "coast", "cobalt", "cocoa", "comet", "coral", "cotton", "cougar",
    "crane", "crater", "crayon", "creek", "cricket", "crown", "crystal", "cube", "cumin", "curtain", "cypress", "daisy", "dance", "delta", "denim", "desert",
    "diesel", "dingo", "dolphin", "domino", "donut", "dragon", "dream", "drift", "drum", "dune", "eagle", "easel", "echo", "eclipse", "elbow", "elder",
    "ember", "emerald", "engine", "falcon", "fable", "fennel", "ferry", "fiddle", "field", "fig", "finch", "fjord", "flame", "flint", "flute", "forest",
    "fossil", "fox", "frost", "galaxy", "garden", "garlic", "gecko", "geyser", "ginger", "glacier", "globe", "goose", "granite", "grape", "gravel", "guitar",
    "habit", "hammer", "harbor", "harvest", "hazel", "heron", "hickory", "hollow", "honey", "horizon", "hornet", "husky", "icicle", "igloo", "indigo", "island",
    "ivory", "jacket", "jade", "jaguar", "jasmine", "jelly", "jigsaw", "juniper", "kayak", "kernel", "kettle", "kiwi", "koala", "ladder", "lagoon", "lantern",
    "laser", "lava", "lemon", "lilac", "linen", "lizard", "lobster", "locket", "lotus", "lunar", "magnet", "mango", "maple", "marble", "meadow", "melon",
    "meteor", "mint", "mirror", "mocha", "monsoon", "mosaic", "moss", "nectar", "needle", "nickel", "noodle", "nutmeg", "oasis", "ocean", "olive", "onyx",
    "orbit", "orchid", "otter", "oyster", "paddle", "panda", "papaya", "parrot", "pebble", "pepper", "piano", "pilot", "pine", "planet", "plum", "polar",
    "pony", "poppy", "prism", "pumpkin", "quartz", "quill", "radar", "raven", "reef", "ribbon", "river", "rocket", "saddle", "salmon", "violet", "walnut",
];

/// A room's code: its number (how joiners find it, said in the clear) and
/// three words (the password, which never is).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub nameplate: u16,
    pub words: String,
}

impl Code {
    /// A new code: a number from 10 to 9999 (unique among rooms open on
    /// Cork's relay, not only on one network) and three random words.
    pub fn fresh() -> Code {
        let bytes = random(5);
        let nameplate = 10 + (u16::from_be_bytes([bytes[0], bytes[1]]) % 9990);
        let words = bytes[2..].iter().map(|b| WORDS[*b as usize]).collect::<Vec<_>>().join("-");
        Code { nameplate, words }
    }

    /// `42-violet-anchor-river`, any case, spaces for dashes too.
    pub fn parse(text: &str) -> Option<Code> {
        let cleaned = text.trim().to_lowercase().replace([' ', '_'], "-");
        let mut parts = cleaned.split('-').filter(|p| !p.is_empty());
        let nameplate: u16 = parts.next()?.parse().ok()?;
        let words: Vec<&str> = parts.collect();
        if words.len() != 3 || !words.iter().all(|w| WORDS.contains(w)) {
            return None;
        }
        Some(Code { nameplate, words: words.join("-") })
    }

    /// What SPAKE2 runs over: the whole code, so a code for one room is no
    /// guess at another.
    fn password(&self) -> Vec<u8> {
        format!("{}-{}", self.nameplate, self.words).into_bytes()
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}", self.nameplate, self.words)
    }
}

// ------------------------------------------------------------------ crypto

fn random(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    rand::fill(&mut out).expect("the system's random source");
    out
}

fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

fn unb64(value: &Value, key: &str) -> Result<Vec<u8>, String> {
    B64.decode(value.get(key).and_then(Value::as_str).unwrap_or("")).map_err(|_| format!("bad {key}"))
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// Everything one handshake yields, from the shared secret (SPAKE2's key on
/// a join, the member's own secret after) and ML-KEM's, bound to the whole
/// transcript.
struct Derived {
    confirm_host: [u8; 32],
    confirm_join: [u8; 32],
    to_host: [u8; 32],
    to_member: [u8; 32],
    member_secret: [u8; 32],
}

fn derive(secret: &[u8], kem_secret: &[u8], transcript: &[u8]) -> Derived {
    let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, &Sha256::digest(transcript));
    let mut ikm = secret.to_vec();
    ikm.extend_from_slice(kem_secret);
    let prk = salt.extract(&ikm);
    let take = |info: &str| {
        let mut out = [0u8; 32];
        let label = [LABEL, b" ", info.as_bytes()].concat();
        let info = [label.as_slice()];
        prk.expand(&info, Len(32)).and_then(|okm| okm.fill(&mut out)).expect("32 bytes from HKDF-SHA256");
        out
    };
    Derived {
        confirm_host: take("confirm host"),
        confirm_join: take("confirm member"),
        to_host: take("to host"),
        to_member: take("to member"),
        member_secret: take("member secret"),
    }
}

fn mac(key: &[u8], transcript: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), transcript).as_ref().to_vec()
}

fn mac_ok(key: &[u8], transcript: &[u8], tag: &[u8]) -> bool {
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, key), transcript, tag).is_ok()
}

/// One direction of a sealed stream: its key and the next frame's number.
pub struct Sealer {
    key: aead::LessSafeKey,
    counter: u64,
    direction: u8,
}

impl Sealer {
    fn new(key: &[u8; 32], direction: u8) -> Sealer {
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::CHACHA20_POLY1305, key).expect("a 32-byte key"));
        Sealer { key, counter: 0, direction }
    }

    fn nonce(&mut self) -> Result<aead::Nonce, String> {
        let n = self.counter;
        self.counter = n.checked_add(1).ok_or("frame counter exhausted")?;
        let mut bytes = [0u8; 12];
        bytes[4..].copy_from_slice(&n.to_be_bytes());
        Ok(aead::Nonce::assume_unique_for_key(bytes))
    }

    fn aad(&self) -> Vec<u8> {
        [LABEL, &[self.direction]].concat()
    }

    pub fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>, String> {
        let nonce = self.nonce()?;
        let mut buf = plain.to_vec();
        self.key.seal_in_place_append_tag(nonce, aead::Aad::from(self.aad()), &mut buf).map_err(|_| "seal failed")?;
        Ok(buf)
    }

    pub fn open(&mut self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        let nonce = self.nonce()?;
        let mut buf = sealed.to_vec();
        let plain = self
            .key
            .open_in_place(nonce, aead::Aad::from(self.aad()), &mut buf)
            .map_err(|_| "a frame failed its check: tampered, replayed or out of order")?;
        Ok(plain.to_vec())
    }
}

/// Both directions of a stream, as one side holds them.
pub struct Sealed {
    pub send: Sealer,
    pub recv: Sealer,
}

impl Sealed {
    fn for_member(d: &Derived) -> Sealed {
        Sealed { send: Sealer::new(&d.to_host, 1), recv: Sealer::new(&d.to_member, 2) }
    }
    fn for_host(d: &Derived) -> Sealed {
        Sealed { send: Sealer::new(&d.to_member, 2), recv: Sealer::new(&d.to_host, 1) }
    }
}

// ------------------------------------------------------------------ frames

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, data: &[u8]) -> io::Result<()> {
    w.write_all(&(data.len() as u32).to_be_bytes()).await?;
    w.write_all(data).await?;
    w.flush().await
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok(buf)
}

async fn send_json<W: AsyncWrite + Unpin>(w: &mut W, v: &Value) -> Result<(), String> {
    write_frame(w, v.to_string().as_bytes()).await.map_err(|e| e.to_string())
}

async fn recv_json<R: AsyncRead + Unpin>(r: &mut R) -> Result<Value, String> {
    let frame = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(r))
        .await
        .map_err(|_| "the other side went quiet".to_string())?
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&frame).map_err(|_| "an unreadable handshake frame".to_string())
}

/// A sealed JSON message, for what follows a handshake (the admission).
async fn send_sealed<W: AsyncWrite + Unpin>(w: &mut W, s: &mut Sealer, v: &Value) -> Result<(), String> {
    let sealed = s.seal(v.to_string().as_bytes())?;
    write_frame(w, &sealed).await.map_err(|e| e.to_string())
}

async fn recv_sealed<R: AsyncRead + Unpin>(r: &mut R, s: &mut Sealer) -> Result<Value, String> {
    let frame = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_frame(r))
        .await
        .map_err(|_| "the other side went quiet".to_string())?
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&s.open(&frame)?).map_err(|_| "an unreadable sealed message".to_string())
}

// -------------------------------------------------------------- handshakes

/// The transcript both sides hash: every field either side sent, in order.
fn transcript(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = LABEL.to_vec();
    for part in parts {
        out.extend_from_slice(&(part.len() as u32).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

fn spake(code: &Code) -> (spake2::Spake2<spake2::Ed25519Group>, Vec<u8>) {
    spake2::Spake2::<spake2::Ed25519Group>::start_a(
        &spake2::Password::new(code.password()),
        &spake2::Identity::new(b"cork-room member"),
        &spake2::Identity::new(b"cork-room host"),
    )
}

fn spake_host(code: &Code) -> (spake2::Spake2<spake2::Ed25519Group>, Vec<u8>) {
    spake2::Spake2::<spake2::Ed25519Group>::start_b(
        &spake2::Password::new(code.password()),
        &spake2::Identity::new(b"cork-room member"),
        &spake2::Identity::new(b"cork-room host"),
    )
}

/// What a joiner is given when the host lets it in.
#[derive(Clone, Debug)]
pub struct Admission {
    pub member: String,
    pub member_secret: Vec<u8>,
    pub token: String,
    pub room: String,
    pub host_name: String,
}

/// The member's side of the first join: SPAKE2 over the code and ML-KEM
/// together, then `hello` (who this is) sealed, and the admission back.
pub async fn join_handshake<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S, code: &Code, hello: &Value) -> Result<Admission, String> {
    let (state, pake_a) = spake(code);
    let dk = kem::DecapsulationKey::generate(&kem::ML_KEM_768).map_err(|_| "ML-KEM key generation failed")?;
    let ek = dk.encapsulation_key().and_then(|k| k.key_bytes()).map_err(|_| "ML-KEM key")?;
    let nonce_m = random(32);
    let nameplate = code.nameplate.to_string();
    send_json(io, &json!({"t": "join", "v": 1, "nameplate": code.nameplate, "pake": b64(&pake_a), "nonce": b64(&nonce_m), "kem_ek": b64(ek.as_ref())})).await?;
    let reply = recv_json(io).await?;
    if reply.get("t").and_then(Value::as_str) == Some("refused") {
        return Err(reply.get("why").and_then(Value::as_str).unwrap_or("the host refused the join").to_string());
    }
    let (pake_b, nonce_h, ct, host_mac) = (unb64(&reply, "pake")?, unb64(&reply, "nonce")?, unb64(&reply, "kem_ct")?, unb64(&reply, "mac")?);
    let pake_key = state.finish(&pake_b).map_err(|_| "the host's key exchange was malformed")?;
    let kem_secret = dk.decapsulate(kem::Ciphertext::from(ct.as_slice())).map_err(|_| "the host's ML-KEM ciphertext was malformed")?;
    let t = transcript(&[b"join", nameplate.as_bytes(), &pake_a, &pake_b, &nonce_m, &nonce_h, ek.as_ref(), &ct]);
    let d = derive(&pake_key, kem_secret.as_ref(), &t);
    if !mac_ok(&d.confirm_host, &t, &host_mac) {
        return Err("wrong code: the host could not prove it holds the same one".to_string());
    }
    send_json(io, &json!({"t": "confirm", "mac": b64(&mac(&d.confirm_join, &t))})).await?;
    let mut sealed = Sealed::for_member(&d);
    send_sealed(io, &mut sealed.send, hello).await?;
    let admitted = recv_sealed(io, &mut sealed.recv).await?;
    let text = |k: &str| admitted.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if text("member").is_empty() || text("token").is_empty() {
        return Err(admitted.get("why").and_then(Value::as_str).unwrap_or("the host did not admit this machine").to_string());
    }
    Ok(Admission {
        member: text("member"),
        member_secret: d.member_secret.to_vec(),
        token: text("token"),
        room: text("room"),
        host_name: text("host"),
    })
}

/// The member's side of every later connection: its secret proved, a fresh
/// ML-KEM exchange, its own keys.
pub async fn stream_handshake<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S, member: &str, secret: &[u8]) -> Result<Sealed, String> {
    let dk = kem::DecapsulationKey::generate(&kem::ML_KEM_768).map_err(|_| "ML-KEM key generation failed")?;
    let ek = dk.encapsulation_key().and_then(|k| k.key_bytes()).map_err(|_| "ML-KEM key")?;
    let nonce_m = random(32);
    send_json(io, &json!({"t": "stream", "v": 1, "member": member, "nonce": b64(&nonce_m), "kem_ek": b64(ek.as_ref())})).await?;
    let reply = recv_json(io).await?;
    if reply.get("t").and_then(Value::as_str) == Some("refused") {
        return Err(reply.get("why").and_then(Value::as_str).unwrap_or("the host refused this machine").to_string());
    }
    let (nonce_h, ct, host_mac) = (unb64(&reply, "nonce")?, unb64(&reply, "kem_ct")?, unb64(&reply, "mac")?);
    let kem_secret = dk.decapsulate(kem::Ciphertext::from(ct.as_slice())).map_err(|_| "the host's ML-KEM ciphertext was malformed")?;
    let t = transcript(&[b"stream", member.as_bytes(), &nonce_m, &nonce_h, ek.as_ref(), &ct]);
    let d = derive(secret, kem_secret.as_ref(), &t);
    if !mac_ok(&d.confirm_host, &t, &host_mac) {
        return Err("the host could not prove it is this room's host".to_string());
    }
    send_json(io, &json!({"t": "confirm", "mac": b64(&mac(&d.confirm_join, &t))})).await?;
    Ok(Sealed::for_member(&d))
}

/// What the host keeps to answer handshakes: the code (while it is open to
/// joins) and how to find a member's secret.
pub trait HostKeys: Send + Sync {
    fn code(&self) -> Option<Code>;
    fn member_secret(&self, member: &str) -> Option<Vec<u8>>;
    /// A join that did not prove the code; true when the code is now refused.
    fn failed_join(&self) -> bool;
    /// Let the joiner in: `hello` is what it said about itself, `secret`
    /// the member secret both sides derived. Answers the admission.
    fn admit(&self, hello: &Value, secret: &[u8]) -> Value;
}

/// What came in on a connection the host accepted.
pub enum Accepted {
    /// A new member, already admitted: nothing more on this connection.
    Joined(String),
    /// A member's stream, ready to carry traffic.
    Stream { member: String, sealed: Sealed },
}

/// The host's side of either handshake, from the first frame.
pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(io: &mut S, keys: &dyn HostKeys) -> Result<Accepted, String> {
    let first = recv_json(io).await?;
    let refuse = |why: &str| json!({"t": "refused", "why": why});
    let (nonce_m, ek) = (unb64(&first, "nonce")?, unb64(&first, "kem_ek")?);
    let encapsulation = kem::EncapsulationKey::new(&kem::ML_KEM_768, &ek).map_err(|_| "a malformed ML-KEM key")?;
    let (ct, kem_secret) = encapsulation.encapsulate().map_err(|_| "ML-KEM encapsulation failed")?;
    let nonce_h = random(32);
    match first.get("t").and_then(Value::as_str) {
        Some("join") => {
            let Some(code) = keys.code() else {
                send_json(io, &refuse("this room takes no new members now; ask its host for a new code")).await?;
                return Err("a join while the room takes none".to_string());
            };
            if first.get("nameplate").and_then(Value::as_u64) != Some(u64::from(code.nameplate)) {
                send_json(io, &refuse("no room with that number here")).await?;
                return Err("a join for another room".to_string());
            }
            let pake_a = unb64(&first, "pake")?;
            let (state, pake_b) = spake_host(&code);
            let nameplate = code.nameplate.to_string();
            let t = transcript(&[b"join", nameplate.as_bytes(), &pake_a, &pake_b, &nonce_m, &nonce_h, &ek, ct.as_ref()]);
            // a malformed SPAKE2 message is a failed guess like any other
            let Ok(pake_key) = state.finish(&pake_a) else {
                keys.failed_join();
                return Err("a malformed join".to_string());
            };
            let d = derive(&pake_key, kem_secret.as_ref(), &t);
            send_json(io, &json!({"t": "ok", "pake": b64(&pake_b), "nonce": b64(&nonce_h), "kem_ct": b64(ct.as_ref()), "mac": b64(&mac(&d.confirm_host, &t))})).await?;
            let confirm = match recv_json(io).await {
                Ok(confirm) => confirm,
                Err(why) => {
                    keys.failed_join();
                    return Err(format!("a join that did not confirm ({why})"));
                }
            };
            if !mac_ok(&d.confirm_join, &t, &unb64(&confirm, "mac").unwrap_or_default()) {
                keys.failed_join();
                return Err("a join with the wrong code".to_string());
            }
            let mut sealed = Sealed::for_host(&d);
            let hello = recv_sealed(io, &mut sealed.recv).await?;
            let admitted = keys.admit(&hello, &d.member_secret);
            send_sealed(io, &mut sealed.send, &admitted).await?;
            Ok(Accepted::Joined(admitted.get("member").and_then(Value::as_str).unwrap_or("").to_string()))
        }
        Some("stream") => {
            let member = first.get("member").and_then(Value::as_str).unwrap_or("").to_string();
            let Some(secret) = keys.member_secret(&member) else {
                send_json(io, &refuse("this room does not know this machine; join it again with the room's code")).await?;
                return Err("a stream from an unknown member".to_string());
            };
            let t = transcript(&[b"stream", member.as_bytes(), &nonce_m, &nonce_h, &ek, ct.as_ref()]);
            let d = derive(&secret, kem_secret.as_ref(), &t);
            send_json(io, &json!({"t": "ok", "nonce": b64(&nonce_h), "kem_ct": b64(ct.as_ref()), "mac": b64(&mac(&d.confirm_host, &t))})).await?;
            let confirm = recv_json(io).await?;
            if !mac_ok(&d.confirm_join, &t, &unb64(&confirm, "mac").unwrap_or_default()) {
                return Err("a stream that did not prove its member's secret".to_string());
            }
            Ok(Accepted::Stream { member, sealed: Sealed::for_host(&d) })
        }
        _ => Err("an unknown first frame".to_string()),
    }
}

// --------------------------------------------------------------- the pipe

/// Carry one plain connection over one sealed stream until both ends close.
/// A frame with no bytes says "this side is done sending".
pub async fn pipe<P, S>(plain: P, sealed_io: S, sealed: Sealed)
where
    P: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut plain_r, mut plain_w) = tokio::io::split(plain);
    let (mut sealed_r, mut sealed_w) = tokio::io::split(sealed_io);
    let Sealed { send: mut sealer, recv: mut opener } = sealed;
    let up = async move {
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = match plain_r.read(&mut buf).await {
                Ok(n) => n,
                Err(_) => 0,
            };
            let Ok(frame) = sealer.seal(&buf[..n]) else { break };
            if write_frame(&mut sealed_w, &frame).await.is_err() || n == 0 {
                break;
            }
        }
        let _ = sealed_w.shutdown().await;
    };
    let down = async move {
        loop {
            let Ok(frame) = read_frame(&mut sealed_r).await else { break };
            let Ok(plain) = opener.open(&frame) else { break };
            if plain.is_empty() || plain_w.write_all(&plain).await.is_err() {
                break;
            }
            let _ = plain_w.flush().await;
        }
        let _ = plain_w.shutdown().await;
    };
    tokio::join!(up, down);
}

// ---------------------------------------------------------------- discovery

fn find_line(nameplate: u16) -> String {
    format!("CORK-ROOM/1 FIND {nameplate}")
}

/// Answer "who has room N?" on the LAN while `nameplate` is hosted here.
async fn answer_discovery(socket: UdpSocket, nameplate: u16, port: u16, name: String, open: Arc<AtomicU32>) {
    let mut buf = [0u8; 256];
    let want = find_line(nameplate);
    while open.load(Ordering::Relaxed) == 1 {
        let Ok(Ok((n, from))) = tokio::time::timeout(Duration::from_secs(1), socket.recv_from(&mut buf)).await else { continue };
        if String::from_utf8_lossy(&buf[..n]).trim() == want {
            let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
            let _ = socket.send_to(format!("CORK-ROOM/1 HERE {nameplate} {port} {name}").as_bytes(), from).await;
        }
    }
}

/// The host of room `nameplate` on this network: a broadcast, and the first
/// answer. `also` are addresses asked directly (this machine, for a room
/// hosted beside the joiner).
pub async fn discover(nameplate: u16, wait: Duration, also: &[SocketAddr]) -> Option<(SocketAddr, String)> {
    let socket = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    let _ = socket.set_broadcast(true);
    let line = find_line(nameplate);
    let mut targets: Vec<SocketAddr> = vec![SocketAddr::from(([255, 255, 255, 255], DISCOVERY_PORT))];
    targets.extend_from_slice(also);
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = [0u8; 256];
    let mut next_ask = tokio::time::Instant::now();
    loop {
        if tokio::time::Instant::now() >= next_ask {
            for target in &targets {
                let _ = socket.send_to(line.as_bytes(), target).await;
            }
            next_ask = tokio::time::Instant::now() + Duration::from_millis(400);
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        let Ok(Ok((n, from))) = tokio::time::timeout(left.min(Duration::from_millis(400)), socket.recv_from(&mut buf)).await else { continue };
        let text = String::from_utf8_lossy(&buf[..n]).to_string();
        let mut parts = text.trim().splitn(5, ' ');
        if parts.next() != Some("CORK-ROOM/1") || parts.next() != Some("HERE") || parts.next() != Some(&nameplate.to_string()) {
            continue;
        }
        let Some(port) = parts.next().and_then(|p| p.parse::<u16>().ok()) else { continue };
        let name = parts.next().unwrap_or("").to_string();
        return Some((SocketAddr::new(from.ip(), port), name));
    }
}

// ------------------------------------------------------------------ hosting

/// The address a host listens on: every interface, or `CORK_ROOM_BIND`
/// (the tests keep to the loopback).
fn bind_ip() -> std::net::IpAddr {
    std::env::var("CORK_ROOM_BIND").ok().and_then(|ip| ip.parse().ok()).unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]))
}

/// A room this machine hosts.
pub struct Hosting {
    pub code: Mutex<Option<Code>>,
    pub nameplate: u16,
    pub name: String,
    pub port: u16,
    failures: AtomicU32,
    /// 1 while open; the listener, its connections and the discovery
    /// responder stop at 0
    open: Arc<AtomicU32>,
    keys: Box<dyn RoomStore>,
    /// 1 while the room is held on Cork's relay too
    relayed: AtomicU32,
}

/// Where a host keeps its members and lets one in: the local server's store
/// (main.rs), or memory in tests.
pub trait RoomStore: Send + Sync {
    fn secret(&self, member: &str) -> Option<Vec<u8>>;
    fn admit(&self, hello: &Value, secret: &[u8], room: &str) -> Value;
}

impl HostKeys for Hosting {
    fn code(&self) -> Option<Code> {
        self.code.lock().ok()?.clone()
    }
    fn member_secret(&self, member: &str) -> Option<Vec<u8>> {
        self.keys.secret(member)
    }
    fn failed_join(&self) -> bool {
        let failed = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
        if failed >= JOIN_TRIES {
            if let Ok(mut code) = self.code.lock() {
                *code = None;
            }
            return true;
        }
        false
    }
    fn admit(&self, hello: &Value, secret: &[u8]) -> Value {
        self.keys.admit(hello, secret, &self.name)
    }
}

impl Hosting {
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed) == 1
    }
    pub fn close(&self) {
        self.open.store(0, Ordering::Relaxed);
    }
    /// Failed joins so far, and whether the code still takes joins.
    pub fn joins(&self) -> (u32, bool) {
        (self.failures.load(Ordering::Relaxed), self.code().is_some())
    }
}

/// Open a room: a listener for members, the discovery answer, Cork's relay
/// for members away from this network (`relay`, a control socket already
/// registered under the code's number), and every accepted stream handed
/// to `server` (this machine's own server).
pub async fn host(
    code: Code, name: String, server: SocketAddr, keys: Box<dyn RoomStore>, relay: Option<(RelayCreds, RelaySocket)>,
) -> io::Result<Arc<Hosting>> {
    let listener = TcpListener::bind(SocketAddr::new(bind_ip(), 0)).await?;
    let port = listener.local_addr()?.port();
    let open = Arc::new(AtomicU32::new(1));
    let hosting = Arc::new(Hosting {
        nameplate: code.nameplate,
        code: Mutex::new(Some(code)),
        name: name.clone(),
        port,
        failures: AtomicU32::new(0),
        open: Arc::clone(&open),
        keys,
        relayed: AtomicU32::new(u32::from(relay.is_some())),
    });
    // discovery: one responder per machine; a second room here is found by
    // its address instead (`cork room join CODE --host`)
    if let Ok(socket) = UdpSocket::bind(SocketAddr::new(bind_ip(), DISCOVERY_PORT)).await {
        let _ = socket.set_broadcast(true);
        tokio::spawn(answer_discovery(socket, hosting.nameplate, port, name, Arc::clone(&open)));
    }
    if let Some((creds, socket)) = relay {
        tokio::spawn(relay_serve(socket, creds, Arc::clone(&hosting), server));
    }
    let accepting = Arc::clone(&hosting);
    tokio::spawn(async move {
        while accepting.is_open() {
            let Ok(Ok((stream, _))) = tokio::time::timeout(Duration::from_secs(1), listener.accept()).await else { continue };
            let _ = stream.set_nodelay(true);
            tokio::spawn(serve_connection(stream, Arc::clone(&accepting), server));
        }
    });
    Ok(hosting)
}

/// One connection to the room, from the LAN or through the relay: its
/// handshake, then (a member's stream) its traffic to this machine's server.
async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(mut stream: S, room: Arc<Hosting>, server: SocketAddr) {
    match accept(&mut stream, room.as_ref()).await {
        Ok(Accepted::Stream { sealed, .. }) => {
            if let Ok(local) = TcpStream::connect(server).await {
                let _ = local.set_nodelay(true);
                pipe(local, stream, sealed).await;
            }
        }
        Ok(Accepted::Joined(member)) => tracing::info!("room: {member} joined"),
        Err(why) => tracing::info!("room: a connection was turned away: {why}"),
    }
}

// -------------------------------------------------------------------- relay
//
// Members away from the room's network reach it through Cork's server. The
// host keeps a control WebSocket open under its room's number; a member's
// WebSocket is announced on it, and the host answers with a data WebSocket
// the server joins to the member's. Both carry the room's own sealed frames
// and handshakes, so the server passes along bytes it cannot read, and the
// code still decides who gets in. Each side signs in with its own Cork
// credential, and a number is held by one account at a time.

use futures_util::{SinkExt, StreamExt};

/// Where a machine reaches Cork's relay, and as whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayCreds {
    pub server: String,
    pub token: String,
}

impl RelayCreds {
    pub fn from_json(v: &Value) -> Option<RelayCreds> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let creds = RelayCreds { server: text("server").trim_end_matches('/').to_string(), token: text("token") };
        (!creds.server.is_empty() && !creds.token.is_empty()).then_some(creds)
    }
    fn to_json(&self) -> Value {
        json!({"server": self.server, "token": self.token})
    }
}

pub type RelaySocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;
type ServerSocket = axum::extract::ws::WebSocket;

#[derive(Default)]
struct RelayHub {
    /// a room's number -> the account holding it, which connection, and its
    /// control socket's queue
    hosts: Mutex<std::collections::HashMap<u16, (String, u64, tokio::sync::mpsc::UnboundedSender<String>)>>,
    /// a member waiting for its host's data socket
    waiting: Mutex<std::collections::HashMap<String, (u16, tokio::sync::oneshot::Sender<ServerSocket>)>>,
    epoch: std::sync::atomic::AtomicU64,
}

fn relay_hub() -> &'static RelayHub {
    static HUB: std::sync::OnceLock<RelayHub> = std::sync::OnceLock::new();
    HUB.get_or_init(RelayHub::default)
}

/// `GET /room/v1/relay?role=host|member|accept&nameplate=N[&id=..]`.
pub async fn relay_endpoint(
    ws: axum::extract::WebSocketUpgrade,
    axum::extract::State(app): axum::extract::State<Arc<crate::App>>,
    headers: axum::http::HeaderMap,
    axum::extract::Query(query): axum::extract::Query<Value>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let header = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
    let Some(who) = crate::auth::principal_for_bearer(&app.store, header.as_deref(), crate::store::now()) else {
        return (axum::http::StatusCode::UNAUTHORIZED, "sign in to use Cork's room relay").into_response();
    };
    let text = |k: &str| query.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let role = text("role");
    let Ok(nameplate) = text("nameplate").parse::<u16>() else {
        return (axum::http::StatusCode::BAD_REQUEST, "nameplate").into_response();
    };
    let id = text("id");
    ws.max_message_size(MAX_FRAME + 64).on_upgrade(move |socket| async move {
        match role.as_str() {
            "host" => relay_host(socket, nameplate, who.uid).await,
            "member" => relay_member(socket, nameplate).await,
            "accept" => relay_accept(socket, nameplate, &id, &who.uid),
            _ => {}
        }
    })
}

async fn relay_host(socket: ServerSocket, nameplate: u16, uid: String) {
    use axum::extract::ws::Message;
    let hub = relay_hub();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let epoch = hub.epoch.fetch_add(1, Ordering::Relaxed);
    let (mut sink, mut source) = socket.split();
    let taken = {
        let mut hosts = hub.hosts.lock().unwrap_or_else(|e| e.into_inner());
        match hosts.get(&nameplate) {
            Some((owner, _, control)) if owner != &uid && !control.is_closed() => true,
            _ => {
                hosts.insert(nameplate, (uid, epoch, tx));
                false
            }
        }
    };
    if taken {
        let _ = sink.send(Message::Text(json!({"t": "taken"}).to_string())).await;
        let _ = sink.close().await;
        return;
    }
    let _ = sink.send(Message::Text(json!({"t": "registered", "nameplate": nameplate}).to_string())).await;
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(text) => if sink.send(Message::Text(text)).await.is_err() { break },
                None => break,
            },
            incoming = source.next() => match incoming {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                _ => {}
            },
        }
    }
    let mut hosts = hub.hosts.lock().unwrap_or_else(|e| e.into_inner());
    if hosts.get(&nameplate).is_some_and(|(_, e, _)| *e == epoch) {
        hosts.remove(&nameplate);
    }
}

async fn relay_member(socket: ServerSocket, nameplate: u16) {
    use axum::extract::ws::Message;
    let hub = relay_hub();
    let control = hub.hosts.lock().ok().and_then(|hosts| hosts.get(&nameplate).map(|(_, _, tx)| tx.clone()));
    let Some(control) = control else {
        let mut socket = socket;
        let _ = socket.send(Message::Text(json!({"t": "no_room"}).to_string())).await;
        let _ = socket.close().await;
        return;
    };
    let id = hex(&random(8));
    let (tx, rx) = tokio::sync::oneshot::channel();
    if let Ok(mut waiting) = hub.waiting.lock() {
        waiting.insert(id.clone(), (nameplate, tx));
    }
    let _ = control.send(json!({"t": "incoming", "id": id}).to_string());
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, rx).await {
        Ok(Ok(host)) => join_sockets(socket, host).await,
        _ => {
            if let Ok(mut waiting) = hub.waiting.lock() {
                waiting.remove(&id);
            }
        }
    }
}

fn relay_accept(socket: ServerSocket, nameplate: u16, id: &str, uid: &str) {
    let hub = relay_hub();
    let owns = hub.hosts.lock().ok().is_some_and(|hosts| hosts.get(&nameplate).is_some_and(|(owner, _, _)| owner == uid));
    if !owns {
        return;
    }
    let waiting = hub.waiting.lock().ok().and_then(|mut w| w.remove(id));
    if let Some((for_room, tx)) = waiting {
        if for_room == nameplate {
            let _ = tx.send(socket);
        }
    }
}

/// Pass every frame between a member's socket and its host's until either
/// closes. Binary frames only: the room's sealed bytes.
async fn join_sockets(member: ServerSocket, host: ServerSocket) {
    use axum::extract::ws::Message;
    let (mut member_tx, mut member_rx) = member.split();
    let (mut host_tx, mut host_rx) = host.split();
    let up = async {
        while let Some(Ok(msg)) = member_rx.next().await {
            match msg {
                Message::Binary(b) => if host_tx.send(Message::Binary(b)).await.is_err() { break },
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = host_tx.close().await;
    };
    let down = async {
        while let Some(Ok(msg)) = host_rx.next().await {
            match msg {
                Message::Binary(b) => if member_tx.send(Message::Binary(b)).await.is_err() { break },
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = member_tx.close().await;
    };
    tokio::join!(up, down);
}

/// A WebSocket to Cork's relay, over Cork's post-quantum TLS.
async fn relay_connect(relay: &RelayCreds, query: &str) -> Result<RelaySocket, String> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let base = relay.server.trim_end_matches('/');
    let url = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}/room/v1/relay?{query}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}/room/v1/relay?{query}")
    } else {
        return Err(format!("not a server address: {base}"));
    };
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    let bearer = format!("Bearer {}", relay.token).parse().map_err(|_| "a credential that is not a header".to_string())?;
    request.headers_mut().insert("authorization", bearer);
    let connector = tokio_tungstenite::Connector::Rustls(cork_protocol::tls::client_config());
    let (socket, _) = tokio::time::timeout(HANDSHAKE_TIMEOUT, tokio_tungstenite::connect_async_tls_with_config(request, None, true, Some(connector)))
        .await
        .map_err(|_| "Cork's relay did not answer".to_string())?
        .map_err(|e| format!("Cork's relay: {e}"))?;
    Ok(socket)
}

/// A relay socket as a byte stream, so the handshakes and the pipe run over
/// it as over TCP.
fn bridge(socket: RelaySocket) -> tokio::io::DuplexStream {
    use tokio_tungstenite::tungstenite::Message;
    let (mine, theirs) = tokio::io::duplex(1 << 16);
    let (mut sink, mut source) = socket.split();
    let (mut r, mut w) = tokio::io::split(theirs);
    tokio::spawn(async move {
        let mut buf = vec![0u8; CHUNK + 64];
        loop {
            match r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sink.send(Message::Binary(buf[..n].to_vec())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    });
    tokio::spawn(async move {
        while let Some(Ok(msg)) = source.next().await {
            match msg {
                Message::Binary(b) => {
                    if w.write_all(&b).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = w.shutdown().await;
    });
    mine
}

/// Hold room `nameplate` on the relay: the control socket, once the server
/// said it is this account's.
pub async fn relay_register(relay: &RelayCreds, nameplate: u16) -> Result<RelaySocket, String> {
    use tokio_tungstenite::tungstenite::Message;
    let mut socket = relay_connect(relay, &format!("role=host&nameplate={nameplate}")).await?;
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, socket.next()).await {
        Ok(Some(Ok(Message::Text(t)))) if t.contains("\"registered\"") => Ok(socket),
        Ok(Some(Ok(Message::Text(t)))) if t.contains("\"taken\"") => Err("taken".to_string()),
        _ => Err("Cork's relay did not take the room".to_string()),
    }
}

/// The host's side of the relay: each member announced on the control
/// socket gets a data socket of its own, served like a LAN connection. A
/// dropped control socket is registered again while the room is open.
async fn relay_serve(mut socket: RelaySocket, relay: RelayCreds, room: Arc<Hosting>, server: SocketAddr) {
    use tokio_tungstenite::tungstenite::Message;
    while room.is_open() {
        match tokio::time::timeout(Duration::from_secs(1), socket.next()).await {
            Err(_) => continue,
            Ok(Some(Ok(Message::Text(text)))) => {
                let said: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if said.get("t").and_then(Value::as_str) != Some("incoming") {
                    continue;
                }
                let id = said.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let (relay, room) = (relay.clone(), Arc::clone(&room));
                tokio::spawn(async move {
                    if let Ok(data) = relay_connect(&relay, &format!("role=accept&nameplate={}&id={id}", room.nameplate)).await {
                        serve_connection(bridge(data), room, server).await;
                    }
                });
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_)) | None) => {
                room.relayed.store(0, Ordering::Relaxed);
                loop {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if !room.is_open() {
                        return;
                    }
                    match relay_register(&relay, room.nameplate).await {
                        Ok(again) => {
                            socket = again;
                            room.relayed.store(1, Ordering::Relaxed);
                            break;
                        }
                        // another account took the number while this one was away
                        Err(why) if why == "taken" => return,
                        Err(_) => continue,
                    }
                }
            }
        }
    }
    let _ = socket.close(None).await;
}

// ------------------------------------------------------------------ joining

/// How a member reaches its room: straight over the LAN, through Cork's
/// relay, or the LAN when the host answers there and the relay otherwise.
pub const VIAS: [&str; 3] = ["auto", "lan", "relay"];

/// A member's record of its room, kept beside the local server's data
/// (0600): how to reach the host and prove it belongs.
#[derive(Clone, Debug)]
pub struct Membership {
    pub nameplate: u16,
    /// the host's LAN address, when it was found there (0.0.0.0:0 if never)
    pub host: SocketAddr,
    pub member: String,
    pub secret: Vec<u8>,
    pub token: String,
    pub room: String,
    pub host_name: String,
    pub via: String,
    pub relay: Option<RelayCreds>,
}

impl Membership {
    pub fn to_json(&self) -> Value {
        json!({
            "nameplate": self.nameplate, "host": self.host.to_string(), "member": self.member,
            "secret": b64(&self.secret), "token": self.token, "room": self.room, "host_name": self.host_name,
            "via": self.via, "relay": self.relay.as_ref().map(RelayCreds::to_json),
        })
    }
    pub fn from_json(v: &Value) -> Option<Membership> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let m = Membership {
            nameplate: v.get("nameplate").and_then(Value::as_u64)? as u16,
            host: text("host").parse().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0))),
            member: text("member"),
            secret: B64.decode(text("secret")).ok()?,
            token: text("token"),
            room: text("room"),
            host_name: text("host_name"),
            via: Some(text("via")).filter(|v| VIAS.contains(&v.as_str())).unwrap_or_else(|| "auto".to_string()),
            relay: v.get("relay").and_then(RelayCreds::from_json),
        };
        (!m.member.is_empty() && m.secret.len() == 32).then_some(m)
    }
    fn knows_lan(&self) -> bool {
        self.host.port() != 0
    }
}

pub fn membership_path(dir: &std::path::Path) -> PathBuf {
    dir.join(MEMBERSHIP)
}

type Io = Box<dyn IoStream>;
pub trait IoStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> IoStream for T {}

const LOOPBACK_DISCOVERY: [SocketAddr; 1] = [SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), DISCOVERY_PORT)];

/// A connection to the room's host over the LAN: its last address, else
/// found again by its number. Quick to give up, so `auto` can turn to the relay.
async fn lan_stream(m: &Membership, wait: Duration) -> Option<(TcpStream, SocketAddr)> {
    if m.knows_lan() {
        if let Ok(Ok(stream)) = tokio::time::timeout(wait, TcpStream::connect(m.host)).await {
            return Some((stream, m.host));
        }
    }
    let (addr, _) = discover(m.nameplate, wait, &LOOPBACK_DISCOVERY).await?;
    let stream = tokio::time::timeout(wait, TcpStream::connect(addr)).await.ok()?.ok()?;
    Some((stream, addr))
}

/// One raw connection to the host, the way `m.via` says; the address it was
/// found at on the LAN, when that is how.
async fn open_to_host(m: &Membership) -> Result<(Io, Option<SocketAddr>), String> {
    if m.via != "relay" {
        let wait = if m.via == "lan" { Duration::from_secs(3) } else { Duration::from_millis(1500) };
        if let Some((stream, addr)) = lan_stream(m, wait).await {
            let _ = stream.set_nodelay(true);
            return Ok((Box::new(stream), Some(addr)));
        }
        if m.via == "lan" {
            return Err(format!("room {} did not answer on this network", m.nameplate));
        }
    }
    let Some(relay) = &m.relay else {
        return Err(format!("room {} did not answer on this network, and this machine has no Cork sign-in for the relay (cork login)", m.nameplate));
    };
    let socket = relay_connect(relay, &format!("role=member&nameplate={}", m.nameplate)).await?;
    Ok((Box::new(bridge(socket)), None))
}

/// Join the room `code` names, over the LAN (found by its number, or at
/// `host`) or through Cork's relay, as `via` says; run the join handshake,
/// and keep what it gives.
pub async fn join(code: &Code, host: Option<SocketAddr>, hello: &Value, via: &str, relay: Option<RelayCreds>) -> Result<Membership, String> {
    let via = if VIAS.contains(&via) { via } else { "auto" };
    let mut probe = Membership {
        nameplate: code.nameplate,
        host: host.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0))),
        member: String::new(),
        secret: Vec::new(),
        token: String::new(),
        room: String::new(),
        host_name: String::new(),
        via: if host.is_some() && via == "auto" { "lan".to_string() } else { via.to_string() },
        relay,
    };
    let (mut io, found) = open_to_host(&probe).await.map_err(|why| {
        if probe.via == "lan" && host.is_none() {
            format!("{why} (is the host on the same Wi-Fi? `--host <its address>` skips the search; `--via relay` goes through Cork)")
        } else {
            why
        }
    })?;
    let admission = join_handshake(&mut io, code, hello).await.map_err(|why| {
        if found.is_none() && (why.contains("went quiet") || why.contains("early eof")) {
            format!("no room {} is open on Cork's relay", code.nameplate)
        } else {
            why
        }
    })?;
    if let Some(addr) = found {
        probe.host = addr;
    }
    probe.via = via.to_string();
    Ok(Membership {
        member: admission.member,
        secret: admission.member_secret,
        token: admission.token,
        room: admission.room,
        host_name: admission.host_name,
        ..probe
    })
}

/// A member's loopback port into the room: each connection to it is one
/// sealed stream to the host, over the LAN or the relay as the membership
/// says at that moment. Runs until `open` drops to 0.
pub async fn tunnel(membership: Arc<Mutex<Membership>>, open: Arc<AtomicU32>) -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        while open.load(Ordering::Relaxed) == 1 {
            let Ok(Ok((plain, _))) = tokio::time::timeout(Duration::from_secs(1), listener.accept()).await else { continue };
            let _ = plain.set_nodelay(true);
            let Ok(m) = membership.lock().map(|m| m.clone()) else { continue };
            let shared = Arc::clone(&membership);
            tokio::spawn(async move {
                let (mut host, found) = match open_to_host(&m).await {
                    Ok(opened) => opened,
                    Err(why) => {
                        tracing::info!("room: {why}");
                        return;
                    }
                };
                // the host moved (a new address from the router): remember where
                if let (Some(addr), Ok(mut kept)) = (found, shared.lock()) {
                    kept.host = addr;
                }
                match stream_handshake(&mut host, &m.member, &m.secret).await {
                    Ok(sealed) => pipe(plain, host, sealed).await,
                    Err(why) => tracing::info!("room: the host refused a stream: {why}"),
                }
            });
        }
    });
    Ok((port, handle))
}

// ------------------------------------------------- the local server's rooms
//
// What `cork room ...` asks this machine's local server to do (main.rs's
// /local/room/* routes, for the machine's own token only). The room file,
// `room.json` beside the server's data, is how the hooks learn where to
// report: `{"role": "host"}` (this server is the room), or a member's
// record with the loopback `port` of its tunnel and its `token`.

use crate::store::Store;

const MEMBER_BUCKET: &str = "room_member";
/// A room member's uid on the host: `room-` and a hash of their email.
const MEMBER_UID_PREFIX: &str = "room-";

/// The email a joiner with none (no account, no git email) is known by: its
/// machine's id, which its Cork keeps, so a rejoin is the same member with
/// the same channels; a joiner too old to send one gets this join's alone.
fn stand_in_email(machine_id: &str, member: &str) -> String {
    let id: String = machine_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect::<String>().to_lowercase();
    if id.is_empty() { format!("{member}@room") } else { format!("{id}@machine.room") }
}

/// Whether `uid` is a room member's (on the host's local server): a person
/// of their own there, named by their email, not one of the host's agents.
pub fn is_member_uid(uid: &str) -> bool {
    uid.starts_with(MEMBER_UID_PREFIX)
}
const HOSTING_BUCKET: &str = "room";
/// How long a member's token for the host's server lasts.
const MEMBER_TOKEN_S: f64 = 30.0 * 86_400.0;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A host's members, in its local server's store: who they are, their
/// secret, and (minted on admission) their token as a member of the
/// machine's workspace.
struct StoreKeys {
    store: Arc<Store>,
    workspace: String,
    host_label: String,
}

impl RoomStore for StoreKeys {
    fn secret(&self, member: &str) -> Option<Vec<u8>> {
        let record = self.store.kv_get(MEMBER_BUCKET, member)?;
        B64.decode(record.get("secret")?.as_str()?).ok()
    }

    fn admit(&self, hello: &Value, secret: &[u8], room: &str) -> Value {
        let text = |k: &str| hello.get(k).and_then(Value::as_str).unwrap_or("").trim().chars().take(120).collect::<String>();
        let member = hex(&random(6));
        let email = match text("email").to_lowercase() {
            e if e.contains('@') => e,
            _ => stand_in_email(&text("machine_id"), &member),
        };
        let uid = format!("{MEMBER_UID_PREFIX}{}", hex(&Sha256::digest(email.as_bytes())[..6]));
        let name = match text("name") {
            n if !n.is_empty() => n,
            _ => email.split('@').next().unwrap_or("member").to_string(),
        };
        let now = crate::store::now();
        let principal = crate::workspaces::Principal { uid: uid.clone(), email: email.clone(), name: name.clone() };
        crate::workspaces::add_member(&self.store, &self.workspace, &principal, "member", crate::local::LOCAL_UID, now);
        // a handle, so `@ana` in the host's channels reaches them (kept on rejoin)
        crate::local::claim_username(&self.store, &uid, &email, &name);
        let token = hex(&random(32));
        let _ = self.store.kv_put(
            crate::auth::TOKEN_BUCKET,
            &crate::auth::token_key(&token),
            &json!({
                "kind": "access", "uid": uid, "email": email, "name": name,
                "workspace": self.workspace, "workspaces": [self.workspace], "client_id": "cork-room",
                "created": now, "expires": now + MEMBER_TOKEN_S,
            }),
            now,
        );
        let _ = self.store.kv_put(
            MEMBER_BUCKET,
            &member,
            &json!({"uid": uid, "email": email, "name": name, "secret": b64(secret), "joined": now, "machine": text("machine")}),
            now,
        );
        json!({"member": member, "token": token, "room": room, "host": self.host_label})
    }
}

struct Joined {
    membership: Arc<Mutex<Membership>>,
    open: Arc<AtomicU32>,
    port: u16,
}

#[derive(Default)]
struct Rooms {
    hosting: Mutex<Option<Arc<Hosting>>>,
    member: Mutex<Option<Joined>>,
}

fn rooms() -> &'static Rooms {
    static ROOMS: std::sync::OnceLock<Rooms> = std::sync::OnceLock::new();
    ROOMS.get_or_init(Rooms::default)
}

fn room_file() -> PathBuf {
    membership_path(&crate::local::dir())
}

fn write_room_file(value: &Value) {
    let path = room_file();
    let _ = std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(value).unwrap_or_default()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn read_room_file() -> Value {
    std::fs::read_to_string(room_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

/// The machine's workspace and the name its person goes by, from local.json.
fn local_identity() -> (String, String) {
    let meta: Value = std::fs::read_to_string(crate::local::dir().join("local.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let text = |k: &str| meta.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    (text("workspace"), text("email"))
}

/// This machine's address on its network, as others on it reach it: the
/// interface a route out would use (no packet is sent).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.168.1.1:9").ok()?;
    socket.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

fn server_addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

fn hosting_json(h: &Hosting) -> Value {
    let (failures, open_to_joins) = h.joins();
    let reach = lan_ip().map(|ip| format!("{ip}:{}", h.port)).unwrap_or_default();
    json!({
        "room": h.name, "nameplate": h.nameplate, "port": h.port, "address": reach,
        "code": h.code().map(|c| c.to_string()), "open_to_joins": open_to_joins, "failed_joins": failures,
        "relay": h.relayed.load(Ordering::Relaxed) == 1,
    })
}

/// Open a room on this machine (or say the one already open). With `relay`
/// (this machine's Cork sign-in) it is held on Cork's relay too, for
/// members away from this network.
pub async fn open(store: Arc<Store>, name: &str, server_port: u16, relay: Option<RelayCreds>) -> Value {
    if let Some(h) = rooms().hosting.lock().ok().and_then(|h| h.clone()).filter(|h| h.is_open()) {
        let mut answer = hosting_json(&h);
        answer["ok"] = json!(true);
        answer["already"] = json!(true);
        return answer;
    }
    let code = Code::fresh();
    open_with(store, code, name, server_port, relay, true).await
}

/// Open the room under `code`. On the relay, a number another account
/// holds is traded for a fresh code when `may_renumber` (a new room), and
/// kept off the relay otherwise (a room reopened under the code people have).
async fn open_with(store: Arc<Store>, mut code: Code, name: &str, server_port: u16, relay: Option<RelayCreds>, may_renumber: bool) -> Value {
    let (workspace, email) = local_identity();
    if workspace.is_empty() {
        return json!({"ok": false, "error": "this machine's local server has no workspace yet; start an agent session once, then try again"});
    }
    let name = if name.trim().is_empty() { "room".to_string() } else { name.trim().chars().take(60).collect() };
    let keys = StoreKeys { store: Arc::clone(&store), workspace, host_label: if email.is_empty() { "the host".into() } else { email } };
    let mut relay_note = Value::Null;
    let mut held = None;
    if let Some(creds) = relay.clone() {
        for _ in 0..5 {
            match relay_register(&creds, code.nameplate).await {
                Ok(socket) => {
                    held = Some((creds.clone(), socket));
                    break;
                }
                Err(why) if why == "taken" && may_renumber => code = Code { nameplate: Code::fresh().nameplate, ..code },
                Err(why) => {
                    relay_note = json!(why);
                    break;
                }
            }
        }
    }
    match host(code.clone(), name.clone(), server_addr(server_port), Box::new(keys), held).await {
        Ok(h) => {
            let _ = store.kv_put(
                HOSTING_BUCKET, "hosting",
                &json!({"nameplate": code.nameplate, "words": code.words, "name": name, "relay": relay.as_ref().map(RelayCreds::to_json)}),
                crate::store::now(),
            );
            write_room_file(&json!({"role": "host", "room": name, "nameplate": code.nameplate}));
            let mut answer = hosting_json(&h);
            if let Ok(mut slot) = rooms().hosting.lock() {
                *slot = Some(h);
            }
            answer["ok"] = json!(true);
            answer["relay_error"] = relay_note;
            answer
        }
        Err(e) => json!({"ok": false, "error": format!("could not open a room: {e}")}),
    }
}

/// A new code for the open room: joins work again after the old one was
/// refused (too many wrong tries), and the old one stops working.
pub fn new_code(store: &Store) -> Value {
    let Some(h) = rooms().hosting.lock().ok().and_then(|h| h.clone()).filter(|h| h.is_open()) else {
        return json!({"ok": false, "error": "no room is open on this machine"});
    };
    let code = Code { nameplate: h.nameplate, words: Code::fresh().words };
    if let Ok(mut slot) = h.code.lock() {
        *slot = Some(code.clone());
    }
    h.failures.store(0, Ordering::Relaxed);
    let mut saved = store.kv_get(HOSTING_BUCKET, "hosting").unwrap_or_else(|| json!({}));
    saved["nameplate"] = json!(code.nameplate);
    saved["words"] = json!(code.words);
    saved["name"] = json!(h.name);
    let _ = store.kv_put(HOSTING_BUCKET, "hosting", &saved, crate::store::now());
    let mut answer = hosting_json(&h);
    answer["ok"] = json!(true);
    answer
}

/// Close the room this machine hosts: no member reaches it after.
pub fn close(store: &Store) -> Value {
    let Some(h) = rooms().hosting.lock().ok().and_then(|mut h| h.take()) else {
        return json!({"ok": false, "error": "no room is open on this machine"});
    };
    h.close();
    let _ = store.kv_delete(HOSTING_BUCKET, "hosting");
    if read_room_file().get("role").and_then(Value::as_str) == Some("host") {
        let _ = std::fs::remove_file(room_file());
    }
    json!({"ok": true, "room": h.name})
}

/// Join a room from this machine and start its tunnel.
pub async fn enter(code: &str, host_addr: &str, hello: &Value, via: &str, relay: Option<RelayCreds>) -> Value {
    let Some(code) = Code::parse(code) else {
        return json!({"ok": false, "error": "that is not a room code: a number and three words, like 42-violet-anchor-river"});
    };
    let host_addr = if host_addr.trim().is_empty() {
        None
    } else {
        let given = host_addr.trim();
        match given.parse::<SocketAddr>().or_else(|_| given.parse::<std::net::IpAddr>().map(|ip| SocketAddr::new(ip, 0))) {
            Ok(addr) if addr.port() != 0 => Some(addr),
            _ => return json!({"ok": false, "error": "--host takes the address `cork room host` printed, like 192.168.1.20:52314"}),
        }
    };
    let membership = match join(&code, host_addr, hello, via, relay).await {
        Ok(m) => m,
        Err(why) => return json!({"ok": false, "error": why}),
    };
    start_tunnel(membership).await
}

async fn start_tunnel(membership: Membership) -> Value {
    leave_quietly();
    let shared = Arc::new(Mutex::new(membership.clone()));
    let open = Arc::new(AtomicU32::new(1));
    match tunnel(Arc::clone(&shared), Arc::clone(&open)).await {
        Ok((port, _)) => {
            let mut record = membership.to_json();
            record["role"] = json!("member");
            record["port"] = json!(port);
            write_room_file(&record);
            if let Ok(mut slot) = rooms().member.lock() {
                *slot = Some(Joined { membership: shared, open, port });
            }
            json!({"ok": true, "room": membership.room, "host": membership.host_name, "address": membership.host.to_string(), "port": port, "via": membership.via})
        }
        Err(e) => json!({"ok": false, "error": format!("could not open this machine's way into the room: {e}")}),
    }
}

fn leave_quietly() -> Option<String> {
    let joined = rooms().member.lock().ok().and_then(|mut m| m.take())?;
    joined.open.store(0, Ordering::Relaxed);
    let room = joined.membership.lock().map(|m| m.room.clone()).unwrap_or_default();
    Some(room)
}

/// Leave the room this machine is a member of.
pub fn leave() -> Value {
    let left = leave_quietly();
    let file = read_room_file();
    if file.get("role").and_then(Value::as_str) == Some("member") {
        let _ = std::fs::remove_file(room_file());
    }
    match left.or_else(|| file.get("room").and_then(Value::as_str).map(str::to_string)) {
        Some(room) => json!({"ok": true, "room": room}),
        None => json!({"ok": false, "error": "this machine is not in a room"}),
    }
}

/// Where this machine stands: the room it hosts, the room it is in.
pub fn status(store: &Store) -> Value {
    let hosting = rooms().hosting.lock().ok().and_then(|h| h.clone()).filter(|h| h.is_open()).map(|h| {
        let mut v = hosting_json(&h);
        v["members"] = json!(store.kv_list(MEMBER_BUCKET, "").len());
        v
    });
    let member = rooms().member.lock().ok().and_then(|m| {
        m.as_ref().and_then(|j| {
            let m = j.membership.lock().ok()?;
            Some(json!({"room": m.room, "host": m.host_name, "address": m.host.to_string(), "port": j.port, "via": m.via, "relay": m.relay.is_some()}))
        })
    });
    json!({"ok": true, "hosting": hosting, "member": member})
}

/// How this member reaches its room from now on: `auto`, `lan` or `relay`.
/// `relay` refreshes the sign-in it uses, when one is given.
pub fn set_via(via: &str, relay: Option<RelayCreds>) -> Value {
    if !VIAS.contains(&via) {
        return json!({"ok": false, "error": "auto, lan or relay"});
    }
    let Some(joined) = rooms().member.lock().ok().and_then(|m| m.as_ref().map(|j| (Arc::clone(&j.membership), j.port))) else {
        return json!({"ok": false, "error": "this machine is not a member of a room"});
    };
    let (shared, port) = joined;
    let Ok(mut m) = shared.lock() else { return json!({"ok": false, "error": "busy"}) };
    if via == "relay" && m.relay.is_none() && relay.is_none() {
        return json!({"ok": false, "error": "the relay needs this machine signed in to Cork (cork login)"});
    }
    m.via = via.to_string();
    if relay.is_some() {
        m.relay = relay;
    }
    let mut record = m.to_json();
    record["role"] = json!("member");
    record["port"] = json!(port);
    write_room_file(&record);
    json!({"ok": true, "room": m.room, "via": m.via})
}

/// At the local server's start: reopen the room it hosted, and a member's
/// tunnel, as they were.
pub fn resume(store: Arc<Store>, server_port: u16) {
    tokio::spawn(async move {
        if let Some(saved) = store.kv_get(HOSTING_BUCKET, "hosting") {
            let nameplate = saved.get("nameplate").and_then(Value::as_u64).unwrap_or(0) as u16;
            let words = saved.get("words").and_then(Value::as_str).unwrap_or("").to_string();
            let name = saved.get("name").and_then(Value::as_str).unwrap_or("room").to_string();
            let relay = saved.get("relay").and_then(RelayCreds::from_json);
            if let Some(code) = Code::parse(&format!("{nameplate}-{words}")) {
                let _ = open_with(Arc::clone(&store), code, &name, server_port, relay, false).await;
            }
        }
        let file = read_room_file();
        if file.get("role").and_then(Value::as_str) == Some("member") {
            if let Some(m) = Membership::from_json(&file) {
                let _ = start_tunnel(m).await;
            }
        }
    });
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_code_reads_back_and_rejects_what_is_not_one() {
        let code = Code::fresh();
        assert!((10..10_000).contains(&code.nameplate));
        assert_eq!(Code::parse(&code.to_string()), Some(code.clone()));
        assert_eq!(Code::parse(&code.to_string().to_uppercase().replace('-', " ")), Some(code), "any case, spaces for dashes");
        assert_eq!(Code::parse("42-violet-anchor"), None, "three words");
        assert_eq!(Code::parse("42-violet-anchor-notaword"), None);
        assert_eq!(Code::parse("violet-anchor-river"), None, "a number first");
        let distinct: std::collections::BTreeSet<&str> = WORDS.iter().copied().collect();
        assert_eq!(distinct.len(), 256, "every word once");
    }

    #[test]
    fn a_sealed_frame_opens_once_in_order_and_never_altered() {
        let key = [7u8; 32];
        let (mut a, mut b) = (Sealer::new(&key, 1), Sealer::new(&key, 1));
        let first = a.seal(b"GET /health").unwrap();
        let second = a.seal(b"more").unwrap();
        assert_ne!(&first[..11], b"GET /health", "sealed, not plain");
        assert_eq!(b.open(&first).unwrap(), b"GET /health");
        let mut tampered = second.clone();
        tampered[0] ^= 1;
        assert!(Sealer::new(&key, 1).open(&tampered).is_err());
        assert!(b.open(&first).is_err(), "a replay fails: the counter moved on");
        // the other direction's key never opens this one's frames
        assert!(Sealer::new(&key, 2).open(&a.seal(b"x").unwrap()).is_err());
    }

    /// A joiner with no email is named by its machine's id: joining again
    /// is the same member of the host's workspace, with its channels; two
    /// machines are two members; a joiner that sends no id is new each time.
    #[test]
    fn a_joiner_with_no_email_keeps_its_uid_across_joins() {
        let store = Arc::new(crate::store::Store::open(std::path::Path::new(":memory:")).unwrap());
        let host = crate::workspaces::Principal { uid: crate::local::LOCAL_UID.into(), email: String::new(), name: "you".into() };
        let workspace = crate::workspaces::create(&store, &host, "This machine", "custom", "").unwrap()["id"].as_str().unwrap().to_string();
        let keys = StoreKeys { store: Arc::clone(&store), workspace: workspace.clone(), host_label: "the host".into() };
        let uid_of = |admitted: &Value| {
            let member = admitted["member"].as_str().unwrap().to_string();
            store.kv_get(MEMBER_BUCKET, &member).unwrap()["uid"].as_str().unwrap().to_string()
        };
        let hello = json!({"email": "", "name": "Ana", "machine": "ana-laptop", "machine_id": "9F3A1C2B7D4E5F60"});
        let first = uid_of(&keys.admit(&hello, b"s1", "42"));
        let again = uid_of(&keys.admit(&hello, b"s2", "42"));
        assert_eq!(first, again, "a rejoin is the same member");
        let handle = |uid: &str| store.kv_get("profile", uid).unwrap()["username"].as_str().unwrap().to_string();
        assert_eq!(handle(&first), "ana", "named by the name they joined with, so @ana reaches them");
        assert!(is_member_uid(&first));
        assert!(crate::auth::member(&store, &workspace, &first).is_some(), "a member of the host's workspace");
        let other = uid_of(&keys.admit(&json!({"name": "Bo", "machine_id": "0000aaaa"}), b"s3", "42"));
        assert_ne!(other, first, "another machine, another member");
        let old = |n: &str| uid_of(&keys.admit(&json!({"name": n}), b"s4", "42"));
        assert_ne!(old("Cy"), old("Cy"), "a joiner that sends no id stays new each time, as before");
        let by_email = uid_of(&keys.admit(&json!({"email": "ana@x.dev", "machine_id": "9F3A1C2B7D4E5F60"}), b"s5", "42"));
        assert_ne!(by_email, first, "an email, when there is one, names the member");
        assert_eq!(stand_in_email("../../etc", "ab"), "etc@machine.room");
    }

    /// A host's keys in memory, with a member table.
    struct Memory {
        code: Mutex<Option<Code>>,
        failures: AtomicU32,
        members: Mutex<HashMap<String, Vec<u8>>>,
    }

    impl HostKeys for Memory {
        fn code(&self) -> Option<Code> {
            self.code.lock().unwrap().clone()
        }
        fn member_secret(&self, member: &str) -> Option<Vec<u8>> {
            self.members.lock().unwrap().get(member).cloned()
        }
        fn failed_join(&self) -> bool {
            self.failures.fetch_add(1, Ordering::Relaxed) + 1 >= JOIN_TRIES
        }
        fn admit(&self, hello: &Value, secret: &[u8]) -> Value {
            let member = format!("m-{}", hello["email"].as_str().unwrap_or("?"));
            self.members.lock().unwrap().insert(member.clone(), secret.to_vec());
            json!({"member": member, "token": "tok", "room": "office", "host": "kevin"})
        }
    }

    fn memory(code: &Code) -> Arc<Memory> {
        Arc::new(Memory { code: Mutex::new(Some(code.clone())), failures: AtomicU32::new(0), members: Mutex::new(HashMap::new()) })
    }

    #[tokio::test]
    async fn the_right_code_joins_and_the_member_then_streams_on_its_own_secret() {
        let code = Code::fresh();
        let keys = memory(&code);
        let (mut member_io, mut host_io) = tokio::io::duplex(1 << 16);
        let host_keys = Arc::clone(&keys);
        let host = tokio::spawn(async move { accept(&mut host_io, host_keys.as_ref()).await.map(|a| matches!(a, Accepted::Joined(_))) });
        let admission = join_handshake(&mut member_io, &code, &json!({"email": "joe@x.co"})).await.unwrap();
        assert_eq!(host.await.unwrap(), Ok(true));
        assert_eq!((admission.member.as_str(), admission.token.as_str(), admission.room.as_str()), ("m-joe@x.co", "tok", "office"));
        assert_eq!(keys.member_secret("m-joe@x.co").unwrap(), admission.member_secret, "both sides derived the same secret");

        // a later stream: proved by the secret, its own keys, traffic both ways
        let (mut member_io, mut host_io) = tokio::io::duplex(1 << 16);
        let host_keys = Arc::clone(&keys);
        let host = tokio::spawn(async move {
            match accept(&mut host_io, host_keys.as_ref()).await.unwrap() {
                Accepted::Stream { member, mut sealed } => {
                    let frame = read_frame(&mut host_io).await.unwrap();
                    let got = sealed.recv.open(&frame).unwrap();
                    write_frame(&mut host_io, &sealed.send.seal(b"pong").unwrap()).await.unwrap();
                    (member, got)
                }
                Accepted::Joined(_) => panic!("a stream, not a join"),
            }
        });
        let mut sealed = stream_handshake(&mut member_io, &admission.member, &admission.member_secret).await.unwrap();
        write_frame(&mut member_io, &sealed.send.seal(b"ping").unwrap()).await.unwrap();
        let pong = sealed.recv.open(&read_frame(&mut member_io).await.unwrap()).unwrap();
        let (member, got) = host.await.unwrap();
        assert_eq!((member.as_str(), got.as_slice(), pong.as_slice()), ("m-joe@x.co", &b"ping"[..], &b"pong"[..]));
    }

    #[tokio::test]
    async fn a_wrong_code_learns_nothing_and_burns_a_try_and_enough_tries_close_the_code() {
        let code = Code::fresh();
        let keys = memory(&code);
        let wrong = Code { nameplate: code.nameplate, words: if code.words == "acid-acid-acid" { "acorn-acorn-acorn".into() } else { "acid-acid-acid".into() } };
        for attempt in 1..=JOIN_TRIES {
            let (mut member_io, mut host_io) = tokio::io::duplex(1 << 16);
            let host_keys = Arc::clone(&keys);
            let host = tokio::spawn(async move { accept(&mut host_io, host_keys.as_ref()).await.is_ok() });
            let tried = join_handshake(&mut member_io, &wrong, &json!({"email": "eve@x.co"})).await;
            assert!(tried.unwrap_err().starts_with("wrong code"), "attempt {attempt}");
            drop(member_io);
            assert!(!host.await.unwrap(), "the host admits no one");
        }
        assert_eq!(keys.failures.load(Ordering::Relaxed), JOIN_TRIES);
        assert!(keys.members.lock().unwrap().is_empty());
        // a stream from a member the host never admitted is refused outright
        let (mut member_io, mut host_io) = tokio::io::duplex(1 << 16);
        let host_keys = Arc::clone(&keys);
        let host = tokio::spawn(async move { accept(&mut host_io, host_keys.as_ref()).await.is_ok() });
        let refused = stream_handshake(&mut member_io, "m-eve@x.co", &[0u8; 32]).await;
        assert!(refused.err().is_some_and(|why| why.contains("join it again")));
        assert!(!host.await.unwrap());
    }

    /// The whole path on this machine's loopback: a host in front of a tiny
    /// HTTP server, a member found by discovery, its tunnel, and a request
    /// through it answered.
    #[tokio::test]
    async fn a_request_through_a_members_tunnel_reaches_the_hosts_server() {
        std::env::set_var("CORK_ROOM_BIND", "127.0.0.1");
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = server.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let asked = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                    let body = format!("{{\"asked\":\"{asked}\"}}");
                    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });

        struct Store(Mutex<HashMap<String, Vec<u8>>>);
        impl RoomStore for Store {
            fn secret(&self, member: &str) -> Option<Vec<u8>> {
                self.0.lock().unwrap().get(member).cloned()
            }
            fn admit(&self, hello: &Value, secret: &[u8], room: &str) -> Value {
                let member = format!("m-{}", hello["email"].as_str().unwrap_or("?"));
                self.0.lock().unwrap().insert(member.clone(), secret.to_vec());
                json!({"member": member, "token": "t", "room": room, "host": "host"})
            }
        }
        let code = Code::fresh();
        let hosting = host(code.clone(), "office".into(), server_addr, Box::new(Store(Mutex::new(HashMap::new()))), None).await.unwrap();
        // found by its number when the responder could bind; by address when
        // another test or room on this machine holds the discovery port
        let found = discover(code.nameplate, Duration::from_secs(2), &[SocketAddr::from(([127, 0, 0, 1], DISCOVERY_PORT))]).await;
        let host_addr = match found {
            Some((addr, name)) => {
                assert_eq!((addr.port(), name.as_str()), (hosting.port, "office"));
                addr
            }
            None => SocketAddr::from(([127, 0, 0, 1], hosting.port)),
        };
        let membership = join(&code, Some(host_addr), &json!({"email": "joe@x.co"}), "auto", None).await.unwrap();
        assert_eq!(membership.room, "office");
        let open = Arc::new(AtomicU32::new(1));
        let (port, _) = tunnel(Arc::new(Mutex::new(membership)), Arc::clone(&open)).await.unwrap();
        let mut through = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        through.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        let mut answer = String::new();
        through.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK") && answer.contains("\"asked\":\"GET /health HTTP/1.1\""), "{answer}");
        open.store(0, Ordering::Relaxed);
        hosting.close();
    }
}
