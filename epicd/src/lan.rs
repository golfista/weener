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
/// Most PCs kept in the table of PCs heard on the network (review 2026-12-15, N2: unsigned hellos are
/// free to make), and most of them from one address.
const MAX_PEERS: usize = 64;
const MAX_PEERS_PER_IP: usize = 4;
/// Most connections at once (handshaking or serving), and from one address.
const MAX_CONNECTIONS: u32 = 16;
const MAX_PER_IP: u32 = 4;
/// Most hellos read from one address in 10 s.
const MAX_HELLOS: u32 = 40;
/// A whole handshake takes at most this long (a stranger can't hold a connection slot longer).
const HANDSHAKE_TIME: Duration = Duration::from_secs(8);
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
    /// Connections now (handshaking or serving) per address; `take_slot` reserves one before a thread starts.
    slots: Mutex<HashMap<IpAddr, u32>>,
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
    let Some(key) = identity(&state.data_dir) else {
        log("local network: no random numbers for this PC's key; staying off");
        return;
    };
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
        slots: Mutex::new(HashMap::new()),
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
fn identity(data: &Path) -> Option<SigningKey> {
    let file = data.join("lan-identity.json");
    if let Some(bytes) = crate::secret::read_string(&file).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["secret"].as_str().and_then(|s| B64.decode(s).ok())) {
        if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
            // Saved before encryption existed: saved again, encrypted.
            if !crate::secret::is_encrypted(&file) {
                let _ = crate::secret::write(&file, json!({ "secret": B64.encode(arr) }).to_string().as_bytes());
            }
            return Some(SigningKey::from_bytes(&arr));
        }
    }
    let mut secret = [0u8; 32];
    // An all-zero key must never be used (review 2026-12-15).
    getrandom::getrandom(&mut secret).ok()?;
    let _ = crate::secret::write(&file, json!({ "secret": B64.encode(secret) }).to_string().as_bytes());
    Some(SigningKey::from_bytes(&secret))
}

/// An address on the local network: private, link-local, shared (carrier-grade NAT, as VPN overlays use)
/// or loopback. The ports are open on every network, so datagrams and connections from anywhere else
/// are ignored.
fn is_lan_addr(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_private() || a.is_loopback() || a.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return is_lan_addr(&IpAddr::V4(v4));
            }
            let seg = a.segments();
            a.is_loopback() || (seg[0] & 0xffc0) == 0xfe80 || (seg[0] & 0xfe00) == 0xfc00
        }
    }
}

fn device_id(pk: &[u8; 32]) -> String {
    let h = sha2::Sha256::digest(pk);
    h[..12].iter().map(|b| format!("{b:02x}")).collect()
}

