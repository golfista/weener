//! Store data for Epic games, so Steam's own library filters, sorts and the game page's Steam Deck
//! block work for them (user, 2026-12-15: "Steam store details (tags, reviews, Metacritic) and size
//! on disk for Epic games", "Steam Deck compatibility labels"). An Epic game is a Steam shortcut, so
//! its Steam app overview has none of it; the UI writes what this module works out into the
//! overview (`ui/src/library/storeFields.ts`).
//!
//! Sources, in order:
//! 1. **The Steam twin** (the same game's Steam app, found by the art pipeline; `steam_apps`): Steam's
//!    own store answer (`IStoreBrowseService/GetItems`, public, no key; the host `prices.rs` already
//!    reads): tag ids, store categories, review summary, supported languages, Deck / SteamOS category.
//!    Metacritic is not in that answer: `store.steampowered.com/api/appdetails?filters=metacritic`,
//!    one app at a time, paced, kept 60 days.
//! 2. **No twin**: Epic's own store tags (links.rs `info.tags`, already cached) mapped onto Steam's
//!    categories and tags. No reviews, no Metacritic.
//! 3. **Deck label**: the twin's real Valve category; when Valve hasn't rated it, ProtonDB's tier for
//!    the twin's Steam app id (`protondb.com/api/v1/reports/summaries/<appid>.json`; only the app id
//!    is sent), mapped as the user decided (2026-12-15: "Map onto Steam's labels"): Platinum ->
//!    Verified, Gold / Silver / Bronze -> Playable, Borked -> Unsupported, anything else Unknown.
//!    Games with no twin stay Unknown (ProtonDB is keyed by Steam app id).
//!
//! Everything is cached in `data/storedata.json` (twins 5 days, ProtonDB 7 days, Metacritic 60 days)
//! and fetched by one background thread, a request every couple of seconds, so a first run of ~160
//! games takes minutes and later runs only the stale entries. `fields` answers from the cache at
//! once and tells the UI (`store.changed`) when the worker has added something.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::state::State;

const GET_ITEMS: &str = "https://api.steampowered.com/IStoreBrowseService/GetItems/v1";
const TWIN_AGE: u64 = 5 * 86400;
const PDB_AGE: u64 = 7 * 86400;
const META_AGE: u64 = 60 * 86400;
/// After a failed round (offline, refused) nothing is asked again for this long.
const RETRY_AFTER: u64 = 1800;
/// Between two single-app requests (Steam's appdetails allows about 200 per 5 minutes).
const PACE: Duration = Duration::from_millis(2000);
const CACHE_VERSION: u64 = 1;

