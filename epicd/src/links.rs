//! The links row on an Epic game's page (Steam's Store Page / DLC / Support row), with Epic's
//! equivalents: the game's Epic store page, its add-ons (Fortnite: the Item Shop), and the
//! publisher's support page. Community Hub, Discussions and Guides have no Epic equivalent.
//!
//! The store page address (the "product slug") isn't in legendary's metadata. Epic's catalog
//! gives it out only to its launcher, so it is asked once per game the way legendary asks Epic
//! for everything (presenting itself as the Epic Games Launcher; the user chose this,
//! 2026-12-08). No sign-in is used. Answers are cached in `data/links/<AppName>.json`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

const CATALOG: &str = "https://launcher.store.epicgames.com/graphql";
/// The Epic Games Launcher's user agent, as legendary presents itself.
const LAUNCHER_UA: &str = "EpicGamesLauncher/17.0.0-37218497+++Portal+Release-Live Windows/10.0.26100.1.256.64bit";
const STORE: &str = "https://store.epicgames.com/en-US/p/";
/// A cached answer is asked again after this long (store pages rarely move).
const MAX_AGE: u64 = 30 * 24 * 3600;
/// Cached answers from an older layout are asked again.
const VERSION: u64 = 7;

fn cache_file(data: &Path, app: &str) -> PathBuf {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    data.join("links").join(format!("{name}.json"))
}

/// The game's page slug and whether its namespace sells add-ons, from Epic's catalog.
/// Epic's store tag "Controller Support" (features group; the same id in every language).
const CONTROLLER_TAG: &str = "9549";

/// Also: whether the game's base offer carries the "Controller Support" tag (`None` when Epic sent no tags).
fn ask_catalog(namespace: &str) -> Result<(Option<String>, bool, serde_json::Map<String, Value>, Option<bool>, Value), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let query = "query($ns:String!){Catalog{catalogOffers(namespace:$ns,params:{count:100}){elements{title offerType urlSlug releaseDate pcReleaseDate developerDisplayName publisherDisplayName tags{id} offerMappings{pageSlug pageType} catalogNs{mappings(pageType:\"productHome\"){pageSlug pageType}}}}}}";
    let mut res = agent
        .post(CATALOG)
        .header("User-Agent", LAUNCHER_UA)
        .header("Content-Type", "application/json")
        .send(json!({ "query": query, "variables": { "ns": namespace } }).to_string())
        .map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    let body = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&body).map_err(|_| format!("Epic's catalog answered HTTP {status}"))?;
    // An answer with `errors` and no data is a failure, not "no offers" (review 2026-12-15 B7: it was
    // cached for 30 days).
    let Some(offers) = v["data"]["Catalog"]["catalogOffers"]["elements"].as_array().cloned() else {
        return Err(format!("Epic's catalog answered HTTP {status} with no offers"));
    };
    let home = |o: &Value| -> Option<String> {
        o["catalogNs"]["mappings"].as_array().into_iter().flatten().chain(o["offerMappings"].as_array().into_iter().flatten()).find(|m| m["pageType"] == "productHome").and_then(|m| m["pageSlug"].as_str()).filter(|s| !s.is_empty()).map(str::to_string)
    };
    let slug = offers.iter().find_map(home);
    let add_ons = offers.iter().any(|o| matches!(o["offerType"].as_str(), Some("ADD_ON") | Some("DLC")));
    // Each offer's own store page, by title (lower case): a DLC opens its page from Steam's DLC list.
    let mut pages = serde_json::Map::new();
    for o in &offers {
        let Some(title) = o["title"].as_str() else { continue };
        let page = o["offerMappings"].as_array().into_iter().flatten().find_map(|m| m["pageSlug"].as_str()).or(o["urlSlug"].as_str());
        if let Some(page) = page.filter(|p| !p.is_empty()) {
            pages.entry(title.to_lowercase()).or_insert(json!(format!("{STORE}{page}")));
        }
    }
    let base: Vec<&Value> = offers.iter().filter(|o| o["offerType"].as_str() == Some("BASE_GAME")).collect();
    let tagged = |o: &&Value| o["tags"].as_array().into_iter().flatten().any(|t| t["id"].as_str() == Some(CONTROLLER_TAG) || t["id"].as_u64().map(|n| n.to_string()).as_deref() == Some(CONTROLLER_TAG));
    // Fortnite's namespace sells items, no base-game offer: it supports controllers fully. Other
    // stores without a base offer: any tagged offer counts.
    let controller = if !base.is_empty() {
        Some(base.iter().any(tagged))
    } else if namespace == "fn" || offers.iter().any(|o| tagged(&o)) {
        Some(true)
    } else {
        None
    };
    // The base game's developer, publisher and release date as the store page shows them. legendary's
    // metadata has only the seller ("Epic Games Publishing" for Alan Wake 2) and the date Epic first
    // listed the build (2026-12-09).
    let main = base.first().copied().or(offers.first());
    let text = |k: &str| main.and_then(|o| o[k].as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let info = json!({
        "developer": text("developerDisplayName"),
        "publisher": text("publisherDisplayName"),
        "released": text("pcReleaseDate").or_else(|| text("releaseDate")),
        // The base game's store tags (ids): features such as Single Player (1370), Achievements
        // (19847) or Cloud Saves (21894), shown as Steam's feature rows on the game page.
        "tags": main.map(|o| o["tags"].as_array().into_iter().flatten().filter_map(|t| t["id"].as_str().map(str::to_string).or_else(|| t["id"].as_u64().map(|n| n.to_string()))).collect::<Vec<_>>()).unwrap_or_default(),
    });
    Ok((slug, add_ons, pages, controller, info))
}