/// A reserved connection slot, given back when dropped.
struct Slot {
    lan: Arc<Lan>,
    ip: IpAddr,
}
impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.lan.slots.lock().unwrap();
        if let Some(c) = m.get_mut(&self.ip) {
            *c = c.saturating_sub(1);
            if *c == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

impl Lan {
    pub fn pk_b64(&self) -> String {
        B64.encode(self.key.verifying_key().to_bytes())
    }

    /// From the UI: Steam's setting, the Steam account and its friends, and the user's PCs.
    /// Settings from the UI. A part it leaves out (its devices before Steam's cloud storage is open,
    /// its friends before Steam's friends list is) keeps what was there: an empty list sent early
    /// made the user's other PC a stranger for a few seconds after each start (2026-12-15).
    pub fn configure(&self, p: &Value) {
        let mut merged = self
            .settings_file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        // Another Steam account signed in: the last one's PCs and friends aren't this one's (review
        // 2026-12-16: they stayed trusted until the new account's lists arrived).
        let new_id = p["steamId"].as_str().filter(|s| !s.is_empty());
        if new_id.is_some_and(|id| merged["steamId"].as_str().is_some_and(|old| !old.is_empty() && old != id)) {
            if let Some(m) = merged.as_object_mut() {
                m.remove("devices");
                m.remove("friends");
            }
        }
        for (k, v) in p.as_object().into_iter().flatten() {
            if !v.is_null() {
                merged[k] = v.clone();
            }
        }
        self.apply_settings(&merged);
        if let Some(f) = &self.settings_file {
            let _ = crate::sys::write_atomic(f, merged.to_string());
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

    /// Is this one of the user's own PCs (Steam's cloud list)?
    fn is_trusted(&self, id: &str, pk: &[u8; 32]) -> bool {
        self.settings.lock().unwrap().trusted.get(id) == Some(pk)
    }

    /// Reserves a connection slot for an address (before any thread is spawned, so a burst of
    /// connects can't exceed the limits; review 2026-12-15).
    fn take_slot(self: &Arc<Self>, ip: IpAddr) -> Option<Slot> {
        let mut m = self.slots.lock().unwrap();
        let total: u32 = m.values().sum();
        if total >= MAX_CONNECTIONS || m.get(&ip).copied().unwrap_or(0) >= MAX_PER_IP {
            return None;
        }
        *m.entry(ip).or_insert(0) += 1;
        Some(Slot { lan: self.clone(), ip })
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

    /// The user's own PCs heard recently, for the UI (it uses no others, and a flood of made-up PCs
    /// on the network can't reach Steam's UI this way; review 2026-12-15, N2). Sorted so an unchanged
    /// list is the same text.
    pub fn peers_json(&self) -> Value {
        let peers = self.peers.lock().unwrap();
        let mut list: Vec<Value> = peers
            .values()
            .filter(|p| p.seen.elapsed() < PEER_TIMEOUT && self.level(&p.id, &p.pk, &p.steam) == Level::Me)
            .map(|p| json!({ "id": p.id, "name": p.name, "me": true, "state": p.state.clone() }))
            .collect();
        list.sort_by_key(|v| v["id"].as_str().unwrap_or("").to_string());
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
        // The PC must be the one heard on the network (its id and key), checked as soon as it
        // answers, before this PC signs anything for it.
        let ch = handshake(self, stream, true, Some((&peer.id, &peer.pk))).map_err(|e| format!("couldn't connect to {}: {e}", peer.name))?;
        Ok(ch)
    }
}

// ---- Discovery -------------------------------------------------------------------------------

fn udp_loop(lan: Arc<Lan>) {
    let mut buf = [0u8; 2048];
    // Hellos read per address in the last 10 s (a flood is dropped before it is even parsed).
    let mut rate: HashMap<IpAddr, (Instant, u32)> = HashMap::new();
    loop {
        let Ok((n, from)) = lan.udp.recv_from(&mut buf) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let ip = from.ip();
        // The port is open on every network: only the local network is listened to.
        if !is_lan_addr(&ip) {
            continue;
        }
        if rate.len() > 512 {
            rate.clear();
        }
        let r = rate.entry(ip).or_insert((Instant::now(), 0));
        if r.0.elapsed() > Duration::from_secs(10) {
            *r = (Instant::now(), 0);
        }
        r.1 += 1;
        if r.1 > MAX_HELLOS {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
        if v["w"].as_str() != Some(MAGIC) || v["v"].as_u64() != Some(PROTOCOL) {
            continue;
        }
        let (Some(id), Some(pk)) = (v["id"].as_str(), v["pk"].as_str().and_then(|s| B64.decode(s).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())) else { continue };
        if id == lan.id || device_id(&pk) != id {
            continue;
        }
        // With Steam's setting off this PC listens to nobody but the user's own PCs (it doesn't
        // announce itself either, and refuses connections).
        let me = lan.is_trusted(id, &pk);
        let mode = lan.mode();
        if mode == 0 && !me {
            continue;
        }
        let name: String = v["name"].as_str().unwrap_or("PC").chars().filter(|c| !c.is_control()).take(64).collect();
        let steam: String = v["steam"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).take(20).collect();
        // Always the fixed port: a hello can't send this PC's connections to another port.
        let addr = SocketAddr::new(ip, PORT);
        let is_new = {
            let mut peers = lan.peers.lock().unwrap();
            let existing = peers.get(id).map(|p| (p.seen.elapsed() < PEER_TIMEOUT, p.addr.ip()));
            // A PC heard recently keeps its address: a hello from another address (made up, or the same PC
            // on a second network card) only takes over after it has been silent.
            if let Some((true, old_ip)) = existing {
                if old_ip != ip {
                    continue;
                }
            }
            if existing.is_none() {
                if peers.len() >= MAX_PEERS {
                    peers.retain(|_, p| p.seen.elapsed() < PEER_TIMEOUT);
                }
                if !me {
                    let from_here = peers.values().filter(|p| p.addr.ip() == ip).count();
                    if peers.len() >= MAX_PEERS || from_here >= MAX_PEERS_PER_IP {
                        continue;
                    }
                } else if peers.len() >= MAX_PEERS {
                    // the user's own PC always gets in: the one heard longest ago that isn't one goes
                    let out = peers.values().filter(|p| !lan.is_trusted(&p.id, &p.pk)).min_by_key(|p| p.seen).map(|p| p.id.clone());
                    match out {
                        Some(k) => {
                            peers.remove(&k);
                        }
                        None => continue,
                    }
                }
            }
            let was = existing.filter(|(fresh, _)| *fresh).is_some();
            let state = peers.get(id).map(|p| p.state.clone()).unwrap_or(Value::Null);
            peers.insert(id.to_string(), Peer { id: id.to_string(), name: name.clone(), steam, pk, addr, seen: Instant::now(), state });
            !was
        };
        if is_new && mode > 0 {
            log(&format!("local network: found {name}"));
            // Answer at once so it finds this PC too, without waiting for the next broadcast.
            lan.announce(Some(SocketAddr::new(ip, PORT)));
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

/// What a hello says (after the checks every hello passes).
struct Hello {
    pk: [u8; 32],
    eph: [u8; 32],
    id: String,
    name: String,
    steam: String,
}

/// A hello frame: weener's magic and version, an ephemeral key, and a device id that is the hash of the
/// public key it carries.
fn parse_hello(bytes: &[u8]) -> Result<Hello, String> {
    let h: Value = serde_json::from_slice(bytes).map_err(|_| "bad hello")?;
    if h["w"].as_str() != Some(MAGIC) || h["v"].as_u64() != Some(PROTOCOL) {
        return Err("not weener".into());
    }
    let key = |f: &str| h[f].as_str().and_then(|x| B64.decode(x).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok()).ok_or("bad key");
    let (pk, eph) = (key("pk")?, key("eph")?);
    let id = device_id(&pk);
    if h["id"].as_str() != Some(id.as_str()) {
        return Err("id doesn't match key".into());
    }
    Ok(Hello {
        pk,
        eph,
        id,
        name: h["name"].as_str().unwrap_or("PC").chars().filter(|c| !c.is_control()).take(64).collect(),
        steam: h["steam"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).take(20).collect(),
    })
}

/// Both sides prove their key (ed25519 over the whole exchange) and agree on session keys (X25519).
/// The initiator checks the answer is from the PC it meant (`expect`: id and key, checked when its hello
/// arrives); the listener decides what the caller may do from its key (`Lan::level`). The listener
/// reads and checks the caller's hello before it sends its own (security review, 2026-12-15, N1: it
/// used to answer any bytes with this PC's name, Steam id and key), and the whole handshake has to
/// finish within `HANDSHAKE_TIME`.
fn handshake(lan: &Lan, mut s: TcpStream, initiator: bool, expect: Option<(&str, &[u8; 32])>) -> Result<Channel, String> {
    let io = |e: std::io::Error| e.to_string();
    let deadline = Instant::now() + HANDSHAKE_TIME;
    // Every step waits only for what is left of the handshake's time.
    let step = |s: &TcpStream| -> Result<(), String> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("handshake took too long".into());
        }
        s.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
        s.set_write_timeout(Some(left)).map_err(|e| e.to_string())
    };
    step(&s)?;
    s.set_nodelay(true).ok();
    let mut eph = [0u8; 32];
    getrandom::getrandom(&mut eph).map_err(|_| "no random numbers")?;
    let eph = x25519_dalek::StaticSecret::from(eph);
    let mut hello = lan.hello_json();
    hello["eph"] = json!(B64.encode(x25519_dalek::PublicKey::from(&eph).as_bytes()));
    let mine = hello.to_string().into_bytes();
    let (client, server, h) = if initiator {
        write_plain(&mut s, &mine).map_err(io)?;
        step(&s)?;
        let t = read_plain(&mut s, 4096).map_err(io)?;
        let h = parse_hello(&t)?;
        (mine.clone(), t, h)
    } else {
        let t = read_plain(&mut s, 4096).map_err(io)?;
        let h = parse_hello(&t)?;
        write_plain(&mut s, &mine).map_err(io)?;
        (t, mine.clone(), h)
    };
    if let Some((id, pk)) = expect {
        if h.id != id || &h.pk != pk {
            return Err("answered with another key".into());
        }
    }
    let (peer_pk, peer_eph, peer_id) = (h.pk, h.eph, h.id.clone());
    let mut t = sha2::Sha256::new();
    t.update(b"weener-lan-1");
    t.update((client.len() as u32).to_be_bytes());
    t.update(&client);
    t.update((server.len() as u32).to_be_bytes());
    t.update(&server);
    let transcript: [u8; 32] = t.finalize().into();
    let (my_tag, their_tag): (&[u8], &[u8]) = if initiator { (b"C", b"S") } else { (b"S", b"C") };
    let sig = lan.key.sign(&[my_tag, transcript.as_slice()].concat());
    step(&s)?;
    write_plain(&mut s, &sig.to_bytes()).map_err(io)?;
    step(&s)?;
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
    s.set_write_timeout(Some(Duration::from_secs(60))).map_err(io)?;
    Ok(Channel {
        stream: s,
        tx: ChaCha20Poly1305::new((&tx).into()),
        rx: ChaCha20Poly1305::new((&rx).into()),
        ntx: 0,
        nrx: 0,
        peer_id,
        peer_pk,
        peer_name: h.name,
        peer_steam: h.steam,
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
        // With Steam's setting off, nobody gets an answer, not even a hello (security review,
        // 2026-12-09 and 2026-12-15: it used to tell any host this PC's name, Steam id and key).
        // Neither does an address outside the local network.
        let Some(ip) = stream.peer_addr().ok().map(|a| a.ip()).filter(|ip| lan.mode() > 0 && is_lan_addr(ip)) else { continue };
        // The slot is taken here, before the thread starts, so a burst of connects can't pass the limit.
        let Some(slot) = lan.take_slot(ip) else { continue };
        let (lan, state) = (lan.clone(), state.clone());
        std::thread::spawn(move || {
            let _slot = slot;
            match handshake(&lan, stream, false, None) {
                Ok(ch) => {
                    // Only a PC that may do something here keeps its slot: the user's own PCs, and
                    // PCs Steam's setting lets copy game files. Anyone else is let go at once.
                    let level = lan.level(&ch.peer_id, &ch.peer_pk, &ch.peer_steam);
                    if level == Level::Me || lan.may_send_to(&level) {
                        serve(&lan, &state, ch);
                    } else {
                        log_once(&format!("local network: refused {} ({ip}): not allowed here", ch.peer_name));
                    }
                }
                // A connection that closes before saying anything (a port check) isn't worth a line.
                Err(e) if e.contains("fill whole buffer") => {}
                Err(e) => log_once(&format!("local network: refused a connection from {ip}: {e}")),
            }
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
    let shortcuts: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(Value::Null);
    let games: Vec<Value> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["owners"].as_array().is_some_and(|o| !o.is_empty()))
        .map(|g| {
            let app = g["appName"].as_str().unwrap_or("");
            json!({ "appName": app, "installed": g["installed"].is_object(), "version": g["installed"]["version"], "appId": shortcuts[app]["appId"], "owners": g["owners"] })
        })
        .collect();
    let uploads: Vec<Upload> = lan.uploads.lock().unwrap().values().cloned().collect();
    // The Epic accounts signed in here (another PC's "Stream from <this PC>" asks which one plays)
    let nicks = crate::accounts::nicknames(&state.data_dir);
    let accounts: Vec<Value> = state
        .accounts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .list
        .iter()
        .map(|a| json!({ "id": a.id, "displayName": crate::accounts::shown_name(&nicks, &a.id, &a.display_name), "active": a.active }))
        .collect();
    json!({ "name": lan.name, "jobs": crate::jobs::snapshot(state)["jobs"], "games": games, "uploads": uploads, "mode": lan.mode(), "accounts": accounts })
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
        // Streamed from another of the user's PCs, which asked which Epic account plays: that one
        // becomes active here and the launcher doesn't ask again (user, 2026-12-15: "can you make it
        // show locally in the pc that's about to stream").
        "streamAccount" => {
            // (no account: that PC's own setting is off; this one plays as it would and doesn't ask)
            let id = p["extra"].as_str().unwrap_or("");
            if !id.is_empty() {
                let here = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().map(|a| (a.id.clone(), a.active)).find(|(a, _)| a == id);
                let Some((_, active)) = here else { return Err("account not signed in here".into()) };
                if !active {
                    crate::rpc::call_local(state, "accounts.setActive", &json!({ "id": id }))?;
                }
            }
            crate::rpc::call_local(state, "launch.asked", &json!({ "appName": app }))?;
            Some(())
        }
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

/// An installed game's folder, build, and the files of that build as legendary lists them
/// (`{ filename, sha_hash, file_size, install_tags }`), from the account's own copy of its manifest.
pub fn installed_files(state: &State, cfg: &Path, app: &str) -> Result<(PathBuf, String, Value), String> {
    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no install list")?;
    let (Some(version), Some(root)) = (installed[app]["version"].as_str(), installed[app]["install_path"].as_str()) else { return Err("not installed".into()) };
    let named = |n: String| cfg.join("manifests").join(format!("{}.manifest", clean_filename(&n)));
    let manifest = [named(format!("{app}_Windows_{version}")), named(format!("{app}_{version}"))].into_iter().find(|m| m.exists()).ok_or("no file list for the installed build")?;
    let list = state.legendary.json(cfg, &["list-files", app, "--json", "--manifest", &manifest.to_string_lossy()])?;
    Ok((PathBuf::from(root), version.to_string(), list))
}

/// The files of an app's installed build, else of the one Epic has now: name → (sha1, size).
pub fn files_of(state: &State, cfg: &Path, app: &str) -> Option<HashMap<String, (String, u64)>> {
    installed_files(state, cfg, app).map(|(_, _, l)| l).or_else(|_| list_raw(state, cfg, app, None, false)).ok().map(|l| as_map(&l)).filter(|m| !m.is_empty())
}

/// A build's files from legendary (`list-files --json`): the installed build's (`manifest`), or the
/// newest on Epic's servers (`latest`).
fn list_files(state: &State, cfg: &Path, app: &str, manifest: Option<&Path>, latest: bool) -> Result<HashMap<String, (String, u64)>, String> {
    Ok(as_map(&list_raw(state, cfg, app, manifest, latest)?))
}

fn as_map(v: &Value) -> HashMap<String, (String, u64)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["filename"].as_str()?.to_string(), (f["sha_hash"].as_str()?.to_ascii_lowercase(), f["file_size"].as_u64()?))))
        .collect()
}

fn list_raw(state: &State, cfg: &Path, app: &str, manifest: Option<&Path>, latest: bool) -> Result<Value, String> {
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
    serde_json::from_str(&out.stdout).map_err(|_| "couldn't read the game's file list".to_string())
}

// ---- Receiving: copying a build's files before legendary runs --------------------------------

/// legendary's resume file for a game: `sha1:filename` lines it skips (see the module comment).
pub fn resume_file(cfg: &Path, app: &str) -> PathBuf {
    cfg.join("tmp").join(clean_filename(&format!("{app}.resume")))
}

/// Bytes of a game an earlier install finished in a library's Epic folder (`epic`), which legendary skips
/// when it goes on: the files of its resume list that are there. Steam's window asked for room for the
/// whole game again (2027-01-01: 19 of 47 GB done, 43 free, "not enough space").
pub fn finished_bytes(cfg: &Path, app: &str, epic: &Path) -> u64 {
    let Ok(list) = std::fs::read_to_string(resume_file(cfg, app)) else { return 0 };
    let meta: Value = std::fs::read_to_string(cfg.join("metadata").join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let Some(folder) = meta["metadata"]["customAttributes"]["FolderName"]["value"].as_str().and_then(crate::libscan::safe_dir_name) else { return 0 };
    let root = epic.join(folder);
    let files: HashSet<&str> = list.lines().filter_map(|l| l.trim().split_once(':').map(|(_, f)| f)).collect();
    files.into_iter().filter_map(|f| safe_join(&root, f)).filter_map(|p| std::fs::metadata(p).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

#[cfg(test)]
mod finished_tests {
    #[test]
    fn counts_what_an_earlier_install_finished() {
        let d = std::env::temp_dir().join(format!("weener-finished-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in ["cfg/tmp", "cfg/metadata", "epic/Game/A", "other"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        let (cfg, epic) = (d.join("cfg"), d.join("epic"));
        std::fs::write(cfg.join("metadata/App.json"), r#"{"metadata":{"customAttributes":{"FolderName":{"value":"Game"}}}}"#).unwrap();
        std::fs::write(epic.join("Game/A/one"), vec![0; 300]).unwrap();
        std::fs::write(epic.join("Game/two"), vec![0; 50]).unwrap();
        std::fs::write(epic.join("Game/unfinished"), vec![0; 999]).unwrap();
        std::fs::write(epic.join("outside"), vec![0; 999]).unwrap();
        assert_eq!(super::finished_bytes(&cfg, "App", &epic), 0); // no earlier install
        std::fs::write(super::resume_file(&cfg, "App"), "aa:A/one\nbb:two\nbb:two\ncc:gone\ndd:../outside\n").unwrap();
        assert_eq!(super::finished_bytes(&cfg, "App", &epic), 350); // each once, only what is there
        assert_eq!(super::finished_bytes(&cfg, "App", &d.join("other")), 0); // another library has nothing
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// What an install or update still needs: where it goes, legendary's resume file, and (file, sha1, size).
struct Needed {
    dir: PathBuf,
    rf: PathBuf,
    files: Vec<(String, String, u64)>,
}

/// `changed`: an update's changed files too, not only the ones new in the build.
fn needed(state: &State, cfg: &Path, app: &str, update: bool, base_path: Option<&str>, changed: bool) -> Result<Needed, String> {
    // The build to install, and (an update) the build installed now.
    let mut target = list_raw(state, cfg, app, None, update)?;
    // (of a game installed in parts only the chosen ones: legendary deletes the others again)
    if let (Some(tags), Some(files)) = (crate::sdl::chosen_tags(cfg, app), target.as_array_mut()) {
        files.retain(|f| crate::sdl::wanted(f, &tags));
    }
    let target = as_map(&target);
    let lib = crate::rpc::read_library(state);
    let game = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).cloned().unwrap_or(Value::Null);
    let dir = if update {
        PathBuf::from(game["installed"]["path"].as_str().ok_or("not installed")?)
    } else {
        let folder = std::fs::read_to_string(cfg.join("metadata").join(format!("{app}.json")))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|m| m["metadata"]["customAttributes"]["FolderName"]["value"].as_str().map(str::to_string));
        Path::new(base_path.ok_or("no library folder")?).join(folder.ok_or("no folder name in its metadata")?)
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
        return Err("couldn't read the installed build's files; updating from Epic".into());
    }
    let mut files: Vec<(String, String, u64)> = target.into_iter().filter(|(f, (sha, _))| old.get(f).is_none_or(|o| changed && o.0 != *sha) && !done.contains(f)).map(|(f, (sha, size))| (f, sha, size)).collect();
    files.sort();
    Ok(Needed { dir, rf, files })
}

/// legendary stops at "Download size is 0" without recording the install (a new install then fails, an
/// update never records its version): when everything it needs is there, the smallest file is left for
/// legendary to download, so it finishes its own way.
fn leave_one(plan: &mut Vec<(String, String, u64)>, needed: usize) {
    if plan.len() == needed {
        if let Some(i) = plan.iter().enumerate().filter(|(_, p)| p.2 > 0).min_by_key(|(_, p)| p.2).map(|(i, _)| i) {
            plan.remove(i);
        }
    }
}

/// The build is already on this PC, kept by the program that shares games between its people (shared.rs;
/// user, 2027-01-01: "remember the game files need to share"): every new or changed file is taken from there
/// before legendary runs, sharing its disk space where the drive can. They are checked with everything else
/// the job wrote (`check_written`). True when files were taken.
pub fn take_from_stage(state: &Arc<State>, job_id: u64, app: &str, cfg: &Path, update: bool, base_path: Option<&str>) -> bool {
    let Some((stage, device)) = crate::shared::stage_of(state, app) else { return false };
    let Needed { dir, rf, files } = match needed(state, cfg, app, update, base_path, true) {
        Ok(n) => n,
        Err(e) => {
            log(&format!("{app}: this PC's copy of the build isn't used: {e}"));
            return false;
        }
    };
    let mut plan: Vec<(String, String, u64)> = files.iter().filter(|(f, _, size)| safe_join(&stage, f).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.is_file() && m.len() == *size)).cloned().collect();
    leave_one(&mut plan, files.len());
    if plan.is_empty() {
        return false;
    }
    let total: u64 = plan.iter().map(|p| p.2).sum();
    crate::jobs::with_job(state, job_id, |j| (j.lan_peer = Some(device), j.total_bytes = total, j.downloaded_bytes = 0, j.written_bytes = 0, j.percent = 0.0));
    crate::jobs::publish(state);
    let free = || crate::space::free(state, &dir);
    let mut shown = Instant::now();
    let taken = take_files(&stage, &dir, &rf, &plan, &free, &mut |done| {
        if shown.elapsed() >= Duration::from_millis(500) {
            shown = Instant::now();
            crate::jobs::with_job(state, job_id, |j| (j.downloaded_bytes = done, j.written_bytes = done, j.percent = (done as f64 * 100.0 / total.max(1) as f64).min(99.9)));
            crate::jobs::publish_progress(state);
        }
        crate::jobs::with_job(state, job_id, |j| j.state == "running").unwrap_or(false)
    });
    log(&format!(
        "{app}: {} of {} files ({} MB) taken from this PC's copy of the build, {} sharing its disk space{}",
        taken.files,
        files.len(),
        taken.bytes / 1_000_000,
        taken.shared,
        taken.stopped.map(|e| format!("; stopped: {e}")).unwrap_or_default()
    ));
    crate::jobs::with_job(state, job_id, |j| {
        j.lan_peer = None;
        j.lan_bytes = j.lan_bytes.saturating_add(taken.bytes);
        (j.downloaded_bytes, j.written_bytes, j.percent) = (0, 0, 0.0);
    });
    crate::jobs::publish(state);
    taken.files > 0
}

#[derive(Default, Debug)]
struct Taken {
    files: usize,
    bytes: u64,
    /// Of them, the files that share their disk space with the stage's.
    shared: usize,
    stopped: Option<String>,
}

/// `go_on(bytes so far)`: false stops between two files.
fn take_files(stage: &Path, dir: &Path, rf: &Path, plan: &[(String, String, u64)], free: &dyn Fn() -> u64, go_on: &mut dyn FnMut(u64) -> bool) -> Taken {
    let mut t = Taken::default();
    let _ = std::fs::create_dir_all(rf.parent().unwrap_or(dir));
    let mut resume = match std::fs::OpenOptions::new().create(true).append(true).open(rf) {
        Ok(f) => f,
        Err(e) => return Taken { stopped: Some(format!("can't write legendary's resume file: {e}")), ..t },
    };
    for (file, sha, size) in plan {
        if !go_on(t.bytes) {
            break;
        }
        let (Some(src), Some(dest)) = (safe_join(stage, file), dest_path(dir, file)) else { continue };
        let tmp = dest.with_file_name(format!("{}.weenerlan", dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        let r = (|| -> Result<bool, String> {
            std::fs::create_dir_all(dest.parent().unwrap_or(dir)).map_err(|e| e.to_string())?;
            let shares = clone_file(&src, &tmp);
            if !shares {
                if free() < size.saturating_add(crate::space::HEADROOM) {
                    return Err("not enough space for a copy".into());
                }
                std::fs::copy(&src, &tmp).map_err(|e| e.to_string())?;
            }
            if std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0) != *size {
                return Err(format!("{file} changed while it was copied"));
            }
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
            // Recorded for legendary right away; a file it can't record is removed (legendary would
            // otherwise patch the new file as the old build's).
            writeln!(resume, "{sha}:{file}").map_err(|e| {
                let _ = std::fs::remove_file(&dest);
                format!("couldn't record it in legendary's resume file: {e}")
            })?;
            Ok(shares)
        })();
        match r {
            Ok(shares) => {
                t.files += 1;
                t.bytes += size;
                t.shared += usize::from(shares);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                t.stopped = Some(e);
                break;
            }
        }
    }
    t
}

/// A copy that shares its disk space with `src` (btrfs, XFS…) until one of them changes; false where the
/// drive can't, or the two aren't on the same one.
fn clone_file(src: &Path, dest: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const FICLONE: u32 = 0x4004_9409;
        let (Ok(from), Ok(to)) = (std::fs::File::open(src), std::fs::File::create(dest)) else { return false };
        // SAFETY: both descriptors are open for the whole call, which takes no pointers.
        return unsafe { libc::ioctl(to.as_raw_fd(), FICLONE as _, from.as_raw_fd()) } == 0;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (src, dest);
        false
    }
}

#[cfg(test)]
mod stage_tests {
    use super::*;

    /// By hand on a drive that can share space: WEENER_STAGE_DIR = a folder on it.
    #[test]
    fn a_build_on_this_pc_is_taken_file_by_file() {
        let base = std::env::var("WEENER_STAGE_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let d = base.join(format!("weener-stage-{}", std::process::id()));
        let (stage, game, rf) = (d.join("stage"), d.join("Game"), d.join("tmp/Game.resume"));
        std::fs::create_dir_all(stage.join("Content")).unwrap();
        std::fs::create_dir_all(&game).unwrap();
        let big = vec![7u8; 300_000];
        std::fs::write(stage.join("Content/new.pak"), &big).unwrap();
        std::fs::write(stage.join("changed.pak"), b"new build").unwrap();
        std::fs::write(stage.join("odd.pak"), b"longer than listed").unwrap();
        std::fs::write(d.join("outside"), b"123").unwrap();
        std::fs::write(game.join("changed.pak"), b"old").unwrap();
        std::fs::write(game.join("save.sav"), b"mine").unwrap();
        let p = |f: &str, s: u64| (f.to_string(), format!("sha-{f}"), s);
        let lots = || u64::MAX;
        let t = take_files(&stage, &game, &rf, &[p("../outside", 3), p("Content/new.pak", 300_000), p("changed.pak", 9)], &lots, &mut |_| true);
        assert_eq!((t.files, t.bytes, &t.stopped), (2, 300_009, &None));
        assert_eq!(t.shared, if std::env::var_os("WEENER_STAGE_DIR").is_some() { 2 } else { t.shared });
        assert_eq!(std::fs::read(game.join("Content/new.pak")).unwrap(), big);
        assert_eq!(std::fs::read(game.join("changed.pak")).unwrap(), b"new build");
        assert_eq!(std::fs::read(game.join("save.sav")).unwrap(), b"mine");
        assert_eq!(std::fs::read_to_string(&rf).unwrap(), "sha-Content/new.pak:Content/new.pak\nsha-changed.pak:changed.pak\n");
        // what is written later goes into the person's own copy only
        std::fs::write(game.join("changed.pak"), b"patched!!").unwrap();
        assert_eq!(std::fs::read(stage.join("changed.pak")).unwrap(), b"new build");
        // a file of another size than Epic's stops it and leaves the old one
        std::fs::write(game.join("odd.pak"), b"old").unwrap();
        let t = take_files(&stage, &game, &rf, &[p("odd.pak", 4)], &lots, &mut |_| true);
        assert!(t.files == 0 && t.stopped.is_some());
        assert_eq!(std::fs::read(game.join("odd.pak")).unwrap(), b"old");
        assert!(!game.join("odd.pak.weenerlan").exists());
        // paused: nothing more is taken; no space where it has to be a real copy
        assert_eq!(take_files(&stage, &game, &rf, &[p("changed.pak", 9)], &lots, &mut |_| false).files, 0);
        let t = take_files(&stage, &game, &rf, &[p("changed.pak", 9)], &|| 10, &mut |_| true);
        assert_eq!(t.files, t.shared);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_file_is_left_for_legendary() {
        let p = |f: &str, s: u64| (f.to_string(), String::new(), s);
        let mut all = vec![p("a", 5), p("empty", 0), p("b", 2)];
        leave_one(&mut all, 3);
        assert_eq!(all, [p("a", 5), p("empty", 0)]);
        leave_one(&mut all, 3);
        assert_eq!(all.len(), 2);
    }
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
    // An update copies only files that are new in the build: legendary patches a changed file chunk by
    // chunk, downloading far less than the whole file (a Fortnite update changed 309 files, 130 GB, 2026-12-09).
    let Needed { dir, rf, files: needed } = match needed(state, cfg, app, update, base_path, false) {
        Ok(n) => n,
        Err(e) => return log(&format!("local network: {app}: {e}")),
    };
    if needed.is_empty() {
        return;
    }
    // Nothing is copied that the drive can't hold (user, 2026-12-13: copies from another PC
    // never checked free space): an install needs all of what's left of the build, an update at
    // least its new files. Then legendary's own check gives Steam's "Not enough free disk space".
    let need: u64 = needed.iter().map(|(_, _, size)| *size).sum();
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
        let mut plan: Vec<(String, String, u64)> = needed.iter().filter(|(f, sha, _)| theirs.get(f.as_str()).is_some_and(|s| s.eq_ignore_ascii_case(sha))).cloned().collect();
        leave_one(&mut plan, needed.len());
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
            let file_start = Instant::now();
            // Received into a temporary file, removed whatever goes wrong.
            let received = (|| -> Result<(), String> {
            let mut out = std::io::BufWriter::with_capacity(CHUNK, std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
            loop {
                let (k, b) = ch.recv().map_err(|e| e.to_string())?;
                match k {
                    K_DATA => {
                        // A sender can't stall an install with empty frames or a trickle (review 2026-12-15):
                        // data has to keep coming, at least 16 KB/s after the first 30 s of a file.
                        if b.is_empty() {
                            return Err("empty data frame".into());
                        }
                        let el = file_start.elapsed().as_secs();
                        if el > 30 && n < el * 16 * 1024 {
                            return Err("the other PC is sending too slowly".into());
                        }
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
                            crate::jobs::publish_progress(state);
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
        // counted in the job's total and done bytes from here on, like Steam's own local transfers
        j.lan_bytes = j.lan_bytes.saturating_add(got);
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
    fn only_the_local_network_is_listened_to() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for ok in ["192.168.1.5", "10.0.0.2", "172.16.4.4", "169.254.1.1", "127.0.0.1", "100.100.1.1", "fe80::1", "fd12::1", "::ffff:192.168.0.4"] {
            assert!(is_lan_addr(&ip(ok)), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_lan_addr(&ip(no)), "{no}");
        }
    }

    #[test]
    fn hellos_are_checked_before_anything_is_answered() {
        let lan = Arc::new(Lan {
            key: SigningKey::from_bytes(&[3; 32]),
            id: device_id(&SigningKey::from_bytes(&[3; 32]).verifying_key().to_bytes()),
            name: "secret-name".into(),
            settings: Mutex::new(Settings::default()),
            peers: Mutex::new(HashMap::new()),
            udp: UdpSocket::bind("127.0.0.1:0").unwrap(),
            conns: Mutex::new(HashMap::new()),
            uploads: Mutex::new(HashMap::new()),
            lists: Mutex::new(HashMap::new()),
            stop_transfer: AtomicBool::new(false),
            slots: Mutex::new(HashMap::new()),
            settings_file: None,
        });
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let lan2 = lan.clone();
        let srv = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            handshake(&lan2, s, false, None).err()
        });
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write_plain(&mut c, b"{}").unwrap();
        // nothing comes back (no name, no Steam id, no key): the connection just ends
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        assert!(got.is_empty(), "answered a stranger: {}", String::from_utf8_lossy(&got));
        assert!(srv.join().unwrap().is_some());
    }

    #[test]
    fn connection_slots_are_limited_and_given_back() {
        let lan = Arc::new(Lan {
            key: SigningKey::from_bytes(&[4; 32]),
            id: "x".into(),
            name: "x".into(),
            settings: Mutex::new(Settings::default()),
            peers: Mutex::new(HashMap::new()),
            udp: UdpSocket::bind("127.0.0.1:0").unwrap(),
            conns: Mutex::new(HashMap::new()),
            uploads: Mutex::new(HashMap::new()),
            lists: Mutex::new(HashMap::new()),
            stop_transfer: AtomicBool::new(false),
            slots: Mutex::new(HashMap::new()),
            settings_file: None,
        });
        let a: IpAddr = "192.168.0.2".parse().unwrap();
        let held: Vec<_> = (0..MAX_PER_IP).map(|_| lan.take_slot(a).expect("slot")).collect();
        assert!(lan.take_slot(a).is_none());
        drop(held);
        assert!(lan.take_slot(a).is_some());
        // all of them used by different addresses
        let held: Vec<_> = (0..MAX_CONNECTIONS).map(|i| lan.take_slot(format!("10.0.0.{}", i + 1).parse().unwrap()).expect("slot")).collect();
        assert!(lan.take_slot("10.0.1.1".parse().unwrap()).is_none());
        drop(held);
        assert!(lan.slots.lock().unwrap().is_empty());
    }

    #[test]
    fn addon_skips_files_its_game_wrote() {
        let m = |v: &[(&str, &str, u64)]| v.iter().map(|(f, s, n)| (f.to_string(), (s.to_string(), *n))).collect::<HashMap<_, _>>();
        let game = m(&[("Paks/p60.ucas", "aa", 10), ("Paks/p60.utoc", "bb", 5), ("Paks/p1.pak", "cc", 7)]);
        // same file same contents → skipped; same path other contents → downloaded; the add-on's own
        // file → downloaded; a shared file missing on disk → downloaded
        let addon = m(&[("Paks/p60.ucas", "aa", 10), ("Paks/p60.utoc", "b2", 5), ("Paks/own.pak", "dd", 3), ("Paks/p1.pak", "cc", 7)]);
        assert_eq!(shared_lines(&game, &addon, |f, _| f != "Paks/p1.pak"), vec!["aa:Paks/p60.ucas".to_string()]);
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
            slots: Mutex::new(HashMap::new()),
            settings_file: None,
        };
        let (a, b) = (Arc::new(mk("a")), Arc::new(mk("b")));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let b2 = b.clone();
        let srv = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ch = handshake(&b2, s, false, None).unwrap();
            let v = ch.recv_json().unwrap();
            ch.send_json(&json!({ "echo": v })).unwrap();
            ch.send(K_DATA, &vec![7u8; 3 << 20]).unwrap();
            ch.peer_id.clone()
        });
        let mut ch = handshake(&a, TcpStream::connect(addr).unwrap(), true, Some((&b.id, &b.key.verifying_key().to_bytes()))).unwrap();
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
                    crate::jobs::publish_progress(state);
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

/// An add-on installed in its game's folder whose files the game's own build also lists (Fortnite's
/// LEGO add-on: 8 pakchunk60 files, 8.4 GB, identical in both): the game's update has just written
/// them, so the add-on's update must not touch them. legendary would patch them as if they were
/// still the add-on's old build, reading old pieces out of files that are already new, and break
/// them (2026-12-17: Fortnite 44.10, 5 damaged files after the add-on's update, repaired by
/// downloading them again; user: "it got stuck at 99%", "after it literally just verified files").
/// They go into the add-on's resume list, which legendary skips (it trusts only lines whose hash is
/// the new build's), and the check after the job still reads them against both builds.
pub fn skip_shared_with_game(state: &State, cfg: &Path, game: &str, addon: &str) {
    let Some(installed) = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    let (g, a) = (&installed[game], &installed[addon]);
    let (Some(version), Some(root)) = (g["version"].as_str(), g["install_path"].as_str()) else { return };
    // (an add-on not installed yet goes into the game's folder too)
    if a.is_object() && a["install_path"].as_str() != Some(root) {
        return;
    }
    let root = PathBuf::from(root);
    let manifest = cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{game}_Windows_{version}"))));
    let manifest = if manifest.exists() { manifest } else { cfg.join("manifests").join(format!("{}.manifest", clean_filename(&format!("{game}_{version}")))) };
    let Ok(game_files) = list_files(state, cfg, game, Some(&manifest), false) else { return };
    let addon_files = match list_files(state, cfg, addon, None, true) {
        Ok(f) => f,
        Err(e) => return log(&format!("{addon}: couldn't read the add-on's new build: {e}")),
    };
    let lines = shared_lines(&game_files, &addon_files, |f, size| safe_join(&root, f).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.len() == size));
    if lines.is_empty() {
        return;
    }
    let rf = resume_file(cfg, addon);
    if let Some(dir) = rf.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut text = std::fs::read_to_string(&rf).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let n = lines.len();
    for l in lines {
        text.push_str(&l);
        text.push('\n');
    }
    match std::fs::write(&rf, text) {
        Ok(()) => log(&format!("{addon}: {n} file(s) shared with {game}, already written by its update; not downloaded again")),
        Err(e) => log(&format!("{addon}: couldn't note the files shared with {game}: {e}")),
    }
}

/// What each add-on brings that its game doesn't (bytes on disk; a game not installed yet): only those
/// with something. An add-on or game whose list can't be read counts as nothing.
pub fn beyond_game(state: &State, cfg: &Path, game: &str, addons: &[String]) -> Vec<(String, u64)> {
    let Ok(g) = list_files(state, cfg, game, None, true) else { return Vec::new() };
    addons.iter().filter_map(|a| Some((a.clone(), only_in_addon(&g, &list_files(state, cfg, a, None, true).ok()?)))).filter(|(_, n)| *n > 0).collect()
}

fn only_in_addon(game: &HashMap<String, (String, u64)>, addon: &HashMap<String, (String, u64)>) -> u64 {
    addon.iter().filter(|(f, v)| game.get(*f) != Some(*v)).map(|(_, (_, size))| *size).sum()
}

#[cfg(test)]
mod beyond_tests {
    #[test]
    fn counts_only_what_the_game_lacks() {
        let l = |v: &[(&str, &str, u64)]| v.iter().map(|(f, h, n)| (f.to_string(), (h.to_string(), *n))).collect::<std::collections::HashMap<_, _>>();
        let game = l(&[("a", "1", 10), ("b", "2", 20)]);
        assert_eq!(super::only_in_addon(&game, &l(&[("a", "1", 10), ("b", "2", 20)])), 0); // Fortnite's LEGO content
        assert_eq!(super::only_in_addon(&game, &l(&[("a", "1", 10), ("b", "x", 21), ("c", "3", 300)])), 321);
    }
}

/// Whether everything an add-on brings is already there with its game, file for file (Fortnite's LEGO
/// and Save the World content: 13 GB that were downloaded a second time at install).
pub fn all_in_game(state: &State, cfg: &Path, game: &str, addon: &str) -> bool {
    let Some(installed) = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return false };
    let Some(root) = installed[game]["install_path"].as_str().map(PathBuf::from) else { return false };
    let (Ok(g), Ok(a)) = (list_files(state, cfg, game, None, false), list_files(state, cfg, addon, None, true)) else { return false };
    !a.is_empty() && shared_lines(&g, &a, |f, size| safe_join(&root, f).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.len() == size)).len() == a.len()
}

/// legendary resume lines (`sha1:path`) for the add-on's files that its game's build has with the
/// same contents and that are on disk at their size.
fn shared_lines(game: &HashMap<String, (String, u64)>, addon: &HashMap<String, (String, u64)>, on_disk: impl Fn(&str, u64) -> bool) -> Vec<String> {
    let mut v: Vec<String> = addon.iter().filter(|(f, (sha, size))| game.get(*f) == Some(&(sha.clone(), *size)) && on_disk(f, *size)).map(|(f, (sha, _))| format!("{sha}:{f}")).collect();
    v.sort();
    v
}
