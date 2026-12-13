//! Epic friends' presence and incoming chat through Epic Online Services, where current Epic
//! clients get them (the XMPP service no longer carries friends' presence). Sources: fnbr.js
//! (src/stomp/STOMP.ts, src/auth/Auth.ts, src/Client.ts), late 2026.
//!
//! - EOS token: the account's legendary login → exchange code → Fortnite client token →
//!   exchange code → `api.epicgames.dev/epic/oauth/v2/token` (token_type epic_id, Fortnite's
//!   deployment). The Fortnite session is ended at once (as the avatar feature does). The user
//!   approved this chain for friends (2026-12-08).
//! - Push: STOMP over `wss://connect.epicgames.dev/v2`, subscribed to the account; friends'
//!   `presence.v1.UPDATE` and `social.chat.v1.*` messages arrive there.
//! - Own presence: PATCH `api.epicgames.dev/epic/presence/v1/…` with "Online in Steam".

// TODO(chat send, from fnbr.js main 97a0c679 ChatManager.ts): sending a DM needs
// 1. an ed25519 key registered once: POST https://publickey-service-prod.ecbc.live.use1a.on.epicgames.com/publickey/v2/publickey
//    {"key": base64(raw 32-byte public key), "algorithm": "ed25519"} with the *Fortnite client* token -> { jwt, expiration, ... };
// 2. the DM conversation: POST https://api.epicgames.dev/epic/chat/v1/public/_/conversations?createIfExists=false
//    {"title":"","type":"dm","members":[me, friend]} (EOS token) -> { conversationId } (cache per friend);
// 3. body = base64(JSON {mid: uuid, sid: me, rid: conversationId, msg, tst: ms, seq: 1, rec: false, mts: [], cty: "Persistent"}),
//    Sig = base64(ed25519_sign(utf8(body) + [0x00]));
// 4. POST https://api.epicgames.dev/epic/chat/v1/public/_/conversations/{id}/messages?fromAccountId={me}
//    headers X-Epic-Correlation-ID: EOS-<ms>-<uuid>, bearer EOS token; body {"allowedRecipients":[friend, me],
//    "message":{"body":body},"isReportable":false,"metadata":{"TmV":"2","Pub":jwt,"Sig":sig,"PlfNm":"WIN","PlfId":me}}.
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::log;
use crate::state::State;

const FORTNITE_CLIENT: &str = "3f69e56c7649492c8cc29f1af08a8a12:b51ee9cb12234f50a69efa67ef53812e";
const ACCOUNT_API: &str = "https://account-public-service-prod.ol.epicgames.com/account/api/oauth";
const EOS_TOKEN: &str = "https://api.epicgames.dev/epic/oauth/v2/token";
const DEPLOYMENT: &str = "62a9473a2dca46b29ccf17577fcf42d7";
const CONNECT: &str = "wss://connect.epicgames.dev/v2";

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

fn read(step: &str, r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
    let mut r = r.map_err(|e| format!("{step}: {e}"))?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    // Status only, never tokens or codes.
    log(&format!("eos {step}: HTTP {status} {}", v["errorCode"].as_str().unwrap_or("")));
    if status >= 400 { Err(format!("{step}: HTTP {status} {}", v["errorCode"].as_str().unwrap_or(""))) } else { Ok(v) }
}

/// The EOS token for the account (and how long it lasts, seconds).
fn eos_token(legendary_token: &str) -> Result<(String, u64), String> {
    let a = agent();
    let code = read("exchange", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {legendary_token}")).call())?["code"].as_str().ok_or("no code")?.to_string();
    let basic = base64::engine::general_purpose::STANDARD.encode(FORTNITE_CLIENT);
    let fnt = read(
        "fortnite token",
        a.post(&format!("{ACCOUNT_API}/token")).header("Authorization", &format!("basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code}&token_type=eg1")),
    )?["access_token"]
        .as_str()
        .ok_or("no fortnite token")?
        .to_string();
    let result = (|| {
        let code2 = read("exchange 2", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {fnt}")).call())?["code"].as_str().ok_or("no code")?.to_string();
        let v = read(
            "eos token",
            a.post(EOS_TOKEN).header("Authorization", &format!("Basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code2}&token_type=epic_id&deployment_id={DEPLOYMENT}")),
        )?;
        Ok::<_, String>((v["access_token"].as_str().ok_or("no eos token")?.to_string(), v["expires_in"].as_u64().unwrap_or(7200)))
    })();
    // Friends' pictures: the Fortnite outfit each one picked (Epic's avatar service, 100 accounts
    // per request), while the Fortnite session is open.
    let ids = crate::social::friend_ids();
    let mut avatars = serde_json::Map::new();
    for chunk in ids.chunks(100) {
        let url = format!("https://avatar-service-prod.identity.live.on.epicgames.com/v1/avatar/fortnite/ids?accountIds={}", chunk.join(","));
        if let Ok(v) = read("friend avatars", a.get(&url).header("Authorization", &format!("bearer {fnt}")).call()) {
            for e in v.as_array().into_iter().flatten() {
                if let (Some(id), Some(av)) = (e["accountId"].as_str(), e["avatarId"].as_str()) {
                    avatars.insert(id.to_string(), json!(av.rsplit(':').next().unwrap_or(av)));
                }
            }
        }
    }
    let outfits: Vec<String> = avatars.values().filter_map(|v| v.as_str().map(str::to_string)).collect();
    crate::social::set_avatars(avatars);
    crate::avatar::cache_outfit_colors(&crate::social::data_dir(), &outfits);
    // Chat signing key: registered with Epic once per sign-in (Fortnite client token).
    register_chat_key(&a, &fnt);
    // The Fortnite session isn't needed any more.
    let _ = read("end fortnite session", a.delete(&format!("{ACCOUNT_API}/sessions/kill/{fnt}")).header("Authorization", &format!("bearer {fnt}")).call());
    result
}

// ---- Sending chat messages (Epic's signed DM format, see the notes at the top) ----------------

/// (account id, EOS token) for sending; set while connected.
static SEND: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
/// (signing key, jwt from Epic's public-key service).
static KEY: std::sync::Mutex<Option<(ed25519_dalek::SigningKey, String)>> = std::sync::Mutex::new(None);
/// friend id → DM conversation id.
static CONVS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

fn register_chat_key(a: &ureq::Agent, fnt: &str) {
    let mut seed = [0u8; 32];
    if let Err(e) = getrandom::getrandom(&mut seed) {
        log(&format!("eos chat key: no random source: {e}"));
        return;
    }
    let key = ed25519_dalek::SigningKey::from_bytes(&seed);
    let public = base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes());
    let r = read(
        "chat key",
        a.post("https://publickey-service-prod.ecbc.live.use1a.on.epicgames.com/publickey/v2/publickey/")
            .header("Authorization", &format!("bearer {fnt}"))
            .header("Content-Type", "application/json")
            .send(json!({ "key": public, "algorithm": "ed25519" }).to_string()),
    );
    match r {
        Ok(v) => match v["jwt"].as_str() {
            Some(jwt) => {
                // Kept (encrypted, like the EOS token) so an epicd restart can still send: it reuses
                // the saved token and skips the sign-in that registers a key (2026-12-10: every
                // message failed with "no signing key" after a restart).
                let seed = base64::engine::general_purpose::STANDARD.encode(key.to_bytes());
                let _ = crate::secret::write(&chat_key_file(), json!({ "seed": seed, "jwt": jwt, "at": crate::accounts::now() }).to_string().as_bytes());
                *KEY.lock().unwrap() = Some((key, jwt.to_string()));
                log("eos chat key: registered");
            }
            None => log(&format!("eos chat key: no jwt in the answer (fields: {:?})", v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()))),
        },
        Err(e) => log(&format!("eos chat key: {e}")),
    }
}

