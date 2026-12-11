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
    /// The party check's own answer, kept apart from the presence one (2026-12-10: two writers of
    /// one value took turns, and weener removed and republished its status in a loop).
    party_elsewhere: Value,
    /// friend id → [{type, name}] linked platforms
    links: HashMap<String, Value>,
    eos: HashMap<String, Value>,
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
    let _ = std::fs::write(data_dir().join("social-avatars.json"), serde_json::to_string(&s.avatars).unwrap_or_default());
}

pub fn set_eos_connected(on: bool, me: &str) {
    let mut s = shared().lock().unwrap();
    s.eos_connected = on;
    if on {
        s.me = me.to_string();
    } else {
        s.eos.clear();
    }
}

/// weener's own status texts (eos.rs `activity_text`): "Online - In Steam", "In Steam",
/// "Playing <game> on Steam".
fn is_weener_text(t: &str) -> bool {
    t == "In Steam" || t == "Online - In Steam" || (t.starts_with("Playing ") && t.ends_with(" on Steam"))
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
        log(&format!("social: own presence update ({} products)", payload["perNs"].as_array().map(|a| a.len()).unwrap_or(0)));
        let mut found = Value::Null;
        // Every live session of this account that isn't weener's (the party check counts a party
        // connection as another device only when it's one of these; 2026-12-10).
        let live: Vec<String> = payload["perNs"]
            .as_array()
            .into_iter()
            .flatten()
            // In a game only (an entry with a product, not Epic's general namespace, not offline):
            // the same rule as the presence answer below, so the two can't disagree.
            .filter(|e| e["productId"].as_str().is_some() && e["ns"].as_str() != Some("_") && e["status"].as_str() != Some("offline") && !is_weener_text(e["activity"]["value"].as_str().unwrap_or("")))
            .flat_map(|e| e["conns"].as_array().cloned().unwrap_or_default())
            .filter(|c| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_none())
            .filter_map(|c| c["id"].as_str().map(|x| x.split('#').next().unwrap_or(x).to_string()))
            .filter(|x| own.is_empty() || !x.starts_with(own.split('#').next().unwrap_or(&own)))
            .collect();
        *LIVE_OTHER_CONNS.lock().unwrap() = live;
        for e in payload["perNs"].as_array().into_iter().flatten() {
            // One entry per product: its connections are all of our sessions (weener's and, say, a
            // phone's). Another session than weener's in it = playing elsewhere.
            // Another weener PC signed in to this account (its session's tag, else its "In Steam"
            // / "… on Steam" text) isn't playing elsewhere either (user, 2026-12-09).
            let weener_session = |c: &Value| c["props"][crate::eos::WEENER_CONN_PROP].as_str().is_some();
            let other = e["conns"].as_array().into_iter().flatten().any(|c| (own.is_empty() || !c["id"].as_str().is_some_and(|x| x.starts_with(&own))) && !weener_session(c));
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
            found = json!({ "product": e["props"]["EOS_ProductName"].as_str().or(e["productId"].as_str()), "status": e["activity"]["value"], "platform": e["props"]["EOS_Platform"] });
            break;
        }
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
    s.eos.insert(id.to_string(), payload.clone());
    let f = friend_json(&s, id);
    drop(s);
    state.emit("social.presence", f);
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
        let id = s.party["id"].as_str().ok_or("You're not in a party")?.to_string();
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

/// An attribute of the stanza's first element.
fn attr(stanza: &str, name: &str) -> Option<String> {
    let head = &stanza[..stanza.find('>').unwrap_or(stanza.len())];
    for q in ['"', '\''] {
        let key = format!(" {name}={q}");
        if let Some(i) = head.find(&key) {
            let rest = &head[i + key.len()..];
            return rest.find(q).map(|j| unescape(&rest[..j]));
        }
    }
    None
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
        let act = a.active().ok_or("no Epic account")?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    let _ = state.legendary.run(&cfg, &["status", "--json"]);
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login")?;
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
    state.emit("social.changed", json!(true));
    Ok(json!(true))
}

/// Declines / cancels a request or removes a friend (Epic: DELETE friends/{id}).
pub fn remove_friend(state: &State, id: &str) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    send_req("DELETE", &format!("{FRIENDS}/{me}/friends/{id}"), &token)?;
    load_friends(state, &me, &token);
    state.emit("social.changed", json!(true));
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
            return Err("Epic nicknames are 3 to 16 characters".into());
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
    state.emit("social.changed", json!(true));
    Ok(json!(true))
}

/// Blocks (or unblocks) an Epic account (Steam's "Block all communication"), Epic's block list.
pub fn block(state: &State, id: &str, on: bool) -> Result<Value, String> {
    let (me, token) = active_token(state)?;
    send_req(if on { "POST" } else { "DELETE" }, &format!("{FRIENDS}/{me}/blocklist/{id}"), &token)?;
    load_friends(state, &me, &token);
    state.emit("social.changed", json!(true));
    Ok(json!(true))
}