static RUNNING: AtomicBool = AtomicBool::new(false);
static FAILED_AT: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Clone)]
struct Cache {
    /// Steam app id -> `{ at, tags, cats, rev, langs, hw }`, or `{ at, gone }` when Steam's store has no such app.
    twins: BTreeMap<u64, Value>,
    /// Steam app id -> `{ at, score }` (score null: Metacritic has none).
    meta: BTreeMap<u64, Value>,
    /// Steam app id -> `{ at, tier }` (tier "" when ProtonDB has no summary).
    pdb: BTreeMap<u64, Value>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn cache_file(state: &State) -> std::path::PathBuf {
    state.data_dir.join("storedata.json")
}

fn load(state: &State) -> Cache {
    let mut c = Cache::default();
    let Some(v) = std::fs::read_to_string(cache_file(state)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return c };
    if v["v"].as_u64() != Some(CACHE_VERSION) {
        return c;
    }
    let read = |k: &str| -> BTreeMap<u64, Value> { v[k].as_object().into_iter().flatten().filter_map(|(id, x)| Some((id.parse::<u64>().ok()?, x.clone()))).collect() };
    c.twins = read("twins");
    c.meta = read("meta");
    c.pdb = read("pdb");
    c
}

fn save(state: &State, c: &Cache) {
    let obj = |m: &BTreeMap<u64, Value>| Value::Object(m.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
    let v = json!({ "v": CACHE_VERSION, "twins": obj(&c.twins), "meta": obj(&c.meta), "pdb": obj(&c.pdb) });
    let _ = crate::sys::write_atomic(cache_file(state), v.to_string());
}

fn with_cache<R>(state: &State, f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(|| load(state));
    f(c)
}

/// Each Epic game's Steam twin: `{ AppName: steamAppId }` (from the art pipeline's records).
pub fn steam_apps(data_dir: &std::path::Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(data_dir.join("art")).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let Some(app) = path.file_stem().and_then(|x| x.to_str()).map(str::to_string) else { continue };
        // (from the cache's sidecar: this read every picture's base64 of every game, 344 MB)
        let v: Value = crate::art::cached_meta(&path).unwrap_or(Value::Null);
        if let Some(id) = v["steamAppId"].as_u64() {
            out.insert(app, id);
        }
    }
    out
}

// ---- the mapping (pure, tested) -------------------------------------------------------------------

/// Steam store categories that are Steam's own services, not the game's: trading cards, Workshop,
/// leaderboards / stats, Valve Anti-Cheat, SteamVR collectibles, Remote Play (phone, tablet, TV, Together),
/// Family Sharing, Steam turn notifications. Dropped from the twin's categories (an Epic copy has none
/// of them; the features row and the Remote Play filter would claim they exist). Achievements (22) and
/// cloud saves (23) are set from the Epic copy's own data instead.
const STEAM_ONLY_CATEGORIES: [u32; 13] = [8, 15, 22, 23, 25, 29, 30, 32, 40, 41, 42, 43, 44];
const FAMILY_SHARING: u32 = 62;
const ACHIEVEMENTS: u32 = 22;
const FULL_CONTROLLER: u32 = 28;
const STEAM_CLOUD: u32 = 23;

/// Epic store tag id -> Steam store categories (the same map as `ui/src/epic/features.ts`).
fn epic_categories(tag: &str) -> &'static [u32] {
    match tag {
        "1370" => &[2],      // Single Player -> Single-player
        "1203" => &[1],      // Multiplayer -> Multi-player
        "29088" => &[1, 36], // Online Multiplayer -> Multi-player, Online PvP
        "1183" => &[1, 24],  // Local Multiplayer -> Multi-player, Shared/Split Screen
        "22775" => &[1, 20], // MMO
        "1264" => &[9],      // Co-op
        "1270" => &[9, 38],  // Online Co-op
        "19847" => &[22],    // Achievements
        "21894" => &[23],    // Cloud Saves -> Steam Cloud
        "9549" => &[28],     // Controller Support -> Full controller support
        "1179" => &[31],     // VR
        _ => &[],
    }
}

/// Epic store tag id -> Steam store tag ids (genres and features; ids checked against Steam's tag
/// list, `store.steampowered.com/tagdata/populartags/english`, 2026-12-15).
fn epic_steam_tags(tag: &str) -> &'static [u32] {
    match tag {
        "1216" => &[19],     // Action
        "1117" => &[21],     // Adventure
        "1367" => &[122],    // RPG
        "1115" => &[9],      // Strategy
        "1393" => &[599],    // Simulation
        "1263" => &[492],    // Indie
        "1296" => &[597],    // Casual
        "1212" => &[699],    // Racing
        "1283" => &[701],    // Sports
        "1210" => &[1774],   // Shooter
        "1185" => &[1663],   // FPS
        "1218" => &[1667],   // Horror
        "1151" => &[1625],   // Platformer
        "1344" => &[1743],   // Fighting
        "1080" => &[1662],   // Survival
        "1083" => &[3959],   // Rogue-Lite -> Roguelite
        "1181" => &[1666],   // Card Game
        "1088" => &[1741],   // Turn-Based Strategy
        "1386" => &[1677],   // Turn-Based
        "1120" => &[1676],   // RTS
        "1275" => &[1718],   // MOBA
        "1287" => &[1684],   // Fantasy
        "1381" => &[3834],   // Exploration
        "1336" => &[4106],   // Action-Adventure
        "1294" => &[3839],   // First Person -> First-Person
        "1299" => &[3878],   // Competitive
        "1307" => &[1695],   // Open World
        "1298" => &[1664],   // Puzzle
        "1084" => &[1687],   // Stealth
        "1170" => &[1645],   // Tower Defense
        "1158" => &[1752],   // Rhythm
        "1146" => &[4328],   // City Builder
        "1110" => &[7178],   // Party -> Party Game
        "1247" => &[1628],   // Metroidvania
        "1234" => &[1775],   // PVP
        "1333" => &[4231],   // Action RPG
        "1265" => &[1720],   // Dungeon Crawler
        "1233" => &[7332],   // Base-Building -> Base Building
        "1129" => &[1621],   // Music
        "1116" => &[1719],   // Comedy
        "1121" => &[],       // Space (no single Steam tag)
        "1370" => &[4182],   // Single Player -> Singleplayer
        "1203" => &[3859],   // Multiplayer
        "1264" => &[1685],   // Co-op
        "1270" => &[3843],   // Online Co-op -> Online Co-Op
        "1183" => &[7368],   // Local Multiplayer
        "22775" => &[128],   // MMO -> Massively Multiplayer
        "1179" => &[21978],  // VR
        "1310" => &[493],    // Early Access
        _ => &[],
    }
}

