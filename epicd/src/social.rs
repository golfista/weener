//! Epic friends, their online status / current game, and chat (user, 2026-12-08: "i want epics
//! chat to work and what an user is playing right now too").
//!
//! The friends list comes from Epic's friends service; presence and chat from Epic's XMPP
//! service over a WebSocket, the way the Epic Games Launcher connects (RFC 7395 framing, SASL
//! PLAIN with the account's own legendary login, a launcher resource). While connected, the
//! account shows as online to its Epic friends, as with the Epic Games Launcher open.
//! The UI reads `social.state` and gets `social.presence` / `social.message` events.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::log;
use crate::state::State;

const XMPP_URL: &str = "wss://xmpp-service-prod.ol.epicgames.com//";
const DOMAIN: &str = "prod.ol.epicgames.com";
const FRIENDS: &str = "https://friends-public-service-prod.ol.epicgames.com/friends/api/v1";
const ACCOUNTS: &str = "https://account-public-service-prod.ol.epicgames.com/account/api/public/account";

#[derive(Default)]
struct Shared {
    connected: bool,
    me: String,
    /// friend id → display name
    names: HashMap<String, String>,
    /// friend id → (resource → presence)
    presence: HashMap<String, HashMap<String, Value>>,
    /// friend id → recent messages `{ from, text, at }`
    history: HashMap<String, Vec<Value>>,
    outgoing: Option<Sender<String>>,
    /// EOS (eos.rs): connected, and each friend's latest presence payload.
    eos_connected: bool,
    /// friend id → Fortnite outfit id (their Epic picture)
    avatars: HashMap<String, String>,
    /// friend id → your nickname for them / their own username
    aliases: HashMap<String, String>,
    originals: HashMap<String, String>,
    /// accounts you blocked on Epic
    blocked: Vec<String>,
    /// friend requests to you / from you: [{ id, name, links }]
    incoming: Vec<Value>,
    sent_requests: Vec<Value>,
    /// our current Epic party (or Null)
    party: Value,
    /// our own account playing on another device (or Null)
    me_elsewhere: Value,
    /// Our own account's presence, merged from its updates (Epic sends them as per-namespace
    /// deltas, like friends'; own samples 2026-12-14: one update with only `_`, the next with only
    /// Fortnite's entry), with the account it belongs to.
    me_presence: Option<(String, Value)>,
    /// The party check's own answer, kept apart from the presence one (2026-12-10: two writers of
    /// one value took turns, and weener removed and republished its status in a loop).
    party_elsewhere: Value,
    /// friend id → [{type, name}] linked platforms
    links: HashMap<String, Value>,
    eos: HashMap<String, Value>,
    /// When each friend's EOS presence last arrived (to tell, after a reconnect, who Epic confirmed).
    eos_at: HashMap<String, Instant>,
    /// The account the EOS presence above belongs to (cleared when another account connects).
    eos_me: String,
    /// friend id → when they were last online (unix seconds; Epic's last-online, then presence)
    last_online: HashMap<String, u64>,
    /// The account those times belong to (replaced, not merged, when another account loads them).
    last_online_me: String,
}

/// Steam's offline mode (from the UI): Epic's connections stay down while it is on.
static OFFLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_offline(v: bool) {
    // (the UI repeats it every minute: logged only when it changes)
    if OFFLINE.swap(v, std::sync::atomic::Ordering::SeqCst) == v {
        return;
    }
    log(&format!("social: Steam is {}", if v { "offline: Epic goes offline too" } else { "online" }));
}
/// Steam's away state (from the UI): published as "Away - In Steam".
static AWAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_away(v: bool) -> bool {
    AWAY.swap(v, std::sync::atomic::Ordering::SeqCst) != v
}
/// Away: Steam shows you away, or you chose Away in the Epic window's status menu.
pub fn away() -> bool {
    AWAY.load(std::sync::atomic::Ordering::SeqCst) || epic_status() == 3 || epic_status() == 4
}
/// The status chosen in the Epic window's status menu (Steam's numbers: 1 Online, 3 Away,
/// 7 Invisible, 0 Offline). Kept apart from Steam's offline mode and Steam's away (2026-12-09:
/// Invisible and Offline did nothing; they shared Steam's offline-mode switch).
static EPIC_STATUS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
pub fn set_epic_status(st: i64) {
    EPIC_STATUS.store(st, std::sync::atomic::Ordering::SeqCst);
    log(&format!("social: Epic status chosen: {}", match st { 0 => "offline", 3 | 4 => "away", 7 => "invisible", _ => "online" }));
}
pub fn epic_status() -> i64 {
    EPIC_STATUS.load(std::sync::atomic::Ordering::SeqCst)
}
/// Invisible: connected (chat, friends' status) but your status removed, so you look offline.
pub fn invisible() -> bool {
    epic_status() == 7
}
/// The Steam game being played (from the UI), "" when none.
static STEAM_GAME: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn set_steam_game(name: &str) {
    *STEAM_GAME.lock().unwrap() = name.to_string();
}
pub fn steam_game() -> String {
    STEAM_GAME.lock().unwrap().clone()
}
/// Epic's own Do Not Disturb (the Epic window's checkbox; separate from Steam's).
static DND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_dnd(v: bool) {
    DND.store(v, std::sync::atomic::Ordering::SeqCst);
}
pub fn dnd() -> bool {
    DND.load(std::sync::atomic::Ordering::SeqCst)
}
/// Disconnected from Epic: Steam's offline mode, or Offline chosen in the Epic window.
pub fn offline() -> bool {
    OFFLINE.load(std::sync::atomic::Ordering::SeqCst) || epic_status() == 0
}

/// weener's own EOS connection id (its presence entry is skipped when reading our own account).
static OWN_CONN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn set_own_conn(c: &str) {
    *OWN_CONN.lock().unwrap() = c.to_string();
}

/// Your current Epic party's id, if you're in one.
pub fn current_party_id() -> Option<String> {
    shared().lock().unwrap().party["id"].as_str().map(str::to_string)
}

/// Our current Epic party ({ id, members: [{ id, name, me, platform }] } or Null); the UI hears
/// "social.party" when it changes.
pub fn set_party(v: Value) {
    let mut s = shared().lock().unwrap();
    let mut v = v;
    if v.is_object() {
        for m in v["members"].as_array_mut().into_iter().flatten() {
        let id = m["id"].as_str().unwrap_or("").to_string();
        m["name"] = json!(s.names.get(&id).cloned());
        }
    }
    if s.party == v {
        return;
    }
    s.party = v.clone();
    drop(s);
    if let Some(st) = STATE.get() {
        st.emit("social.party", v);
    }
}

/// This account's live sessions that aren't weener's (connection ids, from its own presence).
pub static LIVE_OTHER_CONNS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// From the party check: our account in a party on another device (or Null).
pub fn set_party_elsewhere(v: Value) {
    let mut s = shared().lock().unwrap();
    if s.party_elsewhere == v {
        return;
    }
    let before = elsewhere(&s);
    s.party_elsewhere = v;
    let now_v = elsewhere(&s);
    drop(s);
    if before != now_v {
        if let Some(st) = STATE.get() {
            st.emit("social.me", now_v);
        }
    }
}

/// Where your account plays elsewhere: the presence answer, else the party check's.
fn elsewhere(s: &Shared) -> Value {
    if s.me_elsewhere.is_null() { s.party_elsewhere.clone() } else { s.me_elsewhere.clone() }
}

/// Our account plays on another device right now (weener then publishes nothing over it).
pub fn is_playing_elsewhere() -> bool {
    !elsewhere(&shared().lock().unwrap()).is_null()
}

/// Debugging (2026-12-09): a friend's raw EOS presence payload as Epic sent it.
pub fn raw_presence(id: &str) -> Value {
    shared().lock().unwrap().eos.get(id).cloned().unwrap_or(Value::Null)
}

/// How many friends have no picture yet (eos.rs refreshes pictures sooner then).
pub fn friends_without_avatar() -> usize {
    let s = shared().lock().unwrap();
    s.names.keys().filter(|id| !s.avatars.contains_key(*id)).count()
}

pub fn friend_ids() -> Vec<String> {
    shared().lock().unwrap().names.keys().cloned().collect()
}

pub fn set_avatars(m: serde_json::Map<String, Value>) {
    let mut s = shared().lock().unwrap();
    for (k, v) in m {
        if let Some(v) = v.as_str() {
            s.avatars.insert(k, v.to_string());
        }
    }
    log(&format!("social: {} friends' pictures", s.avatars.len()));
    // Kept on disk with the friends list: the outfits come with the Epic sign-in chain, which a
    // restart skips while its token lasts (friends showed "?" after a restart, 2026-12-09).
    let _ = crate::sys::write_atomic(data_dir().join("social-avatars.json"), serde_json::to_string(&s.avatars).unwrap_or_default());
}

/// The EOS connection is up or down. Friends' presence is kept through a drop, the way Steam and Epic's
/// own launcher keep their friends list (user, 2026-12-14: "friends randomly go offline and online
/// again"): clearing it on every reconnect (each token renewal, each network blip) showed everyone
/// offline until Epic sent them again. After a reconnect, `eos_resync` drops only the friends Epic
/// doesn't confirm. Another account's presence is dropped at once.
pub fn set_eos_connected(on: bool, me: &str) {
    let mut s = shared().lock().unwrap();
    let was = s.eos_connected;
    s.eos_connected = on;
    if on {
        s.me = me.to_string();
        if s.eos_me != me {
            s.eos.clear();
            s.eos_at.clear();
            s.eos_me = me.to_string();
            if s.last_online_me != me {
                s.last_online.clear();
            }
        }
        return;
    }
    drop(s);
    if was {
        eos_down_watch();
    }
}

/// The EOS connection dropped: if it's still down after LINK_GRACE, what it said about friends is
/// dropped (they show offline, each one told), even while the older chat connection (XMPP) stays up
/// and keeps weener looking connected; otherwise a friend's last status (even "Playing …") stayed
/// while EOS kept being refused.
fn eos_down_watch() {
    static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let generation = GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let at = Instant::now();
        while at.elapsed() < LINK_GRACE {
            std::thread::sleep(Duration::from_millis(500));
            if shared().lock().unwrap().eos_connected || GEN.load(std::sync::atomic::Ordering::SeqCst) != generation {
                return;
            }
        }
        let gone: Vec<Value> = {
            let mut s = shared().lock().unwrap();
            if s.eos_connected {
                return;
            }
            let ids: Vec<String> = s.eos.keys().cloned().collect();
            s.eos.clear();
            s.eos_at.clear();
            ids.iter().map(|id| friend_json(&s, id)).collect()
        };
        if gone.is_empty() {
            return;
        }
        log(&format!("social: Epic presence connection down; {} friends' status dropped until it's back", gone.len()));
        if let Some(st) = STATE.get() {
            for f in gone {
                st.emit("social.presence", f);
            }
        }
    });
}

/// A newer connection makes an older connection's resync stand down.
static RESYNC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// When the last friend presence arrived (the first batch after a connect has settled once it's quiet).
static LAST_PRESENCE: Mutex<Option<Instant>> = Mutex::new(None);

