//! Epic games over the local network, the way Steam does it for its own (user, 2026-12-09:
//! "local game transfer for egs, like steam … also allow managing the downloads of the other device
//! in the downloads tab, and also allow installing remotely like a steam native game"; "this has to
//! also work with updates"; "behave exactly the same like steam's").
//!
//! - **Local network game transfer.** Before legendary downloads an install or an update, epicd asks
//!   the weener PCs on the local network for the build's files. Every file a PC has with the exact
//!   hash of the new build is copied from it, checked against Epic's own hash on arrival, and written
//!   to legendary's resume file (`<account>\tmp\<AppName>.resume`, `sha1:filename`), so legendary
//!   skips it and downloads only the rest. Steam's Downloads shows it Steam's way: "Transferring game
//!   files on local network from device: <PC>" with Stop Transfer here, "Hosting Network Transfer"
//!   on the PC that sends.
//! - **Steam's own setting decides** (Settings → Downloads, `download_peer_content`): 0 = no local
//!   transfers at all; otherwise this PC copies from others, and sends to: 1 only me (the user's own
//!   PCs), 2 Steam Friends, 3 anyone.
//! - **Who is "me".** Each weener PC has its own key (`data\lan-identity.json`, ed25519). The UI keeps
//!   the public keys of the user's PCs in Steam's own synced cloud storage (the place Steam syncs
//!   collections through), so only PCs signed in to the same Steam account know them. Connections
//!   are signed with those keys and encrypted (X25519 + ChaCha20-Poly1305). A friend is a PC whose
//!   weener reports a Steam account on your friends list; Steam can't vouch for that over the local
//!   network, so this only matters for "Steam Friends", and game files are all such a PC can get.
//! - **Remote downloads.** Only the user's own PCs can see this PC's downloads and Epic games and run
//!   Steam's actions on them (pause, resume, remove, install, uninstall): Steam's Downloads → Change
//!   Device and "Install on <device>".
//! - **Network.** One TCP and one UDP port (27046), opened by steam.exe and handed over by the loader
//!   so they fall under Steam's own firewall rule (loader/src/lan.rs): no Windows prompt.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde_json::{Value, json};
use sha1::Digest;

use crate::log;
use crate::state::State;

pub const PORT: u16 = 27046;
const MAGIC: &str = "weener-lan";
const PROTOCOL: u64 = 1;
const MAX_FRAME: usize = 4 << 20;
const CHUNK: usize = 1 << 20;
/// A PC not heard from for this long is gone.
const PEER_TIMEOUT: Duration = Duration::from_secs(20);
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

// Frame kinds inside the encrypted channel.
const K_JSON: u8 = 0;
const K_DATA: u8 = 1;
const K_END: u8 = 2;

#[derive(Default)]
struct Settings {
    /// Steam's download_peer_content.
    mode: u8,
    steam_id: String,
    friends: HashSet<String>,
    /// The user's own PCs: device id -> public key (from Steam's cloud storage, via the UI).
    trusted: HashMap<String, [u8; 32]>,
    known: bool,
}

#[derive(Clone)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub steam: String,
    pk: [u8; 32],
    addr: SocketAddr,
    seen: Instant,
    /// The PC's Epic games and downloads (the user's own PCs only).
    state: Value,
}

#[derive(Clone, PartialEq)]
enum Level {
    Me,
    Friend,
    Other,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    app_name: String,
    to: String,
    bytes: u64,
    bps: u64,
}

pub struct Lan {
    key: SigningKey,
    pub id: String,
    pub name: String,
    settings: Mutex<Settings>,
    peers: Mutex<HashMap<String, Peer>>,
    udp: UdpSocket,
    conns: Mutex<HashMap<String, Arc<Mutex<Channel>>>>,
    uploads: Mutex<HashMap<u64, Upload>>,
    /// Manifest file lists of installed games: (AppName, version) -> filename -> (sha1, size).
    lists: Mutex<HashMap<(String, String), Arc<HashMap<String, (String, u64)>>>>,
    /// Steam's "Stop Transfer" on the running download.
    stop_transfer: AtomicBool,
    serving: std::sync::atomic::AtomicUsize,
    /// The last settings from the UI, kept so a restarted epicd trusts the user's PCs at once
    /// (tester, 2026-12-09: after an epicd restart the UI had nothing new to send).
    settings_file: Option<PathBuf>,
}

static LAN: OnceLock<Arc<Lan>> = OnceLock::new();

pub fn get() -> Option<Arc<Lan>> {
    LAN.get().cloned()
}

/// Starts local-network play with the sockets the loader opened in steam.exe.
pub fn start(state: Arc<State>, tcp: usize, udp: usize) {
    #[cfg(windows)]
    let (listener, udp) = {
        use std::os::windows::io::FromRawSocket;
        unsafe { (TcpListener::from_raw_socket(tcp as u64), UdpSocket::from_raw_socket(udp as u64)) }
    };
    #[cfg(unix)]
    let (listener, udp) = {
        use std::os::fd::FromRawFd;
        unsafe { (TcpListener::from_raw_fd(tcp as i32), UdpSocket::from_raw_fd(udp as i32)) }
    };
    let _ = listener.set_nonblocking(false);
    let _ = udp.set_nonblocking(false);
    let _ = udp.set_broadcast(true);
    let key = identity(&state.data_dir);
    let pk = key.verifying_key().to_bytes();
    let lan = Arc::new(Lan {
        id: device_id(&pk),
        name: crate::sys::hostname(),
        key,
        settings: Mutex::new(Settings::default()),
        peers: Mutex::new(HashMap::new()),
        udp,
        conns: Mutex::new(HashMap::new()),
        uploads: Mutex::new(HashMap::new()),
        lists: Mutex::new(HashMap::new()),
        stop_transfer: AtomicBool::new(false),
        serving: std::sync::atomic::AtomicUsize::new(0),
        settings_file: Some(state.data_dir.join("lan-settings.json")),
    });
    if let Some(saved) = lan.settings_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        lan.apply_settings(&saved);
    }
    if LAN.set(lan.clone()).is_err() {
        return;
    }
    log(&format!("local network: ready on port {PORT} as {}", lan.name));
    {
        let (lan, state) = (lan.clone(), state.clone());
        std::thread::spawn(move || accept_loop(lan, state, listener));
    }
    {
        let lan = lan.clone();
        std::thread::spawn(move || udp_loop(lan));
    }
    {
        let lan = lan.clone();
        // Only while Steam's local network transfer setting is on: with it off, this PC doesn't tell
        // the network it is here (its name, Steam id and key; security review, 2026-12-09).
        std::thread::spawn(move || loop {
            if lan.mode() > 0 {
                lan.announce(None);
            }
            std::thread::sleep(Duration::from_secs(5));
        });
    }
    std::thread::spawn(move || poll_loop(lan, state));
}