/// Steam's `steam_hw_compat_category_packed`: Deck in bits 0-1, SteamOS 4-5, Steam Machine 6-7,
/// Steam Frame 8-9 (bit 10, "native Linux binaries", is not set: the Epic copy is the Windows build).
/// Categories: 0 unknown, 1 unsupported, 2 playable, 3 verified. Checked against a Steam game whose
/// store answer said 3 / 2 / 3 / 0 and whose overview held 227 (2026-12-15).
pub fn pack_compat(deck: u32, os: u32, machine: u32, frame: u32) -> u32 {
    (deck & 3) | ((os & 3) << 4) | ((machine & 3) << 6) | ((frame & 3) << 8)
}

/// ProtonDB tier -> Steam Deck category (user, 2026-12-15: "Map onto Steam's labels"): Platinum is
/// Verified, Gold / Silver / Bronze Playable, Borked Unsupported; `pending`, `native`, empty: Unknown.
pub fn protondb_category(tier: &str) -> u32 {
    match tier.trim().to_ascii_lowercase().as_str() {
        "platinum" => 3,
        "gold" | "silver" | "bronze" => 2,
        "borked" => 1,
        _ => 0,
    }
}

/// Bit set of Steam's ELanguage ids the game supports (Steam's own overview field counts `supported` only).
fn language_bits(list: &[Value]) -> u64 {
    let mut bits = 0u64;
    for l in list {
        if l["supported"].as_bool() == Some(true) {
            if let Some(n) = l["elanguage"].as_u64().filter(|n| *n < 64) {
                bits |= 1 << n;
            }
        }
    }
    bits
}

fn ids(v: &Value) -> Vec<u32> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_u64()).map(|x| x as u32).collect()
}

/// One store item of Steam's GetItems answer, reduced to what is kept. None when Steam's store has no such app.
fn twin_from_item(it: &Value, now: u64) -> Option<(u64, Value)> {
    // (`id` is the app id; a missing app answers `appid` 0)
    let appid = it["id"].as_u64().or(it["appid"].as_u64())?;
    if it["success"].as_u64() != Some(1) {
        return Some((appid, json!({ "at": now, "gone": true })));
    }
    let mut cats: Vec<u32> = Vec::new();
    for k in ["supported_player_categoryids", "feature_categoryids", "controller_categoryids"] {
        for c in ids(&it["categories"][k]) {
            if !cats.contains(&c) {
                cats.push(c);
            }
        }
    }
    let r = &it["reviews"]["summary_filtered"];
    let rev = if r["review_count"].as_u64().unwrap_or(0) > 0 { json!([r["review_score"].as_u64().unwrap_or(0), r["percent_positive"].as_u64().unwrap_or(0)]) } else { Value::Null };
    let p = &it["platforms"];
    let cat = |k: &str| p[k].as_u64().unwrap_or(0);
    let langs: Vec<Value> = it["supported_languages"].as_array().cloned().unwrap_or_default();
    Some((
        appid,
        json!({
            "at": now,
            "tags": ids(&it["tagids"]).into_iter().take(20).collect::<Vec<_>>(),
            "cats": cats,
            "rev": rev,
            "langs": language_bits(&langs).to_string(),
            "hw": [cat("steam_deck_compat_category"), cat("steam_os_compat_category"), cat("steam_machine_compat_category"), cat("steam_frame_compat_category")],
        }),
    ))
}

/// Everything the record of one Epic game is built from.
#[derive(Default)]
pub struct Inputs<'a> {
    pub twin_id: Option<u64>,
    pub twin: Option<&'a Value>,
    /// Metacritic score of the twin.
    pub metacritic: Option<u32>,
    /// ProtonDB's tier for the twin ("" when it has none).
    pub protondb: Option<&'a str>,
    /// Epic's store tag ids of the game, when its links are cached.
    pub epic_tags: Option<Vec<String>>,
    /// legendary reports cloud saves for the game.
    pub cloud: bool,
}

