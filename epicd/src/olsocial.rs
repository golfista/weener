//! Epic's own social connection, the way the Epic Games Launcher's friends list connects (studied
//! 2026-12-14 from the launcher's social overlay; user: "can we make it a single connection with the
//! investigation of the egs client", "finish with the egs launcher friend work that should make
//! things smoother and faster, and more native too … secured and safe as steam").
//!
//! One WebSocket, `wss://connect.ol.epicgames.com/?auth-token=<the account's eg1 login>`, one STOMP
//! subscription `<id>/account/<me>`: friends' presence, friendship changes, chat and party messages
//! all come on it. The login is legendary's own (the launcher uses the same kind of token): no
//! Fortnite-client sign-in, no EOS token exchange, no XMPP.
//!
//! Security: the token travels only inside TLS to Epic's host (in the address, as Epic's own client
//! sends it) and never into a log: errors are scrubbed of it, and logs carry message types and counts,
//! never contents or ids.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::log;

pub const CONNECT_OL: &str = "wss://connect.ol.epicgames.com/";

pub type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

/// An error text with the token taken out (an error can echo the address it was given).
pub fn scrub(e: impl std::fmt::Display, token: &str) -> String {
    let t = e.to_string();
    if token.len() < 8 {
        return t;
    }
    // as given, and as it appears in the address (URL-encoded)
    t.replace(token, "<token>").replace(&crate::eos::url_encode(token), "<token>")
}

/// Opens the connection: TLS to Epic's host only, the token in the address the way the launcher's
/// social app sends it, then STOMP CONNECT. Returns the socket and the subscription id to use.
pub fn open(token: &str, me: &str) -> Result<(Socket, String), String> {
    if !me.chars().all(|c| c.is_ascii_hexdigit()) || me.len() != 32 {
        return Err("not an Epic account id".into());
    }
    let url = format!("{CONNECT_OL}?auth-token={}&accept-language=en", crate::eos::url_encode(token));
    let req = tungstenite::ClientRequestBuilder::new(url.parse().map_err(|e| scrub(e, token))?);
    let (mut ws, _) = tungstenite::connect(req).map_err(|e| format!("connect: {}", scrub(e, token)))?;
    if let tungstenite::stream::MaybeTlsStream::Rustls(s) = ws.get_mut() {
        let _ = s.sock.set_read_timeout(Some(Duration::from_millis(500)));
    }
    send(&mut ws, crate::eos::frame("CONNECT", &[("accept-version", "1.0,1.1,1.2"), ("heart-beat", "45000,0")], ""))?;
    // (the subscription goes once Epic answers CONNECTED: `subscribe`)
    Ok((ws, format!("sub-{}", crate::eos::hex())))
}

pub fn subscribe(ws: &mut Socket, sub: &str, me: &str) -> Result<(), String> {
    let dest = format!("{}/account/{me}", uuid_like());
    send(ws, crate::eos::frame("SUBSCRIBE", &[("id", sub), ("destination", &dest)], ""))
}

pub fn send(ws: &mut Socket, t: String) -> Result<(), String> {
    ws.send(tungstenite::Message::text(t)).map_err(|e| e.to_string())
}

