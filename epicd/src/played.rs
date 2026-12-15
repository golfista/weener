//! "Friends who play" on an Epic game's page (CLAUDE.md 2.7; ui/src/epic/friendsPlay.ts).
//!
//! Steam's section lists friends in game now, friends who played in the last two weeks (with
//! hours) and friends who played before. Epic publishes no friends' play time, so weener keeps
//! what it sees: once a minute, every Epic friend whose presence says they play a game adds a
//! minute to that game. Kept per game (EOS product id, "prod-fn") and friend, with per-day minutes
//! for two weeks and a running total, in `data\social-played.json`. Hours shown are therefore the
//! time weener has seen, never more than the real time.

use serde_json::{json, Map, Value};
use std::time::Duration;

const FILE: &str = "social-played.json";
const RECENT_DAYS: u64 = 14;

fn day(t: u64) -> u64 {
    t / 86400
}

fn load() -> Value {
    std::fs::read(crate::social::data_dir().join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}))
}

/// The value as an object: anything else in its place (a file of another shape) is replaced by an
/// empty one, so the thread never dies on it (2026-12-15 review).
fn obj(v: &mut Value) -> &mut Map<String, Value> {
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().unwrap_or_else(|| unreachable!())
}

fn save(v: &Value) {
    let _ = crate::sys::write_atomic(crate::social::data_dir().join(FILE), serde_json::to_vec(v).unwrap_or_default());
}

/// Adds a minute for every friend playing now.
fn tick() {
    let state = crate::social::state_json();
    let now = crate::accounts::now();
    let today = day(now);
    let mut data = load();
    let mut changed = false;
    for f in state["friends"].as_array().into_iter().flatten() {
        if f["playing"] != json!(true) || f["online"] != json!(true) {
            continue;
        }
        let (Some(id), Some(product)) = (f["id"].as_str(), f["product"].as_str()) else { continue };
        let games = obj(&mut data);
        let g = games.entry(product.to_string()).or_insert_with(|| json!({}));
        let e = obj(g).entry(id.to_string()).or_insert_with(|| json!({ "total": 0, "days": {} }));
        obj(e);
        e["last"] = json!(now);
        e["total"] = json!(e["total"].as_u64().unwrap_or(0) + 1);
        let days = obj(&mut e["days"]);
        let k = today.to_string();
        let m = days.get(&k).and_then(Value::as_u64).unwrap_or(0) + 1;
        days.insert(k, json!(m));
        days.retain(|d, _| d.parse::<u64>().map(|d| today.saturating_sub(d) < RECENT_DAYS).unwrap_or(false));
        changed = true;
    }
    if changed {
        save(&data);
    }
}

pub fn start() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60));
        tick();
    });
}

/// `social.played { product }`: Steam's lists for the game, Epic ids and minutes:
/// `{ in_game: [id], played_recently: [{ id, recent, total }], played_ever: [{ id, total }] }`.
pub fn for_product(product: &str) -> Value {
    let state = crate::social::state_json();
    let friends: Vec<&Value> = state["friends"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    let is_friend = |id: &str| friends.iter().any(|f| f["id"].as_str() == Some(id));
    let in_game: Vec<String> = friends
        .iter()
        .filter(|f| f["online"] == json!(true) && f["playing"] == json!(true) && f["product"].as_str() == Some(product))
        .filter_map(|f| f["id"].as_str().map(str::to_string))
        .collect();
    let data = load();
    let today = day(crate::accounts::now());
    let mut recent = Vec::new();
    let mut ever = Vec::new();
    for (id, e) in data[product].as_object().unwrap_or(&Map::new()) {
        if !is_friend(id) {
            continue;
        }
        let total = e["total"].as_u64().unwrap_or(0);
        let mins: u64 = e["days"].as_object().map(|d| d.iter().filter(|(k, _)| k.parse::<u64>().map(|k| today.saturating_sub(k) < RECENT_DAYS).unwrap_or(false)).filter_map(|(_, v)| v.as_u64()).sum()).unwrap_or(0);
        if in_game.iter().any(|x| x == id) || mins > 0 {
            recent.push(json!({ "id": id, "recent": mins, "total": total }));
        } else {
            ever.push(json!({ "id": id, "total": total }));
        }
    }
    // Friends playing now who weener hasn't counted yet still belong in "played recently".
    for id in &in_game {
        if !recent.iter().any(|x| x["id"].as_str() == Some(id)) {
            recent.push(json!({ "id": id, "recent": 0, "total": 0 }));
        }
    }
    json!({ "in_game": in_game, "played_recently": recent, "played_ever": ever })
}