fn chat_key_file() -> std::path::PathBuf {
    crate::social::data_dir().join("eos-chatkey.json")
}

/// The chat key for this connection: the one in memory, else the saved one for this account while
/// its jwt lasts, else a new one registered with legendary's login (as the launcher does; no
/// Fortnite sign-in).
fn ensure_chat_key(me: &str, legendary_token: &str) {
    if KEY.lock().unwrap().is_some() {
        return;
    }
    let saved: Option<Value> = crate::secret::read_string(&chat_key_file()).and_then(|t| serde_json::from_str(&t).ok());
    if let Some(v) = saved {
        let jwt = v["jwt"].as_str().unwrap_or("").to_string();
        let claims: Value = jwt.split('.').nth(1).and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let mine = claims.to_string().contains(me);
        let fresh = claims["exp"].as_u64().map(|e| e > crate::accounts::now() + 600).unwrap_or_else(|| v["at"].as_u64().is_some_and(|a| crate::accounts::now().saturating_sub(a) < 12 * 3600));
        let seed = v["seed"].as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()).and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok());
        if let (true, true, Some(seed)) = (mine, fresh, seed) {
            *KEY.lock().unwrap() = Some((ed25519_dalek::SigningKey::from_bytes(&seed), jwt));
            log("eos chat key: saved one reused");
            return;
        }
    }
    register_chat_key(&agent(), legendary_token);
}

fn uuid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::getrandom(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Sends a DM to an Epic friend through Epic's chat service.
pub fn send_dm(friend: &str, text: &str) -> Result<(), String> {
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let (key, jwt) = KEY.lock().unwrap().clone().ok_or("Chat isn't ready yet (no signing key)")?;
    let a = agent();
    let conv = dm_conversation(&a, &token, &me, friend)?;
    send_signed(&me, &token, &key, &jwt, &conv, &[friend.to_string(), me.clone()], text)
}

/// A DM conversation's id (Epic's chat service; made by Epic if it doesn't exist), cached.
fn dm_conversation(a: &ureq::Agent, token: &str, me: &str, friend: &str) -> Result<String, String> {
    if let Some(c) = CONVS.lock().unwrap().as_ref().and_then(|m| m.get(friend).cloned()) {
        return Ok(c);
    }
    let v = read(
        "chat conversation",
        a.post("https://api.epicgames.dev/epic/chat/v1/public/_/conversations?createIfExists=false")
            .header("Authorization", &format!("bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "title": "", "type": "dm", "members": [me, friend] }).to_string()),
    )?;
    let c = v["conversationId"].as_str().ok_or("no conversation id")?.to_string();
    CONVS.lock().unwrap().get_or_insert_with(Default::default).insert(friend.to_string(), c.clone());
    Ok(c)
}

/// Sends a message to your current Epic party's chat (conversation `ep-<party id>`, as Fortnite).
pub fn send_party(party: &str, members: &[String], text: &str) -> Result<(), String> {
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let (key, jwt) = KEY.lock().unwrap().clone().ok_or("Chat isn't ready yet (no signing key)")?;
    let mut to: Vec<String> = members.iter().filter(|m| **m != me).cloned().collect();
    to.push(me.clone());
    send_signed(&me, &token, &key, &jwt, &format!("ep-{party}"), &to, text)
}

fn send_signed(me: &str, token: &str, key: &ed25519_dalek::SigningKey, jwt: &str, conv: &str, recipients: &[String], text: &str) -> Result<(), String> {
    use ed25519_dalek::Signer;
    let a = agent();
    let info = json!({ "mid": uuid(), "sid": me, "rid": conv, "msg": text, "tst": now_ms() as u64, "seq": 1, "rec": false, "mts": [], "cty": "Persistent" });
    let body = base64::engine::general_purpose::STANDARD.encode(info.to_string());
    let mut to_sign = body.as_bytes().to_vec();
    to_sign.push(0);
    let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(&to_sign).to_bytes());
    read(
        "chat send",
        a.post(&format!("https://api.epicgames.dev/epic/chat/v1/public/_/conversations/{conv}/messages?fromAccountId={me}"))
            .header("Authorization", &format!("bearer {token}"))
            .header("Content-Type", "application/json")
            .header("X-Epic-Correlation-ID", &format!("EOS-{}-{}", now_ms(), uuid()))
            .send(
                json!({
                    "allowedRecipients": recipients,
                    "message": { "body": body },
                    "isReportable": false,
                    "metadata": { "TmV": "2", "Pub": jwt, "Sig": sig, "PlfNm": "WIN", "PlfId": me }
                })
                .to_string(),
            ),
    )?;
    Ok(())
}

/// Our account's current party (EOS party service, EOS token): its first other connection's
/// platform marks "playing elsewhere".
/// Returns false when Epic rejected the token (it was cancelled, e.g. when Fortnite signs in or
/// out on this PC): the caller reconnects with a fresh one at once.
fn check_party(token: &str, me: &str) -> bool {
    let r = read("party", agent().get(&format!("https://api.epicgames.dev/epic/party/internal/v2/users/{me}")).header("Authorization", &format!("Bearer {token}")).call());
    match r {
        Ok(v) => {
            // (debug: what Epic answers, shape only)
            static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let shape: Vec<String> = v.as_object().map(|o| o.iter().map(|(k, x)| format!("{k}:{}", match x { Value::Array(a) => format!("[{}]", a.len()), Value::Object(_) => "{}".into(), _ => "v".into() })).collect()).unwrap_or_default();
                log(&format!("eos party answer: {}", shape.join(", ")));
            }
            // "current" is the party object itself (older answers: a list of them).
            let party = match &v["current"] {
                Value::Object(o) if !o.is_empty() => Some(v["current"].clone()),
                Value::Array(a) => a.first().cloned(),
                _ => None,
            };
            // weener's own party connection (from Join or the "+" menu) is not another device:
            // only a connection that isn't weener's means you play elsewhere.
            let own: Vec<String> = PARTY_CONNS.lock().unwrap().clone().map(|(a, b)| vec![a, b]).unwrap_or_default();
            let found = party
                .as_ref()
                .and_then(|p| p["members"].as_array().cloned())
                .and_then(|ms| ms.into_iter().find(|m| m["account_id"].as_str() == Some(me)))
                // A connection left in the party by an earlier weener session (it never leaves) isn't a
                // device: only one that is live in this account's presence counts. Counting stale ones
                // made weener remove and republish its status every 1.5 s until Epic throttled it
                // (2026-12-10).
                .and_then(|m| {
                    let live = crate::social::LIVE_OTHER_CONNS.lock().unwrap().clone();
                    m["connections"].as_array().and_then(|c| {
                        c.iter()
                            .find(|x| {
                                let id = x["id"].as_str().unwrap_or("");
                                let base = id.split('#').next().unwrap_or(id);
                                !own.iter().any(|o| o == id || id.starts_with(o.as_str())) && live.iter().any(|l| l == base)
                            })
                            .cloned()
                    })
                })
                .map(|c| json!({ "product": "Fortnite", "status": "In a party", "platform": c["meta"]["platform"].as_str().or(c["meta"]["urn:epic:conn:platform_s"].as_str()) }))
                .unwrap_or(Value::Null);
            let conns: Vec<String> = party
                .as_ref()
                .and_then(|p| p["members"].as_array().cloned())
                .and_then(|ms| ms.into_iter().find(|m| m["account_id"].as_str() == Some(me)))
                .and_then(|m| m["connections"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|c| c["id"].as_str().map(str::to_string))
                .collect();
            let mine = conns.iter().filter(|id| own.iter().any(|o| *id == o || id.starts_with(o.as_str()))).count();
            log(&format!("eos party: {} (your connections: {} weener, {} elsewhere)", if party.is_some() { "in a party" } else { "no party" }, mine, conns.len() - mine));
            crate::social::set_party_elsewhere(found);
            // The party itself (for the Epic window's party group / chat): id and members.
            let summary = party.as_ref().map(|p| {
                let members: Vec<Value> = p["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| {
                        let id = m["account_id"].as_str()?;
                        let c = m["connections"].as_array().and_then(|c| c.first());
                        Some(json!({ "id": id, "me": id == me, "platform": c.and_then(|c| c["meta"]["urn:epic:conn:platform_s"].as_str().or(c["meta"]["platform"].as_str())) }))
                    })
                    .collect();
                json!({ "id": p["id"], "members": members })
            });
            crate::social::set_party(summary.unwrap_or(Value::Null));
            // Open invites, as Epic lists them.
            if let Some(list) = v["invites"].as_array() {
                let known = INVITES.lock().unwrap().clone();
                let fresh: Vec<Value> = list
                    .iter()
                    .filter_map(|i| {
                        let party = i["party_id"].as_str()?;
                        let from = i["sent_by"].as_str()?;
                        let old = known.iter().find(|k| k["partyId"] == party);
                        let name = i["meta"]["urn:epic:member:dn_s"].as_str().map(|s| json!(s)).or_else(|| old.map(|o| o["fromName"].clone())).unwrap_or(Value::Null);
                        let at = old.and_then(|o| o["at"].as_u64()).or_else(|| i["sent_at"].as_str().map(crate::news::parse_time).filter(|&t| t > 0)).unwrap_or_else(crate::accounts::now);
                        Some(json!({ "partyId": party, "from": from, "fromName": name, "expires": i["expires_at"], "at": at }))
                    })
                    .collect();
                *INVITES.lock().unwrap() = fresh;
            }
        }
        Err(e) => {
            log(&format!("eos party: {e}"));
            if e.contains("401") {
                return false;
            }
        }
    }
    true
}

/// Party invites waiting for an answer: `{ partyId, from, fromName, expires }`. Kept here so Steam's
/// UI can show them again after it reloads (`social.invites`); Epic's party service's own list
/// (checked every minute) replaces it, so an invite answered or expired elsewhere goes away.
static INVITES: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());

