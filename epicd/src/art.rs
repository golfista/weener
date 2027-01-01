//! Library artwork for Epic games, in Steam's own formats.
//!
//! First source that has it wins:
//! 1. Steam's official art, when the game is also sold on Steam (title match via the store
//!    search, checked against the developer). Exact library formats.
//! 2. Epic's store art (portrait key art, wide banner, logo). The UI crops it to Steam's
//!    shapes (`crop` = target width/height) before handing it to SetCustomArtworkForApp.
//! (SteamGridDB, looked up by Epic ID with the user's key, slots in between 1 and 2 later.)
//!
//! Results are cached in `weener\data\art\<AppName>.json`, each asset with a fingerprint of
//! its bytes. The cache is re-resolved when its inputs change (Epic replaced an image, the
//! game updated) or when it is older than `MAX_AGE`, which picks up new art on Steam; the
//! fingerprints then say which assets really changed. `pending()` decides what to apply and
//! never touches art the user set themselves (see there).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

/// The most a download from the art server or a store is read for (a hostile or broken server must not fill memory).
const MAX_BODY: u64 = 64 * 1024 * 1024;

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .user_agent("weener/0.1 (Steam client mod)")
        .build()
        .new_agent()
}

fn get_bytes(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut res = agent.get(url).call().ok()?;
    let mut buf = Vec::new();
    res.body_mut().as_reader().take(MAX_BODY).read_to_end(&mut buf).ok()?; // (capped: review 2026-12-15 nit)
    (!buf.is_empty()).then_some(buf)
}

fn get_json(agent: &ureq::Agent, url: &str) -> Option<Value> {
    serde_json::from_slice(&get_bytes(agent, url)?).ok()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Lowercase letters and digits only, so "Rocket League®" == "rocket league".
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Finds the same game on Steam: exact (normalised) title, developer not contradicting.
fn steam_appid(agent: &ureq::Agent, title: &str, developer: Option<&str>) -> Option<u64> {
    // Steam's search finds nothing for "Rocket League®": search without trademark symbols.
    let term: String = title.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
    let search = get_json(agent, &format!("https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US", encode(term.trim())))?;
    let want = norm(title);
    let item = search["items"].as_array()?.iter().find(|i| i["name"].as_str().is_some_and(|n| norm(n) == want))?;
    let id = item["id"].as_u64()?;
    if let Some(dev) = developer.filter(|d| !d.is_empty()) {
        let details = get_json(agent, &format!("https://store.steampowered.com/api/appdetails?appids={id}&filters=basic"));
        let devs: Vec<String> = details
            .as_ref()
            .and_then(|d| d[id.to_string()]["data"]["developers"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(norm))
            .collect();
        let d = norm(dev);
        if !devs.is_empty() && !devs.iter().any(|x| x.contains(&d) || d.contains(x.as_str())) {
            return None;
        }
    }
    Some(id)
}

/// Re-check sources after this long even when nothing in the library changed.
const MAX_AGE: u64 = 3 * 24 * 3600;
/// A lookup that found no cover (offline, a store down) is tried again after this long.
const RETRY_INCOMPLETE: u64 = 2 * 3600;

/// FNV-1a 64: a stable fingerprint of image bytes.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// What the art depends on, besides time: Epic's image versions, the game's title and version.
pub(crate) fn inputs(game: &Value, sgdb: bool) -> String {
    // "v2": bump when the asset set changes (v2 added icons), so caches are re-resolved once.
    // (The game's own .exe icon is added to a cached answer without re-resolving, below.)
    // The server's revision of the game's links: new links on the server re-resolve the cache.
    let epic_first = if epic_key_art_first(game) {
        let rev = server_art(game).and_then(|a| a["rev"].as_str().map(str::to_string)).unwrap_or_default();
        format!("|epic-key-art=6|srv={rev}")
    } else if let Some(rev) = server_art(game).and_then(|a| a["rev"].as_str().map(str::to_string)) {
        // other games the server lists (Fortnite's modes: their icons); `start_watch` compares this
        format!("|srv={rev}")
    } else {
        String::new()
    };
    format!("v2|{}|{}|{}|sgdb={sgdb}{epic_first}", game["title"], game["imageVersions"], game["installed"]["version"])
}

/// Fortnite is on no other store, and SteamGridDB's top-voted cover and header are the 2017
/// Save the World key art (user, 2026-12-12: "now we are doing the fn images", Rocket League's
/// look official). Epic's own store art is the current season's and changes with each season
/// (`imageVersions` is in the inputs), so it wins for the cover and the header. The hero and logo
/// come from the PlayStation Store (`ps_hero_logo`): Epic's wide art has the FORTNITE title in it,
/// and Steam draws the logo over the hero. SteamGridDB's stay when PlayStation's can't be read.
fn epic_key_art_first(game: &Value) -> bool {
    game["appName"].as_str() == Some("Fortnite")
}

/// Cover and header from Epic's store art, for the games in `epic_key_art_first`.
/// Crops: `[w, h, top]`, `top` = where the cut is taken (0 top, 0.5 centre); key art keeps its
/// faces near the top, so the header is cut mostly from the bottom.
fn epic_key_art(agent: &ureq::Agent, game: &Value) -> serde_json::Map<String, Value> {
    let images = &game["images"];
    let mut assets = serde_json::Map::new();
    if let Some(u) = images["DieselGameBoxTall"].as_str() {
        if let Some(b) = get_bytes(agent, u) {
            assets.insert("capsule".into(), asset(b, ext_of(u), Some((600, 900))));
        }
    }
    // No icon from Epic's catalog: its AndroidIcon follows the season (purple in Chapter 7) and
    // Fortnite's icon is always the default blue "F" (user, 2026-12-13), which weener's art server
    // gives (or the installed game's own .exe).
    if let Some(u) = images["DieselGameBox"].as_str() {
        if let Some(b) = get_bytes(agent, u) {
            let mut a = asset(b, ext_of(u), Some((920, 430)));
            a["crop"] = json!([920, 430, 0.16]);
            assets.insert("header".into(), a);
        }
    }
    assets
}

/// weener's art list (stats.cantv.us, closed source like the rest of the stats service; user,
/// 2026-12-12: "in a server, can we keep like the up to date urls so a weener install just fetches
/// cantv and updates faster"): the server checks Epic's catalog and the PlayStation Store every 30
/// minutes and keeps the current links of games like Fortnite, so installs ask it one small question
/// instead of reading the stores (the PlayStation page is 1 MB) and see new art within the hour
/// (`start_watch`). When it can't be reached, epicd reads the stores itself (below).
const ART_SERVER: &str = "https://stats.cantv.us/api/art";
/// How long an answer from the server is used before asking again.
const ART_SERVER_TTL: Duration = Duration::from_secs(25 * 60);

/// Tests: the art server counts as unreachable (no network), for the next 25 minutes.
#[cfg(test)]
pub(crate) fn offline_art_server() {
    *server_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), None));
}

fn server_cache() -> &'static std::sync::Mutex<Option<(std::time::Instant, Option<Value>)>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, Option<Value>)>>> = std::sync::OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

/// Whether the last ask reached the server (a failed one keeps the old list, which mustn't count as
/// new links: "art: new links …" was logged during an outage, second PC 2026-12-12).
static SERVER_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The server's art list, asked at most every `ART_SERVER_TTL` (or now with `force`).
fn server_list(force: bool) -> Option<Value> {
    let mut c = server_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = c.as_ref() {
        if !force && at.elapsed() < ART_SERVER_TTL {
            return v.clone();
        }
    }
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("weener/0.1 (Steam client mod)")
        .build()
        .new_agent();
    let v = get_json(&agent, ART_SERVER).filter(|v| v["games"].is_object());
    SERVER_OK.store(v.is_some(), std::sync::atomic::Ordering::Relaxed);
    // said in epicd.log (user, 2026-12-12: "if the server fails tell the weener stuff when fetching
    // and fallback to epic"); art then comes from the stores themselves
    if v.is_none() {
        crate::log("art: weener's art server (stats.cantv.us) didn't answer; art comes straight from Epic and the PlayStation Store");
    }
    // a failed answer keeps the last good one, and is retried after the same wait
    let keep = v.clone().or_else(|| c.as_ref().and_then(|(_, old)| old.clone()));
    *c = Some((std::time::Instant::now(), keep.clone()));
    keep
}

/// The server's entry for a game: `{ rev, assets: { kind: { url, crop? } } }`.
fn server_art(game: &Value) -> Option<Value> {
    let app = game["appName"].as_str()?;
    let entry = server_list(false)?["games"][app].clone();
    entry["assets"].as_object().is_some_and(|a| !a.is_empty()).then_some(entry)
}

/// Where Steam draws the logo on the banner, as the server gives it (Steam's own logo position:
/// `{ pinnedPosition, nWidthPct, nHeightPct }`), checked; None when absent or not one of Steam's.
fn logo_position(v: &Value) -> Option<Value> {
    let pin = v["pinnedPosition"].as_str().filter(|p| ["BottomLeft", "UpperLeft", "CenterCenter", "UpperCenter", "BottomCenter"].contains(p))?;
    let pct = |k: &str| v[k].as_f64().filter(|n| (1.0..=100.0).contains(n));
    Some(json!({ "pinnedPosition": pin, "nWidthPct": pct("nWidthPct")?, "nHeightPct": pct("nHeightPct")? }))
}

/// Only the stores' own image hosts are downloaded from links the server gives.
fn allowed_art_url(url: &str) -> bool {
    ["https://cdn1.epicgames.com/", "https://cdn2.unrealengine.com/", "https://image.api.playstation.com/", "https://stats.cantv.us/art/"]
        .iter()
        .any(|p| url.starts_with(p))
        && url.len() < 500
}