/// This PC's key, made once.
fn identity(data: &Path) -> SigningKey {
    let file = data.join("lan-identity.json");
    if let Some(bytes) = crate::secret::read_string(&file).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["secret"].as_str().and_then(|s| B64.decode(s).ok())) {
        if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
            // Saved before encryption existed: saved again, encrypted.
            if !crate::secret::is_encrypted(&file) {
                let _ = crate::secret::write(&file, json!({ "secret": B64.encode(arr) }).to_string().as_bytes());
            }
            return SigningKey::from_bytes(&arr);
        }
    }
    let mut secret = [0u8; 32];
    let _ = getrandom::getrandom(&mut secret);
    let _ = crate::secret::write(&file, json!({ "secret": B64.encode(secret) }).to_string().as_bytes());
    SigningKey::from_bytes(&secret)
}

fn device_id(pk: &[u8; 32]) -> String {
    let h = sha2::Sha256::digest(pk);
    h[..12].iter().map(|b| format!("{b:02x}")).collect()
}

impl Lan {
    pub fn pk_b64(&self) -> String {
        B64.encode(self.key.verifying_key().to_bytes())
    }

    /// From the UI: Steam's setting, the Steam account and its friends, and the user's PCs.
    pub fn configure(&self, p: &Value) {
        self.apply_settings(p);
        if let Some(f) = &self.settings_file {
            let _ = std::fs::write(f, p.to_string());
        }
    }

    fn apply_settings(&self, p: &Value) {
        let mut s = self.settings.lock().unwrap();
        s.mode = p["mode"].as_u64().unwrap_or(0).min(3) as u8;
        s.steam_id = p["steamId"].as_str().unwrap_or("").to_string();
        s.friends = p["friends"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
        s.trusted = p["devices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                let pk = <[u8; 32]>::try_from(B64.decode(d["pk"].as_str()?).ok()?.as_slice()).ok()?;
                // A device id is its key's hash: an entry can't claim another PC's id.
                (device_id(&pk) == d["id"].as_str()?).then(|| (device_id(&pk), pk))
            })
            .collect();
        s.known = true;
    }

    fn mode(&self) -> u8 {
        self.settings.lock().unwrap().mode
    }

    fn level(&self, id: &str, pk: &[u8; 32], steam: &str) -> Level {
        let s = self.settings.lock().unwrap();
        if s.trusted.get(id) == Some(pk) {
            Level::Me
        } else if !steam.is_empty() && s.friends.contains(steam) {
            Level::Friend
        } else {
            Level::Other
        }
    }

    /// May this PC send game files to that one (Steam's "Allow transfers from this device to")?
    fn may_send_to(&self, level: &Level) -> bool {
        match self.mode() {
            1 => *level == Level::Me,
            2 => *level != Level::Other,
            3 => true,
            _ => false,
        }
    }

    fn hello_json(&self) -> Value {
        json!({ "w": MAGIC, "v": PROTOCOL, "id": self.id, "pk": self.pk_b64(), "steam": self.settings.lock().unwrap().steam_id, "name": self.name, "port": PORT })
    }

    /// Tells the local network this PC is here (broadcast on every network, or to one PC).
    fn announce(&self, to: Option<SocketAddr>) {
        let msg = self.hello_json().to_string();
        let targets: Vec<SocketAddr> = match to {
            Some(a) => vec![a],
            None => {
                let mut t: Vec<SocketAddr> = crate::sys::ipv4_broadcasts().into_iter().map(|b| SocketAddr::new(IpAddr::V4(b), PORT)).collect();
                t.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), PORT));
                t
            }
        };
        for t in targets {
            let _ = self.udp.send_to(msg.as_bytes(), t);
        }
    }

    /// The user's PCs and other weener PCs heard recently, for the UI.
    pub fn peers_json(&self) -> Value {
        let peers = self.peers.lock().unwrap();
        let list: Vec<Value> = peers
            .values()
            .filter(|p| p.seen.elapsed() < PEER_TIMEOUT)
            .map(|p| {
                let me = self.level(&p.id, &p.pk, &p.steam) == Level::Me;
                json!({ "id": p.id, "name": p.name, "me": me, "state": if me { p.state.clone() } else { Value::Null } })
            })
            .collect();
        json!({ "id": self.id, "pk": self.pk_b64(), "name": self.name, "peers": list })
    }

    pub fn stop_transfer(&self) {
        self.stop_transfer.store(true, Ordering::SeqCst);
    }

    /// A request to one PC over its (kept) connection; reconnects once.
    pub fn request(&self, peer_id: &str, method: &str, params: Value) -> Result<Value, String> {
        for attempt in 0..2 {
            let ch = match self.channel(peer_id, attempt > 0) {
                Ok(c) => c,
                Err(e) if attempt == 0 => {
                    log(&format!("local network: {e}; retrying"));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let mut ch = ch.lock().unwrap();
            let r = ch.send_json(&json!({ "m": method, "p": params })).and_then(|_| ch.recv_json());
            match r {
                Ok(v) => return if let Some(e) = v["e"].as_str() { Err(e.to_string()) } else { Ok(v["r"].clone()) },
                Err(e) => {
                    drop(ch);
                    self.conns.lock().unwrap().remove(peer_id);
                    if attempt == 1 {
                        return Err(e.to_string());
                    }
                }
            }
        }
        Err("unreachable".into())
    }

    fn channel(&self, peer_id: &str, fresh: bool) -> Result<Arc<Mutex<Channel>>, String> {
        if !fresh {
            if let Some(c) = self.conns.lock().unwrap().get(peer_id) {
                return Ok(c.clone());
            }
        }
        let ch = Arc::new(Mutex::new(self.connect(peer_id)?));
        self.conns.lock().unwrap().insert(peer_id.to_string(), ch.clone());
        Ok(ch)
    }

    fn connect(&self, peer_id: &str) -> Result<Channel, String> {
        let peer = self.peers.lock().unwrap().get(peer_id).cloned().ok_or("that PC isn't on the local network")?;
        let stream = TcpStream::connect_timeout(&peer.addr, Duration::from_secs(4)).map_err(|e| format!("couldn't reach {}: {e}", peer.name))?;
        let ch = handshake(self, stream, true).map_err(|e| format!("couldn't connect to {}: {e}", peer.name))?;
        if ch.peer_id != peer.id || ch.peer_pk != peer.pk {
            return Err(format!("{} answered with another key", peer.name));
        }
        Ok(ch)
    }
}

// ---- Discovery -------------------------------------------------------------------------------

fn udp_loop(lan: Arc<Lan>) {
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, from)) = lan.udp.recv_from(&mut buf) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
        if v["w"].as_str() != Some(MAGIC) || v["v"].as_u64() != Some(PROTOCOL) {
            continue;
        }
        let (Some(id), Some(pk)) = (v["id"].as_str(), v["pk"].as_str().and_then(|s| B64.decode(s).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())) else { continue };
        if id == lan.id || device_id(&pk) != id {
            continue;
        }
        let port = v["port"].as_u64().filter(|p| *p > 0 && *p < 65536).unwrap_or(PORT as u64) as u16;
        let name: String = v["name"].as_str().unwrap_or("PC").chars().filter(|c| !c.is_control()).take(64).collect();
        let steam: String = v["steam"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).take(20).collect();
        let addr = SocketAddr::new(from.ip(), port);
        let is_new = {
            let mut peers = lan.peers.lock().unwrap();
            let was = peers.get(id).filter(|p| p.seen.elapsed() < PEER_TIMEOUT).map(|p| p.addr);
            let state = peers.get(id).map(|p| p.state.clone()).unwrap_or(Value::Null);
            peers.insert(id.to_string(), Peer { id: id.to_string(), name: name.clone(), steam, pk, addr, seen: Instant::now(), state });
            was.is_none()
        };
        if is_new && lan.mode() > 0 {
            log(&format!("local network: found {name}"));
            // Answer at once so it finds this PC too, without waiting for the next broadcast.
            lan.announce(Some(SocketAddr::new(from.ip(), PORT)));
        }
    }
}

