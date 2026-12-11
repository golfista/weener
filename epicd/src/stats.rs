//! Anonymous usage stats for weener's public stats page (the stats service, private: weener-dev's
//! stats/, user 2026-12-10 "code for the server will be closed sourced"; 2026-12-09): how many people
//! use weener right now and which Epic games they play through it. On by default; Steam Settings →
//! weener → "Share anonymous usage stats" turns it off (settings.json `shareStats: false`).
//!
//! Every 5 minutes while Steam runs (and at once when an Epic game starts or stops), one small
//! request: a random install id that changes every day, weener's version, and the Epic game running
//! through weener (its AppName, title and the public address of its Epic store image, for the stats
//! page's list), if any. No account ids, names, friends or anything else.
//! Nothing is sent while STATS_URL is empty.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::State;

/// The stats service's heartbeat address (its `/beat`). Empty: nothing is sent.
const STATS_URL: &str = "https://weener-stats.bo-account.workers.dev/beat";
const EVERY: Duration = Duration::from_secs(5 * 60);

fn enabled(state: &State) -> bool {
    !STATS_URL.is_empty()
        && std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_none_or(|v| v["shareStats"] != json!(false))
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
    let _ = getrandom::getrandom(&mut b);
    let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let _ = std::fs::write(&file, json!({ "day": day, "id": id }).to_string());
    id
}

/// The Epic game running through weener here (its launch file), with its title and its wide Epic
/// store image (a public Epic CDN address, or empty).
fn running_game(state: &State) -> Option<(String, String, String)> {
    let dir = state.data_dir.join("launch");
    let app = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .find_map(|e| std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["appName"].as_str().map(str::to_string)))?;
    let lib = crate::rpc::read_library(state);
    let game = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app.as_str()));
    let title = game.and_then(|g| g["title"].as_str()).unwrap_or(&app).to_string();
    let art = game
        .and_then(|g| ["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide"].iter().find_map(|k| g["images"][*k].as_str()))
        .filter(|u| u.starts_with("https://cdn1.epicgames.com/") || u.starts_with("https://cdn2.unrealengine.com/") || u.starts_with("https://cdn1.unrealengine.com/"))
        .unwrap_or("")
        .to_string();
    Some((app, title, art))
}

fn send(state: &State, game: &Option<(String, String, String)>) {
    let mut body = json!({ "id": daily_id(state), "v": env!("CARGO_PKG_VERSION") });
    if let Some((app, title, art)) = game {
        body["game"] = json!(app);
        body["title"] = json!(title);
        if !art.is_empty() {
            body["art"] = json!(art);
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into();
    // Status only, once in a while; never the body.
    match agent.post(STATS_URL).header("Content-Type", "application/json").send(body.to_string()) {
        Ok(r) if r.status().as_u16() >= 400 => crate::log(&format!("stats: HTTP {}", r.status().as_u16())),
        Ok(_) => {}
        Err(_) => {}
    }
}

pub fn start(state: Arc<State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        let mut last_sent: Option<Instant> = None;
        let mut last_game: Option<Option<(String, String, String)>> = None;
        loop {
            if enabled(&state) {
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