/// The store fields of one Epic game, for the UI to write into its overview.
/// `{ twin, cats, tags, review: [score, percent] | null, metacritic, langs, hw, deck: { source, tier? } | null }`.
pub fn build_record(i: &Inputs) -> Value {
    let twin = i.twin.filter(|t| !t["gone"].as_bool().unwrap_or(false) && t["cats"].is_array());
    let epic: &[String] = i.epic_tags.as_deref().unwrap_or(&[]);

    // categories
    let mut cats: Vec<u32> = Vec::new();
    let add = |cats: &mut Vec<u32>, c: u32| {
        if !cats.contains(&c) {
            cats.push(c);
        }
    };
    if let Some(t) = twin {
        for c in ids(&t["cats"]) {
            if !STEAM_ONLY_CATEGORIES.contains(&c) && c != FAMILY_SHARING {
                add(&mut cats, c);
            }
        }
    }
    // The Epic copy's own features: from Epic's store tags, and legendary's cloud saves. Epic's tags are
    // the Epic copy's truth; without them (not cached yet) the twin's achievements stand.
    for t in epic {
        for c in epic_categories(t) {
            // cloud saves come from legendary below; the twin knows its own controller support (features.ts does the same)
            if *c != STEAM_CLOUD && !(twin.is_some() && *c == FULL_CONTROLLER) {
                add(&mut cats, *c);
            }
        }
    }
    if twin.is_some_and(|t| ids(&t["cats"]).contains(&ACHIEVEMENTS)) && i.epic_tags.is_none() {
        add(&mut cats, ACHIEVEMENTS);
    }
    if i.cloud || epic.iter().any(|t| t == "21894") {
        add(&mut cats, STEAM_CLOUD);
    }

    // tags: the twin's (in Steam's popularity order), else Epic's mapped
    let mut tags: Vec<u32> = Vec::new();
    if let Some(t) = twin {
        tags = ids(&t["tags"]);
    } else {
        for t in epic {
            for s in epic_steam_tags(t) {
                if !tags.contains(s) {
                    tags.push(*s);
                }
            }
        }
        tags.truncate(20);
    }

    // Deck: Valve's category for the twin; else ProtonDB's
    let hw = twin.map(|t| ids(&t["hw"])).filter(|h| h.len() == 4);
    let (packed, deck) = match &hw {
        Some(h) if h[0] != 0 => (pack_compat(h[0], h[1], h[2], h[3]), json!({ "source": "valve" })),
        _ => {
            let tier = i.protondb.unwrap_or("");
            let c = protondb_category(tier);
            if twin.is_some() && c != 0 {
                (pack_compat(c, hw.as_ref().map_or(0, |h| h[1]), hw.as_ref().map_or(0, |h| h[2]), hw.as_ref().map_or(0, |h| h[3])), json!({ "source": "protondb", "tier": tier.to_ascii_lowercase() }))
            } else {
                (hw.as_ref().map_or(0, |h| pack_compat(h[0], h[1], h[2], h[3])), Value::Null)
            }
        }
    };

    json!({
        "twin": i.twin_id,
        "cats": cats,
        "tags": tags,
        "review": twin.map(|t| t["rev"].clone()).filter(|r| r.is_array()).unwrap_or(Value::Null),
        "metacritic": i.metacritic.filter(|m| *m > 0),
        "langs": twin.and_then(|t| t["langs"].as_str()).filter(|l| *l != "0"),
        "hw": packed,
        "deck": deck,
    })
}

// ---- fetching -----------------------------------------------------------------------------------

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

enum Fetched {
    Ok(Value),
    /// The server says it has nothing (404, or a non-JSON page).
    Nothing,
    /// Could not ask (offline, refused, rate limited): try later.
    Failed,
}

fn fetch(url: &str) -> Fetched {
    let Ok(mut r) = agent().get(url).call() else { return Fetched::Failed };
    let status = r.status().as_u16();
    if status == 404 {
        return Fetched::Nothing;
    }
    if status != 200 {
        return Fetched::Failed;
    }
    match r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        Some(v) => Fetched::Ok(v),
        None => Fetched::Nothing,
    }
}

fn items_url(ids: &[u64]) -> String {
    let list: Vec<Value> = ids.iter().map(|id| json!({ "appid": id })).collect();
    let input = json!({
        "ids": list,
        "context": { "language": "english", "country_code": "US" },
        "data_request": { "include_tag_count": 20, "include_reviews": true, "include_platforms": true, "include_supported_languages": true }
    });
    format!("{GET_ITEMS}?input_json={}", crate::prices::enc(&input.to_string()))
}

/// The score from Steam's appdetails answer (`{ "<id>": { success, data: { metacritic: { score } } } }`; `data` is `[]` when there is none).
fn metacritic_from(v: &Value, id: u64) -> Option<u32> {
    v[id.to_string()]["data"]["metacritic"]["score"].as_u64().map(|s| s as u32)
}

fn stale(entry: Option<&Value>, age: u64, now: u64) -> bool {
    entry.is_none_or(|e| now.saturating_sub(e["at"].as_u64().unwrap_or(0)) >= age)
}

