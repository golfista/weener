//! Usage stats for weener's public stats page (the stats service, private: weener-dev's
//! stats/, user 2026-12-10 "code for the server will be closed sourced"; 2026-12-09): how many people
//! use weener right now and which Epic games they play through it. On by default; Steam Settings →
//! weener → "Share usage stats" turns it off (settings.json `shareStats: false`).
//!
//! Every 5 minutes while Steam runs (and at once when an Epic game starts or stops), one small
//! request: a random install id that changes every day, weener's version, and the Epic game running
//! through weener (its AppName and its Epic catalog namespace and item id, public identifiers: the
//! service takes the game's name and picture from Epic's catalog, never from a heartbeat), if any, and
//! Epic's proof that an Epic account is signed in (an ID token, from the launcher's EOS sign-in with
//! `openid`; user 2026-12-10). The service counts only installs whose proof checks out, each Epic
//! account once: it sees the account id and display name inside the proof when it checks it and keeps
//! only a keyed fingerprint (user chose this, "option 1", with the opt-out switch). No friends or
//! anything else. The proof lasts 36 hours; it is kept encrypted (DPAPI) in data\stats-proof.json and
//! renewed 2 hours before it ends, or when the active account changes.
//! Turning the switch off sends one last message (user, 2026-12-10: "when opting out it will send it to
//! the server and store how many people opted out"): `POST /optout { v }`, weener's version only (no id,
//! no proof, no game), once per switch-off (data\stats-state.json remembers the last state; the switch
//! is on by default, so off at the first look counts too). Then nothing is sent.
//! Nothing is sent while STATS_URL is empty.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::State;

/// The stats service's heartbeat address (its `/beat`). Empty: nothing is sent.
const STATS_URL: &str = "https://stats.cantv.us/beat";
const EVERY: Duration = Duration::from_secs(5 * 60);

fn enabled(state: &State) -> bool {
    !STATS_URL.is_empty() && sharing_on(&state.data_dir)
}

/// Whether "Share usage stats" is on, read the way the rest of weener reads settings (`settings.json`,
/// else its last good copy `settings.json.bak`). On when there are no settings yet (the default); a file
/// that exists but can't be read, with no good copy, means off: a corrupt file must never turn sharing
/// on for someone who turned it off (2026-12-15 review). Used by the crash reports too.
pub(crate) fn sharing_on(data_dir: &std::path::Path) -> bool {
    let file = data_dir.join("settings.json");
    let readable = |p: &std::path::Path| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.is_object());
    let unreadable = file.exists() && !readable(&file);
    match crate::rpc::read_settings_file(&file) {
        Ok(v) => !(unreadable && v.as_object().is_none_or(|o| o.is_empty())) && v["shareStats"] != json!(false),
        Err(_) => false,
    }
}

/// Today's random install id (a new one each UTC day, so an install can't be followed over days).
fn daily_id(state: &State) -> String {
    let file = state.data_dir.join("stats-id.json");
    let day = crate::accounts::now() / 86_400;
    if let Some(v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        if v["day"].as_u64() == Some(day) {
            if let Some(id) = v["id"].as_str() {
                return id.to_string();
            }
        }
    }
    let mut b = [0u8; 16];
    if getrandom::getrandom(&mut b).is_err() {
        // (no random source: the clock and the process id still make a day's id nobody else shares)
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b = (n ^ ((std::process::id() as u128) << 96)).to_le_bytes();
    }
    let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let _ = crate::sys::write_atomic(&file, json!({ "day": day, "id": id }).to_string());
    id
}

/// The Epic game running through weener here (its launch file), with its Epic catalog namespace and
/// item id (empty when the library doesn't have them).
fn running_game(state: &State) -> Option<(String, String, String)> {
    let dir = state.data_dir.join("launch");
    let app = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .find_map(|e| std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["appName"].as_str().map(str::to_string)))?;
    let lib = crate::rpc::read_library(state);
    let find = |a: &str| lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(a)).cloned();
    let mut game = find(&app);
    // Fortnite's modes (Festival, Save the World…) are played in Fortnite: they count as Fortnite
    let mut app = app;
    if let Some(base) = game.as_ref().and_then(|g| g["launchVia"].as_str()).map(str::to_string) {
        game = find(&base);
        app = base;
    }
    let game = game.as_ref();
    let ns = game.and_then(|g| g["namespace"].as_str()).unwrap_or("").to_string();
    let item = game.and_then(|g| g["catalogItemId"].as_str()).unwrap_or("").to_string();
    Some((app, ns, item))
}