/// Right after an EOS connection is up: Epic sends the presence of every friend who is online. Once
/// that first batch has settled, friends whose presence didn't come again went offline while the
/// connection was down: only those are updated (no full reload, no list re-sort for the others).
pub fn eos_resync() {
    let since = Instant::now();
    let since_ms = now_ms();
    let generation = RESYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    *LAST_PRESENCE.lock().unwrap() = None;
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if RESYNC_GEN.load(std::sync::atomic::Ordering::SeqCst) != generation || !shared().lock().unwrap().eos_connected {
                return; // a newer connection resyncs instead (or this one dropped: the next one will)
            }
            let waited = since.elapsed();
            let quiet = match *LAST_PRESENCE.lock().unwrap() {
                Some(t) => t.elapsed() > Duration::from_secs(3) && waited > Duration::from_secs(5),
                None => waited > Duration::from_secs(15),
            };
            if quiet || waited > Duration::from_secs(45) {
                break;
            }
        }
        let mut s = shared().lock().unwrap();
        let stale: Vec<String> = s.eos.keys().filter(|id| s.eos_at.get(*id).is_none_or(|t| *t < since)).cloned().collect();
        let confirmed = s.eos.len() - stale.len();
        for id in &stale {
            s.eos.remove(id);
            s.eos_at.remove(id);
        }
        let mut gone: Vec<Value> = stale.iter().map(|id| friend_json(&s, id)).collect();
        // Friends Epic did send again: their parts it didn't send (a game closed meanwhile) go.
        let mut trimmed: Vec<String> = Vec::new();
        for (id, p) in s.eos.iter_mut() {
            if let Some(entries) = p["perNs"].as_array_mut() {
                let before = entries.len();
                entries.retain(|e| e["_weenerAt"].as_u64().is_some_and(|t| t >= since_ms));
                if entries.len() != before {
                    trimmed.push(id.clone());
                }
            }
        }
        gone.extend(trimmed.iter().map(|id| friend_json(&s, id)));
        drop(s);
        log(&format!("social: presence after connecting: {confirmed} confirmed, {} went offline meanwhile ({:.1} s)", gone.len(), since.elapsed().as_secs_f32()));
        if let Some(st) = STATE.get() {
            for f in gone {
                st.emit("social.presence", f);
            }
        }
    });
}

/// Whether an error is Epic refusing (an HTTP 4xx, at an ordinary request or at the WebSocket upgrade:
/// tungstenite says `HTTP error: 401 Unauthorized`), not the network. 429 counts: Epic asks to be left alone.
pub fn is_refusal(e: &str) -> bool {
    ["HTTP error: 4", "HTTP 4"].iter().any(|w| e.contains(w))
}

/// Whether an error is the network's (no connection, a timeout, a dropped socket, a gateway's 5xx), not
/// Epic refusing. (The words "connect:" are only the prefix of every connect error, refused or not.)
pub fn is_network_error(e: &str) -> bool {
    if is_refusal(e) {
        return false;
    }
    ["URL error", "IO error", "Unable to connect", "timed out", "os error", "Connection", "closed", "Tls", "dns", "HTTP error: 5"].iter().any(|w| e.contains(w))
}

/// How long to wait before connecting again after `fails` failures in a row, like Epic's launcher
/// (min(0.5 s · 2^n, 5 min) ± 20 %): a dropped network comes back within seconds. Epic refusing the
/// sign-in waits longer (30 s doubling, at most 10 min): no hammering Epic's logins (1.5).
pub fn retry_after(fails: u32, refused: bool) -> Duration {
    let n = fails.min(16);
    let base_ms: u64 = if refused { (30_000u64 << n.saturating_sub(1)).min(600_000) } else { (500u64 << n).min(300_000) };
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let jitter = 0.8 + (nanos % 1000) as f64 / 1000.0 * 0.4;
    Duration::from_millis((base_ms as f64 * jitter) as u64)
}

// ---- connection state, like Steam's (no blinking on a short drop) -----------------------------
/// What the UI was last told: 0 nothing yet, 1 connected, 2 disconnected.
static SHOWN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static DOWN_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A drop shorter than this (a token renewal, a network blip) isn't shown at all.
const LINK_GRACE: Duration = Duration::from_secs(30);

fn link_up() -> bool {
    let s = shared().lock().unwrap();
    s.connected || s.eos_connected
}

/// Tells the UI when weener's Epic connection comes up, and when it has been down for LINK_GRACE
/// (at once for Steam's offline mode, which the person chose). A reconnect within the grace is
/// silent: before, each one reloaded all friends twice (once per connection, down and up).
pub fn link_update(state: &State) {
    use std::sync::atomic::Ordering::SeqCst;
    if link_up() {
        if SHOWN.swap(1, SeqCst) != 1 {
            state.emit("social.changed", json!(true));
        }
        return;
    }
    if SHOWN.load(SeqCst) == 2 {
        return;
    }
    if offline() {
        SHOWN.store(2, SeqCst);
        drop_presence(state);
        state.emit("social.changed", json!(false));
        return;
    }
    if DOWN_PENDING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let at = Instant::now();
        while at.elapsed() < LINK_GRACE && !link_up() && !offline() {
            std::thread::sleep(Duration::from_millis(500));
        }
        DOWN_PENDING.store(false, SeqCst);
        if !link_up() && SHOWN.swap(2, SeqCst) != 2 {
            if let Some(st) = STATE.get() {
                drop_presence(st);
                st.emit("social.changed", json!(false));
            }
        }
    });
}

/// The connection is down for good (past the grace, or Steam's offline mode): what Epic said about
/// friends can't be trusted any more, so they show offline (each one told) until it's back.
fn drop_presence(state: &State) {
    let gone: Vec<Value> = {
        let mut s = shared().lock().unwrap();
        let ids: Vec<String> = s.eos.keys().cloned().chain(s.presence.iter().filter(|(_, r)| !r.is_empty()).map(|(id, _)| id.clone())).filter(|id| *id != s.me).collect();
        s.eos.clear();
        s.eos_at.clear();
        s.presence.clear();
        let mut ids = ids;
        ids.sort();
        ids.dedup();
        ids.iter().map(|id| friend_json(&s, id)).collect()
    };
    if !gone.is_empty() {
        log(&format!("social: Epic connection down; {} friends shown offline until it's back", gone.len()));
    }
    for f in gone {
        state.emit("social.presence", f);
    }
}

/// The friends list (names, requests, blocks) changed: the UI reloads it. Carries the connection
/// state as shown, so a list change never makes a disconnected pill look connected.
pub fn list_changed(state: &State) {
    let shown = SHOWN.load(std::sync::atomic::Ordering::SeqCst) == 1 || (SHOWN.load(std::sync::atomic::Ordering::SeqCst) == 0 && link_up());
    state.emit("social.changed", json!(shown));
}

/// weener's own status texts (eos.rs `activity_text`): "Online - In Steam", "In Steam",
/// "Playing <game> on Steam".
fn is_weener_text(t: &str) -> bool {
    t == "In Steam" || t == "Online - In Steam" || (t.starts_with("Playing ") && t.ends_with(" on Steam"))
}

/// The Steam game in weener's "Playing <game> on Steam" status text.
fn steam_game_of(t: &str) -> Option<&str> {
    t.strip_prefix("Playing ").and_then(|r| r.strip_suffix(" on Steam")).filter(|g| !g.is_empty())
}

/// A friend's presence from EOS (`presence.v1.UPDATE` payload).
pub fn eos_presence(state: &State, id: &str, payload: &Value) {
    // The old debug copy of friends' raw presences is no longer kept (security review, 2026-12-09).
    let _ = std::fs::remove_file(state.data_dir.join("eos-presence-sample.json"));
    let mut s = shared().lock().unwrap();
    if id == s.me {
        // Our own account: a session that isn't weener's (Fortnite on a phone, a console, another
        // PC) playing → "playing elsewhere" (the Epic pill goes green).
        let own = OWN_CONN.lock().unwrap().clone();
        // Merged with what came before the way a friend's is: an update that carries only weener's
        // own entry (the echo of its status) must not make a phone's game disappear.
        let me_id = s.me.clone();
        let prev = s.me_presence.take().filter(|(who, _)| *who == me_id).map(|(_, p)| p);
        let merged = merge_presence(prev.as_ref(), payload);
        log(&format!("social: own presence update ({} products, {} kept)", payload["perNs"].as_array().map(|a| a.len()).unwrap_or(0), merged["perNs"].as_array().map(|a| a.len()).unwrap_or(0)));
        s.me_presence = Some((me_id, merged.clone()));
        let payload = &merged;
        let found;
        // Every live session of this account that isn't weener's (the party check counts a party
        // connection as another device only when it's one of these; 2026-12-10).
        *LIVE_OTHER_CONNS.lock().unwrap() = live_other_conns(payload, &own);
        found = own_game_elsewhere(payload, &own);
        let before = elsewhere(&s);
        s.me_elsewhere = found.clone();
        let now_v = elsewhere(&s);
        drop(s);
        if before != now_v {
            log(&format!("social: own account elsewhere: {now_v}"));
            state.emit("social.me", now_v);
        }
        return;
    }
    // Going offline: "Last online just now", as Steam shows a friend who just left.
    if payload["status"].as_str() == Some("offline") && s.eos.get(id).is_some_and(|p| p["status"].as_str() != Some("offline")) {
        s.last_online.insert(id.to_string(), now());
    }
    let merged = merge_presence(s.eos.get(id), payload);
    s.eos.insert(id.to_string(), merged);
    s.eos_at.insert(id.to_string(), Instant::now());
    *LAST_PRESENCE.lock().unwrap() = Some(Instant::now());
    let f = friend_json(&s, id);
    drop(s);
    state.emit("social.presence", f);
}

/// A friend's presence update merged into what weener has. Epic sends friends only the parts that
/// changed (one `perNs` entry per update: a game's, Epic's general one `_`, …; seen 2026-12-14 when a
/// second connection of bo's published: two updates in the same second, one entry each), so replacing
/// the stored presence with each update lost the others: a friend's game status vanished when their
/// launcher (or weener's other connection) published. Entries are matched by namespace and product;
/// one that's offline or has no sessions left is removed; an offline friend keeps nothing.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The game our account plays in a session that isn't weener's (Null if none), from our merged presence.
fn own_game_elsewhere(payload: &Value, own: &str) -> Value {
    for e in payload["perNs"].as_array().into_iter().flatten() {
        // One entry per product: its connections are all of our sessions (weener's and, say, a
        // phone's). Another session than weener's in it = playing elsewhere.
        // Another weener PC signed in to this account (its session's tag, else its "In Steam"
        // / "… on Steam" text) isn't playing elsewhere either (user, 2026-12-09).
        let weener_session = |c: &Value| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_some();
        let other = e["conns"].as_array().into_iter().flatten().any(|c| (own.is_empty() || !c["id"].as_str().is_some_and(|x| x.starts_with(own))) && !weener_session(c));
        let text = e["activity"]["value"].as_str().unwrap_or("");
        if is_weener_text(text) {
            continue;
        }
        // Only a game counts (an entry with a product). Epic's general namespace `_` holds the
        // account-level status, weener's own internal one included: counting it made weener remove and
        // republish its status in a loop (2026-12-09).
        if e["productId"].as_str().is_none() || e["ns"].as_str() == Some("_") {
            continue;
        }
        if !other || e["status"].as_str() == Some("offline") {
            continue;
        }
        return json!({ "product": e["props"]["EOS_ProductName"].as_str().or(e["productId"].as_str()), "status": e["activity"]["value"], "platform": e["props"]["EOS_Platform"] });
    }
    Value::Null
}