/// Stores Steam's answer for the ids asked: each item, and a "gone" entry for every id the answer leaves out
/// (so it is asked again only after the usual age, never in a loop). Returns how many entries were stored.
fn absorb(c: &mut Cache, asked: &[u64], items: &[Value], now: u64) -> usize {
    let mut n = 0;
    for it in items {
        if let Some((id, rec)) = twin_from_item(it, now) {
            c.twins.insert(id, rec);
            n += 1;
        }
    }
    for id in asked {
        if stale(c.twins.get(id), TWIN_AGE, now) {
            c.twins.insert(*id, json!({ "at": now, "gone": true }));
            n += 1;
        }
    }
    n
}

/// What is missing or old, from the cache and the twins.
struct Needs {
    twins: Vec<u64>,
    meta: Vec<u64>,
    pdb: Vec<u64>,
}

fn needs(c: &Cache, twin_ids: &[u64], now: u64) -> Needs {
    let twins: Vec<u64> = twin_ids.iter().copied().filter(|id| stale(c.twins.get(id), TWIN_AGE, now)).collect();
    let known = |id: &u64| c.twins.get(id).is_some_and(|t| !t["gone"].as_bool().unwrap_or(false));
    let meta = twin_ids.iter().copied().filter(|id| known(id) && stale(c.meta.get(id), META_AGE, now)).collect();
    // ProtonDB only where Valve hasn't rated the game
    let unrated = |id: &u64| c.twins.get(id).and_then(|t| ids(&t["hw"]).first().copied()).unwrap_or(0) == 0;
    let pdb = twin_ids.iter().copied().filter(|id| known(id) && unrated(id) && stale(c.pdb.get(id), PDB_AGE, now)).collect();
    Needs { twins, meta, pdb }
}

/// Clears the running flag when the worker ends, however it ends.
struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