fn remember_invite(inv: Value) {
    let mut l = INVITES.lock().unwrap();
    l.retain(|x| x["partyId"] != inv["partyId"]);
    l.push(inv);
}

/// The invites still open (not expired).
pub fn pending_invites() -> Value {
    let now = crate::accounts::now();
    let l = INVITES.lock().unwrap();
    Value::Array(l.iter().filter(|x| x["expires"].as_str().map(|e| crate::news::parse_time(e)).filter(|&t| t > 0).map_or(true, |t| t > now)).cloned().collect())
}

static PSUB: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// Ask for a party check on the next loop turn (see the session loop).
static PARTY_CHECK_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// (public, private) connection ids, for joining a party.
static PARTY_CONNS: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// An Epic account's display name (EOS account service, EOS token): for people who aren't your
/// Epic friends (e.g. a message from your own other account).
pub fn display_name(id: &str) -> Result<String, String> {
    let (_, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let v = read("display name", agent().get(&format!("https://api.epicgames.dev/epic/id/v2/accounts?accountId={id}")).header("Authorization", &format!("Bearer {token}")).call())?;
    v.as_array()
        .and_then(|a| a.first())
        .and_then(|a| a["displayName"].as_str().map(str::to_string).or_else(|| a["preferredDisplayName"].as_str().map(str::to_string)))
        .ok_or_else(|| "no name".to_string())
}

/// Invites an Epic friend to your current party (EOS party service, EOS token; as Fortnite's
/// "Invite to Party").
pub fn invite_to_party(friend: &str) -> Result<(), String> {
    match send_party_invite(friend) {
        // Not in a party (Fortnite closed): make one, as Fortnite does, then invite.
        Err(e) if e.contains("user_has_no_party") => {
            create_party()?;
            send_party_invite(friend)
        }
        r => r,
    }
}

/// Creates a party for you (EOS party service, EOS token): create, then connect.
fn create_party() -> Result<String, String> {
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let (public, private) = PARTY_CONNS.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let a = agent();
    let v = read(
        "party create",
        a.post("https://api.epicgames.dev/epic/party/internal/v2/parties")
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "config": { "joinability": "OPEN", "max_size": 16 }, "join_info": { "connection": { "id": private, "meta": { "platform": "WIN", "game": "fn" }, "deployment_id": DEPLOYMENT } } }).to_string()),
    )?;
    let id = v["id"].as_str().or(v["party_id"].as_str()).ok_or("no party id")?.to_string();
    read(
        "party connect",
        a.post(&format!("https://api.epicgames.dev/epic/party/v2/{DEPLOYMENT}/parties/{id}/members/{me}/connect"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "connection_id": public, "yield_leadership": false }).to_string()),
    )?;
    log(&format!("eos: party created ({id})"));
    Ok(id)
}

fn send_party_invite(friend: &str) -> Result<(), String> {
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    read(
        "party invite",
        agent()
            .post(&format!("https://api.epicgames.dev/epic/party/internal/v2/users/{friend}/invites/{me}?auto=false&platform=0"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "SocialMenuContext": "Profile", "epv": "1" }).to_string()),
    )?;
    Ok(())
}

/// Asks to join an Epic friend's party (EOS party service, EOS token; Fortnite's "Ask to join party").
pub fn request_to_join(friend: &str) -> Result<(), String> {
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    read(
        "party join request",
        agent()
            .post(&format!("https://api.epicgames.dev/epic/party/internal/v2/users/{friend}/joinRequests/{me}"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "SocialMenuContext": "Profile", "epv": "1" }).to_string()),
    )?;
    Ok(())
}

/// Accepts a Fortnite party invite with the EOS token (join + connect), user 2026-12-08; the UI
/// then opens Fortnite. Leaves the current party.
pub fn join_party(party: &str) -> Result<(), String> {
    INVITES.lock().unwrap().retain(|x| x["partyId"].as_str() != Some(party));
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let (public, private) = PARTY_CONNS.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let a = agent();
    read(
        "party join",
        a.post(&format!("https://api.epicgames.dev/epic/party/internal/v2/parties/{party}/members/{me}/join"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "connection": { "meta": { "platform": "WIN", "game": "fn" }, "deployment_id": DEPLOYMENT, "id": private } }).to_string()),
    )?;
    read(
        "party connect",
        a.post(&format!("https://api.epicgames.dev/epic/party/v2/{DEPLOYMENT}/parties/{party}/members/{me}/connect"))
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({ "connection_id": public, "yield_leadership": false }).to_string()),
    )?;
    Ok(())
}