/// A game weener started on this PC closed: our own presence entries for it go now. Epic can end
/// them in an order the merge misses, and our account can't be in the same game on another device
/// at the same time (Fortnite stayed in the friends window header after it closed, 2026-12-15). The
/// entry of weener's own status (same product, weener's connection) stays.
/// Every live session of this account that isn't weener's (the party check counts a party connection
/// as another device only when it's one of these; 2026-12-10). In a game only (an entry with a
/// product, not Epic's general namespace, not offline): the same rule as the presence answer, so the
/// two can't disagree.
fn live_other_conns(payload: &Value, own: &str) -> Vec<String> {
    payload["perNs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["productId"].as_str().is_some() && e["ns"].as_str() != Some("_") && e["status"].as_str() != Some("offline") && !is_weener_text(e["activity"]["value"].as_str().unwrap_or("")))
        .flat_map(|e| e["conns"].as_array().cloned().unwrap_or_default())
        .filter(|c| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_none())
        .filter_map(|c| c["id"].as_str().map(|x| x.split('#').next().unwrap_or(x).to_string()))
        .filter(|x| own.is_empty() || !x.starts_with(own.split('#').next().unwrap_or(own)))
        .collect()
}

pub fn own_game_closed(state: &State, title: &str) {
    let key = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let want = key(title);
    if want.is_empty() {
        return;
    }
    let mut s = shared().lock().unwrap();
    let me = s.me.clone();
    let Some((who, p)) = s.me_presence.as_mut() else { return };
    if *who != me {
        return;
    }
    let Some(entries) = p["perNs"].as_array_mut() else { return };
    let weeners = |e: &Value| e["conns"].as_array().into_iter().flatten().any(|c| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_some());
    let before = entries.len();
    entries.retain(|e| weeners(e) || e["props"]["EOS_ProductName"].as_str().is_none_or(|n| key(n) != want));
    if entries.len() == before {
        return;
    }
    let own = OWN_CONN.lock().unwrap().clone();
    let found = own_game_elsewhere(p, &own);
    // the closed game's connections leave the party check's list too (review 2026-12-16)
    *LIVE_OTHER_CONNS.lock().unwrap() = live_other_conns(p, &own);
    let was = elsewhere(&s);
    s.me_elsewhere = found;
    let now_v = elsewhere(&s);
    drop(s);
    if was != now_v {
        log(&format!("social: {title} closed here; own account elsewhere: {now_v}"));
        state.emit("social.me", now_v);
    }
}

fn merge_presence(prev: Option<&Value>, update: &Value) -> Value {
    if update["status"].as_str() == Some("offline") {
        return update.clone();
    }
    let key = |e: &Value| format!("{}|{}", e["ns"].as_str().unwrap_or(""), e["productId"].as_str().unwrap_or(""));
    let mut entries: Vec<Value> = prev.and_then(|p| p["perNs"].as_array().cloned()).unwrap_or_default();
    // A connection closing (the account's general entry "_" lists fewer connections than before)
    // ends the games that ran on exactly those connections: Epic sends no "offline" for them (a
    // closed Rocket League stayed shown, 2026-12-15). Only those: a game whose own connection is
    // still listed stays (a friend who closes the Epic launcher during Fortnite loses the launcher's
    // connection, not Fortnite's), and so does anything when the update says nothing about
    // connections. Connection ids are compared by the part before "#" (a game's connection appears in
    // "_"'s list under the same id; seen in our own presence 2026-12-14); a game entry that isn't
    // linked to "_"'s list that way is kept and left to the resync. A "_" update with the same
    // connections is only a status change (a launcher publishing) and keeps the rest. Entries of
    // weener's own connections arrive in updates of their own and are kept until replaced (a real
    // game's entry wins over them anyway).
    let norm = |id: &str| id.split('#').next().unwrap_or(id).to_string();
    let conns_in = |e: &Value| -> Option<Vec<String>> { e["conns"].as_array().map(|a| a.iter().filter_map(|c| c["id"].as_str().map(norm)).collect()) };
    let general_conns = |p: Option<&Value>| -> Option<Vec<String>> { p.and_then(|p| p["perNs"].as_array()).and_then(|a| a.iter().find(|e| e["ns"].as_str() == Some("_"))).and_then(conns_in) };
    // A game entry whose connections "_" once listed is marked `_linked`: Epic can take the connection out
    // of "_"'s list one update before it drops the game's entry (Fortnite closing here, 2026-12-15: the
    // entry was still listed when its connection left, then an update with only "_" came), so the entry
    // ends at any later "_" update that still doesn't list its connections, not only in the one that
    // removed them.
    if let Some(after) = general_conns(Some(update)) {
        let before = general_conns(prev).unwrap_or_default();
        let listed: Vec<String> = update["perNs"].as_array().into_iter().flatten().map(key).collect();
        let weeners = |e: &Value| e["conns"].as_array().into_iter().flatten().any(|c| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_some());
        let ended = |e: &Value| {
            conns_in(e).is_some_and(|c| !c.is_empty() && c.iter().all(|x| !after.contains(x)) && (e["_linked"].as_bool() == Some(true) || c.iter().all(|x| before.contains(x))))
        };
        entries.retain(|x| x["ns"].as_str() == Some("_") || listed.contains(&key(x)) || weeners(x) || !ended(x));
    }
    for e in update["perNs"].as_array().into_iter().flatten() {
        let k = key(e);
        let was_linked = entries.iter().any(|x| key(x) == k && x["_linked"].as_bool() == Some(true));
        let old_conns = entries.iter().find(|x| key(x) == k).map(|x| x["conns"].clone());
        entries.retain(|x| key(x) != k);
        let gone = e["status"].as_str() == Some("offline") || e["conns"].as_array().is_some_and(|c| c.is_empty());
        if !gone {
            // (when weener last heard of this entry: a resync drops the ones Epic didn't send again)
            let mut e = e.clone();
            // A "_" entry that says nothing about connections keeps the list it had: the next update's
            // comparison needs it.
            if e["ns"].as_str() == Some("_") && !e["conns"].is_array() {
                if let Some(c) = old_conns.filter(|c| c.is_array()) {
                    e["conns"] = c;
                }
            }
            e["_weenerAt"] = json!(now_ms());
            if was_linked {
                e["_linked"] = json!(true);
            }
            entries.push(e);
        }
    }
    if let Some(general) = entries.iter().find(|e| e["ns"].as_str() == Some("_")).and_then(conns_in) {
        for e in entries.iter_mut().filter(|e| e["ns"].as_str() != Some("_")) {
            if conns_in(e).is_some_and(|c| !c.is_empty() && c.iter().all(|x| general.contains(x))) {
                e["_linked"] = json!(true);
            }
        }
    }
    // (at most 16 parts per friend: Epic sends them, but a friend's presence can't grow without end)
    let extra = entries.len().saturating_sub(16);
    entries.drain(..extra);
    let mut out = update.clone();
    out["perNs"] = Value::Array(entries);
    out
}

/// The same message arrives over both Epic chat channels (XMPP and EOS): the same text from the
/// same friend within 30 s counts once.
/// Only a copy from the *other* channel counts (the same text sent twice is two messages).
fn is_duplicate(history: Option<&Vec<Value>>, text: &str, via: &str) -> bool {
    let t = now();
    history
        .into_iter()
        .flatten()
        .rev()
        .take(5)
        .any(|m| m["text"].as_str() == Some(text) && m["via"].as_str().is_some_and(|v| v != via) && m["dup"].is_null() && t.saturating_sub(m["at"].as_u64().unwrap_or(0)) <= 10)
}

/// The earlier copy has been paired with its twin from the other channel (one pair = one message).
fn mark_matched(history: Option<&mut Vec<Value>>, text: &str) {
    if let Some(m) = history.into_iter().flatten().rev().take(5).find(|m| m["text"].as_str() == Some(text) && m["dup"].is_null()) {
        m["dup"] = json!(true);
    }
}

/// A message in your Epic party's chat: kept under "party:<id>", UI event "social.partyMessage".
pub fn party_message(state: &State, from: &str, party: &str, text: &str) {
    let msg = json!({ "from": from, "text": text, "at": now(), "via": "eos" });
    let key = format!("party:{party}");
    let mut s = shared().lock().unwrap();
    let h = s.history.entry(key).or_default();
    h.push(msg.clone());
    if h.len() > 200 {
        h.remove(0);
    }
    drop(s);
    state.emit("social.partyMessage", json!({ "party": party, "message": msg }));
}

/// Sends to your current party's chat (members from the last party check).
pub fn send_party_message(text: &str) -> Result<Value, String> {
    let (party, members, me) = {
        let s = shared().lock().unwrap();
        let id = s.party["id"].as_str().ok_or_else(|| crate::msg::err("notInParty", json!({}), "You're not in a party"))?.to_string();
        let members: Vec<String> = s.party["members"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_string)).collect();
        (id, members, s.me.clone())
    };
    crate::eos::send_party(&party, &members, text)?;
    let msg = json!({ "from": me, "text": text, "at": now(), "via": "eos" });
    shared().lock().unwrap().history.entry(format!("party:{party}")).or_default().push(msg.clone());
    Ok(msg)
}

/// A chat message from a friend (EOS chat).
pub fn eos_message(state: &State, from: &str, text: &str) {
    let msg = json!({ "from": from, "text": text, "at": now(), "via": "eos" });
    let mut s = shared().lock().unwrap();
    if is_duplicate(s.history.get(from), text, "eos") {
        mark_matched(s.history.get_mut(from), text);
        return;
    }
    s.history.entry(from.to_string()).or_default().push(msg.clone());
    drop(s);
    state.emit("social.message", json!({ "friend": from, "message": msg }));
}

fn shared() -> &'static Mutex<Shared> {
    static S: OnceLock<Mutex<Shared>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Shared::default()))
}

fn now() -> u64 {
    crate::accounts::now()
}

// ---- tiny XML helpers (XMPP stanzas here are small and flat) --------------------------------

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// An attribute of the stanza's first element. The opening tag is read attribute by attribute with its
/// quotes, so text inside one friend-chosen value (`id="x from='…'"`) is never taken for an attribute
/// of its own (2026-12-15 review).
fn attr(stanza: &str, name: &str) -> Option<String> {
    let b = stanza.as_bytes();
    let mut i = stanza.find('<')? + 1;
    // the tag's name
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' {
            return None;
        }
        let start = i;
        while i < b.len() && b[i] != b'=' && b[i] != b'>' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = &stanza[start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue; // an attribute without a value, or the end
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let q = *b.get(i)?;
        if q != b'"' && q != b'\'' {
            return None;
        }
        let from = i + 1;
        let len = stanza[from..].find(q as char)?;
        if key == name {
            return Some(unescape(&stanza[from..from + len]));
        }
        i = from + len + 1;
    }
}