/// Keeps the user's PCs' Epic games and downloads current for the UI (Change Device, Install on).
fn poll_loop(lan: Arc<Lan>, state: Arc<State>) {
    let mut last = String::new();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let mine: Vec<Peer> = {
            let peers = lan.peers.lock().unwrap();
            peers.values().filter(|p| p.seen.elapsed() < PEER_TIMEOUT && lan.level(&p.id, &p.pk, &p.steam) == Level::Me).cloned().collect()
        };
        for p in mine {
            match lan.request(&p.id, "state", json!({})) {
                Ok(s) => {
                    if let Some(x) = lan.peers.lock().unwrap().get_mut(&p.id) {
                        x.state = s;
                    }
                }
                Err(e) => log_once(&format!("local network: {}'s state: {e}", p.name)),
            }
        }
        lan.peers.lock().unwrap().retain(|_, p| p.seen.elapsed() < Duration::from_secs(300));
        let now = lan.peers_json();
        let text = now.to_string();
        if text != last {
            last = text;
            state.emit("lan.peers", now);
        }
        // Uploads: Steam's "Hosting Network Transfer" while another PC copies from this one.
        let ups: Vec<Upload> = lan.uploads.lock().unwrap().values().cloned().collect();
        if !ups.is_empty() || UPLOADS_SHOWN.swap(false, Ordering::SeqCst) {
            UPLOADS_SHOWN.store(!ups.is_empty(), Ordering::SeqCst);
            state.emit("lan.uploads", json!(ups));
        }
    }
}
static UPLOADS_SHOWN: AtomicBool = AtomicBool::new(false);

fn log_once(msg: &str) {
    static SEEN: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let mut m = SEEN.get_or_init(Default::default).lock().unwrap();
    if m.get(msg).is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
        return;
    }
    m.insert(msg.to_string(), Instant::now());
    log(msg);
}

// ---- The channel: signed handshake, then encrypted frames ------------------------------------

struct Channel {
    stream: TcpStream,
    tx: ChaCha20Poly1305,
    rx: ChaCha20Poly1305,
    ntx: u64,
    nrx: u64,
    peer_id: String,
    peer_pk: [u8; 32],
    peer_name: String,
    peer_steam: String,
}