/// The server's links downloaded, in the cache's asset format. Kinds: capsule, header, hero, logo.
fn server_assets(agent: &ureq::Agent, entry: &Value) -> serde_json::Map<String, Value> {
    let mut assets = serde_json::Map::new();
    for kind in ["capsule", "header", "hero", "logo", "icon"] {
        let a = &entry["assets"][kind];
        let Some(url) = a["url"].as_str().filter(|u| allowed_art_url(u)) else { continue };
        let Some(b) = get_bytes(agent, url) else { continue };
        // a logo must be a PNG (transparency); an icon may be a JPEG (the PlayStation Store's tiles
        // are, whatever the link says): Steam's UI turns it into a PNG
        let is_png = b.starts_with(b"\x89PNG");
        if kind == "logo" && !is_png {
            continue;
        }
        if kind == "icon" && !is_png && !b.starts_with(&[0xff, 0xd8]) {
            continue;
        }
        let ext = if is_png { "png" } else if kind == "icon" { "jpg" } else { ext_of(url) };
        let mut v = asset(b, ext, None);
        // crop: [w, h] or [w, h, top]
        if let Some(c) = a["crop"].as_array() {
            let n: Vec<f64> = c.iter().filter_map(Value::as_f64).collect();
            let ok = (n.len() == 2 || n.len() == 3) && n.len() == c.len() && n[0] >= 1.0 && n[0] <= 8192.0 && n[1] >= 1.0 && n[1] <= 8192.0 && n.get(2).is_none_or(|t| (0.0..=1.0).contains(t));
            if ok {
                v["crop"] = Value::Array(c.clone());
            }
        }
        assets.insert(kind.into(), v);
    }
    assets
}

/// Every 30 minutes: when the server's links for a game in the library changed (its cached art was
/// resolved with another revision), the UI re-syncs, which resolves and applies the new art.
pub fn start_watch(state: std::sync::Arc<crate::state::State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(90));
        loop {
            if let Some(list) = server_list(true).filter(|_| SERVER_OK.load(std::sync::atomic::Ordering::Relaxed)) {
                let dir = state.data_dir.join("art");
                let stale = list["games"].as_object().into_iter().flatten().any(|(app, e)| {
                    let Some(rev) = e["rev"].as_str() else { return false };
                    let Some(cached) = std::fs::read_to_string(dir.join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return false };
                    !cached["inputs"].as_str().unwrap_or("").contains(&format!("|srv={rev}"))
                });
                if stale {
                    crate::log("art: new links on the art server; syncing the library's art");
                    state.emit("library.changed", crate::rpc::read_library(&state));
                }
            }
            std::thread::sleep(Duration::from_secs(30 * 60));
        }
    });
}

/// Fortnite's PlayStation Store concept (public page, no sign-in). PlayStation keeps the
/// current season's art in separate roles (user, 2026-12-12: "in ps5 they have a wide banner"):
/// the PS5 game hub background without the title (`GAMEHUB_COVER_ART`, 3840x2160) and the
/// season's logo alone (`LOGO`, transparent PNG): exactly Steam's hero and logo. Epic's own
/// catalog has only art with the title in it.
const PS_CONCEPT: &str = "https://store.playstation.com/en-us/concept/228748";