/// The text inside the first `<tag …>…</tag>`.
fn inner(stanza: &str, tag: &str) -> Option<String> {
    let open = stanza.find(&format!("<{tag}")).filter(|&i| stanza[i + tag.len() + 1..].starts_with(['>', ' ', '/']))?;
    let after = &stanza[open..];
    let gt = after.find('>')?;
    if after[..gt].ends_with('/') {
        return Some(String::new());
    }
    let body = &after[gt + 1..];
    let close = body.find(&format!("</{tag}>"))?;
    Some(unescape(&body[..close]))
}

fn bare(jid: &str) -> (&str, &str) {
    let (id_domain, resource) = jid.split_once('/').unwrap_or((jid, ""));
    (id_domain.split('@').next().unwrap_or(id_domain), resource)
}

// ---- REST: friends and their names ----------------------------------------------------------

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

/// The active Epic account and its (renewed) legendary token.
pub(crate) fn active_token(state: &State) -> Result<(String, String), String> {
    let (me, cfg) = {
        let a = state.accounts.lock().unwrap();
        let act = a.active().ok_or_else(|| crate::msg::err("noAccount", json!({}), "no Epic account"))?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    // (legendary renews the login on any call: only when it's close to expiring, each run takes ~3 s)
    let read_user = || -> Option<Value> { std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()) };
    if !read_user().and_then(|u| u["expires_at"].as_str().and_then(crate::eos::chrono_left)).is_some_and(|left| left > 900) {
        let _ = state.legendary.run(&cfg, &["status", "--json"]);
    }
    let user: Value = read_user().ok_or("no login")?;
    Ok((me, user["access_token"].as_str().ok_or("no token")?.to_string()))
}

fn send_req(method: &str, url: &str, token: &str) -> Result<(), String> {
    let a = agent();
    let auth = format!("bearer {token}");
    let r = match method {
        "DELETE" => a.delete(url).header("Authorization", &auth).call(),
        _ => a.post(url).header("Authorization", &auth).header("Content-Type", "application/json").send(String::from("{}")),
    };
    match r {
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Accepts a request / sends one (Epic: POST friends/{id}); then the lists reload.
pub fn add_friend(state: &State, id: &str) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    send_req("POST", &format!("{FRIENDS}/{me}/friends/{id}"), &token)?;
    load_friends(state, &me, &token);
    list_changed(state);
    Ok(json!(true))
}

/// Declines / cancels a request or removes a friend (Epic: DELETE friends/{id}).
pub fn remove_friend(state: &State, id: &str) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    send_req("DELETE", &format!("{FRIENDS}/{me}/friends/{id}"), &token)?;
    load_friends(state, &me, &token);
    list_changed(state);
    Ok(json!(true))
}

/// Your nickname for a friend (Steam's "Change nickname"), as Epic's alias: set (3 to 16 letters,
/// digits, spaces, - _ . or emoji, Epic's rule) or cleared (empty).
pub fn set_nickname(state: &State, id: &str, name: &str) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    let url = format!("{FRIENDS}/{me}/friends/{id}/alias");
    let name = name.trim();
    let a = agent();
    let auth = format!("bearer {token}");
    let r = if name.is_empty() {
        a.delete(&url).header("Authorization", &auth).call()
    } else {
        let n = name.chars().count();
        if !(3..=16).contains(&n) {
            return Err(crate::msg::err("nicknameLength", json!({}), "Epic nicknames are 3 to 16 characters"));
        }
        a.put(&url).header("Authorization", &auth).header("Content-Type", "text/plain").send(name.to_string())
    };
    r.map_err(|e| e.to_string())?;
    {
        let mut s = shared().lock().unwrap();
        if name.is_empty() {
            s.aliases.remove(id);
            if let Some(orig) = s.originals.get(id).cloned() {
                s.names.insert(id.to_string(), orig);
            }
        } else {
            s.aliases.insert(id.to_string(), name.to_string());
            s.names.insert(id.to_string(), name.to_string());
        }
    }
    list_changed(state);
    Ok(json!(true))
}

/// Blocks (or unblocks) an Epic account (Steam's "Block all communication"), Epic's block list.
pub fn block(state: &State, id: &str, on: bool) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    send_req(if on { "POST" } else { "DELETE" }, &format!("{FRIENDS}/{me}/blocklist/{id}"), &token)?;
    load_friends(state, &me, &token);
    list_changed(state);
    Ok(json!(true))
}

/// Sends a request to an Epic display name.
pub fn add_by_name(state: &State, name: &str) -> Result<Value, String> {
    let (_, token) = active_token(state)?;
    let v = get_json(&format!("{ACCOUNTS}/displayName/{}", name.replace(' ', "%20")), &token)?;
    let id = v["id"].as_str().ok_or_else(|| crate::msg::err("noAccountWithName", json!({}), "No Epic account has that name"))?.to_string();
    add_friend(state, &id)
}

fn get_json(url: &str, token: &str) -> Result<Value, String> {
    let mut r = agent().get(url).header("Authorization", &format!("bearer {token}")).call().map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = serde_json::from_str(&r.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(format!("HTTP {status}: {}", v["errorCode"].as_str().unwrap_or("")));
    }
    Ok(v)
}

fn load_friends(state: &State, me: &str, token: &str) {
    let summary = match get_json(&format!("{FRIENDS}/{me}/summary"), token) {
        Ok(v) => v,
        Err(e) => return log(&format!("social: friends list unavailable: {e}")),
    };
    let ids: Vec<String> = summary["friends"].as_array().into_iter().flatten().filter_map(|f| f["accountId"].as_str().map(str::to_string)).collect();
    // Friend requests to you / from you (Epic's summary has them too).
    let req_ids = |k: &str| -> Vec<String> { summary[k].as_array().into_iter().flatten().filter_map(|f| f["accountId"].as_str().map(str::to_string)).collect() };
    let (incoming, outgoing) = (req_ids("incoming"), req_ids("outgoing"));
    let blocked = req_ids("blocklist");
    let aliases: HashMap<String, String> = summary["friends"].as_array().into_iter().flatten().filter_map(|f| Some((f["accountId"].as_str()?.to_string(), f["alias"].as_str().filter(|a| !a.is_empty())?.to_string()))).collect();
    // Display names, 100 at a time, kept on disk so the list shows at once next time.
    let cache = state.data_dir.join("social-names.json");
    let mut names: HashMap<String, String> = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    // Linked platforms (PlayStation, Xbox, Nintendo, Steam…) for the hover card, cached too.
    let links_cache = state.data_dir.join("social-links.json");
    let mut links: HashMap<String, Value> = std::fs::read_to_string(&links_cache).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let all: Vec<String> = ids.iter().chain(incoming.iter()).chain(outgoing.iter()).cloned().collect();
    let missing: Vec<&String> = all.iter().filter(|i| !names.contains_key(*i) || !links.contains_key(*i)).collect();
    for chunk in missing.chunks(100) {
        let q: Vec<String> = chunk.iter().map(|i| format!("accountId={i}")).collect();
        if let Ok(v) = get_json(&format!("{ACCOUNTS}?{}", q.join("&")), token) {
            for a in v.as_array().into_iter().flatten() {
                let name = a["displayName"].as_str().map(str::to_string).or_else(|| a["externalAuths"].as_object().and_then(|x| x.values().find_map(|e| e["externalDisplayName"].as_str().map(str::to_string))));
                if let Some(id) = a["id"].as_str() {
                    let l: Vec<Value> = a["externalAuths"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(k, e)| json!({ "type": e["type"].as_str().unwrap_or(k), "name": e["externalDisplayName"].as_str().unwrap_or("") }))
                        .collect();
                    links.insert(id.to_string(), Value::Array(l));
                }
                if let (Some(id), Some(n)) = (a["id"].as_str(), name) {
                    names.insert(id.to_string(), n);
                }
            }
        }
    }
    // Mutual friends of each incoming request, for Steam's "N mutual friends" line (2026-12-09):
    // Epic's own list (account ids), asked once per request and kept in memory only.
    let mutual: HashMap<String, Value> = {
        static CACHE: std::sync::OnceLock<Mutex<HashMap<String, Value>>> = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        for i in &incoming {
            if cache.lock().unwrap().contains_key(i) {
                continue;
            }
            let v = match get_json(&format!("{FRIENDS}/{me}/friends/{i}/mutual"), token) {
                Ok(Value::Array(a)) => Value::Array(a.into_iter().filter(|x| x.as_str().is_some_and(|x| ids.iter().any(|f| f == x))).collect()),
                Ok(_) => json!([]),
                Err(e) => {
                    log(&format!("social: mutual friends of a request: {e}"));
                    json!([])
                }
            };
            cache.lock().unwrap().insert(i.clone(), v);
        }
        cache.lock().unwrap().clone()
    };
    let _ = crate::sys::write_atomic(&cache, serde_json::to_string(&names).unwrap_or_default());
    let _ = crate::sys::write_atomic(&links_cache, serde_json::to_string(&links).unwrap_or_default());
    let mut s = shared().lock().unwrap();
    s.links = links.clone();
    let unnamed = |i: &String| -> String {
        let platform = links.get(i).and_then(|l| l.as_array()).and_then(|a| a.first()).and_then(|x| x["type"].as_str()).unwrap_or("");
        let label = match platform {
            "psn" => "PlayStation player",
            "xbl" => "Xbox player",
            "nintendo" => "Nintendo player",
            "steam" => "Steam player",
            _ => "Epic player",
        };
        format!("{label} ({})", i.chars().take(4).collect::<String>())
    };
    // An account with no Epic display name and no shared console name (e.g. PlayStation-only):
    // "PlayStation player (1a2b)" rather than its raw id. Requests too.
    let named = |i: &String| json!({ "id": i, "name": names.get(i).cloned().unwrap_or_else(|| unnamed(i)), "links": links.get(i) });
    s.incoming = incoming.iter().map(|i| {
        let mut r = named(i);
        r["mutual"] = mutual.get(i).cloned().unwrap_or(json!([]));
        r
    }).collect();
    s.blocked = blocked;
    s.sent_requests = outgoing.iter().map(named).collect();
    s.names = ids.iter().map(|i| (i.clone(), aliases.get(i).or(names.get(i)).cloned().unwrap_or_else(|| unnamed(i)))).collect();
    // Nickname (your alias for a friend) and their own username, shown Steam's way.
    s.aliases = aliases;
    s.originals = ids.iter().filter_map(|i| Some((i.clone(), names.get(i)?.clone()))).collect();
    log(&format!("social: {} Epic friends", s.names.len()));
    // Kept on disk like Steam's friends list, so the list is there at once on the next start
    // (everyone offline until Epic's presence arrives) and never empties during a reconnect.
    let cache = json!({ "me": me, "names": s.names, "aliases": s.aliases, "originals": s.originals });
    drop(s);
    let _ = crate::sys::write_atomic(state.data_dir.join("social-friends.json"), cache.to_string());
}