/// The store's developer / publisher / release date from a game's cached links, without asking Epic.
pub fn cached_info(data: &Path, app: &str) -> Option<Value> {
    let c: Value = serde_json::from_str(&std::fs::read_to_string(cache_file(data, app)).ok()?).ok()?;
    c.get("info").filter(|i| i.is_object()).cloned()
}

/// Links for one game: `{ store, dlc, dlcLabel, support }` (each may be null).
pub fn for_game(data: &Path, app: &str, namespace: &str, metadata: Option<&Value>) -> Value {
    let file = cache_file(data, app);
    let cached: Option<Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok());
    if let Some(c) = &cached {
        if c["v"].as_u64() == Some(VERSION) && crate::accounts::now().saturating_sub(c["at"].as_u64().unwrap_or(0)) < MAX_AGE {
            return c.clone();
        }
    }
    let attrs = metadata.map(|m| &m["customAttributes"]);
    let attr = |k: &str| attrs.and_then(|a| a[k]["value"].as_str()).filter(|s| s.starts_with("https://")).map(str::to_string);
    let support = attr("com.epicgames.portal.product.contactSupportUrl").or_else(|| attr("com.epicgames.portal.product.websiteUrl"));
    let has_dlc_meta = metadata.and_then(|m| m["dlcItemList"].as_array()).is_some_and(|l| !l.is_empty());
    let mut failed = false;
    let (slug, add_ons, dlc_pages, controller, info) = match ask_catalog(namespace) {
        Ok(x) => x,
        Err(e) => {
            crate::log(&format!("store links for {app}: {e}"));
            // Keep an older answer rather than none.
            if let Some(c) = cached {
                return c;
            }
            failed = true;
            (None, false, serde_json::Map::new(), None, Value::Null)
        }
    };
    let store = slug.as_ref().map(|s| format!("{STORE}{s}"));
    // The game's add-ons page on the Epic store (user, 2026-12-08).
    let all_dlc = slug.as_ref().map(|s| format!("https://store.epicgames.com/all-dlc/{s}?sortBy=relevancy&sortDir=DESC&count=40"));
    // Fortnite sells items, not DLC: its add-ons are the Item Shop (user, 2026-12-08).
    let (dlc, dlc_label) = if namespace == "fn" {
        (Some("https://www.fortnite.com/item-shop".to_string()), Some("Item Shop"))
    } else if add_ons || has_dlc_meta {
        (all_dlc, None)
    } else {
        (None, None)
    };
    let out = json!({ "store": store, "dlc": dlc, "dlcLabel": dlc_label, "support": support, "dlcPages": dlc_pages, "controller": controller, "info": info, "at": crate::accounts::now(), "v": VERSION });
    // A failed lookup is answered empty but not saved: it would count as fresh for 30 days (review
    // 2026-12-15 B7). The next open asks again.
    if failed {
        return out;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::sys::write_atomic(&file, out.to_string());
    out
}

/// A game's title and pictures from Epic's public catalog (namespace + catalog item id, as the
/// Epic Games Launcher's install records give them), for games no signed-in account lists yet:
/// `{ title, images: { <keyImage type>: url } }` (the same image map legendary's metadata gives).
/// Kept for the run; null when Epic doesn't answer.
pub fn catalog_item(namespace: &str, item_id: &str) -> Value {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // A failed lookup (null) is kept five minutes, not for the whole run (review 2026-12-15 nit)
    static CACHE: Mutex<Option<HashMap<String, (Value, std::time::Instant)>>> = Mutex::new(None);
    if namespace.is_empty() || item_id.is_empty() {
        return Value::Null;
    }
    let key = format!("{namespace}/{item_id}");
    // (a failed lookup, null, is kept five minutes only; review 2026-12-15 nit)
    if let Some((v, at)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)) {
        if !v.is_null() || at.elapsed() < Duration::from_secs(300) {
            return v.clone();
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let query = "query($ns:String!,$id:String!){Catalog{catalogItem(namespace:$ns,id:$id){title keyImages{type url}}}}";
    let item = agent
        .post(CATALOG)
        .header("User-Agent", LAUNCHER_UA)
        .header("Content-Type", "application/json")
        .send(json!({ "query": query, "variables": { "ns": namespace, "id": item_id } }).to_string())
        .ok()
        .and_then(|mut r| r.body_mut().read_to_string().ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| v["data"]["Catalog"]["catalogItem"].clone())
        .unwrap_or(Value::Null);
    let out = if item.is_object() {
        let mut images = serde_json::Map::new();
        for img in item["keyImages"].as_array().into_iter().flatten() {
            if let (Some(t), Some(u)) = (img["type"].as_str(), img["url"].as_str()) {
                images.entry(t.to_string()).or_insert(json!(u));
            }
        }
        json!({ "title": item["title"], "images": images })
    } else {
        Value::Null
    };
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (out.clone(), std::time::Instant::now()));
    out
}

/// A game's title from Epic's public catalog (see catalog_item).
pub fn catalog_title(namespace: &str, item_id: &str) -> Option<String> {
    catalog_item(namespace, item_id)["title"].as_str().filter(|t| !t.is_empty()).map(str::to_string)
}