/// First image URL the page gives for a media role (the concept's own media come first).
fn ps_media(page: &str, role: &str) -> Option<String> {
    let key = format!(r#""role":"{role}","type":"IMAGE","url":""#);
    let start = page.find(&key)? + key.len();
    let url = &page[start..start + page[start..].find('"')?];
    url.starts_with("https://image.api.playstation.com/").then(|| url.to_string())
}

/// Hero and logo from the PlayStation Store, for the games in `epic_key_art_first`.
fn ps_hero_logo(agent: &ureq::Agent) -> serde_json::Map<String, Value> {
    let mut assets = serde_json::Map::new();
    let Some(page) = get_bytes(agent, PS_CONCEPT).and_then(|b| String::from_utf8(b).ok()) else { return assets };
    if let Some(u) = ps_media(&page, "GAMEHUB_COVER_ART") {
        if let Some(b) = get_bytes(agent, &u) {
            // Faces are near the top of the key art; Steam's play bar covers the bottom.
            let mut a = asset(b, ext_of(&u), Some((3840, 1240)));
            a["crop"] = json!([3840, 1240, 0.0]);
            assets.insert("hero".into(), a);
        }
    }
    if let Some(u) = ps_media(&page, "LOGO") {
        if let Some(b) = get_bytes(agent, &u).filter(|b| b.starts_with(b"\x89PNG")) {
            assets.insert("logo".into(), asset(b, "png", None));
        }
    }
    assets
}

/// SteamGridDB (with the user's API key): the game found by exact title, then its top-voted
/// grid (600x900), hero, logo and icon. NSFW / humor / epilepsy-tagged art is excluded (API
/// defaults). Returns the assets found.
fn steamgriddb(agent: &ureq::Agent, key: &str, title: &str) -> serde_json::Map<String, Value> {
    let mut assets = serde_json::Map::new();
    let get = |url: &str| -> Option<Value> {
        let mut res = agent.get(url).header("Authorization", &format!("Bearer {key}")).call().ok()?;
        let mut buf = Vec::new();
        res.body_mut().as_reader().take(MAX_BODY).read_to_end(&mut buf).ok()?; // (capped: review 2026-12-15 nit)
        serde_json::from_slice(&buf).ok()
    };
    let term: String = title.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
    let Some(found) = get(&format!("https://www.steamgriddb.com/api/v2/search/autocomplete/{}", encode(term.trim()))) else { return assets };
    let want = norm(title);
    let Some(id) = found["data"].as_array().and_then(|d| d.iter().find(|g| g["name"].as_str().is_some_and(|n| norm(n) == want))).and_then(|g| g["id"].as_u64()) else {
        return assets;
    };
    let first = |path: &str| -> Option<(Vec<u8>, &'static str)> {
        let v = get(&format!("https://www.steamgriddb.com/api/v2/{path}"))?;
        let url = v["data"].as_array()?.first()?["url"].as_str()?.to_string();
        get_bytes(agent, &url).map(|b| (b, ext_of(&url)))
    };
    if let Some((b, e)) = first(&format!("grids/game/{id}?dimensions=600x900")) {
        assets.insert("capsule".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("grids/game/{id}?dimensions=920x430,460x215")) {
        assets.insert("header".into(), asset(b, e, Some((920, 430))));
    }
    if let Some((b, e)) = first(&format!("heroes/game/{id}")) {
        assets.insert("hero".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("logos/game/{id}")) {
        assets.insert("logo".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("icons/game/{id}?mimes=image/png")) {
        assets.insert("icon".into(), asset(b, e, Some((256, 256))));
    }
    assets
}

/// weener's SteamGridDB relay (stats.cantv.us/api/sgdb): the same art as `steamgriddb`, found with
/// weener's own key on the server; the pictures come from SteamGridDB's image server (no key there).
const SGDB_RELAY: &str = "https://stats.cantv.us/api/sgdb";

/// The relay's answer for a title: only a 200 with `found` true or false is one. HTTP 429 (too many
/// lookups from this address), 5xx (503 while the server has no key, a Cloudflare error) and anything else
/// is "no answer, try later": never read as "not found", which would be stored and not asked again for a
/// day (leftover of the 2026-12-15 review; checked here instead of leaving it to the HTTP client's default).
fn relay_get(agent: &ureq::Agent, url: &str) -> Option<Value> {
    let Ok(mut res) = agent.get(url).config().http_status_as_error(false).build().call() else {
        relay_backoff();
        return None;
    };
    let status = res.status().as_u16();
    if status != 200 {
        if status == 429 || status >= 500 {
            crate::log(&format!("art: weener's SteamGridDB relay answered HTTP {status}; trying again later"));
            relay_backoff();
        }
        return None;
    }
    let mut buf = Vec::new();
    res.body_mut().as_reader().take(MAX_BODY).read_to_end(&mut buf).ok()?;
    serde_json::from_slice::<Value>(&buf).ok().filter(|v| v["found"].is_boolean())
}

/// After an HTTP 429, a 5xx or no connection the relay isn't asked again for this long, so one sync of 200 games
/// doesn't send the rest of them into its rate limit (300 lookups an hour per address) or an outage.
const RELAY_BACKOFF_SECS: u64 = 300;
static RELAY_QUIET_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn relay_backoff() {
    RELAY_QUIET_UNTIL.store(crate::accounts::now() + RELAY_BACKOFF_SECS, std::sync::atomic::Ordering::Relaxed);
}

fn relay_quiet() -> bool {
    crate::accounts::now() < RELAY_QUIET_UNTIL.load(std::sync::atomic::Ordering::Relaxed)
}

/// None when the relay didn't answer (unreachable, no key on the server, too many lookups).
fn sgdb_relay(agent: &ureq::Agent, title: &str) -> Option<serde_json::Map<String, Value>> {
    if relay_quiet() {
        return None;
    }
    let mut assets = serde_json::Map::new();
    let v = relay_get(agent, &format!("{SGDB_RELAY}?title={}", encode(title)))?;
    if v["found"] != true {
        return Some(assets);
    }
    let kinds: [(&str, Option<(u32, u32)>); 5] = [("capsule", None), ("header", Some((920, 430))), ("hero", None), ("logo", None), ("icon", Some((256, 256)))];
    for (kind, crop) in kinds {
        let Some(url) = v["assets"][kind].as_str().filter(|u| u.starts_with("https://cdn2.steamgriddb.com/") && u.len() < 400) else { continue };
        let Some(b) = get_bytes(agent, url) else { continue };
        if kind == "logo" && !b.starts_with(b"\x89PNG") {
            continue;
        }
        assets.insert(kind.into(), asset(b, ext_of(url), crop));
    }
    Some(assets)
}

fn asset(bytes: Vec<u8>, ext: &str, crop: Option<(u32, u32)>) -> Value {
    json!({
        "fp": fingerprint(&bytes),
        "b64": base64::engine::general_purpose::STANDARD.encode(bytes),
        "ext": ext,
        "crop": crop.map(|(w, h)| json!([w, h])),
    })
}

/// A 16x16 fully transparent PNG: the logo over a banner whose title is painted in.
const BLANK_LOGO: &str = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAACXBIWXMAAAABAAAAAQBPJcTWAAAAGklEQVR4nGNkoBCwjBrAMBoGDKNhwDAswgAAggAAPmp6ZNoAAAAASUVORK5CYII=";

fn ext_of(url: &str) -> &'static str {
    if url.split('?').next().unwrap_or(url).to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" }
}

pub fn resolve(game: &Value, cache_dir: &Path, sgdb_key: Option<&str>) -> Result<Value, String> {
    let app = game["appName"].as_str().ok_or("game has no appName")?;
    let cache = cache_dir.join(format!("{app}.json"));
    let now = crate::accounts::now();
    let old = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    // (no clone of the record, base64 and all: performance review 2026-12-15 #2c)
    let old = match old {
        Some(mut v) if cache_fresh(&v, game, sgdb_key, now) => {
            // Installed since: the game's own icon replaces the cached one (no other art changes).
            // Not Fortnite's: its icon is always the server's default blue "F" (a seasonal .exe icon
            // would bring a season's colour back; user, 2026-12-13).
            let keep_server_icon = v["serverIcon"] == true || (v["source"] == "weener" && v["assets"]["icon"].is_object());
            if let Some(b) = exe_icon(cache_dir, game).filter(|_| !keep_server_icon) {
                if v["assets"]["icon"]["fp"].as_str() != Some(fingerprint(&b).as_str()) {
                    if let Some(assets) = v["assets"].as_object_mut() {
                        assets.insert("icon".into(), asset(b, "png", None));
                        let _ = write_cache(&cache, &v);
                    }
                }
            }
            return Ok(v);
        }
        other => other,
    };
    let agent = agent();
    let title = game["title"].as_str().unwrap_or(app);
    let mut out = json!({ "source": "epic", "assets": {} });

    // Fortnite: straight from weener's art server, even with a SteamGridDB key (user, 2026-12-12:
    // "even if it has it, it has to fetch from our servers directly for fortnite"); Epic's catalog
    // and the PlayStation Store themselves for whatever it can't give (server unreachable). The
    // Steam and SteamGridDB lookups are skipped; they're used only if all of that failed.
    if epic_key_art_first(game) {
        let mut got = server_art(game).map(|e| server_assets(&agent, &e)).unwrap_or_default();
        if !got.contains_key("capsule") || !got.contains_key("header") || !got.contains_key("icon") {
            for (k, v) in epic_key_art(&agent, game) {
                got.entry(k).or_insert(v);
            }
        }
        if !got.contains_key("hero") || !got.contains_key("logo") {
            for (k, v) in ps_hero_logo(&agent) {
                got.entry(k).or_insert(v);
            }
        }
        if got.contains_key("capsule") {
            out = json!({ "source": "weener", "assets": got });
        }
    }

    // Other games weener's art server keeps current (Fortnite's modes; user, 2026-12-14: "banner art
    // and icons too and they have to update"): everything it gives, the usual lookups fill the rest.
    if out["source"] == "epic" && !epic_key_art_first(game) {
        if let Some(entry) = server_art(game).filter(|e| e["assets"]["capsule"].is_object()) {
            let got = server_assets(&agent, &entry);
            if got.contains_key("capsule") {
                out = json!({ "source": "weener", "assets": got });
                if let Some(pos) = logo_position(&entry["assets"]["logoPosition"]) {
                    out["logoPosition"] = pos;
                }
            }
        }
    }

    if out["source"] != "epic" {
        // already found (Fortnite and the server's games, above)
    } else if let Some(id) = steam_appid(&agent, title, game["developer"].as_str()) {
        // Steam's own list of the app's art (newer apps keep it under hashed paths), plus the
        // community icon used in the library list.
        let q = format!(r#"{{"ids":[{{"appid":{id}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_assets":true}}}}"#);
        let items = get_json(&agent, &format!("https://api.steampowered.com/IStoreBrowseService/GetItems/v1/?input_json={}", encode(&q)));
        let a = items.as_ref().map(|i| i["response"]["store_items"][0]["assets"].clone()).unwrap_or(Value::Null);
        let format = a["asset_url_format"].as_str().map(str::to_string).unwrap_or_else(|| format!("steam/apps/{id}/${{FILENAME}}"));
        let url_of = |name: &str| format!("https://shared.cloudflare.steamstatic.com/store_item_assets/{}", format.replace("${FILENAME}", name));
        let pick = |names: &[&str]| names.iter().find_map(|n| get_bytes(&agent, &url_of(n)).map(|b| (b, ext_of(n))));
        let named = |keys: &[&str], fallback: &[&str]| -> Vec<String> {
            keys.iter().filter_map(|k| a[*k].as_str().map(str::to_string)).chain(fallback.iter().map(|s| s.to_string())).collect()
        };
        let mut assets = serde_json::Map::new();
        let capsule = named(&["library_capsule_2x", "library_capsule"], &["library_600x900_2x.jpg", "library_600x900.jpg"]);
        if let Some((b, e)) = pick(&capsule.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("capsule".into(), asset(b, e, None));
        }
        let hero = named(&["library_hero"], &["library_hero.jpg"]);
        if let Some((b, e)) = pick(&hero.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("hero".into(), asset(b, e, None));
        }
        if let Some((b, e)) = pick(&["logo.png"]) {
            assets.insert("logo".into(), asset(b, e, None));
        }
        let header = named(&["header"], &["header.jpg"]);
        if let Some((b, e)) = pick(&header.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("header".into(), asset(b, e, None));
        }
        if let Some(icon) = a["community_icon"].as_str() {
            if let Some(b) = get_bytes(&agent, &format!("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{id}/{icon}.jpg")) {
                assets.insert("icon".into(), asset(b, "jpg", None));
            }
        }
        if assets.contains_key("capsule") {
            out = json!({ "source": "steam", "steamAppId": id, "assets": assets });
        }
    }

    // 2. SteamGridDB: with the person's own key when they set one (weener's settings), else through
    // weener's relay, which holds weener's own key on the server (user, 2026-12-15: "lets host our own
    // relay for our steamgriddb key so it does not get leaked"): no key needed on any PC.
    let mut relay_answered = false;
    let mut relay_silent = false;
    if out["source"] == "epic" {
        let assets = match sgdb_key {
            Some(key) => steamgriddb(&agent, key, title),
            None => match sgdb_relay(&agent, title) {
                Some(a) => {
                    relay_answered = true;
                    a
                }
                None => {
                    relay_silent = true;
                    serde_json::Map::new()
                }
            },
        };
        if assets.contains_key("capsule") {
            out = json!({ "source": "steamgriddb", "assets": assets });
        }
    }

    // 3. Epic's own store art.
    if out["source"] == "epic" {
        let images = &game["images"];
        let url = |keys: &[&str]| keys.iter().find_map(|k| images[*k].as_str().map(str::to_string));
        let mut assets = serde_json::Map::new();
        let tall = url(&["DieselGameBoxTall", "OfferImageTall", "Thumbnail"]);
        let wide = url(&["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide"]);
        if let Some(u) = &tall {
            if let Some(b) = get_bytes(&agent, u) {
                // Epic has no icons: the list icon is the middle of the key art.
                assets.insert("icon".into(), asset(b.clone(), ext_of(u), Some((256, 256))));
                assets.insert("capsule".into(), asset(b, ext_of(u), Some((600, 900))));
            }
        }
        if let Some(u) = &wide {
            if let Some(b) = get_bytes(&agent, u) {
                assets.insert("hero".into(), asset(b.clone(), ext_of(u), Some((3840, 1240))));
                assets.insert("header".into(), asset(b, ext_of(u), Some((920, 430))));
            }
        }
        // Epic's wide art has the title painted in: as the banner, a logo over it (Epic's own, or
        // Steam's name drawn as text when there is none) showed the title twice (user, 2026-12-15,
        // Alan Wake 2, Control). The logo is an empty picture then, so the title shows once.
        if assets.contains_key("hero") {
            if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(BLANK_LOGO) {
                assets.insert("logo".into(), asset(b, "png", None));
            }
        } else if let Some(u) = url(&["DieselGameBoxLogo"]) {
            if let Some(b) = get_bytes(&agent, &u) {
                assets.insert("logo".into(), asset(b, "png", None));
            }
        }
        out["assets"] = Value::Object(assets);
    }


    // An icon the art server keeps for a game (Fortnite's modes: Save the World, Festival, LEGO
    // Fortnite: Odyssey, Rocket Racing; user, 2026-12-14: "find actual icons for them and keep it
    // cached in our server") replaces whatever icon was found above. Fortnite's own came in above.
    let mut server_icon = out["source"] == "weener" && out["assets"]["icon"].is_object();
    if !epic_key_art_first(game) && !server_icon {
        if let Some(entry) = server_art(game) {
            let only_icon = json!({ "assets": { "icon": entry["assets"]["icon"].clone() } });
            if let (Some(icon), Some(assets)) = (server_assets(&agent, &only_icon).remove("icon"), out["assets"].as_object_mut()) {
                assets.insert("icon".into(), icon);
                server_icon = true;
            }
        }
    }

    // The game's own icon (its .exe's, what Windows and the Epic launcher show) wins for the
    // library list once the game is installed; kept after an uninstall.
    let keep_server_icon = server_icon || (epic_key_art_first(game) && out["source"] == "weener" && out["assets"]["icon"].is_object());
    if let Some(b) = exe_icon(cache_dir, game).filter(|_| !keep_server_icon) {
        if let Some(assets) = out["assets"].as_object_mut() {
            assets.insert("icon".into(), asset(b, "png", None));
        }
    }

    if server_icon {
        out["serverIcon"] = json!(true);
    }
    // The relay didn't answer (429, 5xx, offline) for a game whose art came from SteamGridDB before: its
    // record stays (the Epic art that would replace it has the title painted in and the old logo clear: the
    // title twice again), and the relay is asked again in 2 hours, as for a lookup with no cover below.
    if relay_silent && out["source"] == "epic" {
        if let Some(keep) = keep_for_silent_relay(old.as_ref(), now, &inputs(game, sgdb_key.is_some())) {
            let _ = write_cache(&cache, &keep);
            return Ok(keep);
        }
        // Epic's own art stands for now, and the relay is asked again in 2 hours, not at every call
        // (`cache_fresh` asks it once a day from `relayAt2`).
        out["relayAt2"] = json!(now.saturating_sub(24 * 3600 - RETRY_INCOMPLETE));
    }
    // (only an answer counts: while the relay had no key yet it answered 503, and those games then
    // waited a day; `relayAt2`, so the marks from then are ignored)
    if relay_answered {
        out["relayAt2"] = json!(now);
    }
    // A picture that didn't download this time (90 s timeout, no retry) must not look like one the
    // source doesn't have: `pending` clears a kind the record lacks, so one dropped logo took the logo
    // off a game that had it. The previous record's picture of that kind stays while the same source
    // answers again (review 2026-12-15 B8).
    keep_missing_assets(&mut out, old.as_ref());
    out["inputs"] = json!(inputs(game, sgdb_key.is_some()));
    out["resolvedAt"] = json!(now);
    let _ = std::fs::create_dir_all(cache_dir);
    // Without a cover the lookup didn't really work (second PC, 2026-12-12: during an outage
    // Fortnite's record was saved with only its icon and counted as fresh for 3 days, so Steam kept
    // the old art): the last good record stays, and it's tried again in 2 hours.
    if !out["assets"].as_object().is_some_and(|a| a.contains_key("capsule")) {
        // read again now: a good record can have been written while this lookup ran (second PC)
        let now_saved = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let good = |v: &Option<Value>| v.as_ref().is_some_and(|o| o["assets"].as_object().is_some_and(|a| a.contains_key("capsule")));
        let looked_up_with = out["inputs"].clone();
        let mut keep = if good(&now_saved) {
            now_saved.unwrap()
        } else if good(&old) {
            old.unwrap()
        } else {
            out
        };
        keep["retryAt"] = json!(now + RETRY_INCOMPLETE);
        // the inputs this lookup was made with, so the wait isn't skipped as "new inputs" each time
        keep["inputs"] = looked_up_with;
        if keep["assets"].as_object().is_some_and(|a| !a.is_empty()) {
            let _ = write_cache(&cache, &keep);
        }
        return Ok(keep);
    }
    if out["assets"].as_object().is_some_and(|a| !a.is_empty()) {
        let _ = write_cache(&cache, &out);
    }
    Ok(out)
}

/// Whether a cached record (with or without its base64) still stands: nothing it was looked up with
/// changed and it isn't due. Used by `resolve` and by `resolve_lite`, so both decide alike.
fn cache_fresh(v: &Value, game: &Value, sgdb_key: Option<&str>, now: u64) -> bool {
    // A record kept after a lookup that came back without the main picture (no connection, a
    // store down) is tried again at `retryAt`, whatever its inputs say.
    // New inputs (new pictures in the library, new links on the art server) are looked up at once,
    // also during that wait (the Fortnite modes' covers and icons waited 2 hours, 2026-12-14).
    let same_inputs = v["inputs"].as_str() == Some(inputs(game, sgdb_key.is_some()).as_str());
    // a banner from Epic with no logo record from before the empty logo (2026-12-15): looked up again
    let same_inputs = same_inputs && !(v["source"] == "epic" && v["assets"]["hero"].is_object() && !v["assets"]["logo"].is_object());
    // art from Epic's store pictures: weener's SteamGridDB relay is asked again (once a day)
    let same_inputs = same_inputs && !(v["source"] == "epic" && sgdb_key.is_none() && now.saturating_sub(v["relayAt2"].as_u64().unwrap_or(0)) > 24 * 3600);
    match v["retryAt"].as_u64() {
        Some(r) => now < r && same_inputs,
        None => same_inputs && now.saturating_sub(v["resolvedAt"].as_u64().unwrap_or(0)) < MAX_AGE,
    }
}

// ---- The cache's metadata sidecar (performance review 2026-12-15 #2c) -----------------------------
// `data\art\<AppName>.json` holds the pictures as base64 (up to 16 MB, 344 MB over 214 games), and
// deciding that nothing is to be done only needs the record without them. `<AppName>.meta` is that
// record, tied to the exact cache file it came from by its size and modification time; a cache with no
// sidecar, or a changed one, is parsed once and the sidecar made (migrated on read; old caches keep
// working). The extension isn't `json`, so nothing that lists the cache folder takes it for a cache.

fn meta_path(cache: &Path) -> std::path::PathBuf {
    cache.with_extension("meta")
}

/// (size, modification time in ns) of a file: what ties a sidecar to its cache.
fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some((m.len(), u64::try_from(t).ok()?))
}

/// The record without the pictures' base64 (everything else, fingerprints included, stays).
fn without_b64(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(assets) = v["assets"].as_object_mut() {
        for a in assets.values_mut() {
            if let Some(m) = a.as_object_mut() {
                m.remove("b64");
            }
        }
    }
    v
}

/// Writes the sidecar for the cache file as it is now (`record` = what was written to it).
fn write_meta(cache: &Path, record: &Value) {
    let Some((len, mtime)) = stamp(cache) else { return };
    let meta = json!({ "len": len, "mtime": mtime, "record": without_b64(record) });
    let _ = crate::sys::write_atomic(meta_path(cache), meta.to_string());
}

/// Writes a cache record, and its sidecar.
fn write_cache(cache: &Path, record: &Value) -> std::io::Result<()> {
    crate::sys::write_atomic(cache, record.to_string())?;
    write_meta(cache, record);
    Ok(())
}

/// The cache's record without base64: from the sidecar while it matches the cache file, else parsed
/// from the cache once (and the sidecar made). None when there is no readable cache.
pub fn cached_meta(cache: &Path) -> Option<Value> {
    let now = stamp(cache)?;
    if let Some(m) = std::fs::read_to_string(meta_path(cache)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        if m["len"].as_u64() == Some(now.0) && m["mtime"].as_u64() == Some(now.1) && m["record"].is_object() {
            return Some(m["record"].clone());
        }
    }
    let record: Value = std::fs::read_to_string(cache).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    write_meta(cache, &record);
    Some(without_b64(&record))
}

/// `resolve`, for deciding what to apply: when the cached record still stands it comes back from the
/// sidecar, **without** its pictures' base64 (`true`); anything that needs looking up, or a game icon
/// that changed, goes through `resolve` and comes back whole (`false`). Same decisions as `resolve`.
pub fn resolve_lite(game: &Value, cache_dir: &Path, sgdb_key: Option<&str>) -> Result<(Value, bool), String> {
    let app = game["appName"].as_str().ok_or("game has no appName")?;
    let cache = cache_dir.join(format!("{app}.json"));
    if let Some(v) = cached_meta(&cache).filter(|v| cache_fresh(v, game, sgdb_key, crate::accounts::now())) {
        // Same check as `resolve`'s: an installed game's own icon replaces the cached one.
        let keep_server_icon = v["serverIcon"] == true || (v["source"] == "weener" && v["assets"]["icon"].is_object());
        let icon_changed = !keep_server_icon && exe_icon_fp(cache_dir, game).is_some_and(|fp| v["assets"]["icon"]["fp"].as_str() != Some(fp.as_str()));
        if !icon_changed {
            return Ok((v, true));
        }
    }
    resolve(game, cache_dir, sgdb_key).map(|v| (v, false))
}

/// Lookups at once in `warm`: each is a few requests to different servers, mostly waiting.
const LOOKUPS: usize = 6;

/// Looks up the games of a batch that have no current record, a few at a time, so that deciding what to
/// apply (one game after the other) finds them on disk. One by one a first sync of 215 games took 6
/// minutes, and the most played game's picture came after 4 (a Linux PC, 2027-01-01). Returns the answers
/// that couldn't be kept on disk (nothing found, offline), so those aren't looked up twice.
pub fn warm(games: &[&Value], cache_dir: &Path, sgdb_key: Option<&str>) -> std::collections::HashMap<String, Value> {
    let current = |g: &Value| g["appName"].as_str().is_some_and(|app| cached_meta(&cache_dir.join(format!("{app}.json"))).is_some_and(|v| cache_fresh(&v, g, sgdb_key, crate::accounts::now())));
    let due: Vec<&Value> = games.iter().copied().filter(|g| g["appName"].is_string() && !current(g)).collect();
    let kept = std::sync::Mutex::new(std::collections::HashMap::new());
    if due.len() < 2 {
        return Default::default();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..LOOKUPS.min(due.len()) {
            s.spawn(|| {
                while let Some(g) = due.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let Ok(v) = resolve(g, cache_dir, sgdb_key) else { continue };
                    if !current(g) {
                        kept.lock().unwrap_or_else(|e| e.into_inner()).insert(g["appName"].as_str().unwrap_or_default().to_string(), v);
                    }
                }
            });
        }
    });
    kept.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// The record that stays when the relay gave no answer: the previous one, if it was SteamGridDB's with a cover,
/// tried again in 2 hours with the inputs of this lookup.
fn keep_for_silent_relay(old: Option<&Value>, now: u64, inputs: &str) -> Option<Value> {
    let mut keep = old.filter(|o| o["source"] == "steamgriddb" && o["assets"]["capsule"].is_object())?.clone();
    keep["retryAt"] = json!(now + RETRY_INCOMPLETE);
    keep["inputs"] = json!(inputs);
    Some(keep)
}

/// Fills the kinds a fresh record lacks from the previous record of the same source. A failed download
/// and a picture the source doesn't have look the same here (both are just absent), so a picture the
/// source dropped for good stays until the source or its inputs change; that is the cheaper mistake
/// than clearing art the person sees. Only when the new record has its cover (a real lookup).
fn keep_missing_assets(out: &mut Value, old: Option<&Value>) {
    let Some(old) = old else { return };
    if old["source"] != out["source"] || !out["assets"]["capsule"].is_object() {
        return;
    }
    let epic = out["source"] == "epic";
    let (Some(from), Some(to)) = (old["assets"].as_object(), out["assets"].as_object_mut()) else { return };
    // Epic's wide art has the title painted in and goes with a blank logo (never a real one over it: the
    // title twice). If the banner is the one carried over, its logo comes with it, as a group.
    if epic && !to.contains_key("hero") && from.get("hero").is_some_and(Value::is_object) {
        for kind in ["hero", "header", "logo"] {
            match from.get(kind).filter(|a| a.is_object()) {
                Some(a) => {
                    to.insert(kind.to_string(), a.clone());
                }
                None if kind == "logo" => {
                    to.remove("logo");
                }
                None => {}
            }
        }
    }
    for kind in ["capsule", "header", "hero", "logo", "icon"] {
        if let (false, Some(a)) = (to.contains_key(kind), from.get(kind).filter(|a| a.is_object())) {
            to.insert(kind.to_string(), a.clone());
        }
    }
}

/// The installed game's executable icon as a 256 px PNG, cached in `dataicons-exe<AppName>.png`
/// (re-read when the game is installed again or updated).
fn exe_icon(cache_dir: &Path, game: &Value) -> Option<Vec<u8>> {
    let out = exe_icon_file(cache_dir, game)?;
    std::fs::read(&out).ok().filter(|b| b.len() > 100)
}

/// The fingerprint of the game's executable icon (what `fingerprint(&exe_icon(..))` gives), by the
/// memoised file fingerprint: no read of the PNG while it is unchanged.
fn exe_icon_fp(cache_dir: &Path, game: &Value) -> Option<String> {
    let out = exe_icon_file(cache_dir, game)?;
    let m = std::fs::metadata(&out).ok().filter(|m| m.is_file() && m.len() > 100)?;
    file_fp(&out, m.len(), m.modified().ok()?)
}

/// Extracts the icon when needed and says where the file is.
fn exe_icon_file(cache_dir: &Path, game: &Value) -> Option<std::path::PathBuf> {
    let app = game["appName"].as_str()?;
    let data = cache_dir.parent()?;
    let out = data.join("icons-exe").join(format!("{}.png", crate::launch::file_name(app)));
    #[cfg(windows)]
    if let (Some(acct), Some(dir)) = (game["installed"]["accountId"].as_str(), game["installed"]["path"].as_str()) {
        let installed: Value = std::fs::read_to_string(data.join("accounts").join(acct).join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let exe = installed[app]["executable"].as_str().map(|e| Path::new(dir).join(e));
        // Extracted again only when the .exe is newer than the saved icon (an update).
        let stale = |exe: &Path| {
            let m = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            match (m(exe), m(&out)) {
                (Some(e), Some(o)) => e > o,
                _ => true,
            }
        };
        if let Some(exe) = exe.filter(|e| e.is_file() && stale(e)) {
            let _ = std::fs::create_dir_all(out.parent()?);
            const SCRIPT: &str = r#"Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class WeenerIco { [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint PrivateExtractIcons(string f,int i,int cx,int cy,IntPtr[] h,IntPtr[] id,uint n,uint flags); [DllImport("user32.dll")] public static extern bool DestroyIcon(IntPtr h); }'; Add-Type -AssemblyName System.Drawing; $h=New-Object IntPtr[] 1; $id=New-Object IntPtr[] 1; $n=[WeenerIco]::PrivateExtractIcons($env:WEENER_EXE,0,256,256,$h,$id,1,0); if($n -ge 1 -and $h[0] -ne [IntPtr]::Zero){ $ic=[System.Drawing.Icon]::FromHandle($h[0]); $ic.ToBitmap().Save($env:WEENER_OUT,[System.Drawing.Imaging.ImageFormat]::Png); [void][WeenerIco]::DestroyIcon($h[0]) }"#;
            let _ = crate::sys::hide_window(crate::sys::windows_command("powershell").args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]))
                .env("WEENER_EXE", &exe)
                .env("WEENER_OUT", &out)
                .output();
            // No icon came out: an empty file stands for "tried", so PowerShell isn't started again at
            // every art.pending until the .exe changes (review 2026-12-15 nit); read below as none.
            if !out.exists() {
                let _ = std::fs::write(&out, b"");
            }
        }
    }
    Some(out)
}

// ---- Applying, without ever overwriting the user's own art ----------------------------------

/// Writes a game's list icon to `data\icons\<AppName>.png` and returns its path.
pub fn save_icon(data_dir: &Path, app: &str, b64: &str) -> Result<std::path::PathBuf, String> {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?;
    let dir = data_dir.join("icons");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.png"));
    crate::sys::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    // Steam copies a shortcut's icon path into the desktop shortcuts it makes (a .url file), and
    // Windows draws no PNG there: a blank page (user, 2026-12-12: "desktop shortcuts do not show the
    // icon?"). The same picture as an .ico serves both Steam's list and the desktop.
    let Some(ico) = png_to_ico(&bytes) else { return Ok(path) };
    let ico_path = dir.join(format!("{name}.ico"));
    crate::sys::write_atomic(&ico_path, &ico).map_err(|e| e.to_string())?;
    // The same icon under a second name: Steam redraws a shortcut's icon only when its path changes
    // (rewriting the file isn't seen), so an updated icon moves the shortcut to the other name
    // (`icon_repoint`). Both always hold the current icon (desktop shortcuts copy either path).
    let _ = crate::sys::write_atomic(&alt_icon_path(&ico_path), &ico);
    fix_desktop_shortcuts(data_dir);
    Ok(ico_path)
}

/// `<name>.ico` → `<name>-2.ico`.
fn alt_icon_path(ico: &Path) -> std::path::PathBuf {
    let stem = ico.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    ico.with_file_name(format!("{stem}-2.ico"))
}

/// After an icon changed (not its first time): the path the shortcut should move to so Steam redraws
/// it, when the shortcut still shows weener's icon (`current`, its icon in shortcuts.vdf); None when
/// the person picked another icon in Properties (kept) or the shortcut isn't known.
pub fn icon_repoint(ico_path: &Path, current: Option<&str>) -> Option<std::path::PathBuf> {
    let norm = |p: &str| p.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    let cur = norm(current?);
    let main = norm(&ico_path.to_string_lossy());
    let alt = alt_icon_path(ico_path);
    if cur == main {
        Some(alt)
    } else if cur == norm(&alt.to_string_lossy()) {
        Some(ico_path.to_path_buf())
    } else {
        None
    }
}

/// A PNG wrapped as a one-image .ico (PNG-compressed icons: Windows Vista and later).
pub fn png_to_ico(png: &[u8]) -> Option<Vec<u8>> {
    if png.len() < 24 || !png.starts_with(b"\x89PNG\r\n\x1a\n") || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
    let dim = |n: u32| if n >= 256 { 0u8 } else { n as u8 };
    let mut out = Vec::with_capacity(22 + png.len());
    out.extend_from_slice(&[0, 0, 1, 0, 1, 0]); // reserved, type 1 (icon), one image
    out.extend_from_slice(&[dim(w), dim(h), 0, 0]); // size (0 = 256), no palette, reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
    out.extend_from_slice(&(png.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes()); // the image follows the header
    out.extend_from_slice(png);
    Some(out)
}

/// True for a path to one of weener's list icons (`data\icons\…`, PNG or .ico).
pub fn is_weener_icon(path: &str) -> bool {
    path.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase().contains("\\weener\\data\\icons\\")
}

/// True for a path to one of weener's PNG list icons (`data\icons\<name>.png`).
pub fn is_weener_png_icon(path: &str) -> bool {
    let p = path.trim().trim_matches('"').replace('/', "\\").to_ascii_lowercase();
    p.contains("\\weener\\data\\icons\\") && p.ends_with(".png")
}

/// Desktop shortcuts Steam made while a shortcut pointed at weener's PNG: pointed at the .ico
/// beside it (only the IconFile line of .url files whose icon is one of weener's PNGs changes).
pub fn fix_desktop_shortcuts(data_dir: &Path) {
    let _ = data_dir;
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for var in ["USERPROFILE", "OneDrive", "PUBLIC"] {
        if let Some(base) = std::env::var_os(var) {
            dirs.push(Path::new(&base).join("Desktop"));
        }
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("url")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let mut changed = false;
            let lines: Vec<String> = text
                .lines()
                .map(|l| match l.strip_prefix("IconFile=") {
                    Some(icon) if is_weener_png_icon(icon) => {
                        let ico = format!("{}.ico", &icon.trim()[..icon.trim().len() - 4]);
                        if Path::new(&ico).exists() {
                            changed = true;
                            format!("IconFile={ico}")
                        } else {
                            l.to_string()
                        }
                    }
                    _ => l.to_string(),
                })
                .collect();
            if changed {
                let _ = crate::sys::write_atomic(&p, lines.join("\r\n") + "\r\n");
            }
        }
    }
}

/// Steam's custom art files in `userdata\<account>\config\grid` (checked 2026-12-07):
/// `<appid>p` capsule, `<appid>_hero`, `<appid>_logo`, `<appid>` header.
const KINDS: [(&str, &str); 4] = [("capsule", "p"), ("hero", "_hero"), ("logo", "_logo"), ("header", "")];

fn grid_file(grid: &Path, app_id: u64, kind: &str) -> Option<std::path::PathBuf> {
    let suffix = KINDS.iter().find(|k| k.0 == kind)?.1;
    ["png", "jpg", "jpeg", "webp"].iter().map(|e| grid.join(format!("{app_id}{suffix}.{e}"))).find(|p| p.is_file())
}

/// Fingerprints of files already read, by path, tied to the size and modification time they had
/// (performance review 2026-12-15 #2b: every sync read each of a game's grid files about three times).
static FP_MEMO: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, (u64, std::time::SystemTime, String)>>> = std::sync::LazyLock::new(Default::default);

/// The fingerprint of a file's bytes, from the memo while its size and modification time are the ones it
/// was read with. A file written in the last 2 seconds is read every time and not remembered: a second
/// write of the same size within the clock's granularity must not be missed (the same rule git uses).
fn file_fp(path: &Path, len: u64, mtime: std::time::SystemTime) -> Option<String> {
    if let Some((l, t, fp)) = FP_MEMO.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if *l == len && *t == mtime {
            return Some(fp.clone());
        }
    }
    let fp = fingerprint(&std::fs::read(path).ok()?);
    if mtime.elapsed().is_ok_and(|age| age > Duration::from_secs(2)) {
        let mut memo = FP_MEMO.lock().unwrap_or_else(|e| e.into_inner());
        if memo.len() > 8192 {
            memo.clear();
        }
        memo.insert(path.to_path_buf(), (len, mtime, fp.clone()));
    }
    Some(fp)
}