/// Leaves your current Epic party (user, 2026-12-10): the EOS party service's own member removal
/// (fnbr.js `EOSPartyManager.removeMember`). fnbr.js also tells Fortnite's older party service,
/// which needs a Fortnite sign-in; weener doesn't (CLAUDE.md 1.5): a running Fortnite follows the EOS
/// party. A party already gone counts as left.
pub fn leave_party() -> Result<(), String> {
    let party = crate::social::current_party_id().ok_or("You're not in a party")?;
    let (me, token) = SEND.lock().unwrap().clone().ok_or("Not connected to Epic yet")?;
    let r = read("party leave", agent().delete(&format!("https://api.epicgames.dev/epic/party/internal/v2/parties/{party}/members/{me}")).header("Authorization", &format!("Bearer {token}")).call());
    if let Err(e) = r {
        if !e.contains("party_not_found") && !e.contains("member_not_found") {
            return Err(e);
        }
    }
    crate::social::set_party(Value::Null);
    crate::social::set_party_elsewhere(Value::Null);
    PARTY_CHECK_NOW.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

/// The EOS token, reused across reconnects while it lasts; dropped when Epic rejects it.
static CACHE: std::sync::Mutex<Option<(String, String, Instant, u64)>> = std::sync::Mutex::new(None);

/// Epic rejected the token (expired, 401): the next connection gets a fresh one.
fn forget_token_if_rejected(err: &str) {
    let e = err.to_lowercase();
    if e.contains("401") || e.contains("expired") || e.contains("authentication") || e.contains("unauthorized") {
        *CACHE.lock().unwrap() = None;
        // The saved copy too: reloading it from disk retried the rejected token forever
        // (2026-12-09: Epic friends stayed offline after Fortnite closed).
        let _ = std::fs::remove_file(token_file());
        log("eos: token rejected; a new one is made on reconnect");
    }
}

type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

fn frame(command: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut s = format!("{command}\n");
    for (k, v) in headers {
        s.push_str(&format!("{k}:{v}\n"));
    }
    s.push('\n');
    s.push_str(body);
    s.push('\0');
    s
}

/// Parses a STOMP frame: (command, body).
fn parse(frame: &str) -> (String, String) {
    let f = frame.trim_start_matches(['\n', '\r']);
    let (head, body) = f.split_once("\n\n").unwrap_or((f, ""));
    (head.lines().next().unwrap_or("").to_string(), body.trim_end_matches('\0').to_string())
}

fn hex() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:032x}", n ^ ((std::process::id() as u128) << 70))
}

fn url_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The status text: "Playing <game> on Steam" while a Steam game runs and the setting
/// "Show my Steam game on Epic" is on (user, 2026-12-08), else "In Steam": Epic shows the state in
/// front of it ("Online - In Steam", "Away - In Steam"; user, 2026-12-09).
fn activity_text(away: bool) -> String {
    let game = crate::social::steam_game();
    let settings = std::fs::read_to_string(crate::social::data_dir().join("settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let on = settings.as_ref().is_none_or(|v| v["showSteamGameOnEpic"] != json!(false)); // on unless turned off (user, 2026-12-09)
    if on && !game.is_empty() {
        return format!("Playing {game} on Steam");
    }
    // "Show that I'm in Steam" off (user, 2026-12-09): no text, only Online / Away.
    if settings.as_ref().is_some_and(|v| v["showInSteamOnEpic"] == json!(false)) {
        return String::new();
    }
    // Fortnite puts "Away - " in front when away and nothing when online (user, 2026-12-09: online has
    // to read "Online In Steam").
    (if away { "In Steam" } else { "Online - In Steam" }).to_string()
}

/// Our own session offline (another device is playing: its status shows alone).
/// The live connection's own id (launcher mode publishes presence on it; see publish()).
static RAW_CONN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Launcher mode: the status the way Epic's launcher sets it (its social app's
/// `PresenceApi.updateStatus`): POST, as a PATCH, `…/presence/internal/v1/_/{me}/presence/{connection}`
/// in Epic's general namespace, which legendary's login may write (presence:_:{me}).
fn publish_launcher(token: &str, me: &str, body: Option<Value>) {
    // The private party connection (as the Fortnite path's internal status), else the bare one.
    let Some(raw) = RAW_CONN.lock().unwrap().clone() else { return };
    let url = format!("https://api.epicgames.dev/epic/presence/v1/{LAUNCHER_DEPLOYMENT}/{me}/presence/{}", url_encode(&raw));
    let a = agent();
    let _ = match body {
        Some(b) => read(&format!("presence {} (launcher)", b["status"].as_str().unwrap_or("")), a.patch(&url).header("Authorization", &format!("Bearer {token}")).header("Content-Type", "application/json").send(b.to_string())),
        None => read("presence remove (launcher)", a.delete(&url).header("Authorization", &format!("Bearer {token}")).call()),
    };
}

fn publish_offline(token: &str, me: &str, connection: &str) {
    if launcher_mode() {
        return publish_launcher(token, me, None);
    }
    let url = format!("https://api.epicgames.dev/epic/presence/v1/{DEPLOYMENT}/{me}/presence/{}", url_encode(connection));
    // "offline" isn't accepted in a PATCH (400 validation_failed): remove our session's presence.
    let _ = read("presence remove", agent().delete(&url).header("Authorization", &format!("Bearer {token}")).call());
    if let Some(private) = private_conn() {
        let url = format!("https://api.epicgames.dev/epic/presence/internal/v1/_/{me}/presence/{}", url_encode(&private));
        let _ = read("internal presence remove", agent().delete(&url).header("Authorization", &format!("Bearer {token}")).call());
    }
}

/// weener's private connection (its party subscription, `…#sub-eas-private-…`), if connected.
fn private_conn() -> Option<String> {
    PARTY_CONNS.lock().unwrap().clone().map(|(_, private)| private)
}

/// The internal presence Fortnite clients also set (fnbr.js `patchInternalPresence`, rebootpy
/// `send_eos_presence`): `PATCH …/presence/internal/v1/_/{me}/presence/{private connection}` with
/// the status. Fortnite reads Online/Away from it; without it Fortnite showed the weener account as
/// "Away" with no Invite while the Epic Games app showed it online (2026-12-09).
fn publish_internal(token: &str, me: &str, status: &str) {
    let Some(private) = private_conn() else { return };
    let url = format!("https://api.epicgames.dev/epic/presence/internal/v1/_/{me}/presence/{}", url_encode(&private));
    // `party.invitable`: Fortnite offers Invite only when it's true (friends it lets you invite all have it;
    // weener's was false; set this way it reads back true, 2026-12-09).
    let body = json!({ "status": status, "activity": {}, "conn": { "props": weener_conn_props() }, "party": { "invitable": true, "joinable": false } });
    let _ = read(&format!("internal presence {status}"), agent().patch(&url).header("Authorization", &format!("Bearer {token}")).header("Content-Type", "application/json").send(body.to_string()));
}

/// weener's sessions carry this tag, so another weener PC on the same account sees them as weener,
/// not as the account playing elsewhere (social.rs `eos_presence`; user, 2026-12-09).
pub const WEENER_CONN_PROP: &str = "weener";
fn weener_conn_props() -> Value {
    json!({ WEENER_CONN_PROP: "1" })
}

/// Extra presence props for testing (social.presenceProps).
pub static EXTRA_PROPS: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);
/// Ask the session loop to publish again now.
pub static REPUBLISH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Our own presence: online/away with "Online in Steam" (user, 2026-12-08).
fn publish(token: &str, me: &str, connection: &str, away: bool) {
    if launcher_mode() {
        let status = if crate::social::dnd() { "dnd" } else if away { "away" } else { "online" };
        // The "In Steam" text, and Fortnite's Invite (party.invitable), as in the other path.
        let body = json!({ "status": status, "activity": { "value": activity_text(away) }, "conn": { "props": weener_conn_props() }, "party": { "invitable": true, "joinable": false } });
        return publish_launcher(token, me, Some(body));
    }
    let url = format!("https://api.epicgames.dev/epic/presence/v1/{DEPLOYMENT}/{me}/presence/{}", url_encode(connection));
    let body = json!({
        "status": if crate::social::dnd() { "dnd" } else if away { "away" } else { "online" },
        "activity": { "value": activity_text(away) },
        "conn": { "props": weener_conn_props() },
        "props": {
            "EOS_Platform": "WIN", "EOS_IntegratedPlatform": "EGS", "EOS_OnlinePlatformType": "100",
            "EOS_ProductVersion": "++Fortnite+Release-00.00-CL-00000000", "EOS_ProductName": "Fortnite",
            "EOS_Session": "{\"version\":3}", "EOS_Lobby": "{\"version\":3}"
        }
    });
    // Testing which fields make Fortnite show "Online" (2026-12-09): extra props set over RPC.
    let mut body = body;
    if let Some(extra) = EXTRA_PROPS.lock().unwrap().as_ref().and_then(|v| v.as_object().cloned()) {
        for (k, v) in extra {
            body["props"][k] = v;
        }
    }
    let step = format!("presence {}", body["status"].as_str().unwrap_or(""));
    publish_internal(token, me, body["status"].as_str().unwrap_or("online"));
    let _ = read(&step, agent().patch(&url).header("Authorization", &format!("Bearer {token}")).header("Content-Type", "application/json").send(body.to_string()));
}

/// True the first time a message (its "mid" inside the signed body, else the body itself) is seen.
fn first_time(b64: &str) -> bool {
    static SEEN: std::sync::Mutex<std::collections::VecDeque<String>> = std::sync::Mutex::new(std::collections::VecDeque::new());
    let id = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .ok()
        .and_then(|b| serde_json::from_str::<Value>(String::from_utf8_lossy(&b).trim_end_matches('\0')).ok())
        .and_then(|v| v["mid"].as_str().map(str::to_string))
        .unwrap_or_else(|| b64.to_string());
    let mut seen = SEEN.lock().unwrap();
    if seen.contains(&id) {
        return false;
    }
    seen.push_back(id);
    if seen.len() > 200 {
        seen.pop_front();
    }
    true
}

/// The conversation id inside a signed message body ("rid"), if any.
fn chat_body_rid(b64: &str) -> Option<String> {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .ok()
        .and_then(|b| serde_json::from_str::<Value>(String::from_utf8_lossy(&b).trim_end_matches('\0')).ok())
        .and_then(|v| v["rid"].as_str().map(str::to_string))
}

fn decode_chat_body(b64: &str) -> String {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim_end_matches('\0').to_string())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["msg"].as_str().map(str::to_string))
        .unwrap_or_else(|| b64.to_string())
}

