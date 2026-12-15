//! Prices on both stores' pages (user, 2026-12-08: "Steam and Epic prices on both stores' pages;
//! Steam reviews on Epic pages"). Public store data only, no sign-in:
//! - Steam: `store.steampowered.com/api/storesearch` (title → app id, price) and
//!   `api.steampowered.com/IStoreBrowseService/GetItems` (review summary, best purchase option).
//! - Epic: the store's catalog search (`launcher.store.epicgames.com/graphql`, `searchStore`), asked
//!   the way the Epic Games Launcher asks, like the store-link lookup (links.rs).
//! Matched on the exact title (letters and digits only). Answers kept 6 hours in memory; a failed lookup only 2 minutes.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CATALOG: &str = "https://launcher.store.epicgames.com/graphql";
const LAUNCHER_UA: &str = "EpicGamesLauncher/17.0.0-37218497+++Portal+Release-Live Windows/10.0.26100.1.256.64bit";
const MAX_AGE: Duration = Duration::from_secs(6 * 3600);

static CACHE: Mutex<Option<HashMap<String, (Instant, Value)>>> = Mutex::new(None);
/// The store country (Steam's, from the UI); prices are in its currency.
static COUNTRY: Mutex<String> = Mutex::new(String::new());

pub fn set_country(c: &str) {
    let c = c.trim().to_uppercase();
    if c.len() == 2 {
        *COUNTRY.lock().unwrap_or_else(|e| e.into_inner()) = c;
    }
}
fn country() -> String {
    let c = COUNTRY.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if c.is_empty() { "US".into() } else { c }
}

/// A title reduced to lower-case letters and digits ("Hades™" == "hades"); "&" counts as "and"
/// ("Hood: Outlaws & Legends" == "Hood Outlaws and Legends").
pub fn norm(s: &str) -> String {
    s.replace('&', "and").chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into()
}

/// `f` answers `None` when the store could not be asked (offline, a timeout, an error page): that is not kept,
/// so one failed call no longer hides the other store's price for six hours (review 2026-12-15, 2.x). `Some(Null)`
/// is a definite "not there" and is kept.
fn cached(key: &str, f: impl FnOnce() -> Option<Value>) -> Value {
    {
        let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = c.as_ref().and_then(|m| m.get(key)) {
            if at.elapsed() < MAX_AGE {
                return v.clone();
            }
        }
    }
    let Some(v) = f() else {
        // a failure is remembered for two minutes only (stored as already old), so a dead line isn't asked again at every call
        let aged = Instant::now().checked_sub(MAX_AGE - Duration::from_secs(120)).unwrap_or_else(Instant::now);
        CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.to_string(), (aged, Value::Null));
        return Value::Null;
    };
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key.to_string(), (Instant::now(), v.clone()));
    v
}

fn get_json(url: &str) -> Option<Value> {
    let mut r = agent().get(url).call().ok()?;
    if r.status().as_u16() != 200 {
        return None;
    }
    serde_json::from_str(&r.body_mut().read_to_string().ok()?).ok()
}

pub(crate) fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The same game on Steam: `{ appid, url, price, original, discount, reviewLabel, percent, count }`, or null.
pub fn steam_for(title: &str) -> Value {
    let want = norm(title);
    if want.is_empty() {
        return Value::Null;
    }
    let cc = country();
    cached(&format!("steam:{cc}:{want}"), || {
        let Some(s) = get_json(&format!("https://store.steampowered.com/api/storesearch/?term={}&cc={cc}&l=english", enc(title))) else { return None };
        let Some(item) = s["items"].as_array().into_iter().flatten().find(|i| i["name"].as_str().is_some_and(|n| norm(n) == want)) else { return Some(Value::Null) };
        let Some(appid) = item["id"].as_u64() else { return Some(Value::Null) };
        let input = json!({ "ids": [{ "appid": appid }], "context": { "language": "english", "country_code": cc }, "data_request": { "include_reviews": true } });
        let info = get_json(&format!("https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}", enc(&input.to_string())))?;
        let it = info["response"]["store_items"][0].clone();
        let r = &it["reviews"]["summary_filtered"];
        let p = &it["best_purchase_option"];
        Some(json!({
            "appid": appid,
            "url": format!("https://store.steampowered.com/app/{appid}/"),
            "price": p["formatted_final_price"],
            "original": p["formatted_original_price"],
            "discount": p["discount_pct"],
            "free": it["is_free"],
            "reviewLabel": r["review_score_label"],
            "percent": r["percent_positive"],
            "count": r["review_count"],
        }))
    })
}