/// Every file Steam has for this kind (`<appid>p.png` and `<appid>p.jpg` can both be there: Steam
/// keeps the other extension when art of another type is set), newest first, with fingerprints.
fn grid_files(grid: &Path, app_id: u64, kind: &str) -> Vec<(std::path::PathBuf, String, std::time::SystemTime)> {
    let Some(suffix) = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1) else { return Vec::new() };
    let mut v: Vec<_> = ["png", "jpg", "jpeg", "webp"]
        .iter()
        .map(|e| grid.join(format!("{app_id}{suffix}.{e}")))
        .filter_map(|p| {
            let m = std::fs::metadata(&p).ok().filter(|m| m.is_file())?;
            let at = m.modified().ok()?;
            Some((p.clone(), file_fp(&p, m.len(), at)?, at))
        })
        .collect();
    v.sort_by(|a, b| b.2.cmp(&a.2));
    v
}

/// A game's grid files of every kind, listed once per `pending` (it asked for each kind's three times;
/// performance review 2026-12-15 #2).
struct GridFiles(Vec<(&'static str, Vec<(std::path::PathBuf, String, std::time::SystemTime)>)>);

impl GridFiles {
    fn read(grid: &Path, app_id: u64) -> GridFiles {
        GridFiles(KINDS.iter().map(|(kind, _)| (*kind, grid_files(grid, app_id, kind))).collect())
    }

    fn of(&self, kind: &str) -> &[(std::path::PathBuf, String, std::time::SystemTime)] {
        self.0.iter().find(|(k, _)| *k == kind).map_or(&[], |(_, v)| v.as_slice())
    }
}

/// When weener last applied art for this game here: the newest grid file (of any kind) that is one
/// weener recorded, or a record's `at`. None when nothing is known.
fn weener_since(applied: &Value, listed: &GridFiles) -> Option<std::time::SystemTime> {
    let mut best: Option<std::time::SystemTime> = None;
    for (kind, _) in KINDS.iter() {
        let rec = &applied[*kind];
        let known = known_files(rec);
        for (_, f, at) in listed.of(kind) {
            if known.contains(f) && best.is_none_or(|b| *at > b) {
                best = Some(*at);
            }
        }
        if let Some(t) = rec["at"].as_u64().map(|s| std::time::UNIX_EPOCH + Duration::from_secs(s)) {
            if best.is_none_or(|b| t > b) {
                best = Some(t);
            }
        }
    }
    // a minute's grace: Steam writes the kinds of one apply a few seconds apart
    best.map(|b| b - Duration::from_secs(60))
}

/// The file fingerprints weener has written for a kind: the current one and earlier ones.
fn known_files(rec: &Value) -> Vec<String> {
    let mut k: Vec<String> = rec["files"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
    if let Some(f) = rec["file"].as_str() {
        k.push(f.to_string());
    }
    k
}

/// The assets of `art` that should be applied now, so art follows its source like a Steam game's
/// (user, 2026-12-15: "it needs to detect changes and auto update, like a steam game"). `applied`
/// is what weener applied before, `{ kind: { fp, file } }` (`fp` = source asset, `file` =
/// fingerprint of the file Steam wrote); `user` = `{ kind: true }` for art the person set through
/// Steam (its custom-art action, seen by the UI: `art.userSet`) or an icon of their own.
/// - set by the person: left alone;
/// - weener applied it and the file is unchanged: apply when the source asset changed;
/// - the file differs from what weener wrote (replaced outside Steam, e.g. a grid tool): theirs;
/// - no file, or weener has no record of it (lost: reinstalls, resets; the second PC kept the 2017
///   Fortnite art although the server had the season's): weener's, applied.
pub fn pending(art: &Value, applied: &Value, grid: &Path, app_id: u64, user: &Value) -> Value {
    let mut out = serde_json::Map::new();
    let listed = GridFiles::read(grid, app_id);
    let since = weener_since(applied, &listed);
    for (kind, a) in art["assets"].as_object().into_iter().flatten() {
        if user[kind.as_str()] == true {
            continue;
        }
        let rec = &applied[kind.as_str()];
        // The list icon is weener's own file (data\icons), which the shortcut points at; the
        // user picking another icon points Steam elsewhere, so ours can always be refreshed.
        if kind == "icon" {
            if rec["fp"] != a["fp"] {
                let mut a = a.clone();
                // Only the first time does the shortcut get pointed at weener's file.
                a["first"] = json!(!rec.is_object());
                out.insert(kind.clone(), a);
            }
            continue;
        }
        // The newest copy decides (an older copy in another format is a leftover); any file weener
        // ever wrote for it counts as weener's (the second PC: its header was weener's earlier one,
        // its cover's old .png sat beside weener's current .jpg, and both read as the user's).
        // A file older than weener's latest art for this game can't be a picture the person put there
        // afterwards: it's left from before (the second PC's 2017 set came from a weener that kept no
        // record, and weener's later files sat beside it as .jpg copies).
        let files = listed.of(kind);
        let known = known_files(rec);
        // when weener applied this kind: its record's time (kept since 2026-12-15); for an older
        // record, when weener last applied any kind here (once, for records from before)
        let kind_since = rec["at"].as_u64().map(|t| std::time::UNIX_EPOCH + Duration::from_secs(t.saturating_sub(60))).or(since);
        let leftover = |f: &str, at: std::time::SystemTime| known.iter().any(|k| k == f) || kind_since.is_some_and(|s| at < s);
        let apply = match (rec.is_object(), files.first()) {
            (_, None) => true,
            (false, Some(_)) => true,
            (true, Some((_, newest, at))) if known.contains(newest) || leftover(newest, *at) => {
                rec["fp"] != a["fp"] || rec["file"].as_str() != Some(newest.as_str()) || files.iter().skip(1).any(|(_, f, at)| leftover(f, *at))
            }
            (true, Some(_)) => false,
        };
        if apply {
            out.insert(kind.clone(), a.clone());
        }
    }
    // Kinds weener applied before that its art no longer has (a SteamGridDB logo left over a banner
    // that now comes from Epic with the title painted in: the title showed twice; user, 2026-12-15):
    // cleared, when the file there is still weener's.
    let mut clear = Vec::new();
    for (kind, _) in KINDS.iter() {
        if art["assets"][*kind].is_object() || user[*kind] == true {
            continue;
        }
        let rec = &applied[*kind];
        if !rec.is_object() {
            continue;
        }
        let files = listed.of(kind);
        let Some((_, newest, at)) = files.first() else { continue };
        let known = known_files(rec);
        let kind_since = rec["at"].as_u64().map(|t| std::time::UNIX_EPOCH + Duration::from_secs(t.saturating_sub(60))).or(since);
        if known.contains(newest) || kind_since.is_some_and(|s| *at < s) {
            clear.push(json!(kind));
        }
    }
    json!({ "source": art["source"], "assets": out, "logoPosition": art["logoPosition"], "clear": clear })
}

/// What weener applied for one Steam account: a shortcuts.json entry's `artAppliedBy[account]`.
/// Each Steam account has its own grid folder, but until 2026-12-10 one record (`artApplied`)
/// was shared by every Steam account on the PC: art applied while one account was signed in
/// counted as applied for all of them, and on another account the missing file read as "the
/// user cleared it", so that account never got it (Fortnite, Rocket League and Fall Guys on the
/// second test PC). An old shared record is trusted only for kinds whose file is in this
/// account's grid (and the list icon, which is weener's own file).
pub fn applied_for(entry: &Value, account: &str, grid: &Path, app_id: u64) -> Value {
    let own = &entry["artAppliedBy"][account];
    if own.is_object() {
        // the old shared record's files were weener's too (the second PC's Fortnite header was one)
        let mut own = own.clone();
        for (kind, rec) in entry["artApplied"].as_object().into_iter().flatten() {
            if let (Some(f), Some(r)) = (rec["file"].as_str(), own.get_mut(kind.as_str()).filter(|r| r.is_object())) {
                if r["file"].as_str() != Some(f) {
                    let mut files = r["files"].as_array().cloned().unwrap_or_default();
                    if !files.iter().any(|x| x.as_str() == Some(f)) {
                        files.push(json!(f));
                    }
                    r["files"] = Value::Array(files);
                }
            }
        }
        return own;
    }
    let mut shared = entry["artApplied"].clone();
    if let Some(m) = shared.as_object_mut() {
        m.retain(|kind, _| kind == "icon" || grid_file(grid, app_id, kind).is_some());
    }
    shared
}

/// Waits (5 s at most, for all kinds together) until Steam has written each applied kind's file just
/// now. Steam writes it right after SetCustomArtworkForApp resolves; the old loop stopped at the
/// first file of the kind, which could be the old `7p.jpg` while the new `7p.png` was still coming,
/// so the new file was never recorded as weener's (review 2026-12-15 R1). Called without the library
/// lock held (the wait used to run 5 s per kind inside it).
pub fn wait_for_written(grid: &Path, app_id: u64, kinds: &Value) {
    let since = std::time::SystemTime::now() - Duration::from_secs(20);
    let wanted: Vec<&str> = kinds.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).filter(|k| *k != "icon").collect();
    for _ in 0..25 {
        if wanted.iter().all(|k| grid_files(grid, app_id, k).first().is_some_and(|(_, _, at)| *at >= since)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// After Steam saved the art: remembers, per kind, the source fingerprint and the file's own.
#[cfg(test)]
pub fn record_applied(grid: &Path, app_id: u64, kinds: &Value, applied: &mut Value, wait: bool) {
    record_applied_keeping(grid, app_id, kinds, applied, wait, None)
}

/// `backup`: where a file deleted as an "older copy" that weener has no record of is kept first (weener's own
/// data folder, never the Steam folder: it holds only `secur32.dll` and `weener\`; review 2026-12-15 R2).
pub fn record_applied_keeping(grid: &Path, app_id: u64, kinds: &Value, applied: &mut Value, wait: bool, backup: Option<&Path>) {
    if !applied.is_object() {
        *applied = json!({});
    }
    if wait {
        wait_for_written(grid, app_id, kinds);
    }
    for (kind, fp) in kinds.as_object().into_iter().flatten() {
        if kind == "icon" {
            applied["icon"] = json!({ "fp": fp });
            continue;
        }
        let files = grid_files(grid, app_id, kind);
        let Some((_, newest, _)) = files.first().cloned() else { continue };
        // the files weener wrote before stay known (up to 20), so an older one of weener's is
        // never taken for the user's
        let prev = &applied[kind.as_str()];
        let mut history = known_files(prev);
        history.retain(|f| *f != newest);
        history.dedup();
        let keep = history.len().saturating_sub(20);
        history.drain(..keep);
        // older copies in another format go (Steam keeps them beside the new one): weener's own, and
        // any older than the file just written (left from before; Steam shows the new one)
        let newest_at = files.first().map(|x| x.2);
        for (path, f, at) in files.iter().skip(1) {
            if history.contains(f) || newest_at.is_some_and(|n| *at < n) {
                // A file weener has no record of is only guessed to be a leftover (by its time, and
                // Explorer keeps a copied file's old time): kept in weener's data folder first, so art the person
                // copied in is never lost (review 2026-12-15 R2).
                if let (false, Some(keep)) = (history.contains(f), backup) {
                    if std::fs::create_dir_all(keep).is_ok() {
                        if let Some(name) = path.file_name() {
                            let _ = std::fs::copy(path, keep.join(name));
                        }
                    }
                }
                let _ = std::fs::remove_file(path);
            }
        }
        applied[kind.as_str()] = json!({ "fp": fp, "file": newest, "files": history, "at": crate::accounts::now() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_download_keeps_the_picture_it_had() {
        let old = json!({ "source": "steamgriddb", "assets": { "capsule": { "fp": "a" }, "logo": { "fp": "l" } } });
        let mut out = json!({ "source": "steamgriddb", "assets": { "capsule": { "fp": "b" } } });
        keep_missing_assets(&mut out, Some(&old));
        assert_eq!(out["assets"]["capsule"]["fp"], "b");
        assert_eq!(out["assets"]["logo"]["fp"], "l");
        // another source: nothing carried over
        let mut other = json!({ "source": "epic", "assets": { "capsule": { "fp": "b" } } });
        keep_missing_assets(&mut other, Some(&old));
        assert!(!other["assets"]["logo"].is_object());
        // Epic's banner carried over brings its blank logo, not the new real one (title twice)
        let old_epic = json!({ "source": "epic", "assets": { "capsule": { "fp": "a" }, "hero": { "fp": "h" }, "header": { "fp": "hd" }, "logo": { "fp": "blank" } } });
        let mut new_epic = json!({ "source": "epic", "assets": { "capsule": { "fp": "b" }, "logo": { "fp": "real" } } });
        keep_missing_assets(&mut new_epic, Some(&old_epic));
        assert_eq!(new_epic["assets"]["hero"]["fp"], "h");
        assert_eq!(new_epic["assets"]["logo"]["fp"], "blank");
        // no cover: not a real lookup
        let mut nocover = json!({ "source": "steamgriddb", "assets": {} });
        keep_missing_assets(&mut nocover, Some(&old));
        assert!(nocover["assets"].as_object().unwrap().is_empty());
    }

    #[test]
    fn icons_as_ico() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&256u32.to_be_bytes());
        png.extend_from_slice(&256u32.to_be_bytes());
        let ico = png_to_ico(&png).unwrap();
        assert_eq!(&ico[..8], &[0, 0, 1, 0, 1, 0, 0, 0]);
        assert_eq!(u32::from_le_bytes(ico[14..18].try_into().unwrap()) as usize, png.len());
        assert_eq!(&ico[22..], &png[..]);
        assert!(png_to_ico(b"not a png at all, nope").is_none());
        assert!(is_weener_png_icon(r"C:\program files (x86)\steam\weener\data\icons\Fortnite.png"));
        let ico = Path::new(r"C:\Steam\weener\data\icons\Fortnite.ico");
        assert_eq!(icon_repoint(ico, Some(r"c:\steam\weener\data\icons\fortnite.ico")).unwrap(), Path::new(r"C:\Steam\weener\data\icons\Fortnite-2.ico"));
        assert_eq!(icon_repoint(ico, Some(r"C:\Steam\weener\data\icons\Fortnite-2.ico")).unwrap(), ico);
        assert!(icon_repoint(ico, Some(r"D:\my icons\fn.ico")).is_none());
        assert!(icon_repoint(ico, None).is_none());
        assert!(!is_weener_png_icon(r"C:\games\Fortnite.png"));
        assert!(!is_weener_png_icon(r"C:\program files (x86)\steam\weener\data\icons\Fortnite.ico"));
    }

    /// One-shot local HTTP server: answers every request with the status and body, returns its address.
    fn serve(status: &'static str, body: &'static str) -> String {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut b = [0u8; 2048];
                let _ = std::io::Read::read(&mut c, &mut b);
                let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        format!("http://{addr}/api/sgdb")
    }

    #[test]
    fn a_silent_relay_keeps_the_steamgriddb_art() {
        offline_art_server();
        let old = json!({ "source": "steamgriddb", "assets": { "capsule": { "fp": "a" }, "logo": { "fp": "l" } }, "inputs": "old", "resolvedAt": 5 });
        let keep = keep_for_silent_relay(Some(&old), 1000, "new").unwrap();
        assert_eq!((keep["assets"].clone(), keep["retryAt"].as_u64(), keep["inputs"].as_str()), (old["assets"].clone(), Some(1000 + RETRY_INCOMPLETE), Some("new")));
        // nothing from SteamGridDB before (Epic's art, Steam's, none), or no cover in it: nothing to keep
        assert!(keep_for_silent_relay(None, 1000, "new").is_none());
        assert!(keep_for_silent_relay(Some(&json!({ "source": "epic", "assets": { "capsule": {} } })), 1000, "new").is_none());
        assert!(keep_for_silent_relay(Some(&json!({ "source": "steamgriddb", "assets": { "logo": {} } })), 1000, "new").is_none());
        // and the record then counts as fresh for the 2 hours, and not after
        let mut g = json!({ "appName": "G", "title": "G", "installed": null });
        g["imageVersions"] = Value::Null;
        let mut k = keep_for_silent_relay(Some(&old), crate::accounts::now(), &inputs(&g, false)).unwrap();
        k["resolvedAt"] = json!(0); // far older than MAX_AGE: only the retry time holds it
        assert!(cache_fresh(&k, &g, None, crate::accounts::now() + 60));
        assert!(!cache_fresh(&k, &g, None, crate::accounts::now() + RETRY_INCOMPLETE + 60));
    }

    #[test]
    fn the_relay_failing_is_no_answer_not_not_found() {
        let a = agent();
        // too many lookups, no key on the server, a bad gateway: try later, whatever the body says
        for (status, body) in [("429 Too Many Requests", r#"{"found":false,"assets":{}}"#), ("503 Service Unavailable", r#"{"found":false}"#), ("502 Bad Gateway", "bad gateway"), ("500 Internal Server Error", r#"{"found":false}"#), ("404 Not Found", r#"{"found":false}"#)] {
            assert!(relay_get(&a, &serve(status, body)).is_none(), "{status}");
        }
        // a 200 that isn't the relay's answer (an error page, no found flag) is none either
        assert!(relay_get(&a, &serve("200 OK", "<html>captive portal</html>")).is_none());
        assert!(relay_get(&a, &serve("200 OK", r#"{"error":"x"}"#)).is_none());
        // the real answers: not found (kept as one) and found
        assert_eq!(relay_get(&a, &serve("200 OK", r#"{"found":false,"assets":{}}"#)).unwrap()["found"], false);
        assert_eq!(relay_get(&a, &serve("200 OK", r#"{"found":true,"assets":{"capsule":"https://cdn2.steamgriddb.com/x.png"}}"#)).unwrap()["found"], true);
    }

    #[test]
    fn art_server_links_only_from_the_stores() {
        assert!(allowed_art_url("https://image.api.playstation.com/vulcan/ap/rnd/x.png"));
        assert!(allowed_art_url("https://cdn1.epicgames.com/item/fn/x"));
        assert!(!allowed_art_url("https://cdn1.epicgames.com.evil.example/x"));
        assert!(!allowed_art_url("http://cdn1.epicgames.com/x"));
        let e = json!({ "assets": { "hero": { "url": "https://evil.example/x.jpg" } } });
        assert!(server_assets(&agent(), &e).is_empty());
    }

    #[test]
    fn playstation_media_first_of_its_role() {
        let page = r#"x{"role":"LOGO","type":"IMAGE","url":"https://image.api.playstation.com/a/1.png"}{"role":"LOGO","type":"IMAGE","url":"https://image.api.playstation.com/a/2.png"}{"role":"GAMEHUB_COVER_ART","type":"IMAGE","url":"https://evil.example/x.jpg"}"#;
        assert_eq!(ps_media(page, "LOGO").as_deref(), Some("https://image.api.playstation.com/a/1.png"));
        assert_eq!(ps_media(page, "GAMEHUB_COVER_ART"), None);
        assert_eq!(ps_media(page, "MASTER"), None);
    }

    fn art(fp: &str) -> Value {
        json!({ "source": "epic", "assets": { "capsule": { "fp": fp, "b64": "", "ext": "jpg" } } })
    }

    fn grid() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("weener-art-test-{}-{}", std::process::id(), fingerprint(format!("{:?}", std::thread::current().id()).as_bytes())));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn kinds(p: &Value) -> Vec<String> {
        p["assets"].as_object().unwrap().keys().cloned().collect()
    }

    #[test]
    fn new_art_is_applied_when_nothing_is_there() {
        let g = grid();
        assert_eq!(kinds(&pending(&art("a"), &Value::Null, &g, 7, &Value::Null)), ["capsule"]);
    }

    /// Real lookups, by hand: WEENER_DATA = a weener data folder (only read); an empty cache in a temp folder.
    /// One by one for 24 games, then all together in the UI's batches, then the sources against WEENER_DATA's.
    #[test]
    #[ignore]
    fn warm_timing() {
        let data = std::path::PathBuf::from(std::env::var("WEENER_DATA").expect("WEENER_DATA"));
        let lib: Value = serde_json::from_str(&std::fs::read_to_string(data.join("library.json")).unwrap()).unwrap();
        let games: Vec<&Value> = lib["games"].as_array().unwrap().iter().collect();
        let tmp = std::env::temp_dir().join(format!("weener-warm-{}", std::process::id()));
        let t = std::time::Instant::now();
        for g in games.iter().step_by(games.len().div_ceil(24)) {
            let _ = resolve(g, &tmp.join("serial"), None);
        }
        println!("one by one, 24 games: {:.1} s", t.elapsed().as_secs_f64());
        let (t, mut i, mut size, mut kept) = (std::time::Instant::now(), 0, 4, 0);
        while i < games.len() {
            let batch = &games[i..(i + size).min(games.len())];
            kept += warm(batch, &tmp.join("warm"), None).len();
            i += size;
            if i <= 28 {
                println!("first {i}: {:.1} s", t.elapsed().as_secs_f64());
            }
            size = (size * 2).min(20);
        }
        println!("together, {} games: {:.1} s, {kept} not kept on disk", games.len(), t.elapsed().as_secs_f64());
        let (mut same, mut sources) = (0, std::collections::BTreeMap::new());
        for g in &games {
            let app = g["appName"].as_str().unwrap();
            let src = |d: &Path| cached_meta(&d.join(format!("{app}.json"))).map(|v| v["source"].as_str().unwrap_or("?").to_string()).unwrap_or("none".into());
            let (new, old) = (src(&tmp.join("warm")), src(&data.join("art")));
            *sources.entry(new.clone()).or_insert(0) += 1;
            if new == old { same += 1 } else { println!("{}: {old} -> {new}", g["title"]) }
        }
        println!("sources {sources:?}; same as before {same}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn art_set_through_steam_is_never_touched() {
        let g = grid();
        std::fs::write(g.join("7p.png"), b"user's art").unwrap();
        assert!(kinds(&pending(&art("a"), &Value::Null, &g, 7, &json!({ "capsule": true }))).is_empty());
        // a file weener has no record of and nobody marked (records lost): weener's, refreshed
        assert_eq!(kinds(&pending(&art("a"), &Value::Null, &g, 7, &Value::Null)), ["capsule"]);
    }

    #[test]
    fn changed_source_is_reapplied_only_over_our_own_file() {
        let g = grid();
        std::fs::write(g.join("7p.jpg"), b"weener's art v1").unwrap();
        let mut applied = Value::Null;
        record_applied(&g, 7, &json!({ "capsule": "a" }), &mut applied, true);
        // Unchanged source: nothing to do.
        assert!(kinds(&pending(&art("a"), &applied, &g, 7, &Value::Null)).is_empty());
        // Source changed, file still ours: re-apply.
        assert_eq!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)), ["capsule"]);
        // The user replaced the file: theirs from now on.
        std::fs::write(g.join("7p.jpg"), b"user's art").unwrap();
        assert!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)).is_empty());
        // The file is gone (not through Steam's clear, which the UI sees): applied again.
        std::fs::remove_file(g.join("7p.jpg")).unwrap();
        assert_eq!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)), ["capsule"]);
    }

    #[test]
    fn weeners_older_files_stay_weeners() {
        let g = grid();
        // weener applied v1 as a .png, then v2 as a .jpg: Steam kept the .png beside it
        std::fs::write(g.join("7p.png"), b"weener's art v1").unwrap();
        let mut applied = Value::Null;
        record_applied(&g, 7, &json!({ "capsule": "a" }), &mut applied, true);
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(g.join("7p.jpg"), b"weener's art v2").unwrap();
        record_applied(&g, 7, &json!({ "capsule": "b" }), &mut applied, true);
        // the old .png (weener's) went; nothing to do now
        assert!(!g.join("7p.png").exists());
        assert!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)).is_empty());
        // an older file of weener's back on disk (lost update): weener's, applied again
        std::fs::remove_file(g.join("7p.jpg")).unwrap();
        std::fs::write(g.join("7p.png"), b"weener's art v1").unwrap();
        assert_eq!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)), ["capsule"]);
        // an older copy that isn't weener's stays, and doesn't make weener apply again and again
        std::fs::write(g.join("7p.png"), b"someone's").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(g.join("7p.jpg"), b"weener's art v2").unwrap();
        assert!(kinds(&pending(&art("b"), &applied, &g, 7, &Value::Null)).is_empty());
    }

    #[test]
    fn files_from_before_weeners_record_are_weeners() {
        let g = grid();
        // an old weener's set with no record, then weener's recorded .jpg copies a while later
        std::fs::write(g.join("7.png"), b"old header").unwrap();
        std::fs::write(g.join("7p.png"), b"old cover").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        for f in ["7.png", "7p.png"] {
            std::fs::File::options().write(true).open(g.join(f)).unwrap().set_modified(old).unwrap();
        }
        std::fs::write(g.join("7p.jpg"), b"weener's cover").unwrap();
        let rec = json!({ "capsule": { "fp": "a", "file": fingerprint(b"weener's cover") }, "header": { "fp": "a", "file": "0000000000000000" } });
        let mut both = art("a");
        both["assets"]["header"] = both["assets"]["capsule"].clone();
        // header: the old file predates weener's cover, so it's weener's (stale); capsule: its old
        // .png copy is a leftover
        let got = kinds(&pending(&both, &rec, &g, 7, &Value::Null));
        assert!(got.contains(&"header".to_string()) && got.contains(&"capsule".to_string()), "{got:?}");
        // a picture replaced after weener applied that kind (with a time) stays the person's
        let rec = json!({ "header": { "fp": "a", "file": "0000000000000000", "at": crate::accounts::now() - 7200 } });
        std::fs::write(g.join("7.png"), b"the person's header").unwrap();
        let mut h = art("a");
        h["assets"] = json!({ "header": h["assets"]["capsule"].clone() });
        assert!(kinds(&pending(&h, &rec, &g, 7, &Value::Null)).is_empty());
    }

    #[test]
    fn a_kind_weener_no_longer_has_is_cleared() {
        let g = grid();
        std::fs::write(g.join("7_logo.png"), b"weener's old logo").unwrap();
        let mut applied = Value::Null;
        record_applied(&g, 7, &json!({ "logo": "l" }), &mut applied, true);
        // the art now has no logo: weener's old one is cleared
        assert_eq!(pending(&art("a"), &applied, &g, 7, &Value::Null)["clear"], json!(["logo"]));
        // set by the person through Steam: kept
        assert_eq!(pending(&art("a"), &applied, &g, 7, &json!({ "logo": true }))["clear"], json!([]));
        // replaced by the person after weener applied it: kept
        std::fs::write(g.join("7_logo.png"), b"the person's logo").unwrap();
        assert_eq!(pending(&art("a"), &applied, &g, 7, &Value::Null)["clear"], json!([]));
    }

    #[test]
    fn the_old_shared_record_counts_as_weeners() {
        let g = grid();
        std::fs::write(g.join("7.jpg"), b"weener's header v1").unwrap();
        let mut shared = Value::Null;
        record_applied(&g, 7, &json!({ "header": "a" }), &mut shared, true);
        // a per-account record with a newer file than the one on disk
        let entry = json!({ "artApplied": shared, "artAppliedBy": { "1": { "header": { "fp": "b", "file": "0000000000000000" } } } });
        let applied = applied_for(&entry, "1", &g, 7);
        let mut art_h = art("b");
        art_h["assets"] = json!({ "header": art_h["assets"]["capsule"].clone() });
        assert_eq!(kinds(&pending(&art_h, &applied, &g, 7, &Value::Null)), ["header"]);
    }

    #[test]
    fn art_applied_on_another_steam_account_is_applied_here_too() {
        let (a, b) = (grid(), grid().join("b"));
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("7p.jpg"), b"weener's art").unwrap();
        // Account A got it; an old weener kept that as the one shared record.
        let mut rec = Value::Null;
        record_applied(&a, 7, &json!({ "capsule": "a", "icon": "i" }), &mut rec, true);
        let entry = json!({ "artApplied": rec });
        // Account B has no file: the shared record doesn't count there, so B gets the art.
        assert_eq!(kinds(&pending(&art("a"), &applied_for(&entry, "2", &b, 7), &b, 7, &Value::Null)), ["capsule"]);
        // Account A keeps it as weener's (unchanged source: nothing to do).
        assert!(kinds(&pending(&art("a"), &applied_for(&entry, "1", &a, 7), &a, 7, &Value::Null)).is_empty());
        // A per-account record wins over the shared one: art replaced on B stays B's.
        let mut own = Value::Null;
        std::fs::write(b.join("7p.jpg"), b"weener's art").unwrap();
        record_applied(&b, 7, &json!({ "capsule": "a" }), &mut own, true);
        std::fs::write(b.join("7p.jpg"), b"user's art").unwrap();
        let entry = json!({ "artApplied": rec, "artAppliedBy": { "2": own } });
        assert!(kinds(&pending(&art("b"), &applied_for(&entry, "2", &b, 7), &b, 7, &Value::Null)).is_empty());
    }
}

/// Tests: forget every remembered file fingerprint (the cost of a first read).
#[cfg(test)]
pub(crate) fn clear_fp_memo() {
    FP_MEMO.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Tests: `grid_files` for the memo test.
#[cfg(test)]
pub(crate) fn grid_files_for_test(grid: &Path, app_id: u64, kind: &str) -> Vec<(std::path::PathBuf, String, std::time::SystemTime)> {
    grid_files(grid, app_id, kind)
}