fn refresh(state: Arc<State>) {
    let _running = Running;
    let now = crate::accounts::now;
    let twin_ids: Vec<u64> = {
        let mut v: Vec<u64> = steam_apps(&state.data_dir).values().copied().collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut changed = false;
    let mut failed = false;

    // 1. Steam's store answer for every stale twin, 50 at a time
    let todo = with_cache(&state, |c| needs(c, &twin_ids, now()).twins);
    for chunk in todo.chunks(50) {
        match fetch(&items_url(chunk)) {
            Fetched::Ok(v) => {
                let items = v["response"]["store_items"].as_array().cloned().unwrap_or_default();
                let added = with_cache(&state, |c| {
                    let n = absorb(c, chunk, &items, now());
                    save(&state, c);
                    n
                });
                if added > 0 {
                    changed = true;
                }
            }
            _ => {
                failed = true;
                break;
            }
        }
    }
    if changed {
        state.emit("store.changed", json!({}));
    }

    // 2. ProtonDB, where Valve has no rating (a request every couple of seconds)
    if !failed {
        let todo = with_cache(&state, |c| needs(c, &twin_ids, now()).pdb);
        let mut n = 0;
        for id in todo {
            let rec = match fetch(&format!("https://www.protondb.com/api/v1/reports/summaries/{id}.json")) {
                Fetched::Ok(v) => json!({ "at": now(), "tier": v["tier"].as_str().unwrap_or("") }),
                Fetched::Nothing => json!({ "at": now(), "tier": "" }),
                Fetched::Failed => {
                    failed = true;
                    break;
                }
            };
            with_cache(&state, |c| {
                c.pdb.insert(id, rec);
                n += 1;
                if n % 10 == 0 {
                    save(&state, c);
                }
            });
            // (the UI hears of progress now and then, not after every request)
            if n % 30 == 0 {
                state.emit("store.changed", json!({}));
            }
            std::thread::sleep(PACE);
        }
        with_cache(&state, |c| save(&state, c));
        if n > 0 {
            state.emit("store.changed", json!({}));
        }
    }

    // 3. Metacritic, one app at a time
    if !failed {
        let todo = with_cache(&state, |c| needs(c, &twin_ids, now()).meta);
        let mut n = 0;
        for id in todo {
            let url = format!("https://store.steampowered.com/api/appdetails?appids={id}&filters=metacritic");
            let rec = match fetch(&url) {
                Fetched::Ok(v) => json!({ "at": now(), "score": metacritic_from(&v, id) }),
                Fetched::Nothing => json!({ "at": now(), "score": null }),
                Fetched::Failed => {
                    failed = true;
                    break;
                }
            };
            with_cache(&state, |c| {
                c.meta.insert(id, rec);
                n += 1;
                if n % 10 == 0 {
                    save(&state, c);
                }
            });
            // (the UI hears of progress now and then, not after every request)
            if n % 30 == 0 {
                state.emit("store.changed", json!({}));
            }
            std::thread::sleep(PACE);
        }
        with_cache(&state, |c| save(&state, c));
        if n > 0 {
            state.emit("store.changed", json!({}));
        }
    }

    if failed {
        FAILED_AT.store(now(), Ordering::SeqCst);
        crate::log("store data: Steam's store or ProtonDB could not be asked; trying again later");
    }
}

/// The store fields of every Epic game in the library (from the cache; starts the background fetch of what
/// is missing or old): `{ games: { AppName: record }, pending }`.
pub fn fields(state: &Arc<State>) -> Value {
    let lib = crate::rpc::read_library(state);
    let twins = steam_apps(&state.data_dir);
    let now = crate::accounts::now();
    let mut twin_ids: Vec<u64> = twins.values().copied().collect();
    twin_ids.sort_unstable();
    twin_ids.dedup();

    let (games, pending) = with_cache(state, |c| {
        let n = needs(c, &twin_ids, now);
        let pending = !(n.twins.is_empty() && n.meta.is_empty() && n.pdb.is_empty());
        let mut out = serde_json::Map::new();
        for g in lib["games"].as_array().into_iter().flatten() {
            let Some(app) = g["appName"].as_str() else { continue };
            let twin_id = twins.get(app).copied();
            let epic_tags = crate::links::cached_info(&state.data_dir, app).and_then(|i| i["tags"].as_array().map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>())).filter(|t| !t.is_empty());
            let inputs = Inputs {
                twin_id,
                twin: twin_id.and_then(|id| c.twins.get(&id)),
                metacritic: twin_id.and_then(|id| c.meta.get(&id)).and_then(|m| m["score"].as_u64()).map(|s| s as u32),
                protondb: twin_id.and_then(|id| c.pdb.get(&id)).and_then(|m| m["tier"].as_str()),
                epic_tags,
                cloud: g["cloudSaves"].as_bool() == Some(true),
            };
            out.insert(app.to_string(), build_record(&inputs));
        }
        (Value::Object(out), pending)
    });

    if pending && !RUNNING.load(Ordering::SeqCst) && now.saturating_sub(FAILED_AT.load(Ordering::SeqCst)) >= RETRY_AFTER && !RUNNING.swap(true, Ordering::SeqCst) {
        let st = state.clone();
        std::thread::spawn(move || refresh(st));
    }
    json!({ "games": games, "pending": pending })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks the real stores once (cargo test -p epicd live_stores -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn live_stores() {
        let Fetched::Ok(v) = fetch(&items_url(&[1382070, 1386780, 1])) else { panic!("GetItems failed") };
        for it in v["response"]["store_items"].as_array().unwrap() {
            println!("{:?}", twin_from_item(it, 1));
        }
        let Fetched::Ok(p) = fetch("https://www.protondb.com/api/v1/reports/summaries/1386780.json") else { panic!("protondb") };
        println!("protondb tier {}", p["tier"]);
        assert!(matches!(fetch("https://www.protondb.com/api/v1/reports/summaries/999999999.json"), Fetched::Nothing));
        let Fetched::Ok(m) = fetch("https://store.steampowered.com/api/appdetails?appids=1382070&filters=metacritic") else { panic!("appdetails") };
        println!("metacritic {:?}", metacritic_from(&m, 1382070));
    }

    fn tags(v: &[&str]) -> Option<Vec<String>> {
        Some(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn packs_like_steams_overview() {
        // a Steam game whose store answer said Deck 3, SteamOS 2, Machine 3, Frame 0 held 227
        assert_eq!(pack_compat(3, 2, 3, 0), 227);
        // Deck 3, SteamOS 2, Machine 3, Frame 1 held 483; Deck 1, SteamOS 1, Machine 1 held 1105 with the native-Linux bit (1024)
        assert_eq!(pack_compat(3, 2, 3, 1), 483);
        assert_eq!(pack_compat(1, 1, 1, 0) | 1024, 1105);
        // read back the way Steam's getters do
        let p = pack_compat(2, 2, 2, 0);
        assert_eq!((p & 3, (p >> 4) & 3, (p >> 6) & 3, (p >> 8) & 3), (2, 2, 2, 0));
    }

    #[test]
    fn protondb_tiers_map_to_steams_labels() {
        assert_eq!(protondb_category("platinum"), 3);
        assert_eq!(protondb_category("Platinum"), 3);
        assert_eq!(protondb_category("gold"), 2);
        assert_eq!(protondb_category("silver"), 2);
        assert_eq!(protondb_category("bronze"), 2);
        assert_eq!(protondb_category("borked"), 1);
        assert_eq!(protondb_category("pending"), 0);
        assert_eq!(protondb_category("native"), 0);
        assert_eq!(protondb_category(""), 0);
    }

    #[test]
    fn languages_count_only_supported() {
        let l = vec![json!({ "elanguage": 0, "supported": true }), json!({ "elanguage": 2, "supported": true }), json!({ "elanguage": 5, "supported": false, "subtitles": true }), json!({ "elanguage": 70, "supported": true })];
        assert_eq!(language_bits(&l), 0b101);
    }

    fn item() -> Value {
        json!({
            "id": 1382070, "appid": 1382070, "success": 1,
            "tagids": [5537, 1664, 3839],
            "categories": { "supported_player_categoryids": [2], "feature_categoryids": [22, 29, 62], "controller_categoryids": [28] },
            "reviews": { "summary_filtered": { "review_count": 12529, "percent_positive": 94, "review_score": 8 } },
            "platforms": { "windows": true, "steam_deck_compat_category": 3, "steam_os_compat_category": 2, "steam_frame_compat_category": 0, "steam_machine_compat_category": 3 },
            "supported_languages": [{ "elanguage": 0, "supported": true }, { "elanguage": 1, "supported": true }]
        })
    }

    #[test]
    fn a_store_item_is_reduced() {
        let (id, t) = twin_from_item(&item(), 100).unwrap();
        assert_eq!(id, 1382070);
        assert_eq!(t["tags"], json!([5537, 1664, 3839]));
        assert_eq!(t["cats"], json!([2, 22, 29, 62, 28]));
        assert_eq!(t["rev"], json!([8, 94]));
        assert_eq!(t["langs"], "3");
        assert_eq!(t["hw"], json!([3, 2, 3, 0]));
        // an app Steam's store doesn't have
        let (id, t) = twin_from_item(&json!({ "id": 1, "appid": 0, "success": 15 }), 100).unwrap();
        assert_eq!(id, 1);
        assert_eq!(t["gone"], true);
    }

    #[test]
    fn a_twin_gets_its_steam_data_without_steams_services() {
        let (_, t) = twin_from_item(&item(), 100).unwrap();
        // Epic's tags known: no Achievements tag, so the twin's achievements row goes; cloud saves from legendary
        let r = build_record(&Inputs { twin_id: Some(1382070), twin: Some(&t), metacritic: Some(84), epic_tags: tags(&["1370", "9549"]), cloud: true, ..Default::default() });
        let cats = r["cats"].as_array().unwrap().iter().map(|c| c.as_u64().unwrap()).collect::<Vec<_>>();
        assert!(cats.contains(&2) && cats.contains(&28) && cats.contains(&23));
        assert!(!cats.contains(&29) && !cats.contains(&62) && !cats.contains(&22));
        // the twin says what controllers it supports: Epic's tag adds nothing
        let mut partial = t.clone();
        partial["cats"] = json!([2, 18]);
        let p = build_record(&Inputs { twin_id: Some(1), twin: Some(&partial), epic_tags: tags(&["9549"]), ..Default::default() });
        assert_eq!(p["cats"], json!([2, 18]));
        assert_eq!(r["tags"], json!([5537, 1664, 3839]));
        assert_eq!(r["review"], json!([8, 94]));
        assert_eq!(r["metacritic"], 84);
        assert_eq!(r["langs"], "3");
        assert_eq!(r["hw"], 227);
        assert_eq!(r["deck"]["source"], "valve");
        // Epic's links not cached yet: the twin's achievements stand
        let r = build_record(&Inputs { twin_id: Some(1382070), twin: Some(&t), ..Default::default() });
        assert!(r["cats"].as_array().unwrap().contains(&json!(22)));
        assert!(!r["cats"].as_array().unwrap().contains(&json!(23)));
    }

    #[test]
    fn protondb_fills_in_only_where_valve_has_no_rating() {
        let mut it = item();
        it["platforms"]["steam_deck_compat_category"] = json!(0);
        it["platforms"]["steam_os_compat_category"] = json!(0);
        it["platforms"]["steam_machine_compat_category"] = json!(0);
        let (_, unrated) = twin_from_item(&it, 100).unwrap();
        let r = build_record(&Inputs { twin_id: Some(5), twin: Some(&unrated), protondb: Some("gold"), ..Default::default() });
        assert_eq!(r["hw"], 2);
        assert_eq!(r["deck"], json!({ "source": "protondb", "tier": "gold" }));
        let r = build_record(&Inputs { twin_id: Some(5), twin: Some(&unrated), protondb: Some("pending"), ..Default::default() });
        assert_eq!(r["hw"], 0);
        assert!(r["deck"].is_null());
        let r = build_record(&Inputs { twin_id: Some(5), twin: Some(&unrated), protondb: Some("borked"), ..Default::default() });
        assert_eq!(r["hw"], 1);
        // Valve's rating wins over ProtonDB's
        let (_, rated) = twin_from_item(&item(), 100).unwrap();
        let r = build_record(&Inputs { twin_id: Some(5), twin: Some(&rated), protondb: Some("borked"), ..Default::default() });
        assert_eq!(r["hw"], 227);
        assert_eq!(r["deck"]["source"], "valve");
    }

    #[test]
    fn an_epic_only_game_maps_epic_tags_and_stays_unknown_on_deck() {
        let r = build_record(&Inputs { epic_tags: tags(&["1216", "1117", "1370", "9549", "19847", "21894", "9547", "21138"]), ..Default::default() });
        assert_eq!(r["tags"], json!([19, 21, 4182]));
        let cats = r["cats"].as_array().unwrap().iter().map(|c| c.as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(cats, vec![2, 28, 22, 23]);
        assert!(r["review"].is_null() && r["metacritic"].is_null() && r["langs"].is_null());
        assert_eq!(r["hw"], 0);
        assert!(r["deck"].is_null());
        // ProtonDB is keyed by Steam app id: no twin, no rating, even if a tier were passed
        let r = build_record(&Inputs { protondb: Some("platinum"), ..Default::default() });
        assert_eq!(r["hw"], 0);
    }

    #[test]
    fn a_missing_twin_is_treated_as_none() {
        let gone = json!({ "at": 1, "gone": true });
        let r = build_record(&Inputs { twin_id: Some(9), twin: Some(&gone), epic_tags: tags(&["1210"]), ..Default::default() });
        assert_eq!(r["tags"], json!([1774]));
        assert!(r["deck"].is_null());
    }

    #[test]
    fn what_is_fetched_follows_age_and_valves_rating() {
        let mut c = Cache::default();
        let now = 10_000_000;
        let (_, fresh) = twin_from_item(&item(), now).unwrap();
        c.twins.insert(1, fresh);
        let mut it = item();
        it["platforms"]["steam_deck_compat_category"] = json!(0);
        let (_, unrated) = twin_from_item(&it, now).unwrap();
        c.twins.insert(2, unrated);
        c.twins.insert(3, json!({ "at": now, "gone": true }));
        c.twins.insert(4, json!({ "at": 1, "tags": [], "cats": [], "hw": [0, 0, 0, 0] }));
        let n = needs(&c, &[1, 2, 3, 4, 5], now);
        assert_eq!(n.twins, vec![4, 5]); // old and never asked
        assert_eq!(n.meta, vec![1, 2, 4]); // not the one Steam doesn't have, not the unasked
        assert_eq!(n.pdb, vec![2, 4]); // Valve rated 1
        c.meta.insert(1, json!({ "at": now, "score": null }));
        c.pdb.insert(2, json!({ "at": now, "tier": "" }));
        let n = needs(&c, &[1, 2], now);
        assert!(n.meta == vec![2] && n.pdb.is_empty());
    }

    #[test]
    fn an_answer_that_leaves_an_id_out_is_not_asked_again_at_once() {
        let mut c = Cache::default();
        let now = 5_000_000;
        // asked for 1382070 and 7; the answer has only the first
        let n = absorb(&mut c, &[1382070, 7], &[item()], now);
        assert_eq!(n, 2);
        assert_eq!(c.twins[&7]["gone"], true);
        assert!(needs(&c, &[1382070, 7], now).twins.is_empty());
        // an empty or short answer still settles every id asked
        let mut c = Cache::default();
        assert_eq!(absorb(&mut c, &[3, 4], &[], now), 2);
        assert!(needs(&c, &[3, 4], now).twins.is_empty());
        // after the age they are asked again
        assert_eq!(needs(&c, &[3, 4], now + TWIN_AGE).twins, vec![3, 4]);
    }

    #[test]
    fn metacritic_reads_steams_answer() {
        assert_eq!(metacritic_from(&json!({ "1": { "success": true, "data": { "metacritic": { "score": 84 } } } }), 1), Some(84));
        assert_eq!(metacritic_from(&json!({ "2": { "success": true, "data": [] } }), 2), None);
    }
}