fn write_plain(s: &mut TcpStream, b: &[u8]) -> std::io::Result<()> {
    s.write_all(&(b.len() as u32).to_be_bytes())?;
    s.write_all(b)
}
fn read_plain(s: &mut TcpStream, max: usize) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let n = u32::from_be_bytes(len) as usize;
    if n > max {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut b = vec![0u8; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

/// Both sides prove their key (ed25519 over the whole exchange) and agree on session keys (X25519).
/// The initiator checks the answer is from the PC it meant; the listener decides what the caller may
/// do from its key (`Lan::level`).
fn handshake(lan: &Lan, mut s: TcpStream, initiator: bool) -> Result<Channel, String> {
    let io = |e: std::io::Error| e.to_string();
    s.set_read_timeout(Some(Duration::from_secs(10))).map_err(io)?;
    s.set_nodelay(true).ok();
    let mut eph = [0u8; 32];
    let _ = getrandom::getrandom(&mut eph);
    let eph = x25519_dalek::StaticSecret::from(eph);
    let mut hello = lan.hello_json();
    hello["eph"] = json!(B64.encode(x25519_dalek::PublicKey::from(&eph).as_bytes()));
    let mine = hello.to_string().into_bytes();
    let (theirs, client, server) = if initiator {
        write_plain(&mut s, &mine).map_err(io)?;
        let t = read_plain(&mut s, 4096).map_err(io)?;
        (t.clone(), mine.clone(), t)
    } else {
        let t = read_plain(&mut s, 4096).map_err(io)?;
        write_plain(&mut s, &mine).map_err(io)?;
        (t.clone(), t, mine.clone())
    };
    let h: Value = serde_json::from_slice(&theirs).map_err(|_| "bad hello")?;
    if h["w"].as_str() != Some(MAGIC) || h["v"].as_u64() != Some(PROTOCOL) {
        return Err("not weener".into());
    }
    let peer_pk = h["pk"].as_str().and_then(|x| B64.decode(x).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok()).ok_or("bad key")?;
    let peer_eph = h["eph"].as_str().and_then(|x| B64.decode(x).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok()).ok_or("bad key")?;
    let peer_id = device_id(&peer_pk);
    if h["id"].as_str() != Some(peer_id.as_str()) {
        return Err("id doesn't match key".into());
    }
    let mut t = sha2::Sha256::new();
    t.update(b"weener-lan-1");
    t.update((client.len() as u32).to_be_bytes());
    t.update(&client);
    t.update((server.len() as u32).to_be_bytes());
    t.update(&server);
    let transcript: [u8; 32] = t.finalize().into();
    let (my_tag, their_tag): (&[u8], &[u8]) = if initiator { (b"C", b"S") } else { (b"S", b"C") };
    let sig = lan.key.sign(&[my_tag, transcript.as_slice()].concat());
    write_plain(&mut s, &sig.to_bytes()).map_err(io)?;
    let their_sig = read_plain(&mut s, 64).map_err(io)?;
    let their_sig = Signature::from_bytes(&<[u8; 64]>::try_from(their_sig.as_slice()).map_err(|_| "bad signature")?);
    VerifyingKey::from_bytes(&peer_pk).map_err(|_| "bad key")?.verify(&[their_tag, transcript.as_slice()].concat(), &their_sig).map_err(|_| "signature doesn't match")?;
    let shared = eph.diffie_hellman(&x25519_dalek::PublicKey::from(peer_eph));
    let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(transcript.as_slice()), shared.as_bytes());
    let (mut c2s, mut s2c) = ([0u8; 32], [0u8; 32]);
    hk.expand(b"c2s", &mut c2s).map_err(|_| "hkdf")?;
    hk.expand(b"s2c", &mut s2c).map_err(|_| "hkdf")?;
    let (tx, rx) = if initiator { (c2s, s2c) } else { (s2c, c2s) };
    s.set_read_timeout(Some(Duration::from_secs(60))).map_err(io)?;
    Ok(Channel {
        stream: s,
        tx: ChaCha20Poly1305::new((&tx).into()),
        rx: ChaCha20Poly1305::new((&rx).into()),
        ntx: 0,
        nrx: 0,
        peer_id,
        peer_pk,
        peer_name: h["name"].as_str().unwrap_or("PC").chars().filter(|c| !c.is_control()).take(64).collect(),
        peer_steam: h["steam"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).take(20).collect(),
    })
}

fn nonce(n: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[..8].copy_from_slice(&n.to_le_bytes());
    b
}

impl Channel {
    fn send(&mut self, kind: u8, payload: &[u8]) -> std::io::Result<()> {
        let mut plain = Vec::with_capacity(payload.len() + 1);
        plain.push(kind);
        plain.extend_from_slice(payload);
        let n = nonce(self.ntx);
        self.ntx += 1;
        let ct = self.tx.encrypt(&Nonce::from(n), plain.as_slice()).map_err(|_| std::io::Error::other("encrypt"))?;
        write_plain(&mut self.stream, &ct)
    }
    fn recv(&mut self) -> std::io::Result<(u8, Vec<u8>)> {
        let ct = read_plain(&mut self.stream, MAX_FRAME + 64)?;
        let n = nonce(self.nrx);
        self.nrx += 1;
        let mut plain = self.rx.decrypt(&Nonce::from(n), ct.as_slice()).map_err(|_| std::io::Error::other("bad frame"))?;
        if plain.is_empty() {
            return Err(std::io::Error::other("empty frame"));
        }
        let kind = plain.remove(0);
        Ok((kind, plain))
    }
    fn send_json(&mut self, v: &Value) -> std::io::Result<()> {
        self.send(K_JSON, v.to_string().as_bytes())
    }
    fn recv_json(&mut self) -> std::io::Result<Value> {
        let (k, b) = self.recv()?;
        if k != K_JSON {
            return Err(std::io::Error::other("expected a message"));
        }
        serde_json::from_slice(&b).map_err(|_| std::io::Error::other("bad message"))
    }
}

// ---- Serving ---------------------------------------------------------------------------------

fn accept_loop(lan: Arc<Lan>, state: Arc<State>, listener: TcpListener) {
    for conn in listener.incoming() {
        let Ok(stream) = conn else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        // Accepted sockets take the listener's settings: kept to epicd (second-PC tester, 2026-12-09:
        // one leaked into the restarted steam.exe through the Steam-exit helper).
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            crate::sys::no_inherit(stream.as_raw_socket() as usize);
        }
        if lan.serving.load(Ordering::SeqCst) >= 16 {
            continue; // dropped: too many at once
        }
        let (lan, state) = (lan.clone(), state.clone());
        std::thread::spawn(move || {
            lan.serving.fetch_add(1, Ordering::SeqCst);
            let peer = stream.peer_addr().ok();
            match handshake(&lan, stream, false) {
                Ok(ch) => serve(&lan, &state, ch),
                // A connection that closes before saying anything (a port check) isn't worth a line.
                Err(e) if e.contains("fill whole buffer") => {}
                Err(e) => log_once(&format!("local network: refused a connection from {}: {e}", peer.map(|p| p.ip().to_string()).unwrap_or_default())),
            }
            lan.serving.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn serve(lan: &Arc<Lan>, state: &Arc<State>, mut ch: Channel) {
    // What this connection sent, logged when it ends (the sender's side of a transfer; tester).
    let mut sent: Option<(String, u64, u64, Instant)> = None; // (AppName, files, bytes, start)
    let report = |sent: &Option<(String, u64, u64, Instant)>, peer: &str| {
        if let Some((app, files, bytes, t)) = sent {
            log(&format!("local network: sent {files} files ({} MB) of {app} to {peer} in {:.0} s", bytes / 1_000_000, t.elapsed().as_secs_f64()));
        }
    };
    loop {
        let Ok(req) = ch.recv_json() else {
            report(&sent, &ch.peer_name);
            return;
        };
        // Asked again for every request: a connection outlives changes to who is trusted (a PC
        // joining the user's list in Steam's cloud storage after it connected; tester, 2026-12-09).
        let level = lan.level(&ch.peer_id, &ch.peer_pk, &ch.peer_steam);
        let method = req["m"].as_str().unwrap_or("");
        let p = &req["p"];
        if method == "files.get" {
            let app = p["appName"].as_str().unwrap_or("").to_string();
            if sent.as_ref().is_none_or(|x| x.0 != app) {
                report(&sent, &ch.peer_name);
                log(&format!("local network: sending {app} to {}", ch.peer_name));
                sent = Some((app, 0, 0, Instant::now()));
            }
            match send_file(lan, state, &mut ch, &level, p) {
                Ok(n) => {
                    if let Some(x) = sent.as_mut() {
                        x.1 += 1;
                        x.2 += n;
                    }
                }
                Err(e) => {
                    if ch.send_json(&json!({ "e": e })).is_err() {
                        report(&sent, &ch.peer_name);
                        return;
                    }
                }
            }
            continue;
        }
        let r = match method {
            "state" if level == Level::Me => Ok(local_state(lan, state)),
            "act" if level == Level::Me => act(lan, state, p),
            "files.list" => file_list_for(lan, state, &level, p["appName"].as_str().unwrap_or("")).map(|(version, list)| {
                let files: Vec<Value> = list.iter().map(|(f, (sha, size))| json!([f, sha, size])).collect();
                json!({ "version": version, "files": files })
            }),
            _ => Err("not allowed".to_string()),
        };
        let msg = match r {
            Ok(v) => json!({ "r": v }),
            Err(e) => json!({ "e": e }),
        };
        if ch.send_json(&msg).is_err() {
            report(&sent, &ch.peer_name);
            return;
        }
    }
}

/// What the user's other PCs see of this one: its Epic games (owned, installed) and downloads.
fn local_state(lan: &Lan, state: &State) -> Value {
    let lib = crate::rpc::read_library(state);
    // Each game's Steam shortcut id on this PC: another PC's "Stream from <this PC>" asks Steam
    // to start that one (ids are equal everywhere only once preset ids are applied, §10).
    let shortcuts: Value = std::fs::read_to_string(state.data_dir.join("shortcuts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let games: Vec<Value> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["owners"].as_array().is_some_and(|o| !o.is_empty()))
        .map(|g| {
            let app = g["appName"].as_str().unwrap_or("");
            json!({ "appName": app, "installed": g["installed"].is_object(), "version": g["installed"]["version"], "appId": shortcuts[app]["appId"] })
        })
        .collect();
    let uploads: Vec<Upload> = lan.uploads.lock().unwrap().values().cloned().collect();
    json!({ "name": lan.name, "jobs": crate::jobs::snapshot(state)["jobs"], "games": games, "uploads": uploads, "mode": lan.mode() })
}

/// Steam's actions from another of the user's PCs (Downloads → Change Device, Install on). Installs
/// and uninstalls go through this PC's UI, which runs them the way its own buttons do.
fn act(lan: &Lan, state: &Arc<State>, p: &Value) -> Result<Value, String> {
    let action = p["action"].as_str().unwrap_or("");
    let app = p["appName"].as_str().unwrap_or("");
    let job_app_id = || state.jobs.lock().unwrap().jobs.iter().find(|j| j.app_name == app).map(|j| j.app_id);
    log(&format!("local network: {action} {app} from another PC"));
    match action {
        "pause" => job_app_id().map(|id| crate::jobs::pause(state, id)),
        "resume" => job_app_id().map(|id| crate::jobs::resume(state, id)),
        "remove" => job_app_id().map(|id| crate::jobs::remove(state, id)),
        "moveUp" => job_app_id().map(|id| crate::jobs::move_by(state, id, -1)),
        "moveDown" => job_app_id().map(|id| crate::jobs::move_by(state, id, 1)),
        "enableAll" => {
            let enable = p["extra"].as_bool().unwrap_or(true);
            let ids: Vec<(u64, String)> = state.jobs.lock().unwrap().jobs.iter().map(|j| (j.app_id, j.state.clone())).collect();
            for (id, st) in ids {
                if enable && st == "paused" {
                    crate::jobs::resume(state, id);
                } else if !enable && (st == "running" || st == "queued") {
                    crate::jobs::pause(state, id);
                }
            }
            Some(())
        }
        "stopTransfer" => Some(lan.stop_transfer()),
        "install" | "uninstall" | "update" => Some(state.emit("lan.request", json!({ "action": action, "appName": app }))),
        _ => return Err("unknown action".into()),
    };
    Ok(json!(true))
}

/// The files of this PC's installed copy of a game (its installed build's manifest), if it may
/// send them: Steam's setting allows that PC, and the game is neither running nor being changed.
fn file_list_for(lan: &Lan, state: &State, level: &Level, app: &str) -> Result<(String, Arc<HashMap<String, (String, u64)>>), String> {
    if !lan.may_send_to(level) {
        return Err("This PC doesn't allow transfers to that device".into());
    }
    let lib = crate::rpc::read_library(state);
    let g = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).ok_or("not here")?;
    let inst = &g["installed"];
    let (Some(version), Some(account)) = (inst["version"].as_str(), inst["accountId"].as_str()) else { return Err("not installed here".into()) };
    if state.data_dir.join("launch").join(format!("{}.json", crate::launch::file_name(app))).exists() {
        return Err("the game is running".into());
    }
    if state.jobs.lock().unwrap().jobs.iter().any(|j| j.app_name == app && (j.state == "running" || j.state == "queued")) {
        return Err("the game is being changed".into());
    }
    let key = (app.to_string(), version.to_string());
    if let Some(l) = lan.lists.lock().unwrap().get(&key) {
        return Ok((version.to_string(), l.clone()));
    }
    let cfg = state.accounts.lock().unwrap().config_dir(account);
    let manifest = cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{app}_Windows_{version}"))));
    let manifest = if manifest.exists() { manifest } else { cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{app}_{version}")))) };
    if !manifest.exists() {
        return Err("no manifest for the installed build".into());
    }
    // Only files this PC really has (install tags leave some of a manifest's files out).
    let root = std::path::PathBuf::from(inst["path"].as_str().unwrap_or(""));
    let mut all = list_files(state, &cfg, app, Some(&manifest), false)?;
    all.retain(|f, (_, size)| safe_join(&root, f).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.len() == *size));
    let list = Arc::new(all);
    lan.lists.lock().unwrap().insert(key, list.clone());
    Ok((version.to_string(), list))
}

fn send_file(lan: &Lan, state: &State, ch: &mut Channel, level: &Level, p: &Value) -> Result<u64, String> {
    let app = p["appName"].as_str().unwrap_or("");
    let file = p["file"].as_str().unwrap_or("");
    let (_, list) = file_list_for(lan, state, level, app)?;
    let (_, size) = list.get(file).cloned().ok_or("not one of the game's files")?;
    let lib = crate::rpc::read_library(state);
    let root = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).and_then(|g| g["installed"]["path"].as_str()).map(PathBuf::from).ok_or("not installed here")?;
    let path = safe_join(&root, file).ok_or("not one of the game's files")?;
    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    if f.metadata().map(|m| m.len()).unwrap_or(0) != size {
        return Err("this PC's copy of that file differs".into());
    }
    ch.send_json(&json!({ "r": { "size": size } })).map_err(|e| e.to_string())?;
    let key = UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst);
    lan.uploads.lock().unwrap().insert(key, Upload { app_name: app.into(), to: ch.peer_name.clone(), bytes: 0, bps: 0 });
    let mut buf = vec![0u8; CHUNK];
    let (mut sent, mut window, mut t0) = (0u64, 0u64, Instant::now());
    let r = (|| -> std::io::Result<()> {
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            ch.send(K_DATA, &buf[..n])?;
            sent += n as u64;
            window += n as u64;
            if t0.elapsed() >= Duration::from_secs(1) {
                let bps = (window as f64 / t0.elapsed().as_secs_f64()) as u64;
                if let Some(u) = lan.uploads.lock().unwrap().get_mut(&key) {
                    u.bytes = sent;
                    u.bps = bps;
                }
                (window, t0) = (0, Instant::now());
            }
        }
        ch.send(K_END, &[])
    })();
    // Keep the "Hosting" line between files of the same transfer: drop it a little later.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        if let Some(l) = get() {
            l.uploads.lock().unwrap().remove(&key);
        }
    });
    r.map(|_| sent).map_err(|e| e.to_string())
}
static UPLOAD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// `root\file` for a manifest file name, refusing anything that would leave the game's folder.
pub(crate) fn safe_join(root: &Path, file: &str) -> Option<PathBuf> {
    let rel = Path::new(file);
    if rel.is_absolute() || file.contains(':') || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    let path = root.join(rel);
    let (r, p) = (root.canonicalize().ok()?, path.canonicalize().ok()?);
    p.starts_with(&r).then_some(p)
}