// ---- Chat log on this PC ---------------------------------------------------------------------
// Epic's chat service gives no history to clients (Epic's own apps only get messages live), so,
// like Steam's chat log, weener keeps the active account's conversations on this PC
// (`data\social-chat.json`: the last 30 days, at most 500 messages a conversation) and loads them
// at start, so a conversation keeps its messages when weener or Steam restarts.

const CHAT_DAYS: u64 = 30;
const CHAT_MAX: usize = 500;

fn chat_file(state: &State) -> std::path::PathBuf {
    state.data_dir.join("social-chat.json")
}

fn load_chat_log(state: &State, me: &str) {
    let Some(v) = crate::secret::read_string(&chat_file(state)).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    if v["me"].as_str() != Some(me) {
        return;
    }
    let saved: HashMap<String, Vec<Value>> = serde_json::from_value(v["history"].clone()).unwrap_or_default();
    let mut s = shared().lock().unwrap();
    for (id, msgs) in saved {
        let list = s.history.entry(id).or_default();
        for m in msgs {
            let dup = list.iter().any(|x| x["text"] == m["text"] && x["at"].as_u64().unwrap_or(0).abs_diff(m["at"].as_u64().unwrap_or(0)) < 5);
            if !dup {
                list.push(m);
            }
        }
        list.sort_by_key(|m| m["at"].as_u64().unwrap_or(0));
    }
}

/// Saves the chat log whenever it changed (checked every 10 s).
fn start_chat_log(state: Arc<State>) {
    std::thread::spawn(move || {
        let mut last = (String::new(), 0usize, 0u64);
        loop {
            std::thread::sleep(Duration::from_secs(10));
            let Some(me) = state.accounts.lock().unwrap().active().map(|a| a.id.clone()) else { continue };
            let (count, newest, snapshot) = {
                let mut s = shared().lock().unwrap();
                // The same limits in memory, so a long session doesn't grow without end.
                let cutoff_mem = now().saturating_sub(CHAT_DAYS * 86400);
                for msgs in s.history.values_mut() {
                    msgs.retain(|m| m["at"].as_u64().unwrap_or(0) >= cutoff_mem || m.get("invite").is_some());
                    let extra = msgs.len().saturating_sub(CHAT_MAX);
                    msgs.drain(..extra);
                }
                let cutoff = now().saturating_sub(CHAT_DAYS * 86400);
                let mut out = serde_json::Map::new();
                let (mut count, mut newest) = (0usize, 0u64);
                for (id, msgs) in &s.history {
                    let keep: Vec<Value> = msgs.iter().filter(|m| m["at"].as_u64().unwrap_or(0) >= cutoff && m.get("invite").is_none()).cloned().collect();
                    let keep = keep[keep.len().saturating_sub(CHAT_MAX)..].to_vec();
                    count += keep.len();
                    newest = newest.max(keep.last().and_then(|m| m["at"].as_u64()).unwrap_or(0));
                    if !keep.is_empty() {
                        out.insert(id.clone(), Value::Array(keep));
                    }
                }
                (count, newest, Value::Object(out))
            };
            if (me.clone(), count, newest) == last || count == 0 {
                continue;
            }
            let _ = crate::secret::write(&chat_file(&state), json!({ "me": me, "history": snapshot }).to_string().as_bytes());
            last = (me, count, newest);
        }
    });
}