fn session(state: &State) -> Result<(), String> {
    let (me, cfg) = {
        let a = state.accounts.lock().unwrap();
        let act = a.active().ok_or("no Epic account")?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    let _ = state.legendary.run(&cfg, &["status", "--json"]);
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login")?;
    // The launcher's way (user-approved test, 2026-12-09; settings.json socialLogin "launcher", the
    // old path stays the default): Epic's launcher calls the party, chat, presence and key services
    // with its own account login, and legendary's login carries the same permissions
    // (social:party, social:chat, presence, publickey). No Fortnite-client sign-in, no EOS token:
    // nothing for a game's own sign-in to cancel. legendary renews the login (status above); the
    // connection is rebuilt before it expires.
    IN_GAME.store(false, std::sync::atomic::Ordering::SeqCst);
    if launcher_mode() {
        return launcher_session(state, &me, &user);
    }
    // Reused while it lasts (a reconnect doesn't run the sign-in chain again).
    if CACHE.lock().unwrap().is_none() {
        *CACHE.lock().unwrap() = load_token();
    }
    let cached = CACHE.lock().unwrap().clone().filter(|(acct, _, at, ttl)| acct == &me && at.elapsed().as_secs() + 300 < *ttl);
    let (token, started, ttl) = match cached {
        Some((_, t, at, ttl)) => {
            *SEND.lock().unwrap() = Some((me.clone(), t.clone()));
            (t, at, ttl)
        }
        None => {
            // Never sign in as Fortnite's app while an Epic game runs here (user, 2026-12-08: it
            // could disturb the game): wait until it closes.
            // Until then, legendary's own login keeps chat and invites coming (user, 2026-12-10:
            // the in-game fallback; it never signs in as Fortnite, so the game's session is
            // untouched). Back to the usual way once the game closes (connected_session).
            if game_running(state) {
                IN_GAME.store(true, std::sync::atomic::Ordering::SeqCst);
                log("eos: an Epic game is running; connecting with legendary's login until it closes");
                return launcher_session(state, &me, &user);
            }
            // The friends list first (its pictures are fetched during this sign-in).
            let wait = Instant::now();
            while crate::social::friend_ids().is_empty() && wait.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(500));
            }
            let (t, ttl) = eos_token(user["access_token"].as_str().ok_or("no token")?)?;
            *CACHE.lock().unwrap() = Some((me.clone(), t.clone(), Instant::now(), ttl));
            save_token(&me, &t, ttl);
            *SEND.lock().unwrap() = Some((me.clone(), t.clone()));
            (t, Instant::now(), ttl)
        }
    };

    if let Some(lt) = user["access_token"].as_str() {
        ensure_chat_key(&me, lt);
    }
    connected_session(state, &me, token, started, ttl)
}

/// The launcher's way: legendary's login for chat, keys and parties, the launcher's EOS token for
/// the live connection (see session()).
fn launcher_session(state: &State, me: &str, user: &Value) -> Result<(), String> {
    let token = user["access_token"].as_str().ok_or("no token")?.to_string();
    let left = user["expires_at"].as_str().and_then(|e| chrono_left(e)).unwrap_or(3600);
    *SEND.lock().unwrap() = Some((me.to_string(), token.clone()));
    if KEY.lock().unwrap().is_none() {
        register_chat_key(&agent(), &token);
    }
    log(&format!("eos: launcher-mode login ({} min left)", left / 60));
    // The live connection and your status: the launcher's EOS token (presence scope), made from
    // legendary's login as the launcher client for the launcher's deployment (test 1).
    let (eos, eos_ttl) = launcher_eos_token(&token)?;
    connected_session(state, me, eos, Instant::now(), eos_ttl.min(left.max(600)))
}