/// Sends a request to an Epic display name.
pub fn add_by_name(state: &State, name: &str) -> Result<Value, String> {
    let (_, token) = active_token(state)?;
    let v = get_json(&format!("{ACCOUNTS}/displayName/{}", name.replace(' ', "%20")), &token)?;
    let id = v["id"].as_str().ok_or("No Epic account has that name")?.to_string();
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
    let _ = std::fs::write(&cache, serde_json::to_string(&names).unwrap_or_default());
    let _ = std::fs::write(&links_cache, serde_json::to_string(&links).unwrap_or_default());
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
        format!("{label} ({})", &i[..4.min(i.len())])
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
    let _ = std::fs::write(state.data_dir.join("social-friends.json"), cache.to_string());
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
        // Epic announces friendship changes (a new request, an accepted one…): reload the lists and
        // tell the UI about new requests to you (Steam's own friend-request notification).
        let before: Vec<String> = shared().lock().unwrap().incoming.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
        let st = STATE.get().cloned();
        std::thread::spawn(move || {
            let Some(st) = st else { return };
            if let Ok((me, token)) = active_token(&st) {
                load_friends(&st, &me, &token);
                let now: Vec<Value> = shared().lock().unwrap().incoming.clone();
                let fresh: Vec<Value> = now.iter().filter(|r| r["id"].as_str().is_some_and(|i| !before.iter().any(|b| b == i))).cloned().collect();
                st.emit("social.changed", json!(true));
                if !fresh.is_empty() {
                    log(&format!("social: {} new friend request(s)", fresh.len()));
                    st.emit("social.friendRequest", json!({ "new": fresh, "count": now.len() }));
                }
            }
        });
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

/// One friend as the UI shows them: online, away, what they're playing.
fn friend_json(s: &Shared, id: &str) -> Value {
    let name = s.names.get(id).cloned().unwrap_or_else(|| id.to_string());
    // EOS presence (current Epic clients) wins over the old XMPP one.
    if let Some(p) = s.eos.get(id) {
        let status = p["status"].as_str().unwrap_or("offline");
        let online = status != "offline";
        let ns: Vec<&Value> = p["perNs"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let game = ns.iter().find(|n| n["status"].as_str().is_some_and(|x| x != "offline") && n["productId"].as_str().is_some());
        let text = game.and_then(|n| n["activity"]["value"].as_str().or(n["props"]["EOS_RichPresence"].as_str())).unwrap_or("").to_string();
        return json!({
            "id": id, "name": name, "alias": s.aliases.get(id), "original": s.originals.get(id), "avatar": s.avatars.get(id), "links": s.links.get(id), "avatarColors": s.avatars.get(id).and_then(|o| crate::avatar::outfit_colors(&data_dir(), o)), "online": online, "away": status == "away",
            // weener's own "Online in Steam" / "Away in Steam" (published under Fortnite's product)
            // isn't playing anything.
            "playing": online && game.is_some() && !text.is_empty() && text != "In Steam" && text != "Online - In Steam" && !text.ends_with(" in Steam"),
            "product": game.and_then(|n| n["productId"].as_str()),
            "productName": game.and_then(|n| n["props"]["EOS_ProductName"].as_str()),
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
    json!({ "id": id, "name": name, "alias": s.aliases.get(id), "original": s.originals.get(id), "avatar": s.avatars.get(id), "links": s.links.get(id), "avatarColors": s.avatars.get(id).and_then(|o| crate::avatar::outfit_colors(&data_dir(), o)), "online": online, "away": away, "playing": playing, "product": product, "status": status, "platform": platform })
}

fn session(state: &State, rx: &Receiver<String>) -> Result<(), String> {
    let (me, cfg) = {
        let a = state.accounts.lock().unwrap();
        let act = a.active().ok_or("no Epic account")?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    // A current login: legendary renews it on any call.
    let _ = state.legendary.run(&cfg, &["status", "--json"]);
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login")?;
    let token = user["access_token"].as_str().ok_or("no token")?.to_string();

    load_friends(state, &me, &token);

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
    state.emit("social.changed", json!(true));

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
        if offline() {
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
        let snap = |s: &Shared| (s.names.clone(), s.aliases.clone(), s.blocked.clone());
        let before = snap(&shared().lock().unwrap());
        load_friends(&st, &me, &token);
        if snap(&shared().lock().unwrap()) != before {
            st.emit("social.changed", json!(true));
        }
    });
    std::thread::spawn(move || {
        let (tx, rx) = channel::<String>();
        shared().lock().unwrap().outgoing = Some(tx);
        let mut wait = 5;
        loop {
            while offline() {
                std::thread::sleep(Duration::from_secs(2));
            }
            let r = session(&state, &rx);
            {
                let mut s = shared().lock().unwrap();
                s.connected = false;
                s.presence.clear();
            }
            state.emit("social.changed", json!(false));
            match r {
                Ok(()) => wait = 5,
                Err(e) => {
                    log(&format!("social: {e}"));
                    wait = (wait * 2).min(300);
                }
            }
            std::thread::sleep(Duration::from_secs(wait));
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

pub fn state_json() -> Value {
    let s = shared().lock().unwrap();
    let mut friends: Vec<Value> = s.names.keys().map(|id| friend_json(&s, id)).collect();
    friends.sort_by(|a, b| b["online"].as_bool().cmp(&a["online"].as_bool()).then_with(|| a["name"].as_str().unwrap_or("").to_lowercase().cmp(&b["name"].as_str().unwrap_or("").to_lowercase())));
    json!({ "connected": s.connected || s.eos_connected, "eos": s.eos_connected, "me": s.me, "meElsewhere": elsewhere(&s), "party": s.party, "incoming": s.incoming, "outgoing": s.sent_requests, "blocked": s.blocked, "friends": friends })
}

/// A conversation's messages, with the friend's open party invites among them (`{ from, at,
/// invite: partyId }`): Steam's chat rebuilds a conversation from this history, so an invite
/// added only to Steam's copy would vanish when Steam reloads it.
pub fn history(id: &str) -> Value {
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
    fn another_weener_isnt_playing_elsewhere() {
        assert!(is_weener_text("Online - In Steam"));
        assert!(is_weener_text("In Steam"));
        assert!(is_weener_text("Playing Hades II on Steam"));
        assert!(!is_weener_text("Battle Royale - Lobby"));
        assert!(!is_weener_text(""));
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
        assert_eq!(inner(m, "body").as_deref(), Some("hi & bye"));
    }
}