/// Epic's proof that the active account is signed in (see the top of this file), or None.
fn proof(state: &State) -> Option<String> {
    let (me, cfg) = {
        let a = state.accounts.lock().unwrap();
        let act = a.active()?;
        (act.id.clone(), a.config_dir(&act.id))
    };
    let file = state.data_dir.join("stats-proof.json");
    let now = crate::accounts::now() as i64;
    let mut old: Option<Value> = None;
    if let Some(v) = crate::secret::read_string(&file).and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        if v["account"].as_str() == Some(me.as_str()) && v["exp"].as_i64().unwrap_or(0) > now + 2 * 3600 {
            return v["token"].as_str().map(str::to_string);
        }
        // a failed try is retried after an hour, not every heartbeat; the proof it was renewing (valid
        // until its `exp`, renewal starts 2 hours before) stays in use meanwhile
        if v["account"].as_str() == Some(me.as_str()) && v["tried"].as_i64().unwrap_or(0) > now - 3600 {
            return if v["exp"].as_i64().unwrap_or(0) > now { v["token"].as_str().map(str::to_string) } else { None };
        }
        old = Some(v);
    }
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    match crate::eos::stats_id_token(user["access_token"].as_str()?) {
        Ok((token, exp)) => {
            let _ = crate::secret::write(&file, json!({ "account": me, "token": token, "exp": exp, "got": now }).to_string().as_bytes());
            Some(token)
        }
        Err(e) => {
            crate::log(&format!("stats: proof failed: {e}"));
            // (the old proof stays in the file, still good until its `exp`, with the time of this try)
            let kept = old.filter(|v| v["account"].as_str() == Some(me.as_str()) && v["exp"].as_i64().unwrap_or(0) > now && v["token"].is_string());
            let record = match kept {
                Some(mut v) => {
                    v["tried"] = json!(now);
                    v
                }
                None => json!({ "account": me, "token": null, "tried": now }),
            };
            let _ = crate::secret::write(&file, record.to_string().as_bytes());
            record["token"].as_str().map(str::to_string)
        }
    }
}

fn send(state: &State, game: &Option<(String, String, String)>) {
    let mut body = json!({ "id": daily_id(state), "v": env!("CARGO_PKG_VERSION") });
    if let Some(p) = proof(state) {
        body["proof"] = json!(p);
    }
    if let Some((app, ns, item)) = game {
        body["game"] = json!(app);
        if !ns.is_empty() && !item.is_empty() {
            body["ns"] = json!(ns);
            body["item"] = json!(item);
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
    // Status only, once in a while; never the body.
    // the first heartbeat of each run is logged, and failures at most once an hour, so the log shows
    // whether reporting works (status codes only; second-PC tester's suggestion, 2026-12-10)
    static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    static LAST_ERR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = crate::accounts::now();
    let quiet = |what: String| {
        if now.saturating_sub(LAST_ERR.swap(now, std::sync::atomic::Ordering::SeqCst)) >= 3600 {
            crate::log(&format!("stats: {what}"));
        }
    };
    match agent.post(STATS_URL).header("Content-Type", "application/json").send(body.to_string()) {
        Ok(r) if r.status().as_u16() >= 400 => quiet(format!("HTTP {}", r.status().as_u16())),
        Ok(r) => {
            // the service says whether the heartbeat counted; a proof it couldn't check (Epic takes its
            // signing keys out of service before the proofs expire; found 2026-12-11) is replaced at once,
            // at most once an hour
            if body["proof"].is_string() && r.headers().get("x-weener-counted").and_then(|v| v.to_str().ok()) == Some("0") {
                drop_stale_proof(state);
            }
            if FIRST.swap(false, std::sync::atomic::Ordering::SeqCst) {
                crate::log(&format!("stats: reporting (HTTP {}{})", r.status().as_u16(), if body["proof"].is_string() { ", with Epic's proof" } else { ", no Epic proof: not counted" }));
            }
        }
        Err(e) => quiet(format!("couldn't reach the stats page ({})", e.to_string().chars().take(80).collect::<String>())),
    }
}

/// Forgets a proof the stats page didn't accept, unless it was fetched within the last hour.
fn drop_stale_proof(state: &State) {
    let file = state.data_dir.join("stats-proof.json");
    let now = crate::accounts::now() as i64;
    let got = crate::secret::read_string(&file).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["got"].as_i64()).unwrap_or(0);
    if got > now - 3600 {
        return;
    }
    if std::fs::remove_file(&file).is_ok() {
        crate::log("stats: the stats page didn't accept Epic's proof, getting a new one");
    }
}

/// Sends the one opt-out message when the switch went from on to off since the last look.
fn note_opt_out(state: &State, on: bool) {
    let file = state.data_dir.join("stats-state.json");
    let was_on = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| v["on"] != json!(false)).unwrap_or(true);
    if was_on == on {
        return;
    }
    let _ = crate::sys::write_atomic(&file, json!({ "on": on }).to_string());
    if on || STATS_URL.is_empty() {
        return;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
    let url = STATS_URL.replace("/beat", "/optout");
    match agent.post(&url).header("Content-Type", "application/json").send(json!({ "v": env!("CARGO_PKG_VERSION") }).to_string()) {
        Ok(r) => crate::log(&format!("stats: switched off, told the stats page once (HTTP {})", r.status().as_u16())),
        Err(_) => crate::log("stats: switched off (the opt-out message didn't go through)"),
    }
}

pub fn start(state: Arc<State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        let mut last_sent: Option<Instant> = None;
        let mut last_game: Option<Option<(String, String, String)>> = None;
        loop {
            let on = enabled(&state);
            note_opt_out(&state, on);
            if on {
                let game = running_game(&state);
                let changed = last_game.as_ref() != Some(&game);
                if changed || last_sent.is_none_or(|t| t.elapsed() >= EVERY) {
                    send(&state, &game);
                    last_sent = Some(Instant::now());
                    last_game = Some(game);
                }
            }
            std::thread::sleep(Duration::from_secs(20));
        }
    });
}