/// Like steam_for, but None when Steam couldn't be asked (no answer, an error page): only Some(Null)
/// means the game isn't on Steam.
pub fn steam_checked(title: &str) -> Option<Value> {
    let want = norm(title);
    if want.is_empty() {
        return Some(Value::Null);
    }
    let cc = country();
    let s = get_json(&format!("https://store.steampowered.com/api/storesearch/?term={}&cc={cc}&l=english", enc(title)))?;
    if !s["items"].as_array().into_iter().flatten().any(|i| i["name"].as_str().is_some_and(|n| norm(n) == want)) {
        return Some(Value::Null);
    }
    let v = steam_for(title);
    // on Steam, but its reviews couldn't be read: not known yet
    if v.is_null() { None } else { Some(v) }
}

/// The same game on the Epic Games Store: `{ url, price, original, discount }`, or null.
pub fn epic_for(title: &str) -> Value {
    let want = norm(title);
    if want.is_empty() {
        return Value::Null;
    }
    let cc = country();
    cached(&format!("epic:{cc}:{want}"), || {
        let query = "query($kw:String!,$c:String!){Catalog{searchStore(keywords:$kw,country:$c,count:10,category:\"games/edition/base\"){elements{title productSlug urlSlug catalogNs{mappings(pageType:\"productHome\"){pageSlug}} price(country:$c){totalPrice{discountPrice originalPrice discount fmtPrice(locale:\"en-US\"){originalPrice discountPrice}}}}}}}";
        let res = agent().post(CATALOG).header("User-Agent", LAUNCHER_UA).header("Content-Type", "application/json").send(json!({ "query": query, "variables": { "kw": title, "c": cc } }).to_string());
        let Ok(mut res) = res else { return None };
        let Some(v) = res.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return None };
        let Some(els) = v["data"]["Catalog"]["searchStore"]["elements"].as_array() else { return None };
        let Some(e) = els.iter().find(|e| e["title"].as_str().is_some_and(|t| norm(t) == want)) else { return Some(Value::Null) };
        let slug = e["catalogNs"]["mappings"][0]["pageSlug"].as_str().or(e["productSlug"].as_str()).or(e["urlSlug"].as_str()).unwrap_or_default();
        let t = &e["price"]["totalPrice"];
        let (orig, now) = (t["originalPrice"].as_u64().unwrap_or(0), t["discountPrice"].as_u64().unwrap_or(0));
        Some(json!({
            "url": if slug.is_empty() { Value::Null } else { json!(format!("https://store.epicgames.com/p/{slug}")) },
            "price": if now == 0 && orig > 0 { json!("Free") } else { t["fmtPrice"]["discountPrice"].clone() },
            "original": t["fmtPrice"]["originalPrice"],
            "discount": if orig > 0 && now < orig { json!(((orig - now) * 100 / orig) as u64) } else { json!(0) },
        }))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn titles_match_loosely() {
        assert_eq!(super::norm("Hades™"), super::norm("HADES"));
        assert_ne!(super::norm("Hades II"), super::norm("Hades"));
        assert_eq!(super::norm("Hood: Outlaws & Legends"), super::norm("Hood Outlaws and Legends"));
    }
}

/// Steam's store categories of Steam apps (`controller_categoryids` and the others), for Epic games
/// that are also on Steam: their controller support info is the Steam version's own (user,
/// 2026-12-09, comparing a Steam game's controller screen). Public data; kept a day in memory.
static CATEGORIES: Mutex<Option<HashMap<u64, (Instant, Value)>>> = Mutex::new(None);
pub fn steam_categories(appids: &[u64]) -> Value {
    let mut out = serde_json::Map::new();
    let mut missing: Vec<u64> = Vec::new();
    {
        let mut c = CATEGORIES.lock().unwrap_or_else(|e| e.into_inner());
        let c = c.get_or_insert_with(HashMap::new);
        for id in appids {
            match c.get(id) {
                Some((t, v)) if t.elapsed() < Duration::from_secs(86400) => {
                    out.insert(id.to_string(), v.clone());
                }
                _ => missing.push(*id),
            }
        }
    }
    for chunk in missing.chunks(50) {
        let ids: Vec<Value> = chunk.iter().map(|id| json!({ "appid": id })).collect();
        let input = json!({ "ids": ids, "context": { "language": "english", "country_code": "US" }, "data_request": { "include_basic_info": true } });
        let Some(info) = get_json(&format!("https://api.steampowered.com/IStoreBrowseService/GetItems/v1?input_json={}", enc(&input.to_string()))) else { continue };
        let mut c = CATEGORIES.lock().unwrap_or_else(|e| e.into_inner());
        let c = c.get_or_insert_with(HashMap::new);
        for it in info["response"]["store_items"].as_array().into_iter().flatten() {
            let Some(id) = it["appid"].as_u64() else { continue };
            let cats = &it["categories"];
            let v = json!({ "controller": cats["controller_categoryids"].as_array().cloned().unwrap_or_default() });
            c.insert(id, (Instant::now(), v.clone()));
            out.insert(id.to_string(), v);
        }
    }
    Value::Object(out)
}