/// Connected the launcher's way only because an Epic game runs (the in-game fallback).
static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The live connection (STOMP), status, invites and messages, with a token from either path.
fn connected_session(state: &State, me: &str, token: String, started: Instant, ttl: u64) -> Result<(), String> {
    let me = me.to_string();
    let req = tungstenite::ClientRequestBuilder::new(CONNECT.parse().map_err(|e| format!("{e}"))?)
        .with_header("Authorization", format!("Bearer {token}"))
        .with_header("Epic-Connect-Device-Id", " ")
        .with_header("Epic-Connect-Protocol", "stomp");
    let (mut ws, _): (Socket, _) = tungstenite::connect(req).map_err(|e| format!("connect: {e}"))?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
        let _ = s.sock.set_read_timeout(Some(Duration::from_millis(500)));
    }
    let send = |ws: &mut Socket, t: String| ws.send(tungstenite::Message::text(t)).map_err(|e| e.to_string());
    send(&mut ws, frame("CONNECT", &[("accept-version", "1.0,1.1,1.2"), ("heart-beat", "30000,0"), ("authorization", &format!("Bearer {token}"))], ""))?;
    let sub = format!("sub-eas-{}", hex());
    // Launcher mode subscribes the way the launcher's social app does (its own deployment), which is
    // what makes Epic count the connection for presence in the general namespace.
    let dest = if launcher_mode() { format!("deploymentId/{LAUNCHER_DEPLOYMENT}/epicAccountId/{me}") } else { format!("deploymentId/{DEPLOYMENT}/epicAccountId/{me}") };
    let mut subscribed = false;
    let mut connection: Option<String> = None;
    let mut last_beat = Instant::now();
    let mut seen = 0;
    let mut published_away = false;
    let mut published_text = String::new();
    // Party check (user, 2026-12-08): read our account's current party with the EOS token (no
    // Fortnite sign-in) - a party held elsewhere (Fortnite on a phone) means "playing elsewhere".
    let mut last_party = Instant::now() - Duration::from_secs(120);
    log("eos: connecting");
    loop {
        if started.elapsed().as_secs() + 120 > ttl {
            return Ok(()); // token about to expire: reconnect with a new one
        }
        if IN_GAME.load(std::sync::atomic::Ordering::SeqCst) && !game_running(state) {
            log("eos: the Epic game closed; reconnecting the usual way");
            if let Some(conn) = &connection {
                publish_offline(&token, &me, conn);
            }
            return Ok(());
        }
        // Steam went away / came back: publish it.
        if let Some(conn) = &connection {
            let away = crate::social::away();
            // (Do Not Disturb changes the published status too)
            let text = format!("{}{}", activity_text(away), if crate::social::dnd() { "dnd" } else { "" });
            // Playing on another device: its status shows; weener doesn't publish over it.
            // Playing elsewhere, or an Epic game launched here: the game's own status shows; weener
            // stays connected (friends' presence, chat, invites) but doesn't publish over it.
            if crate::social::invisible() {
                // Invisible: your status removed (you look offline), chat and friends stay connected.
                if published_text != "(invisible)" {
                    publish_offline(&token, &me, conn);
                    let _ = crate::social::xmpp_presence("unavailable");
                }
                published_text = String::from("(invisible)");
            } else if crate::social::is_playing_elsewhere() || game_running(state) {
                // Our own session goes offline, so only the other device's status shows (no overlap).
                if published_text != "(elsewhere)" {
                    publish_offline(&token, &me, conn);
                }
                published_text = String::from("(elsewhere)");
            } else if away != published_away || text != published_text || REPUBLISH.swap(false, std::sync::atomic::Ordering::SeqCst) {
                if published_text == "(invisible)" {
                    let _ = crate::social::xmpp_presence("available");
                }
                published_text = text;
                publish(&token, &me, conn, away);
                published_away = away;
            }
        }
        // Every minute, and at once when your own presence changes (a game on another device
        // closing or opening: its party goes with it).
        if last_party.elapsed() > Duration::from_secs(60) || PARTY_CHECK_NOW.swap(false, std::sync::atomic::Ordering::SeqCst) {
            last_party = Instant::now();
            if !check_party(&token, &me) {
                return Err("token rejected (401)".into());
            }
        }
        // Renew before Epic ends it: a fresh token ~5 min before this one expires (no outage).
        if started.elapsed().as_secs() + 300 >= ttl {
            log("eos: token about to expire; reconnecting with a fresh one");
            *CACHE.lock().unwrap() = None;
            return Ok(());
        }
        if last_beat.elapsed() > Duration::from_secs(25) {
            send(&mut ws, "\n".into())?;
            last_beat = Instant::now();
        }
        let msg = match ws.read() {
            Ok(tungstenite::Message::Text(t)) => t.to_string(),
            Ok(tungstenite::Message::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
            Ok(tungstenite::Message::Close(c)) => return Err(format!("closed: {c:?}")),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.to_string()),
        };
        let (cmd, body) = parse(&msg);
        if cmd.is_empty() {
            continue; // heartbeat
        }
        if seen < 6 {
            seen += 1;
            // The message's type only, never its contents (status texts, chat; security review).
            let kind = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["type"].as_str().map(str::to_string)).unwrap_or_default();
            log(&format!("eos: {cmd} {kind}"));
        }
        match cmd.as_str() {
            "CONNECTED" if !subscribed => {
                send(&mut ws, frame("SUBSCRIBE", &[("id", &sub), ("destination", &dest), ("ec-coord-accept-language", "en"), ("authorization", &format!("Bearer {token}"))], ""))?;
                // Party messages (invites) come on a second, "parties-internal" subscription.
                let psub = format!("sub-eas-private-{}", hex());
                *PSUB.lock().unwrap() = psub.clone();
                send(&mut ws, frame("SUBSCRIBE", &[("id", &psub), ("destination", &dest), ("ec-coord-accept-language", "en"), ("ec-coord-temporary-subscription", "parties-internal"), ("authorization", &format!("Bearer {token}"))], ""))?;
                subscribed = true;
            }
            "ERROR" => return Err(format!("STOMP error: {}", body.chars().take(200).collect::<String>())),
            "MESSAGE" => {
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                match v["type"].as_str().unwrap_or("") {
                    "core.connect.v1.connected" => {
                        if let Some(c) = v["connectionId"].as_str() {
                            *RAW_CONN.lock().unwrap() = Some(c.to_string());
                            let conn = format!("{c}#{sub}");
                            *PARTY_CONNS.lock().unwrap() = Some((conn.clone(), format!("{c}#{}", PSUB.lock().unwrap())));
                            // A previous epicd's connection (a restart doesn't get to remove it) keeps its
                            // last status on Epic's side next to this one, and Fortnite may show the old one
                            // ("Away - In Steam" after Steam came back; 2026-12-09): remove it first.
                            let conn_file = crate::social::data_dir().join("eos-conn.json");
                            if let Some(old) = std::fs::read_to_string(&conn_file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                                if old["account"].as_str() == Some(me.as_str()) {
                                    // Off for now (2026-12-09): after this removal went in, Epic accepted weener's
                                    // updates but stopped passing them on; testing whether it caused that.
                                    if let Some(o) = old["conn"].as_str().filter(|o| *o != conn) {
                                        log(&format!("eos: previous connection {} not removed (test)", o.chars().take(8).collect::<String>()));
                                    }
                                }
                            }
                            let _ = std::fs::write(&conn_file, json!({ "account": me, "conn": conn }).to_string());
                            if !game_running(state) {
                                publish(&token, &me, &conn, crate::social::away());
                            }
                            published_away = crate::social::away();
                            crate::social::set_own_conn(&conn);
                            connection = Some(conn);
                            crate::social::set_eos_connected(true, &me);
                            state.emit("social.changed", json!(true));
                            log("eos: connected; presence published (In Steam)");
                        }
                    }
                    "presence.v1.UPDATE" => {
                        let p = &v["payload"];
                        if p["accountId"].as_str() == Some(me.as_str()) {
                            PARTY_CHECK_NOW.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        record_presence_shape(state, p, p["accountId"].as_str() == Some(me.as_str()));
                        if let Some(id) = p["accountId"].as_str() {
                            crate::social::eos_presence(state, id, p);
                        }
                    }
                    // A Fortnite party invite: shown in Steam (user, 2026-12-08); Join accepts it with
                    // this token and opens Fortnite.
                    "party.v2.INVITE_CREATED" => {
                        let p = &v["payload"];
                        // Epic tells the inviter too (an invite you sent from the "+" menu).
                        if p["inviter_id"].as_str() == Some(me.as_str()) {
                            log("eos invite sent");
                            continue;
                        }
                        log(&format!("eos invite from {}", p["inviter_dn"].as_str().unwrap_or("?")));
                        let inv = json!({ "partyId": p["party_id"], "from": p["inviter_id"], "fromName": p["inviter_dn"], "expires": p["expires_at"], "at": crate::accounts::now() });
                        remember_invite(inv.clone());
                        state.emit("social.invite", inv);
                    }
                    t if t.starts_with("social.chat.v1.") => {
                        let m = if v["payload"]["message"].is_object() { &v["payload"]["message"] } else { &v["payload"] };
                        if let (Some(from), Some(b)) = (m["senderId"].as_str(), m["body"].as_str()) {
                            // Epic can deliver one message in more than one event: once per message id.
                            if !first_time(b) {
                                continue;
                            }
                            if from != me {
                                match chat_body_rid(b).filter(|r| r.starts_with("ep-")) {
                                    // Party chat: into the party conversation, not the sender's DM.
                                    Some(rid) => crate::social::party_message(state, from, &rid[3..], &decode_chat_body(b)),
                                    None => crate::social::eos_message(state, from, &decode_chat_body(b)),
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        let _ = &connection;
        if crate::social::offline() || state.accounts.lock().unwrap().active().map(|a| a.id.as_str()) != Some(me.as_str()) {
            // Going offline (or switching account): remove this connection's status first, or Epic
            // keeps showing it after the connection closes.
            if let Some(conn) = &connection {
                publish_offline(&token, &me, conn);
            }
            return Ok(());
        }
    }
}

/// An Epic game launched through weener is running: its own presence (e.g. "Battle Royale
/// Lobby") replaces weener's "Online in Steam" (user, 2026-12-08), so weener steps aside.
pub fn game_running(state: &State) -> bool {
    std::fs::read_dir(state.data_dir.join("launch")).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x == "json"))
}

pub fn start(state: Arc<State>) {
    std::thread::spawn(move || {
        let mut wait = 10;
        loop {
            while crate::social::offline() {
                std::thread::sleep(Duration::from_secs(2));
            }
            let r = session(&state);
            crate::social::set_eos_connected(false, "");
            state.emit("social.changed", json!(false));
            match r {
                Ok(()) => wait = 10,
                Err(e) => {
                    log(&format!("eos: {e}"));
                    forget_token_if_rejected(&e);
                    // A network failure (no connection, a timeout) is tried again within a minute:
                    // after an outage chat stayed down 4.5 minutes (second PC, 2026-12-12). Epic
                    // refusing the sign-in keeps the long backoff (no hammering Epic's logins).
                    let network = ["URL error", "IO error", "Unable to connect", "timed out", "os error", "Connection"].iter().any(|w| e.contains(w));
                    wait = (wait * 2).min(if network { 60 } else { 600 });
                }
            }
            // Waiting for an Epic game to close: reconnect as soon as it does, not after the
            // backoff (chat stayed down up to 10 minutes after Fortnite closed, 2026-12-10).
            let mut slept = 0;
            let blocked_by_game = game_running(&state);
            while slept < wait {
                std::thread::sleep(Duration::from_secs(2));
                slept += 2;
                if blocked_by_game && !game_running(&state) {
                    break;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stomp_frames() {
        assert_eq!(frame("SUBSCRIBE", &[("id", "a"), ("destination", "d")], ""), "SUBSCRIBE\nid:a\ndestination:d\n\n\0");
        assert_eq!(parse("MESSAGE\nsubscription:a\n\n{\"type\":\"x\"}\0"), ("MESSAGE".to_string(), "{\"type\":\"x\"}".to_string()));
        assert_eq!(parse("\n").0, "");
    }
}

/// Debugging what makes Fortnite offer "Invite" (2026-12-09): the shape of presences Fortnite
/// accepts, kept in `data\presence-shapes.json` (local only): your own presence from other apps
/// (product, status, the props' names, lobby/session structure), and the first in-Fortnite
/// presence of a friend for comparison. No tokens; friends only by "friend".
fn record_presence_shape(state: &crate::state::State, p: &Value, own: bool) {
    static FRIEND_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !own && FRIEND_DONE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut shapes = Vec::new();
    for n in p["perNs"].as_array().into_iter().flatten() {
        let props = &n["props"];
        let keep = |k: &str| props[k].clone();
        shapes.push(json!({
            "ns": n["ns"], "productId": n["productId"], "status": n["status"], "activity": n["activity"],
            "propNames": props.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "EOS_Lobby": keep("EOS_Lobby"), "EOS_Session": keep("EOS_Session"), "EOS_ProductName": keep("EOS_ProductName"),
            "EOS_Platform": keep("EOS_Platform"), "EOS_IntegratedPlatform": keep("EOS_IntegratedPlatform"),
            "conns": n["conns"].as_array().map(|c| c.iter().map(|x| json!({ "id": x["id"].as_str().map(|s| s.chars().take(12).collect::<String>()), "props": x["props"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()) })).collect::<Vec<_>>()),
        }));
    }
    if shapes.is_empty() {
        return;
    }
    if !own {
        if !shapes.iter().any(|s| s["EOS_ProductName"] == json!("Fortnite") && s["status"] != json!("offline")) {
            return;
        }
        FRIEND_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let file = state.data_dir.join("presence-shapes.json");
    let mut all: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!([]));
    if let Some(a) = all.as_array_mut() {
        a.push(json!({ "at": crate::accounts::now(), "who": if own { "you" } else { "friend" }, "perNs": shapes }));
        if a.len() > 40 {
            a.remove(0);
        }
    }
    let _ = std::fs::write(&file, serde_json::to_string_pretty(&all).unwrap_or_default());
}

// The EOS token is kept on disk (`data/eos-token.json`, like legendary keeps its login in the same
// folder) so an epicd restart reuses it while it lasts: a restart while a game runs would otherwise
// leave weener disconnected from Epic until the game closes (no new sign-in during a game).
fn token_file() -> std::path::PathBuf {
    crate::social::data_dir().join("eos-token.json")
}
fn save_token(account: &str, token: &str, ttl: u64) {
    let v = json!({ "account": account, "token": token, "at": crate::accounts::now(), "ttl": ttl });
    let _ = crate::secret::write(&token_file(), v.to_string().as_bytes());
}
fn load_token() -> Option<(String, String, Instant, u64)> {
    let v: Value = crate::secret::read_string(&token_file()).and_then(|t| serde_json::from_str(&t).ok())?;
    let age = crate::accounts::now().saturating_sub(v["at"].as_u64()?);
    let ttl = v["ttl"].as_u64()?;
    if age + 300 >= ttl {
        return None;
    }
    let at = Instant::now().checked_sub(Duration::from_secs(age))?;
    Some((v["account"].as_str()?.to_string(), v["token"].as_str()?.to_string(), at, ttl))
}

// ---- Test (user-approved 2026-12-09, one account, one run): the launcher's own EOS sign-in -------
//
// The Epic Games Launcher signs in to Epic Online Services as itself (its log: ClientId
// 34a02cf8… = legendary's launcher client, ProductId 42c61cfd…, DeploymentId 83364c64…), so
// Fortnite's sign-in never cuts it off. `epicd eos-launcher-test <account folder> [friend id]`:
// legendary's login → exchange code → EOS token as the launcher client for the launcher's
// deployment → read your party → (with a friend id) one party invite. Status codes only.

const LAUNCHER_CLIENT: &str = "34a02cf8f4414e29b15921876da36f9a:daafbccc737745039dffe53d94fc76cf";
const LAUNCHER_DEPLOYMENT: &str = "83364c64d38841d49c4de2f6f0eb3360";

/// The launcher's EOS token from legendary's login (exchange code → EOS token as the launcher client
/// for the launcher's deployment), and how long it lasts.
fn launcher_eos_token(legendary: &str) -> Result<(String, u64), String> {
    let a = agent();
    let code = read("exchange (launcher)", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {legendary}")).call())?["code"].as_str().ok_or("no code")?.to_string();
    let basic = base64::engine::general_purpose::STANDARD.encode(LAUNCHER_CLIENT);
    let v = read(
        "eos token (launcher)",
        a.post(EOS_TOKEN).header("Authorization", &format!("Basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code}&token_type=epic_id&deployment_id={LAUNCHER_DEPLOYMENT}")),
    )?;
    Ok((v["access_token"].as_str().ok_or("no eos token")?.to_string(), v["expires_in"].as_u64().unwrap_or(7200)))
}

/// Epic's proof that this account is signed in, for the stats service's player check (user, 2026-12-10:
/// "use what exists on egs"; option 1, the service sees the account id and name when it checks the
/// proof and keeps only a keyed fingerprint): the launcher's EOS sign-in, the one epicd uses in game,
/// with `scope=openid`. Returns the ID token and when it expires (Unix seconds). The EOS access token
/// that comes with it isn't used. Logs status codes only.
pub fn stats_id_token(legendary: &str) -> Result<(String, i64), String> {
    let a = agent();
    let code = read("exchange (stats proof)", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {legendary}")).call())?["code"].as_str().ok_or("no code")?.to_string();
    let basic = base64::engine::general_purpose::STANDARD.encode(LAUNCHER_CLIENT);
    let v = read(
        "id token (stats proof)",
        a.post(EOS_TOKEN).header("Authorization", &format!("Basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code}&token_type=epic_id&deployment_id={LAUNCHER_DEPLOYMENT}&scope=openid")),
    )?;
    let id = v["id_token"].as_str().ok_or("no id token")?.to_string();
    let claims: Value = id.split('.').nth(1).and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    Ok((id, claims["exp"].as_i64().unwrap_or(0)))
}

/// Test (user-approved, 2026-12-10): the launcher's EOS sign-in as epicd does it in game, plus
/// `scope=openid`. Logs whether Epic returned an ID token, its header and claim names, issuer,
/// audience and lifetime, and whether its key id is in Epic's published key set. Never a token, a
/// code or the account id.
pub fn idtoken_test(cfg: &std::path::Path) -> Result<(), String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login in that folder")?;
    let (me, legendary) = (user["account_id"].as_str().ok_or("no account id")?.to_string(), user["access_token"].as_str().ok_or("no token")?.to_string());
    let a = agent();
    let code = read("exchange (launcher client)", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {legendary}")).call())?["code"].as_str().ok_or("no code")?.to_string();
    let basic = base64::engine::general_purpose::STANDARD.encode(LAUNCHER_CLIENT);
    let v = read(
        "eos token with openid (launcher client, launcher deployment)",
        a.post(EOS_TOKEN).header("Authorization", &format!("Basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code}&token_type=epic_id&deployment_id={LAUNCHER_DEPLOYMENT}&scope=openid")),
    )?;
    let fields: Vec<String> = v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    log(&format!("eos id token test: response fields {fields:?}, scope {}", v["scope"]));
    let Some(id) = v["id_token"].as_str() else {
        log("eos id token test: no id_token in the answer");
        return Ok(());
    };
    let part = |i: usize| -> Value { id.split('.').nth(i).and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null) };
    let (head, claims) = (part(0), part(1));
    let keys: Vec<String> = claims.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    let life = claims["exp"].as_i64().unwrap_or(0) - claims["iat"].as_i64().unwrap_or(0);
    log(&format!(
        "eos id token test: alg {} kid present {}, claim keys {keys:?}, iss {}, aud {}, lifetime {life} s, sub is this account {}",
        head["alg"], head["kid"].is_string(), claims["iss"], claims["aud"], claims["sub"].as_str() == Some(me.as_str())
    ));
    let jwks = read("jwks", a.get("https://api.epicgames.dev/epic/oauth/v2/.well-known/jwks.json").call())?;
    let listed = jwks["keys"].as_array().into_iter().flatten().any(|k| k["kid"] == head["kid"]);
    log(&format!("eos id token test: its key id is in Epic's published key set: {listed}"));
    Ok(())
}

pub fn launcher_test(cfg: &std::path::Path, friend: Option<&str>) -> Result<(), String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login in that folder")?;
    let (me, legendary) = (user["account_id"].as_str().ok_or("no account id")?.to_string(), user["access_token"].as_str().ok_or("no token")?.to_string());
    let a = agent();
    let code = read("exchange (launcher client)", a.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {legendary}")).call())?["code"].as_str().ok_or("no code")?.to_string();
    let basic = base64::engine::general_purpose::STANDARD.encode(LAUNCHER_CLIENT);
    let v = read(
        "eos token (launcher client, launcher deployment)",
        a.post(EOS_TOKEN).header("Authorization", &format!("Basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(format!("grant_type=exchange_code&exchange_code={code}&token_type=epic_id&deployment_id={LAUNCHER_DEPLOYMENT}")),
    )?;
    let token = v["access_token"].as_str().ok_or("no eos token")?.to_string();
    // What Epic granted (not secret): lifetime, and the token's own claims minus anything personal.
    let claims: Value = token.split('.').nth(1).and_then(|p| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let keys: Vec<String> = claims.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    log(&format!("eos launcher test: token granted, expires_in {}, claim keys {:?}, pfdid {}, scope {}", v["expires_in"], keys, claims["pfdid"], claims["scope"]));
    let party = read("party read (launcher token)", a.get(&format!("https://api.epicgames.dev/epic/party/internal/v2/users/{me}")).header("Authorization", &format!("Bearer {token}")).call())?;
    log(&format!("eos launcher test: current parties {}", party["current"].as_array().map(|c| c.len()).unwrap_or(0)));
    if let Some(friend) = friend {
        read(
            "party invite (launcher token)",
            a.post(&format!("https://api.epicgames.dev/epic/party/internal/v2/users/{friend}/invites/{me}?auto=false&platform=0"))
                .header("Authorization", &format!("Bearer {token}"))
                .header("Content-Type", "application/json")
                .send(json!({ "SocialMenuContext": "Profile", "epv": "1" }).to_string()),
        )?;
        log("eos launcher test: invite sent");
    }
    Ok(())
}


/// settings.json "socialLogin": "launcher" (the launcher's way; see session()).
fn launcher_mode() -> bool {
    IN_GAME.load(std::sync::atomic::Ordering::SeqCst) || std::fs::read_to_string(crate::social::data_dir().join("settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v["socialLogin"] == json!("launcher"))
}

/// Seconds until legendary's "expires_at" ("2026-12-10T05:12:34.567Z"), if it can be read.
fn chrono_left(expires: &str) -> Option<u64> {
    let d = expires.get(..19)?;
    let (date, time) = d.split_once('T')?;
    let v: Vec<i64> = date.split('-').chain(time.split(':')).filter_map(|x| x.parse().ok()).collect();
    if v.len() != 6 {
        return None;
    }
    // Days from 1970-01-01 (civil calendar, UTC).
    let (y, m, dd) = (v[0] - if v[1] <= 2 { 1 } else { 0 }, v[1], v[2]);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let t = days * 86400 + v[3] * 3600 + v[4] * 60 + v[5];
    let now = crate::accounts::now() as i64;
    Some((t - now).max(0) as u64)
}

#[cfg(test)]
mod launcher_tests {
    #[test]
    fn reads_legendary_expiry() {
        // 2001-09-09T01:46:40Z = 1_000_000_000; anything in the past is 0 left.
        assert_eq!(super::chrono_left("2001-09-09T01:46:40.000Z"), Some(0));
        let now = crate::accounts::now();
        let in_an_hour = now + 3600;
        // Round trip through a date string built from the same civil-calendar formula.
        let days = in_an_hour / 86400;
        let secs = in_an_hour % 86400;
        let z = days as i64 + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        let s = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", secs / 3600, secs % 3600 / 60, secs % 60);
        let left = super::chrono_left(&s).unwrap();
        assert!((3590..=3600).contains(&left), "{left}");
    }
}