/// The friends list kept from last time, for the signed-in Epic account (see load_friends).
fn load_cached_friends(state: &State) {
    let Some(active) = state.accounts.lock().unwrap().active().map(|a| a.id.clone()) else { return };
    let Some(v) = std::fs::read_to_string(state.data_dir.join("social-friends.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    if v["me"].as_str() != Some(active.as_str()) {
        return;
    }
    let map = |k: &str| -> HashMap<String, String> { serde_json::from_value(v[k].clone()).unwrap_or_default() };
    let links: HashMap<String, Value> = std::fs::read_to_string(state.data_dir.join("social-links.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut s = shared().lock().unwrap();
    if !s.names.is_empty() {
        return;
    }
    s.names = map("names");
    s.aliases = map("aliases");
    s.originals = map("originals");
    s.links = links;
    if s.avatars.is_empty() {
        s.avatars = std::fs::read_to_string(state.data_dir.join("social-avatars.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    }
    log(&format!("social: {} Epic friends from the local cache", s.names.len()));
    drop(s);
    load_chat_log(state, &active);
}

// ---- the XMPP session -----------------------------------------------------------------------

type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

fn send(ws: &mut Socket, xml: &str) -> Result<(), String> {
    ws.send(tungstenite::Message::text(xml.to_string())).map_err(|e| e.to_string())
}

/// The next stanza (waits up to `wait`); None on a read timeout.
fn next(ws: &mut Socket, wait: Duration) -> Result<Option<String>, String> {
    let deadline = Instant::now() + wait;
    loop {
        match ws.read() {
            Ok(tungstenite::Message::Text(t)) => return Ok(Some(t.to_string())),
            Ok(tungstenite::Message::Close(_)) => return Err("closed by Epic".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Waits for a stanza that `want` accepts (others are handled as usual).
fn expect(ws: &mut Socket, want: impl Fn(&str) -> bool, what: &str) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(s) = next(ws, Duration::from_secs(1))? {
            if s.starts_with("<failure") {
                return Err(format!("{what}: {s}"));
            }
            if want(&s) {
                return Ok(s);
            }
        }
    }
    Err(format!("{what}: no answer"))
}

const IDLE_STATUS: &str = r#"{"Status":"","bIsPlaying":false,"bIsJoinable":false,"bHasVoiceSupport":false,"SessionId":"","Properties":{}}"#;

fn handle(state: &State, me: &str, stanza: &str) {
    if stanza.starts_with("<presence") {
        let Some(from) = attr(stanza, "from") else { return };
        let (id, resource) = bare(&from);
        let gone = attr(stanza, "type").as_deref() == Some("unavailable");
        if id == me {
            // Our own account on its other devices (Fortnite on a console, phone, another PC):
            // "playing elsewhere" turns the Epic pill green like an Epic game here.
            let status: Value = inner(stanza, "status").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let mut s = shared().lock().unwrap();
            let entry = s.presence.entry(id.to_string()).or_default();
            if gone {
                entry.remove(resource);
            } else {
                entry.insert(resource.to_string(), json!({ "status": status, "at": now() }));
            }
            let before = elsewhere(&s);
            s.me_elsewhere = playing_elsewhere(s.presence.get(id));
            let now_v = elsewhere(&s);
            drop(s);
            if before != now_v {
                state.emit("social.me", now_v);
            }
            return;
        }
        let status: Value = inner(stanza, "status").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let show = inner(stanza, "show").unwrap_or_default();
        let mut s = shared().lock().unwrap();
        let entry = s.presence.entry(id.to_string()).or_default();
        if gone {
            entry.remove(resource);
        } else {
            entry.insert(resource.to_string(), json!({ "status": status, "show": show, "at": now() }));
        }
        let summary = friend_json(&s, id);
        drop(s);
        state.emit("social.presence", summary);
    } else if stanza.starts_with("<message") && attr(stanza, "from").is_some_and(|f| f.starts_with("xmpp-admin@")) && inner(stanza, "body").is_some_and(|b| b.contains("friends") || b.contains("Friend")) {
        friendship_changed();
    } else if stanza.starts_with("<message") && attr(stanza, "type").as_deref() == Some("chat") {
        let (Some(from), Some(text)) = (attr(stanza, "from"), inner(stanza, "body")) else { return };
        let (id, _) = bare(&from);
        let msg = json!({ "from": id, "text": text, "at": now(), "via": "xmpp" });
        let mut s = shared().lock().unwrap();
        if is_duplicate(s.history.get(id), &text, "xmpp") {
            mark_matched(s.history.get_mut(id), &text);
            return;
        }
        let h = s.history.entry(id.to_string()).or_default();
        h.push(msg.clone());
        if h.len() > 200 {
            h.remove(0);
        }
        drop(s);
        state.emit("social.message", json!({ "friend": id, "message": msg }));
    }
}

/// Epic announced a friendship change (a new request, an accepted or removed friend, a block): the
/// lists are read again and the UI told about new requests to you (Steam's own friend-request
/// notification). From Epic's launcher connection (`friends.v1.*`) or the older XMPP notice. Several
/// notices close together read the lists once.
pub fn friendship_changed() {
    static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if PENDING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let before: Vec<String> = shared().lock().unwrap().incoming.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
    let st = STATE.get().cloned();
    // At most one read every 10 s (a stream of friend requests sent and cancelled can't push the
    // account's login toward Epic's rate limits, 1.5).
    let wait = LAST.lock().unwrap().map_or(Duration::from_millis(800), |t| Duration::from_secs(10).saturating_sub(t.elapsed()).max(Duration::from_millis(800)));
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        *LAST.lock().unwrap() = Some(Instant::now());
        PENDING.store(false, std::sync::atomic::Ordering::SeqCst);
        let Some(st) = st else { return };
        if let Ok((me, token)) = active_token(&st) {
            load_friends(&st, &me, &token);
            let now: Vec<Value> = shared().lock().unwrap().incoming.clone();
            let fresh: Vec<Value> = now.iter().filter(|r| r["id"].as_str().is_some_and(|i| !before.iter().any(|b| b == i))).cloned().collect();
            list_changed(&st);
            if !fresh.is_empty() {
                log(&format!("social: {} new friend request(s)", fresh.len()));
                st.emit("social.friendRequest", json!({ "new": fresh, "count": now.len() }));
            }
        }
    });
}

/// Reads the friends list (names, nicknames, requests, blocks) and tells the UI only if it changed.
pub fn refresh_friends(state: &State, me: &str, token: &str) {
    let snap = |s: &Shared| (s.names.clone(), s.aliases.clone(), s.blocked.clone(), s.incoming.clone(), s.sent_requests.clone(), s.last_online.clone());
    let before = snap(&shared().lock().unwrap());
    load_friends(state, me, token);
    load_last_online(me, token);
    if snap(&shared().lock().unwrap()) != before {
        list_changed(state);
    }
}

/// When each friend was last online (Epic's own record, as its launcher shows it: user-approved
/// 2026-12-14). One request; status code only in the log.
fn load_last_online(me: &str, token: &str) {
    let url = format!("https://api.epicgames.dev/epic/presence/internal/v1/_/{me}/last-online?circle=friends");
    let Ok(v) = get_json(&url, token) else { return };
    let Some(o) = v.as_object() else { return };
    let mut got: HashMap<String, u64> = HashMap::new();
    for (id, entries) in o {
        let t = entries.as_array().into_iter().flatten().filter_map(|e| e["last_online"].as_str()).map(crate::news::parse_time).max().unwrap_or(0);
        if t > 0 {
            got.insert(id.clone(), t);
        }
    }
    let mut s = shared().lock().unwrap();
    if s.last_online_me != me {
        s.last_online.clear();
        s.last_online_me = me.to_string();
    }
    for (id, t) in got {
        let e = s.last_online.entry(id).or_insert(0);
        *e = (*e).max(t);
    }
}

/// When each conversation may be fetched from Epic again: 5 minutes after a fetch, 30 s after a failed one.
static HISTORY_FETCHED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// Messages from Epic's chat service merged into a conversation (user-approved 2026-12-14: "Epic chat
/// history from Epic's servers"): messages sent or received on your other devices (phone, console,
/// another PC) show up like in Steam's chat. A message weener already has (same id, or same sender and
/// text within two minutes) isn't added twice.
fn merge_server_history(id: &str) {
    if id.starts_with("party:") || id.len() != 32 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return;
    }
    {
        let mut f = HISTORY_FETCHED.lock().unwrap();
        let m = f.get_or_insert_with(HashMap::new);
        if m.get(id).is_some_and(|next| Instant::now() < *next) {
            return;
        }
        m.insert(id.to_string(), Instant::now() + Duration::from_secs(300));
    }
    let Some(st) = STATE.get() else { return };
    let Ok((me, token)) = active_token(st) else { return };
    let since = now().saturating_sub(CHAT_DAYS * 86400);
    // Opening a chat waits at most a couple of seconds (the newest page, 3 s per request; slow or
    // high-ping lines), the older pages come in the background for the next time it's drawn.
    match crate::eos::conversation_history(&token, &me, id, since, 1, Duration::from_secs(3)) {
        Ok(m) => {
            merge_history_messages(id, m);
            let (id, me, token) = (id.to_string(), me.clone(), token.clone());
            std::thread::spawn(move || {
                if let Ok(m) = crate::eos::conversation_history(&token, &me, &id, since, 6, Duration::from_secs(10)) {
                    merge_history_messages(&id, m);
                }
            });
        }
        Err(e) => {
            // Asked again on the next open after 30 s (not 5 minutes).
            if let Some(m) = HISTORY_FETCHED.lock().unwrap().as_mut() {
                m.insert(id.to_string(), Instant::now() + Duration::from_secs(30));
            }
            log(&format!("social: chat history unavailable: {e}"));
        }
    }
}

/// Adds Epic's messages to a conversation. A message counts as known by its id; a local message
/// without one (received live, or sent from here) by sender and text within two minutes. Messages
/// added from Epic never match each other that way (two "ok"s are two messages).
fn merge_history_messages(id: &str, msgs: Vec<(String, String, u64, String)>) {
    let mut s = shared().lock().unwrap();
    let h = s.history.entry(id.to_string()).or_default();
    let local_without_id: Vec<(String, String, u64)> = h.iter().filter(|m| m["mid"].as_str().is_none()).map(|m| (m["from"].as_str().unwrap_or("").to_string(), m["text"].as_str().unwrap_or("").to_string(), m["at"].as_u64().unwrap_or(0))).collect();
    let mut matched = vec![false; local_without_id.len()];
    let mut added = 0;
    for (mid, from, at, text) in msgs {
        if h.iter().any(|m| m["mid"].as_str() == Some(mid.as_str())) {
            continue;
        }
        // each local message stands in for one Epic message at most
        if let Some(i) = local_without_id.iter().enumerate().position(|(i, (f, t, a))| !matched[i] && *f == from && *t == text && a.abs_diff(at) <= 120) {
            matched[i] = true;
            continue;
        }
        h.push(json!({ "from": from, "text": text, "at": at, "mid": mid, "via": "history" }));
        added += 1;
    }
    h.sort_by_key(|m| m["at"].as_u64().unwrap_or(0));
    if added > 0 {
        log(&format!("social: chat history: {added} message(s) from Epic added"));
    }
}

/// One friend as the UI shows them: online, away, what they're playing.
fn friend_json(s: &Shared, id: &str) -> Value {
    let name = s.names.get(id).cloned().unwrap_or_else(|| id.to_string());
    // EOS presence (current Epic clients) wins over the old XMPP one.
    if let Some(p) = s.eos.get(id) {
        let status = p["status"].as_str().unwrap_or("offline");
        let online = status != "offline";
        let ns: Vec<&Value> = p["perNs"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let live = |n: &&&Value| n["status"].as_str().is_some_and(|x| x != "offline") && n["productId"].as_str().is_some();
        // A real game's entry wins over weener's own "In Steam" one: Epic doesn't tell friends when a
        // status is removed (it sends only what's left), so a weener friend's "In Steam" from before
        // their game started stayed and hid Rocket League (second PC, 2026-12-15).
        let weeners = |n: &&&Value| {
            is_weener_text(n["activity"]["value"].as_str().unwrap_or(""))
                || n["conns"].as_array().into_iter().flatten().any(|c| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_some())
        };
        // and of two games, the one Epic told about last (a closed game's entry can stay when no
        // removal reached weener: golfista. showed in Rocket League through a whole Fortnite session)
        let at = |n: &&&Value| n["_weenerAt"].as_u64().unwrap_or(0);
        let game = ns.iter().filter(|n| live(n) && !weeners(n)).max_by_key(|n| at(n)).or_else(|| ns.iter().find(|n| live(n)));
        let text = game.and_then(|n| n["activity"]["value"].as_str().or(n["props"]["EOS_RichPresence"].as_str())).unwrap_or("").to_string();
        // Another weener user's "Playing <game> on Steam" is published under Fortnite's product (the
        // only sign-in that may publish a status), but they're playing that Steam game, not Fortnite:
        // no Fortnite group, no "friends who play" Fortnite, no Fortnite play time (user, 2026-12-14:
        // "in the egs game list that is playing fortnite and in the fortnite library tab it shows as
        // playing the steam game and fortnite").
        let steam_game = steam_game_of(&text);
        let game = if is_weener_text(&text) { None } else { game };
        return json!({
            "id": id, "name": name, "alias": s.aliases.get(id), "original": s.originals.get(id), "avatar": s.avatars.get(id), "links": s.links.get(id), "lastOnline": s.last_online.get(id), "avatarColors": s.avatars.get(id).and_then(|o| crate::avatar::outfit_colors(&data_dir(), o)), "online": online, "away": status == "away",
            // weener's own "Online in Steam" / "Away in Steam" (published under Fortnite's product)
            // isn't playing anything.
            "playing": online && (steam_game.is_some() || (game.is_some() && !text.is_empty() && text != "In Steam" && text != "Online - In Steam" && !text.ends_with(" in Steam"))),
            "product": game.and_then(|n| n["productId"].as_str()),
            "productName": steam_game.or_else(|| game.and_then(|n| n["props"]["EOS_ProductName"].as_str())),
            // Fortnite's party size ("i3" = 3), shown as "Party of 3" like the launcher's presence.
            "partySize": game.and_then(|n| n["props"]["FortPartySize"].as_str()).and_then(|x| x.trim_start_matches('i').parse::<u32>().ok()),
            // The match's session id: everyone in the same match shares it (none in the lobby).
            "session": game.and_then(|n| n["props"]["SessionIdAttributeKey"].as_str()).map(|x| x.trim_start_matches('s')).filter(|x| !x.is_empty()),
            "status": text,
            // Where they are: Epic's platform code (WIN, PS5, XSX, SWT, IOS, AND…), from the game or any
            // other Epic app they have open.
            "platform": game.and_then(|n| n["props"]["EOS_Platform"].as_str()).or_else(|| ns.iter().find_map(|n| n["props"]["EOS_Platform"].as_str())),
        });
    }
    let res = s.presence.get(id);
    let online = res.is_some_and(|r| !r.is_empty());
    // A game's resource ("V2:Fortnite:WIN::…") beats the launcher's.
    let best = res.and_then(|r| r.iter().max_by_key(|(k, v)| (v["status"]["bIsPlaying"].as_bool().unwrap_or(false), !k.contains(":launcher:"))).map(|(k, v)| (k.clone(), v.clone())));
    let (product, status, away, playing) = match &best {
        Some((k, v)) => (
            k.split(':').nth(1).filter(|p| *p != "launcher").map(str::to_string),
            v["status"]["Status"].as_str().unwrap_or("").to_string(),
            matches!(v["show"].as_str(), Some("away") | Some("xa")),
            v["status"]["bIsPlaying"].as_bool().unwrap_or(false),
        ),
        None => (None, String::new(), false, false),
    };
    // The resource names the platform: "V2:Fortnite:WIN::…".
    let platform = best.as_ref().and_then(|(k, _)| k.split(':').nth(2).map(str::to_string)).filter(|x| !x.is_empty());
    json!({ "id": id, "name": name, "alias": s.aliases.get(id), "original": s.originals.get(id), "avatar": s.avatars.get(id), "links": s.links.get(id), "lastOnline": s.last_online.get(id), "avatarColors": s.avatars.get(id).and_then(|o| crate::avatar::outfit_colors(&data_dir(), o)), "online": online, "away": away, "playing": playing, "product": product, "status": status, "platform": platform })
}

fn session(state: &State, rx: &Receiver<String>) -> Result<(), String> {
    let (me, cfg) = {
        let a = state.accounts.lock().unwrap();
        let act = a.active().ok_or_else(|| crate::msg::err("noAccount", json!({}), "no Epic account"))?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    // A current login: legendary renews it on any call (only when it's close to expiring).
    let read_user = || -> Option<Value> { std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()) };
    if !read_user().and_then(|u| u["expires_at"].as_str().and_then(crate::eos::chrono_left)).is_some_and(|left| left > 900) {
        let _ = state.legendary.run(&cfg, &["status", "--json"]);
    }
    let user: Value = read_user().ok_or("no login")?;
    let token = user["access_token"].as_str().ok_or("no token")?.to_string();

    // The friends list: the UI reloads only when it changed (a reconnect no longer reloads it).
    refresh_friends(state, &me, &token);

    let req = tungstenite::ClientRequestBuilder::new(XMPP_URL.parse().map_err(|e| format!("{e}"))?).with_sub_protocol("xmpp");
    let (mut ws, _) = tungstenite::connect(req).map_err(|e| e.to_string())?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
        let _ = s.sock.set_read_timeout(Some(Duration::from_millis(500)));
    }
    let open = format!(r#"<open xmlns="urn:ietf:params:xml:ns:xmpp-framing" to="{DOMAIN}" version="1.0"/>"#);
    send(&mut ws, &open)?;
    expect(&mut ws, |s| s.contains("<stream:features") || s.contains("mechanisms"), "features")?;
    use base64::Engine;
    let plain = base64::engine::general_purpose::STANDARD.encode(format!("\0{me}\0{token}"));
    send(&mut ws, &format!(r#"<auth xmlns="urn:ietf:params:xml:ns:xmpp-sasl" mechanism="PLAIN">{plain}</auth>"#))?;
    expect(&mut ws, |s| s.starts_with("<success"), "sign-in")?;
    send(&mut ws, &open)?;
    expect(&mut ws, |s| s.contains("bind"), "features after sign-in")?;
    let resource = format!("V2:launcher:WIN::{}", hex_id());
    send(&mut ws, &format!(r#"<iq type="set" id="bind1"><bind xmlns="urn:ietf:params:xml:ns:xmpp-bind"><resource>{resource}</resource></bind></iq>"#))?;
    expect(&mut ws, |s| s.contains(r#"id="bind1""#) || s.contains("id='bind1'"), "bind")?;
    send(&mut ws, r#"<iq type="set" id="sess1"><session xmlns="urn:ietf:params:xml:ns:xmpp-session"/></iq>"#)?;
    send(&mut ws, &format!("<presence><status>{}</status></presence>", escape(IDLE_STATUS)))?;
    {
        let mut s = shared().lock().unwrap();
        s.connected = true;
        s.me = me.clone();
    }
    log("social: connected to Epic's chat service");
    link_update(state);

    let mut last_ping = Instant::now();
    let mut seen = 0;
    loop {
        while let Ok(out) = rx.try_recv() {
            send(&mut ws, &out)?;
        }
        if last_ping.elapsed() > Duration::from_secs(60) {
            send(&mut ws, r#"<iq type="get" id="ping"><ping xmlns="urn:xmpp:ping"/></iq>"#)?;
            last_ping = Instant::now();
        }
        if let Some(stanza) = next(&mut ws, Duration::from_millis(500))? {
            if seen < 12 {
                seen += 1;
                // Only the element's name and type: never its contents (messages, statuses).
                let tag: String = stanza.trim_start_matches('<').chars().take_while(|c| c.is_ascii_alphanumeric() || *c == ':').collect();
                log(&format!("social: stanza <{tag}> type={}", attr(&stanza, "type").unwrap_or_default()));
            }
            handle(state, &me, &stanza);
        }
        if offline() || crate::eos::ol_active() {
            return Ok(());
        }
        // Switched account: reconnect as the new one.
        if state.accounts.lock().unwrap().active().map(|a| a.id.as_str()) != Some(me.as_str()) {
            return Ok(());
        }
    }
}

/// Testing what Fortnite reads as "Away" (2026-12-09): weener's XMPP presence, sent again as
/// "available" or withdrawn ("unavailable").
pub fn xmpp_presence(mode: &str) -> Result<(), String> {
    let stanza = if mode == "unavailable" { r#"<presence type="unavailable"/>"#.to_string() } else { format!("<presence><status>{}</status></presence>", escape(IDLE_STATUS)) };
    let tx = shared().lock().unwrap().outgoing.clone().ok_or("not connected to Epic's chat service")?;
    tx.send(stanza).map_err(|e| e.to_string())?;
    log(&format!("social: xmpp presence {mode}"));
    Ok(())
}

fn hex_id() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:032X}", n ^ (std::process::id() as u128) << 64)
}

/// Keeps the active account connected (reconnects after errors and account switches).
static DATA_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static STATE: std::sync::OnceLock<Arc<State>> = std::sync::OnceLock::new();
/// The shared state (set when social starts), for work that finishes on its own thread.
pub fn state() -> Option<Arc<State>> {
    STATE.get().cloned()
}
/// weener's data folder (set when social starts).
pub fn data_dir() -> std::path::PathBuf {
    DATA_DIR.get().cloned().unwrap_or_default()
}

pub fn start(state: Arc<State>) {
    let _ = DATA_DIR.set(state.data_dir.clone());
    let _ = STATE.set(state.clone());
    load_cached_friends(&state);
    start_chat_log(state.clone());
    // Every 10 minutes: the friends list again (nicknames or blocks changed in Epic's own apps);
    // the UI hears of it only when something changed.
    let st = state.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(600));
        let Ok((me, token)) = active_token(&st) else { continue };
        let snap = |s: &Shared| (s.names.clone(), s.aliases.clone(), s.blocked.clone(), s.last_online.clone());
        let before = snap(&shared().lock().unwrap());
        load_friends(&st, &me, &token);
        load_last_online(&me, &token);
        if snap(&shared().lock().unwrap()) != before {
            list_changed(&st);
        }
    });
    std::thread::spawn(move || {
        let (tx, rx) = channel::<String>();
        shared().lock().unwrap().outgoing = Some(tx);
        let mut fails = 0;
        loop {
            // (no XMPP while Epic's launcher connection is up: it carries presence, chat and
            // friendship changes on its own; eos.rs `ol_session`)
            while offline() || crate::eos::ol_active() {
                std::thread::sleep(Duration::from_secs(2));
            }
            let began = Instant::now();
            let r = session(&state, &rx);
            // This connection's presences (older Epic clients) end with it: only friends they
            // showed (EOS has no presence for them) are told, one by one.
            let changed: Vec<Value> = {
                let mut s = shared().lock().unwrap();
                s.connected = false;
                let only_here: Vec<String> = s.presence.iter().filter(|(id, r)| !r.is_empty() && !s.eos.contains_key(*id)).map(|(id, _)| id.clone()).collect();
                s.presence.clear();
                only_here.iter().filter(|id| **id != s.me).map(|id| friend_json(&s, id)).collect()
            };
            for f in changed {
                state.emit("social.presence", f);
            }
            link_update(&state);
            let wait = match r {
                // A planned end (account switch, Steam offline, Epic launcher's connection taking
                // over) after a working session, or the takeover at once: no backoff.
                Ok(()) if crate::eos::ol_active() || began.elapsed() > Duration::from_secs(30) => {
                    fails = 0;
                    Duration::from_millis(500)
                }
                Ok(()) => {
                    fails += 1;
                    retry_after(fails, false)
                }
                Err(e) => {
                    log(&format!("social: {e}"));
                    fails += 1;
                    retry_after(fails, !is_network_error(&e))
                }
            };
            std::thread::sleep(wait);
        }
    });
}

/// `social.state`: connection and every friend (online first, then by name).
/// What our own account plays on another device, if anything: { product, status, platform }.
fn playing_elsewhere(own: Option<&HashMap<String, Value>>) -> Value {
    for (resource, v) in own.into_iter().flatten() {
        let st = &v["status"];
        if st["bIsPlaying"] == json!(true) {
            // Resource: "V2:<product>:<platform>::<id>"
            let mut parts = resource.split(':');
            let product = parts.nth(1).unwrap_or("").to_string();
            let platform = parts.next().unwrap_or("").to_string();
            return json!({ "product": st["ProductName"].as_str().map(str::to_string).unwrap_or(product), "status": st["Status"], "platform": platform });
        }
    }
    Value::Null
}

/// `social.me`: `{ meElsewhere }`, the same value `social.state` has, without every friend.
pub fn me_json() -> Value {
    let s = shared().lock().unwrap();
    json!({ "meElsewhere": elsewhere(&s) })
}

pub fn state_json() -> Value {
    let s = shared().lock().unwrap();
    let mut friends: Vec<Value> = s.names.keys().map(|id| friend_json(&s, id)).collect();
    friends.sort_by(|a, b| b["online"].as_bool().cmp(&a["online"].as_bool()).then_with(|| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase())));
    json!({ "connected": s.connected || s.eos_connected, "eos": s.eos_connected, "launcherConnection": crate::eos::ol_active(), "me": s.me, "meElsewhere": elsewhere(&s), "party": s.party, "incoming": s.incoming, "outgoing": s.sent_requests, "blocked": s.blocked, "friends": friends })
}

/// A conversation's messages, with the friend's open party invites among them (`{ from, at,
/// invite: partyId }`): Steam's chat rebuilds a conversation from this history, so an invite
/// added only to Steam's copy would vanish when Steam reloads it.
pub fn history(id: &str) -> Value {
    merge_server_history(id);
    let mut list: Vec<Value> = shared().lock().unwrap().history.get(id).cloned().unwrap_or_default();
    if let Some(invites) = crate::eos::pending_invites().as_array() {
        for inv in invites.iter().filter(|i| i["from"].as_str() == Some(id)) {
            list.push(json!({ "from": id, "at": inv["at"], "text": "", "invite": inv["partyId"] }));
        }
    }
    list.sort_by_key(|m| m["at"].as_u64().unwrap_or(0));
    json!(list)
}

/// Sends a chat message to a friend.
pub fn send_message(to: &str, text: &str) -> Result<Value, String> {
    // Epic's chat service (signed DMs); the XMPP channel no longer reaches friends.
    crate::eos::send_dm(to, text)?;
    let mut s = shared().lock().unwrap();
    let me = s.me.clone();
    let msg = json!({ "from": me, "text": text, "at": now() });
    s.history.entry(to.to_string()).or_default().push(msg.clone());
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weener_users_playing_a_steam_game_arent_playing_fortnite() {
        assert_eq!(steam_game_of("Playing Hollow Knight: Silksong on Steam"), Some("Hollow Knight: Silksong"));
        assert_eq!(steam_game_of("Online - In Steam"), None);
        assert_eq!(steam_game_of("Battle Royale - In Lobby"), None);
        let mut s = Shared::default();
        let fortnite = |text: &str| json!({ "status": "online", "perNs": [{ "status": "online", "productId": "prod-fn", "activity": { "value": text }, "props": { "EOS_ProductName": "Fortnite", "EOS_Platform": "WIN" } }] });
        s.eos.insert("a".into(), fortnite("Playing Hades II on Steam"));
        s.eos.insert("b".into(), fortnite("Battle Royale - In Lobby"));
        s.eos.insert("c".into(), fortnite("Online - In Steam"));
        let a = friend_json(&s, "a");
        assert_eq!((a["playing"].as_bool(), a["product"].as_str(), a["productName"].as_str()), (Some(true), None, Some("Hades II")));
        let b = friend_json(&s, "b");
        assert_eq!((b["playing"].as_bool(), b["product"].as_str()), (Some(true), Some("prod-fn")));
        let c = friend_json(&s, "c");
        assert_eq!((c["playing"].as_bool(), c["product"].as_str()), (Some(false), None));
    }

    #[test]
    fn another_weener_isnt_playing_elsewhere() {
        assert!(is_weener_text("Online - In Steam"));
        assert!(is_weener_text("In Steam"));
        assert!(is_weener_text("Playing Hades II on Steam"));
        assert!(!is_weener_text("Battle Royale - Lobby"));
        assert!(!is_weener_text(""));
    }

    #[test]
    fn a_game_missing_from_a_full_update_has_ended() {
        let rl = json!({ "ns": "da32", "status": "away", "productId": "e6bc", "activity": { "value": "Main Menu" }, "props": { "EOS_ProductName": "Rocket League" }, "conns": [{ "id": "r#sub-eas-2", "props": {} }] });
        let in_steam = json!({ "ns": "62a9", "status": "online", "productId": "prod-fn", "activity": { "value": "Online - In Steam" }, "conns": [{ "id": "x#sub-eas-1", "props": { "weener": "1" } }] });
        let general = json!({ "ns": "_", "status": "online", "conns": [{ "id": "z", "props": {} }] });
        let general_rl = json!({ "ns": "_", "status": "online", "conns": [{ "id": "z", "props": {} }, { "id": "r", "props": {} }] });
        let a = merge_presence(None, &json!({ "status": "online", "perNs": [rl.clone(), general_rl.clone()] }));
        assert_eq!(a["perNs"].as_array().unwrap().len(), 2);
        // a weener "In Steam" arrives on its own: kept beside the rest
        let b = merge_presence(Some(&a), &json!({ "status": "online", "perNs": [in_steam.clone()] }));
        assert_eq!(b["perNs"].as_array().unwrap().len(), 3);
        // a status change of "_" (same connections) keeps Rocket League
        let same = merge_presence(Some(&b), &json!({ "status": "online", "perNs": [general_rl.clone()] }));
        assert_eq!(same["perNs"].as_array().unwrap().len(), 3);
        // Rocket League closed: "_" lost its connection and the update has no Rocket League entry
        let c = merge_presence(Some(&same), &json!({ "status": "online", "perNs": [general.clone()] }));
        let ns: Vec<&str> = c["perNs"].as_array().unwrap().iter().filter_map(|e| e["ns"].as_str()).collect();
        assert!(!ns.contains(&"da32") && ns.contains(&"62a9") && ns.contains(&"_"), "{ns:?}");
    }

    #[test]
    fn a_friend_closing_the_launcher_keeps_their_game() {
        // Fortnite runs on connection f, the Epic launcher on l; both are listed in "_"
        let fortnite = json!({ "ns": "62a9", "status": "online", "productId": "prod-fn", "activity": { "value": "Battle Royale - In Lobby" }, "props": { "EOS_ProductName": "Fortnite" }, "conns": [{ "id": "f#sub-eas-1", "props": {} }] });
        let general = |ids: &[&str]| json!({ "ns": "_", "status": "online", "conns": ids.iter().map(|i| json!({ "id": i, "props": {} })).collect::<Vec<_>>() });
        let a = merge_presence(None, &json!({ "status": "online", "perNs": [fortnite.clone(), general(&["l", "f"])] }));
        // the launcher closes: "_" lists one connection less and the update has no Fortnite entry
        let b = merge_presence(Some(&a), &json!({ "status": "online", "perNs": [general(&["f"])] }));
        let ns = |p: &Value| p["perNs"].as_array().unwrap().iter().filter_map(|e| e["ns"].as_str().map(str::to_string)).collect::<Vec<_>>();
        assert!(ns(&b).contains(&"62a9".to_string()), "{:?}", ns(&b));
        // an update that says nothing about connections prunes nothing
        let c = merge_presence(Some(&b), &json!({ "status": "online", "perNs": [{ "ns": "_", "status": "away" }] }));
        assert!(ns(&c).contains(&"62a9".to_string()));
        // Fortnite's own connection leaving ends it
        let d = merge_presence(Some(&c), &json!({ "status": "online", "perNs": [general(&[])] }));
        assert!(!ns(&d).contains(&"62a9".to_string()), "{:?}", ns(&d));
    }

    #[test]
    fn a_game_whose_connection_left_an_update_earlier_has_ended() {
        // Fortnite closing (2026-12-15): first "_" loses Fortnite's connection while Fortnite's entry is
        // still in the same update, then an update with only "_" (same connections) comes
        let ns = |p: &Value| p["perNs"].as_array().unwrap().iter().map(|e| e["ns"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let fortnite = json!({ "ns": "fn", "status": "online", "productId": "prod-fn", "activity": { "value": "1v1" }, "props": { "EOS_ProductName": "Fortnite" }, "conns": [{ "id": "f#sub", "props": {} }] });
        let general = |ids: &[&str]| json!({ "ns": "_", "status": "online", "conns": ids.iter().map(|i| json!({ "id": i, "props": {} })).collect::<Vec<_>>() });
        let a = merge_presence(None, &json!({ "status": "online", "perNs": [general(&["f", "l"]), fortnite.clone()] }));
        assert_eq!(ns(&a), ["_", "fn"]);
        let b = merge_presence(Some(&a), &json!({ "status": "online", "perNs": [general(&["l"]), fortnite] }));
        assert_eq!(ns(&b), ["_", "fn"]);
        let c = merge_presence(Some(&b), &json!({ "status": "online", "perNs": [general(&["l"])] }));
        assert_eq!(ns(&c), ["_"]);
        // a game whose connection "_" never listed stays (left to the resync)
        let phone = json!({ "ns": "rl", "status": "online", "productId": "e6bc", "conns": [{ "id": "p", "props": {} }] });
        let d = merge_presence(Some(&c), &json!({ "status": "online", "perNs": [phone] }));
        let e = merge_presence(Some(&d), &json!({ "status": "online", "perNs": [general(&["l"])] }));
        assert_eq!(ns(&e), ["rl", "_"]);
    }

    #[test]
    fn own_updates_are_merged_like_friends() {
        // our own account's updates are deltas too: a phone's game survives an update that carries only "_"
        let phone = json!({ "ns": "da32", "status": "online", "productId": "e6bc", "activity": { "value": "Main Menu" }, "conns": [{ "id": "p#sub", "props": {} }] });
        let general = json!({ "ns": "_", "status": "online", "conns": [{ "id": "p", "props": {} }, { "id": "w", "props": { "weener": "1" } }] });
        let a = merge_presence(None, &json!({ "status": "online", "perNs": [phone] }));
        let b = merge_presence(Some(&a), &json!({ "status": "online", "perNs": [general] }));
        assert_eq!(b["perNs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_game_told_about_last_wins() {
        let mut s = Shared::default();
        s.eos.insert(
            "a".into(),
            json!({ "status": "online", "perNs": [
                { "ns": "da32", "status": "away", "productId": "e6bc", "activity": { "value": "Main Menu" }, "props": { "EOS_ProductName": "Rocket League" }, "conns": [{ "id": "y", "props": {} }], "_weenerAt": 1000 },
                { "ns": "62a9", "status": "online", "productId": "prod-fn", "activity": { "value": "Battle Royale - Lobby" }, "props": { "EOS_ProductName": "Fortnite" }, "conns": [{ "id": "f", "props": {} }], "_weenerAt": 2000 }
            ] }),
        );
        assert_eq!(friend_json(&s, "a")["productName"].as_str(), Some("Fortnite"));
    }

    #[test]
    fn a_real_game_wins_over_a_stale_in_steam() {
        // a weener friend's "In Steam" (Fortnite's product, weener's connection) left from before
        // their Rocket League started (Epic sends no removal), listed first
        let mut s = Shared::default();
        s.eos.insert(
            "a".into(),
            json!({ "status": "online", "perNs": [
                { "ns": "62a9", "status": "online", "productId": "prod-fn", "activity": { "value": "Online - In Steam" }, "props": { "EOS_ProductName": "Fortnite", "EOS_Platform": "WIN" }, "conns": [{ "id": "x#sub-eas-1", "props": { "weener": "1" } }] },
                { "ns": "_", "status": "online", "conns": [] },
                { "ns": "da32", "status": "away", "productId": "e6bc", "activity": { "value": "Main Menu" }, "props": { "EOS_ProductName": "Rocket League", "EOS_Platform": "WIN" }, "conns": [{ "id": "y#sub-eas-2", "props": {} }] }
            ] }),
        );
        let a = friend_json(&s, "a");
        assert_eq!((a["playing"].as_bool(), a["productName"].as_str(), a["status"].as_str()), (Some(true), Some("Rocket League"), Some("Main Menu")));
    }

    #[test]
    fn presence_updates_merge_by_namespace() {
        let game = json!({ "ns": "fn", "productId": "prod-fn", "status": "online", "activity": { "value": "Battle Royale" }, "conns": [{ "id": "a" }] });
        let general = json!({ "ns": "_", "status": "online", "conns": [{ "id": "b" }] });
        let first = merge_presence(None, &json!({ "accountId": "x", "status": "online", "perNs": [game.clone()] }));
        // the launcher (or another connection) publishing in `_` keeps the game's entry
        let both = merge_presence(Some(&first), &json!({ "accountId": "x", "status": "online", "perNs": [general.clone()] }));
        assert_eq!(both["perNs"].as_array().unwrap().len(), 2);
        // an update with no entries changes only the overall status
        let away = merge_presence(Some(&both), &json!({ "accountId": "x", "status": "away", "perNs": [] }));
        assert_eq!(away["perNs"].as_array().unwrap().len(), 2);
        assert_eq!(away["status"], "away");
        // the game closing (its entry offline, or no sessions left) removes it
        let closed = merge_presence(Some(&both), &json!({ "accountId": "x", "status": "online", "perNs": [{ "ns": "fn", "productId": "prod-fn", "status": "offline", "conns": [] }] }));
        assert_eq!(closed["perNs"].as_array().unwrap().len(), 1);
        // offline: nothing kept
        let off = merge_presence(Some(&both), &json!({ "accountId": "x", "status": "offline" }));
        assert!(off["perNs"].is_null());
    }

    #[test]
    fn reconnects_back_off_like_the_launcher() {
        // a network drop: half a second, then doubling, never past 5 min (±20 %)
        let first = retry_after(1, false).as_millis();
        assert!((800..=1200).contains(&first), "{first}");
        assert!(retry_after(30, false) <= Duration::from_secs(360));
        // Epic refusing: 30 s first, at most 10 min
        let refused = retry_after(1, true).as_secs();
        assert!((24..=36).contains(&refused), "{refused}");
        assert!(retry_after(30, true) <= Duration::from_secs(720));
        assert!(is_network_error("connect: IO error: timed out"));
        // Epic refusing the WebSocket upgrade is a refusal (slow backoff), not a network error
        assert!(!is_network_error("connect: HTTP error: 401 Unauthorized"));
        assert!(is_refusal("launcher connection: connect: HTTP error: 403 Forbidden"));
        assert!(is_refusal("party: HTTP 401 errors.com.epicgames.common.authentication"));
        assert!(!is_refusal("connect: IO error: timed out"));
        assert!(!is_network_error("STOMP error: errors.com.epicgames.common.authentication"));
    }

    #[test]
    fn stanzas() {
        let p = r#"<presence from="abc@prod.ol.epicgames.com/V2:Fortnite:WIN::X" to="me@prod.ol.epicgames.com"><status>{&quot;Status&quot;:&quot;Battle Royale Lobby&quot;,&quot;bIsPlaying&quot;:true}</status><show>away</show></presence>"#;
        assert_eq!(attr(p, "from").as_deref(), Some("abc@prod.ol.epicgames.com/V2:Fortnite:WIN::X"));
        assert_eq!(inner(p, "status").as_deref(), Some(r#"{"Status":"Battle Royale Lobby","bIsPlaying":true}"#));
        assert_eq!(inner(p, "show").as_deref(), Some("away"));
        assert_eq!(bare("abc@prod.ol.epicgames.com/V2:Fortnite:WIN::X"), ("abc", "V2:Fortnite:WIN::X"));
        let m = "<message from='f@prod.ol.epicgames.com/r' type='chat'><body>hi &amp; bye</body></message>";
        assert_eq!(attr(m, "type").as_deref(), Some("chat"));
        // a value that merely contains text like an attribute is not one
        let spoof = "<message id=\"x from='victim@prod.ol.epicgames.com/r'\" from='real@prod.ol.epicgames.com/r'><body>hi</body></message>";
        assert_eq!(attr(spoof, "from").as_deref(), Some("real@prod.ol.epicgames.com/r"));
        assert_eq!(attr(spoof, "to"), None);
        assert_eq!(inner(m, "body").as_deref(), Some("hi & bye"));
    }
}

#[cfg(test)]
mod me_tests {
    #[test]
    fn social_me_is_the_state_without_the_friends() {
        let me = super::me_json();
        assert_eq!(me.as_object().map(|o| o.len()), Some(1));
        assert_eq!(me["meElsewhere"], super::state_json()["meElsewhere"]);
    }
}