fn clean_filename(s: &str) -> String {
    s.chars().filter(|c| !"<>:\"/\\|?*".contains(*c)).collect()
}

/// A build's files from legendary (`list-files --json`): the installed build's (`manifest`), or the
/// newest on Epic's servers (`latest`).
fn list_files(state: &State, cfg: &Path, app: &str, manifest: Option<&Path>, latest: bool) -> Result<HashMap<String, (String, u64)>, String> {
    let m = manifest.map(|m| m.to_string_lossy().to_string());
    let mut args = vec!["list-files", app, "--json"];
    if let Some(m) = &m {
        args.extend(["--manifest", m.as_str()]);
    } else if latest {
        args.push("--force-download");
    }
    let out = state.legendary.run(cfg, &args)?;
    if !out.ok {
        return Err(format!("couldn't read the game's file list: {}", crate::legendary::last_error(&out.stderr)));
    }
    let v: Value = serde_json::from_str(&out.stdout).map_err(|_| "couldn't read the game's file list")?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["filename"].as_str()?.to_string(), (f["sha_hash"].as_str()?.to_ascii_lowercase(), f["file_size"].as_u64()?))))
        .collect())
}

// ---- Receiving: copying a build's files before legendary runs --------------------------------

/// legendary's resume file for a game: `sha1:filename` lines it skips (see the module comment).
pub fn resume_file(cfg: &Path, app: &str) -> PathBuf {
    cfg.join("tmp").join(clean_filename(&format!("{app}.resume")))
}