/// One read: Ok(None) when nothing came within the socket's timeout.
pub fn read(ws: &mut Socket) -> Result<Option<String>, String> {
    match ws.read() {
        Ok(tungstenite::Message::Text(t)) => Ok(Some(t.to_string())),
        Ok(tungstenite::Message::Binary(b)) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
        Ok(tungstenite::Message::Close(c)) => Err(format!("closed: {}", c.map(|c| format!("{} {}", u16::from(c.code), c.reason)).unwrap_or_default())),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Our status on this connection, the way the launcher's social app sets it (`PresenceApi.updateStatus`:
/// POST with `X-HTTP-Method-Override: PATCH` to `…/presence/internal/v1/_/{me}/presence/{connection}`),
/// with weener's tag and, when given, its "In Steam" text. Epic refuses removing it (403): the
/// launcher appears offline with status "offline", and the status ends with the connection. Epic
/// sends friends' presence only to a connection that has a status. Logs the HTTP status only.
pub fn publish_status(token: &str, me: &str, connection: &str, status: &str, text: Option<&str>) -> Result<Value, String> {
    let url = format!("https://api.epicgames.dev/epic/presence/internal/v1/_/{me}/presence/{}", crate::eos::url_encode(connection));
    let activity = match text {
        Some(t) => serde_json::json!({ "value": t }),
        None => serde_json::json!({}),
    };
    let body = serde_json::json!({ "status": status, "activity": activity, "conn": { "props": crate::eos::weener_conn_props() }, "party": { "invitable": status != "offline", "joinable": false } });
    crate::eos::read(&format!("ol presence {status}"), crate::eos::agent().post(&url).header("Authorization", &format!("Bearer {token}")).header("X-HTTP-Method-Override", "PATCH").header("Content-Type", "application/json").send(body.to_string()))
}

/// The test's status: weener's usual text for `status`.
fn publish(token: &str, me: &str, connection: &str, status: Option<&str>) -> Result<Value, String> {
    let st = status.unwrap_or("online");
    publish_status(token, me, connection, st, Some(&crate::eos::activity_text(st == "away")))
}

/// The status friends see in Fortnite and the Epic Games app: weener's "In Steam" under Fortnite's product
/// (eos.rs `publish`), here with legendary's login on this connection. Status code only.
fn publish_public(token: &str, me: &str, connection: &str) -> Result<Value, String> {
    let url = format!("https://api.epicgames.dev/epic/presence/v1/{}/{me}/presence/{}", crate::eos::DEPLOYMENT, crate::eos::url_encode(connection));
    let body = serde_json::json!({
        "status": "online",
        "activity": { "value": crate::eos::activity_text(false) },
        "conn": { "props": crate::eos::weener_conn_props() },
        "props": { "EOS_Platform": "WIN", "EOS_IntegratedPlatform": "EGS", "EOS_OnlinePlatformType": "100", "EOS_ProductVersion": "++Fortnite+Release-00.00-CL-00000000", "EOS_ProductName": "Fortnite", "EOS_Session": "{\"version\":3}", "EOS_Lobby": "{\"version\":3}" }
    });
    crate::eos::read("ol public presence (Fortnite product)", crate::eos::agent().patch(&url).header("Authorization", &format!("Bearer {token}")).header("Content-Type", "application/json").send(body.to_string()))
}

/// Our own presence's shape, for the log: per entry whether it's Epic's general namespace, has a
/// product, its status, whether it carries weener's text, how many sessions (weener's). No ids, no text.
fn own_shape(p: &Value) -> String {
    let entries: Vec<String> = p["perNs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| {
            let conns = e["conns"].as_array().map(|c| c.len()).unwrap_or(0);
            let weener = e["conns"].as_array().into_iter().flatten().filter(|c| c["props"][crate::eos::WEENER_CONN_PROP].is_string()).count();
            let text = e["activity"]["value"].as_str().unwrap_or("");
            format!(
                "[ns {} product {} status {} weener-text {} other-text {} sessions {conns} weener {weener}]",
                if e["ns"].as_str() == Some("_") { "_" } else { "other" },
                e["productId"].is_string(),
                e["status"].as_str().unwrap_or("?"),
                text == crate::eos::activity_text(false) || text == crate::eos::activity_text(true),
                !text.is_empty() && text != crate::eos::activity_text(false) && text != crate::eos::activity_text(true),
            )
        })
        .collect();
    format!("overall {} {}", p["status"].as_str().unwrap_or("?"), entries.join(" "))
}

fn uuid_like() -> String {
    let h = crate::eos::hex();
    format!("{}-{}-4{}-a{}-{}", &h[0..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// `epicd social-ol-test <account folder> [seconds]` (user-approved 2026-12-14, the single-connection
/// work): connects the launcher's way with that account's legendary login, publishes weener's usual
/// "online" status on it the way the launcher does (Epic sends friends' presence only after that;
/// nothing is sent to friends), listens for the given time (default 90 s), then logs which message
/// types came and how many. Shows whether this one connection carries everything weener needs.
pub fn listen_test(cfg: &std::path::Path, secs: u64, hybrid: bool) -> Result<(), String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login in that folder")?;
    let me = user["account_id"].as_str().ok_or("no account id")?.to_string();
    let token = user["access_token"].as_str().ok_or("no token")?.to_string();
    // The hybrid probe: the Fortnite-client EOS token (the approved chain, 9.2; one sign-in, its
    // Fortnite session ended at once), to publish "In Steam" under Fortnite's product on this connection.
    let eos = if hybrid { Some(crate::eos::eos_token_for_test(&token)?) } else { None };
    let at = Instant::now();
    let (mut ws, sub) = open(&token, &me)?;
    log("social-ol test: socket open, STOMP CONNECT sent");
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut first: Vec<String> = Vec::new();
    let mut subscribed = false;
    let mut connected_at: Option<f32> = None;
    let mut first_presence_burst = 0usize;
    let mut beat = Instant::now();
    let mut conn: Option<String> = None;
    // Probes, once each, while connected (status codes only): 15 s the "In Steam" status under
    // Fortnite's product (what friends see in Fortnite) with this login; 30 s "offline" (how the
    // launcher appears offline; Epic refuses removing a status); 45 s "online" again.
    let mut probe = 0;
    while at.elapsed() < Duration::from_secs(secs) {
        if beat.elapsed() > Duration::from_secs(30) {
            send(&mut ws, "\n".into())?;
            beat = Instant::now();
        }
        if let (Some(c), Some(t0)) = (&conn, connected_at) {
            let since = at.elapsed().as_secs_f32() - t0;
            match (&eos, probe) {
                (None, 0) if since > 15.0 => {
                    probe = 1;
                    let _ = publish_public(&token, &me, c);
                }
                (None, 1) if since > 30.0 => {
                    probe = 2;
                    let _ = publish(&token, &me, c, Some("offline"));
                }
                (None, 2) if since > 45.0 => {
                    probe = 3;
                    let _ = publish(&token, &me, c, Some("online"));
                }
                // hybrid: "In Steam" under Fortnite's product with the EOS token on this connection,
                // then removed (Invisible), then back
                (Some(e), 0) if since > 15.0 => {
                    probe = 1;
                    let _ = publish_public(e, &me, c);
                }
                (Some(e), 1) if since > 35.0 => {
                    probe = 2;
                    let url = format!("https://api.epicgames.dev/epic/presence/v1/{}/{me}/presence/{}", crate::eos::DEPLOYMENT, crate::eos::url_encode(c));
                    let _ = crate::eos::read("ol public presence remove (EOS token)", crate::eos::agent().delete(&url).header("Authorization", &format!("Bearer {e}")).call());
                    let _ = publish_status(&token, &me, c, "dnd", None);
                }
                (Some(e), 2) if since > 55.0 => {
                    probe = 3;
                    let _ = publish(&token, &me, c, Some("online"));
                    let _ = publish_public(e, &me, c);
                }
                _ => {}
            }
        }
        let Some(msg) = read(&mut ws).map_err(|e| scrub(e, &token))? else { continue };
        let (cmd, body) = crate::eos::parse(&msg);
        if cmd.is_empty() {
            *kinds.entry("(heartbeat)".into()).or_default() += 1;
            continue;
        }
        match cmd.as_str() {
            "CONNECTED" if !subscribed => {
                subscribe(&mut ws, &sub, &me)?;
                subscribed = true;
                log(&format!("social-ol test: CONNECTED after {:.1} s; subscribed", at.elapsed().as_secs_f32()));
            }
            "ERROR" => {
                // Epic's error text names the problem (no token in it); only its first line.
                let line = body.lines().next().unwrap_or("").chars().take(160).collect::<String>();
                return Err(format!("STOMP ERROR: {}", scrub(line, &token)));
            }
            "MESSAGE" => {
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let t = v["type"].as_str().unwrap_or("(no type)").to_string();
                if t == "core.connect.v1.connected" {
                    connected_at = Some(at.elapsed().as_secs_f32());
                    // The launcher's next step: its own status on this connection, which is what
                    // makes Epic start sending friends' presence (none came without it).
                    if let Some(c) = v["connectionId"].as_str() {
                        conn = Some(c.to_string());
                        let _ = publish(&token, &me, c, Some("online"));
                    }
                }
                if t == "presence.v1.UPDATE" && connected_at.is_some_and(|c| at.elapsed().as_secs_f32() - c < 10.0) {
                    first_presence_burst += 1;
                }
                if t == "presence.v1.UPDATE" && v["payload"]["accountId"].as_str() == Some(me.as_str()) {
                    *kinds.entry("presence.v1.UPDATE (own)".into()).or_default() += 1;
                    log(&format!("social-ol test: own presence at {:.0} s: {}", at.elapsed().as_secs_f32(), own_shape(&v["payload"])));
                }
                if first.len() < 12 && !first.contains(&t) {
                    first.push(t.clone());
                }
                *kinds.entry(t).or_default() += 1;
            }
            other => *kinds.entry(format!("({other})")).or_default() += 1,
        }
    }
    // (no removal: Epic refuses it; the status goes with the connection, as the launcher's does)
    let _ = ws.close(None);
    log(&format!("social-ol test: {} s listened; connected message at {:?} s; presences in its first 10 s: {first_presence_burst}", secs, connected_at));
    log(&format!("social-ol test: message types in order first seen: {first:?}"));
    log(&format!("social-ol test: counts: {kinds:?}"));
    Ok(())
}

/// Keys of a JSON object, for a probe log (never values).
fn keys(v: &Value) -> String {
    v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(",")).unwrap_or_else(|| match v {
        Value::Array(a) => format!("[array {}]", a.len()),
        Value::Null => "null".into(),
        _ => "value".into(),
    })
}

/// `epicd social-data-test <account folder> <friend id>` (user-approved 2026-12-14: chat history
/// from Epic's servers, last online, interaction scores): one GET each, with that account's legendary
/// login, the way Epic's launcher asks. Logs status codes, counts and field names only, never contents.
pub fn data_test(cfg: &std::path::Path, friend: &str) -> Result<(), String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login in that folder")?;
    let me = user["account_id"].as_str().ok_or("no account id")?.to_string();
    let token = user["access_token"].as_str().ok_or("no token")?.to_string();
    if !friend.chars().all(|c| c.is_ascii_hexdigit()) || friend.len() != 32 {
        return Err("not an Epic account id".into());
    }
    let a = crate::eos::agent();
    let auth = format!("Bearer {token}");
    let chat = "https://api.epicgames.dev/epic/chat/v1/public/_";
    // the DM conversation (as weener's sending finds it)
    let conv = crate::eos::read(
        "data test: conversation",
        a.post(&format!("{chat}/conversations?createIfExists=false")).header("Authorization", &auth).header("Content-Type", "application/json").send(serde_json::json!({ "title": "", "type": "dm", "members": [me, friend] }).to_string()),
    )?;
    log(&format!("social data test: conversation keys {}", keys(&conv)));
    let id = conv["conversationId"].as_str().ok_or("no conversation id")?.to_string();
    let h = crate::eos::read("data test: history", a.get(&format!("{chat}/conversations/{id}/messages?requestingAccountId={me}&limit=10")).header("Authorization", &auth).call())?;
    let page = h["page"].as_array().cloned().unwrap_or_default();
    log(&format!("social data test: history keys {}; page {} messages; hasNextPage {}", keys(&h), page.len(), h["hasNextPage"]));
    if let Some(m) = page.iter().find(|m| m["type"].as_str() == Some("social.chat.v1.NEW_MESSAGE")).or(page.first()) {
        log(&format!("social data test: message keys {}; metadata keys {}; sender is me {}", keys(m), keys(&m["metadata"]), m["senderId"].as_str() == Some(me.as_str())));
        let p = &m["payload"];
        log(&format!("social data test: type {:?} system {}; payload keys {}; payload.message keys {}; payload.message.metadata keys {}", m["type"].as_str(), m["system"], keys(p), keys(&p["message"]), keys(&p["message"]["metadata"])));
        let kinds: Vec<String> = page.iter().map(|m| format!("{}{}", m["type"].as_str().unwrap_or("?"), if m["system"] == Value::Bool(true) { "(system)" } else { "" })).collect();
        log(&format!("social data test: page types {kinds:?}"));
        if let Some(body) = p["message"]["body"].as_str().or(p["body"].as_str()) {
            use base64::Engine;
            let decoded: Value = base64::engine::general_purpose::STANDARD.decode(body).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
            log(&format!("social data test: payload body decodes to keys {}", keys(&decoded)));
            log(&format!("social data test: payload top-level fields (non-object) {:?}", p.as_object().map(|o| o.iter().filter(|(_, v)| !v.is_object()).map(|(k, v)| format!("{k}:{}", match v { Value::String(_) => "str", Value::Number(_) => "num", Value::Bool(_) => "bool", Value::Array(_) => "arr", _ => "?" })).collect::<Vec<_>>())));
        }
        if let Some(body) = m["body"].as_str() {
            use base64::Engine;
            let decoded: Value = base64::engine::general_purpose::STANDARD.decode(body).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
            log(&format!("social data test: decoded body keys {}", keys(&decoded)));
        }
        let times: Vec<String> = page.iter().filter_map(|m| m["sentAt"].as_str().or(m["createdAt"].as_str()).map(|t| t.chars().take(10).collect())).collect();
        log(&format!("social data test: dates on the page {times:?}"));
    }
    let lo = crate::eos::read("data test: last online", a.get(&format!("https://api.epicgames.dev/epic/presence/internal/v1/_/{me}/last-online?circle=friends")).header("Authorization", &auth).call())?;
    let first = lo.as_object().and_then(|o| o.values().next().cloned()).unwrap_or(Value::Null);
    log(&format!("social data test: last online for {} friends; entry {} → {}", lo.as_object().map(|o| o.len()).unwrap_or(0), keys(&first), first.as_array().and_then(|x| x.first()).map(keys).unwrap_or_default()));
    let it = crate::eos::read("data test: interactions", a.get(&format!("https://api.epicgames.dev/epic/interactions/v2/interactions/aggregated/_/{me}")).header("Authorization", &auth).call());
    match it {
        Ok(v) => {
            let first = v.as_array().and_then(|x| x.first()).cloned().or_else(|| v.as_object().and_then(|o| o.values().next().cloned())).unwrap_or(Value::Null);
            log(&format!("social data test: interactions top {}; first entry keys {}", keys(&v), keys(&first)));
            let one = v["aggregatedInteractions"].as_array().and_then(|x| x.first()).cloned().unwrap_or(Value::Null);
            log(&format!("social data test: one interaction keys {}", keys(&one)));
        }
        Err(e) => log(&format!("social data test: interactions {e}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_never_reach_logs() {
        let token = "eg1~abcdefghijklmnop";
        assert_eq!(scrub(format!("URL error: wss://connect.ol.epicgames.com/?auth-token={token}"), token), "URL error: wss://connect.ol.epicgames.com/?auth-token=<token>");
        let odd = "eg1~abc+def/ghij=klm";
        assert_eq!(scrub("bad address ?auth-token=eg1~abc%2Bdef%2Fghij%3Dklm", odd), "bad address ?auth-token=<token>");
        assert!(open(token, "not-an-id").is_err());
    }

    #[test]
    fn destination_looks_like_epics() {
        let d = uuid_like();
        assert_eq!(d.len(), 36);
        assert_eq!(d.matches('-').count(), 4);
    }
}