/// Copies what the user's (or allowed) PCs on the local network have of the build this install or
/// update needs into `dir`, before legendary runs. Returns when done, stopped (Stop Transfer,
/// pause), or when no PC has anything useful; legendary then fetches the rest from Epic.
pub fn transfer(state: &Arc<State>, job_id: u64, app: &str, cfg: &Path, update: bool, base_path: Option<&str>) {
    let Some(lan) = get() else { return };
    if lan.mode() == 0 {
        return;
    }
    let candidates: Vec<Peer> = {
        let peers = lan.peers.lock().unwrap();
        // Only PCs Steam's setting allows (the same rule as sending; security review, 2026-12-09).
        let mut v: Vec<Peer> = peers.values().filter(|p| p.seen.elapsed() < PEER_TIMEOUT && lan.may_send_to(&lan.level(&p.id, &p.pk, &p.steam))).cloned().collect();
        // The user's own PCs that have the game first.
        v.sort_by_key(|p| {
            let me = lan.level(&p.id, &p.pk, &p.steam) == Level::Me;
            let has = p.state["games"].as_array().is_some_and(|g| g.iter().any(|x| x["appName"].as_str() == Some(app) && x["installed"].as_bool() == Some(true)));
            (!has, !me)
        });
        v
    };
    if candidates.is_empty() {
        return;
    }
    lan.stop_transfer.store(false, Ordering::SeqCst);
    // The build to install, and (an update) the build installed now.
    let target = match list_files(state, cfg, app, None, update) {
        Ok(t) => t,
        Err(e) => return log(&format!("local network: {app}: {e}")),
    };
    let lib = crate::rpc::read_library(state);
    let game = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).cloned().unwrap_or(Value::Null);
    let dir = if update {
        match game["installed"]["path"].as_str() {
            Some(p) => PathBuf::from(p),
            None => return,
        }
    } else {
        let Some(base) = base_path else { return };
        let folder = std::fs::read_to_string(cfg.join("metadata").join(format!("{app}.json")))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|m| m["metadata"]["customAttributes"]["FolderName"]["value"].as_str().map(str::to_string));
        match folder {
            Some(f) => Path::new(base).join(f),
            None => return log(&format!("local network: {app}: no folder name in its metadata")),
        }
    };
    let old: HashMap<String, (String, u64)> = if update {
        let v = game["installed"]["version"].as_str().unwrap_or("");
        let m = cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{app}_Windows_{v}"))));
        list_files(state, cfg, app, Some(&m), false).unwrap_or_default()
    } else {
        HashMap::new()
    };
    let rf = resume_file(cfg, app);
    let done: HashSet<String> = std::fs::read_to_string(&rf).unwrap_or_default().lines().filter_map(|l| l.split_once(':').map(|(_, f)| f.to_string())).collect();
    if update && old.is_empty() {
        return log(&format!("local network: {app}: couldn't read the installed build's files; updating from Epic"));
    }
    // Files this PC still needs and not copied already. An update copies only files that are new in
    // the build: legendary patches a changed file chunk by chunk, downloading far less than the
    // whole file (a Fortnite update changed 309 files, 130 GB, 2026-12-09).
    let needed: Vec<(&String, &(String, u64))> = target.iter().filter(|(f, (sha, _))| if update { !old.contains_key(*f) } else { old.get(*f).map(|o| &o.0) != Some(sha) } && !done.contains(*f)).collect();
    if needed.is_empty() {
        return;
    }
    // Nothing is copied that the drive can't hold (user, 2026-12-13: copies from another PC
    // never checked free space): an install needs all of what's left of the build, an update at
    // least its new files. Then legendary's own check gives Steam's "Not enough free disk space".
    let need: u64 = needed.iter().map(|(_, (_, size))| *size).sum();
    let free = crate::space::free(state, &dir);
    if free < need.saturating_add(crate::space::HEADROOM) {
        return log(&format!("local network: {app}: not copying, the drive has {} MB free and the files need {} MB", free / 1_000_000, need / 1_000_000));
    }
    for peer in candidates {
        let list = match lan.request(&peer.id, "files.list", json!({ "appName": app })) {
            Ok(l) => l,
            Err(_) => continue,
        };
        let theirs: HashMap<&str, &str> = list["files"].as_array().into_iter().flatten().filter_map(|f| Some((f[0].as_str()?, f[1].as_str()?))).collect();
        let mut plan: Vec<(String, String, u64)> = needed.iter().filter(|(f, (sha, _))| theirs.get(f.as_str()).is_some_and(|s| s.eq_ignore_ascii_case(sha))).map(|(f, (sha, size))| ((*f).clone(), sha.clone(), *size)).collect();
        // legendary stops at "Download size is 0" without recording the install (a new install
        // then fails, an update never records its version): when this PC has every file, the
        // smallest one is left for legendary to download, so it finishes the install its own way.
        if plan.len() == needed.len() {
            if let Some(i) = plan.iter().enumerate().filter(|(_, p)| p.2 > 0).min_by_key(|(_, p)| p.2).map(|(i, _)| i) {
                plan.remove(i);
            }
        }
        if plan.is_empty() {
            continue;
        }
        let total: u64 = plan.iter().map(|p| p.2).sum();
        log(&format!("local network: copying {} files ({} MB) of {app} from {}", plan.len(), total / 1_000_000, peer.name));
        copy_from(state, &lan, job_id, &peer, app, &dir, &rf, &plan, total);
        return;
    }
}

#[allow(clippy::too_many_arguments)]
fn copy_from(state: &Arc<State>, lan: &Lan, job_id: u64, peer: &Peer, app: &str, dir: &Path, rf: &Path, plan: &[(String, String, u64)], total: u64) {
    crate::jobs::with_job(state, job_id, |j| {
        j.lan_peer = Some(peer.name.clone());
        j.total_bytes = total;
        j.downloaded_bytes = 0;
        j.written_bytes = 0;
        j.percent = 0.0;
    });
    crate::jobs::publish(state);
    let mut ch = match lan.connect(&peer.id) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("local network: {e}"));
            crate::jobs::with_job(state, job_id, |j| j.lan_peer = None);
            return;
        }
    };
    let _ = std::fs::create_dir_all(rf.parent().unwrap_or(dir));
    // A file is replaced only once it can be recorded in legendary's resume file: an update that
    // finds a new file it doesn't know about would patch it as the old build (a corrupt file).
    let mut resume = match std::fs::OpenOptions::new().create(true).append(true).open(rf) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("local network: can't write legendary's resume file ({e}); downloading from Epic instead"));
            crate::jobs::with_job(state, job_id, |j| j.lan_peer = None);
            return;
        }
    };
    let (mut got, mut window, mut t0, mut last_pub, mut copied) = (0u64, 0u64, Instant::now(), Instant::now(), 0usize);
    let start = Instant::now();
    let mut buf_err = None;
    for (file, sha, size) in plan {
        let running = crate::jobs::with_job(state, job_id, |j| j.state == "running").unwrap_or(false);
        if !running || lan.stop_transfer.load(Ordering::SeqCst) {
            break;
        }
        let Some(dest) = dest_path(dir, file) else { continue };
        let r = (|| -> Result<bool, String> {
            ch.send_json(&json!({ "m": "files.get", "p": { "appName": app, "file": file } })).map_err(|e| e.to_string())?;
            let head = ch.recv_json().map_err(|e| e.to_string())?;
            // That PC can't send this file: skip it (legendary downloads it), the rest still come.
            if let Some(e) = head["e"].as_str() {
                log(&format!("local network: {file}: {e}; legendary will download it"));
                return Ok(false);
            }
            if head["r"]["size"].as_u64() != Some(*size) {
                return Err("size differs".into());
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let tmp = dest.with_file_name(format!("{}.weenerlan", dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
            let mut h = sha1::Sha1::new();
            let mut n = 0u64;
            // Received into a temporary file, removed whatever goes wrong.
            let received = (|| -> Result<(), String> {
            let mut out = std::io::BufWriter::with_capacity(CHUNK, std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
            loop {
                let (k, b) = ch.recv().map_err(|e| e.to_string())?;
                match k {
                    K_DATA => {
                        // Steam's PAUSE / Remove / Stop Transfer take effect at once, not after a
                        // file of several GB.
                        if lan.stop_transfer.load(Ordering::SeqCst) || !crate::jobs::with_job(state, job_id, |j| j.state == "running").unwrap_or(false) {
                            return Err("stopped".into());
                        }
                        // Never more than the file's size: another PC can't fill the drive.
                        if n + b.len() as u64 > *size {
                            return Err("more data than the file's size".into());
                        }
                        h.update(&b);
                        out.write_all(&b).map_err(|e| e.to_string())?;
                        n += b.len() as u64;
                        got += b.len() as u64;
                        window += b.len() as u64;
                        if last_pub.elapsed() >= Duration::from_millis(500) {
                            let bps = (window as f64 / t0.elapsed().as_secs_f64().max(0.001)) as u64;
                            let eta = if bps > 0 { (total.saturating_sub(got)) / bps } else { 0 };
                            crate::jobs::with_job(state, job_id, |j| {
                                j.downloaded_bytes = got;
                                j.written_bytes = got;
                                j.net_bps = bps;
                                j.peak_net_bps = j.peak_net_bps.max(bps);
                                j.disk_bps = bps;
                                j.eta_secs = eta;
                                j.percent = (got as f64 * 100.0 / total.max(1) as f64).min(99.9);
                            });
                            crate::jobs::publish(state);
                            (window, t0, last_pub) = (0, Instant::now(), Instant::now());
                        }
                    }
                    K_END => break,
                    _ => return Err("unexpected frame".into()),
                }
            }
            out.flush().map_err(|e| e.to_string())
            })();
            if let Err(e) = received {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if n != *size || &hex != sha {
                let _ = std::fs::remove_file(&tmp);
                log(&format!("local network: {file} arrived different; legendary will download it"));
                return Ok(false); // legendary downloads it
            }
            if dest.exists() {
                let _ = std::fs::remove_file(&dest);
            }
            if let Err(e) = std::fs::rename(&tmp, &dest) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.to_string());
            }
            // Recorded for legendary right away; a file it can't record is removed (legendary
            // would otherwise take the new file for the old build).
            if let Err(e) = writeln!(resume, "{sha}:{file}") {
                let _ = std::fs::remove_file(&dest);
                return Err(format!("couldn't record it in legendary's resume file: {e}"));
            }
            Ok(true)
        })();
        match r {
            Ok(true) => copied += 1,
            Ok(false) => {}
            Err(e) => {
                buf_err = Some(e);
                break;
            }
        }
    }
    let secs = start.elapsed().as_secs_f64().max(0.001);
    log(&format!(
        "local network: copied {copied}/{} files of {app} ({} MB, {:.0} MB/s){}",
        plan.len(),
        got / 1_000_000,
        got as f64 / 1e6 / secs,
        buf_err.map(|e| format!("; stopped: {e}")).unwrap_or_default()
    ));
    crate::jobs::with_job(state, job_id, |j| {
        j.lan_peer = None;
        j.net_bps = 0;
        j.disk_bps = 0;
        j.downloaded_bytes = 0;
        j.written_bytes = 0;
        j.percent = 0.0;
    });
    crate::jobs::publish(state);
}

/// Where a manifest file goes in this PC's copy (never outside the game's folder).
fn dest_path(dir: &Path, file: &str) -> Option<PathBuf> {
    let rel = Path::new(file);
    if rel.is_absolute() || file.contains(':') || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    Some(dir.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_file_name_is_legendarys() {
        let p = resume_file(Path::new("C:\\cfg"), "Sugar");
        assert!(p.ends_with("tmp\\Sugar.resume") || p.ends_with("tmp/Sugar.resume"));
    }

    #[test]
    fn refuses_paths_out_of_the_game() {
        let d = Path::new("C:\\games\\x");
        assert!(dest_path(d, "a/b.pak").is_some());
        assert!(dest_path(d, "../evil.dll").is_none());
        assert!(dest_path(d, "C:/Windows/evil.dll").is_none());
        assert!(dest_path(d, "/etc/x").is_none());
    }

    #[test]
    fn handshake_and_frames() {
        let mk = |n: &str| Lan {
            key: SigningKey::from_bytes(&[if n == "a" { 1 } else { 2 }; 32]),
            id: device_id(&SigningKey::from_bytes(&[if n == "a" { 1 } else { 2 }; 32]).verifying_key().to_bytes()),
            name: n.into(),
            settings: Mutex::new(Settings::default()),
            peers: Mutex::new(HashMap::new()),
            udp: UdpSocket::bind("127.0.0.1:0").unwrap(),
            conns: Mutex::new(HashMap::new()),
            uploads: Mutex::new(HashMap::new()),
            lists: Mutex::new(HashMap::new()),
            stop_transfer: AtomicBool::new(false),
            serving: std::sync::atomic::AtomicUsize::new(0),
            settings_file: None,
        };
        let (a, b) = (Arc::new(mk("a")), Arc::new(mk("b")));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let b2 = b.clone();
        let srv = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ch = handshake(&b2, s, false).unwrap();
            let v = ch.recv_json().unwrap();
            ch.send_json(&json!({ "echo": v })).unwrap();
            ch.send(K_DATA, &vec![7u8; 3 << 20]).unwrap();
            ch.peer_id.clone()
        });
        let mut ch = handshake(&a, TcpStream::connect(addr).unwrap(), true).unwrap();
        assert_eq!(ch.peer_id, b.id);
        ch.send_json(&json!({ "hi": 1 })).unwrap();
        assert_eq!(ch.recv_json().unwrap()["echo"]["hi"], 1);
        let (k, d) = ch.recv().unwrap();
        assert_eq!((k, d.len()), (K_DATA, 3 << 20));
        assert_eq!(srv.join().unwrap(), a.id);
    }
}

// ---- After an install or update: checking what was written (Steam's "Validating") ------------

/// The files an install or update wrote (changed since `since`), hashed against the installed
/// build's file list, like Steam validates what it downloads (user, 2026-12-09: "thought it checked
/// files while installing? and updating too"; a damaged Fortnite pak was left by an interrupted
/// update). legendary checks each downloaded piece but not the finished files. Returns the damaged
/// files (empty: all good). Progress goes to the job as Steam's Validating.
pub fn check_written(state: &State, job_id: u64, cfg: &Path, app: &str, since: u64, pre: Option<&crate::prehash::PreHash>) -> Result<Vec<String>, String> {
    use sha1::Digest;
    use std::io::Read;
    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no install list")?;
    let entry = &installed[app];
    let (Some(version), Some(root)) = (entry["version"].as_str(), entry["install_path"].as_str()) else { return Err("not installed".into()) };
    let root = PathBuf::from(root);
    let manifest = cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{app}_Windows_{version}"))));
    let manifest = if manifest.exists() { manifest } else { cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{app}_{version}")))) };
    if !manifest.exists() {
        return Err("no file list for the installed build".into());
    }
    let list = list_files(state, cfg, app, Some(&manifest), false)?;
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(since.saturating_sub(5));
    // Written during the job: changed since it started (a file the build doesn't have on this PC,
    // because of install tags, is left out: it was never written).
    let todo: Vec<(&String, &(String, u64), PathBuf)> = list
        .iter()
        .filter_map(|(f, v)| {
            let p = safe_join(&root, f)?;
            let m = std::fs::metadata(&p).ok()?;
            (m.modified().ok()? >= since).then_some((f, v, p))
        })
        .collect();
    // Files already hashed while they downloaded (prehash.rs) and unchanged since: only compared.
    let resume_name = resume_file(cfg, app).file_stem().and_then(|s| s.to_str()).unwrap_or(app).to_string();
    let mut bad = Vec::new();
    let (mut early, mut early_bytes) = (0usize, 0u64);
    let todo: Vec<_> = todo
        .into_iter()
        .filter(|(f, (sha, size), p)| match pre.and_then(|pre| pre.hash_of(&resume_name, f, p)) {
            Some(h) => {
                if h != *sha {
                    bad.push((*f).clone());
                }
                early += 1;
                early_bytes += size;
                false
            }
            None => true,
        })
        .collect();
    if early > 0 {
        crate::log(&format!("{app}: {early} file(s), {} MB, checked while downloading; {} left to check", early_bytes >> 20, todo.len()));
    }
    let total: u64 = todo.iter().map(|(_, (_, s), _)| *s).sum::<u64>().max(1);
    crate::jobs::with_job(state, job_id, |j| (j.phase = "validating".into(), j.percent = 0.0));
    crate::jobs::publish(state);
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    let mut buf = vec![0u8; 1 << 20];
    for (f, (sha, size), p) in todo {
        if crate::jobs::with_job(state, job_id, |j| j.state != "running").unwrap_or(true) {
            return Err("stopped".into());
        }
        let ok = (|| -> Option<bool> {
            let mut file = std::fs::File::open(&p).ok()?;
            if file.metadata().ok()?.len() != *size {
                return Some(false);
            }
            let mut h = sha1::Sha1::new();
            loop {
                let n = file.read(&mut buf).ok()?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                done += n as u64;
                if last.elapsed() > std::time::Duration::from_millis(500) {
                    last = std::time::Instant::now();
                    crate::jobs::with_job(state, job_id, |j| j.percent = done as f64 * 100.0 / total as f64);
                    crate::jobs::publish(state);
                }
            }
            Some(format!("{:x}", h.finalize()) == *sha)
        })()
        .unwrap_or(false);
        if !ok {
            bad.push(f.clone());
        }
    }
    crate::jobs::with_job(state, job_id, |j| (j.phase.clear(), j.percent = 100.0));
    Ok(bad)
}
