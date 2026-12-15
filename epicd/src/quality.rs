//! Which free Epic games to hide (alpha0.11.00; CLAUDE.md 2.12; user, 2026-12-13: "auto hidden is
//! determided by score then, if the game is on steam or not, score in egs, ratings on steam, outside
//! sources, etc"; "only free egs games get auto hidden").
//!
//! - Free games: the games some signed-in account got through a $0 order (Epic's order history, read
//!   with the account's website session in Steam's invisible page; user OK 2026-12-13) and that no
//!   signed-in account bought. A game waits for the history of every account that owns it (a
//!   game an unread account bought could otherwise look free): an unread account holds back only the
//!   games it owns. Never one with Epic play time.
//! - The score (0–100) from every signal found, each weighted by how much it says: Steam's reviews (%
//!   positive, weighted by the number of reviews), OpenCritic (critic score and its number of reviews,
//!   from Epic's store), Epic's player rating (out of 5), whether the game is on Steam at all, and its
//!   normal price. A game is hidden only below `HIDE_BELOW` and with enough evidence (`MIN_EVIDENCE`);
//!   not enough evidence keeps it.
//!
//! Public data only for the score (no sign-in), cached a week per game in `data\quality\<AppName>.json`.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::state::State;
use crate::log;

pub const HIDE_BELOW: f64 = 60.0;
/// Steam with ~100 reviews, or OpenCritic with ~16 critics, or Epic's rating plus another rating:
/// Epic's player rating alone (generous: most games sit at 4+) never hides a game.
pub const MIN_EVIDENCE: f64 = 2.0;

/// The verdict from a score and its evidence (worked out each time, so a changed rule applies at once).
pub fn verdict(score: Option<f64>, evidence: f64) -> &'static str {
    match score {
        Some(s) if evidence >= MIN_EVIDENCE && s < HIDE_BELOW => "hide",
        Some(_) if evidence >= MIN_EVIDENCE => "keep",
        _ => "unknown",
    }
}
const CACHE_SECS: u64 = 7 * 86_400;
/// Cached scores of another version are worked out again (2: no price signal for free-to-play, failed
/// Steam lookups not cached).
const SCORE_VERSION: u64 = 2;
const GRAPHQL: &str = "https://store.epicgames.com/graphql";
const LAUNCHER_UA: &str = "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

fn graphql(query: &str, vars: Value) -> Option<Value> {
    let mut r = agent().post(GRAPHQL).header("User-Agent", LAUNCHER_UA).header("Content-Type", "application/json").send(json!({ "query": query, "variables": vars }).to_string()).ok()?;
    r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// Epic's player rating (out of 5) for a namespace.
fn epic_rating(ns: &str) -> Option<f64> {
    let v = graphql("query($s:String!,$l:String!){RatingsPolls{getProductResult(sandboxId:$s,locale:$l){averageRating}}}", json!({ "s": ns, "l": "en-US" }))?;
    v["data"]["RatingsPolls"]["getProductResult"]["averageRating"].as_f64().filter(|r| *r > 0.0)
}

/// OpenCritic through Epic's store: (score, number of reviews) for a store page slug.
fn opencritic(slug: &str) -> Option<(f64, f64)> {
    let v = graphql("query($sku:String!){OpenCritic{productReviews(sku:$sku){openCriticScore reviewCount}}}", json!({ "sku": format!("EPIC_{slug}") }))?;
    let p = &v["data"]["OpenCritic"]["productReviews"];
    let s = p["openCriticScore"].as_f64().filter(|s| *s > 0.0)?;
    Some((s, p["reviewCount"].as_f64().unwrap_or(0.0)))
}

/// The store page slug weener knows for a game (links.rs cache: `store`).
fn store_slug(data_dir: &Path, app: &str) -> Option<String> {
    let v: Value = std::fs::read_to_string(data_dir.join("links").join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let url = v["store"].as_str()?;
    let slug = url.rsplit("/p/").next()?.split(['?', '#', '/']).next()?.to_string();
    (!slug.is_empty() && url.contains("/p/")).then_some(slug)
}

/// A price like "$19.99" or "19,99 €" in whole units.
fn price_units(s: &str) -> Option<f64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    let d = digits.replace(',', ".");
    let n = d.matches('.').count();
    let d = if n > 1 { d.replacen('.', "", n - 1) } else { d };
    d.parse::<f64>().ok()
}

/// One signal: (source, what it said, its 0–100 score, its weight).
type Signal = (&'static str, String, f64, f64);

/// The score from the signals: weighted mean, and the evidence (the weight of the signals that
/// actually rate the game: reviews and ratings, not presence or price).
pub fn combine(signals: &[Signal]) -> (Option<f64>, f64) {
    let total: f64 = signals.iter().map(|s| s.3).sum();
    let evidence: f64 = signals.iter().filter(|s| s.0 != "steamPresence" && s.0 != "price").map(|s| s.3).sum();
    if total <= 0.0 {
        return (None, 0.0);
    }
    (Some(signals.iter().map(|s| s.2 * s.3).sum::<f64>() / total), evidence)
}

/// The signals for one game (network; see `score`); None when Steam couldn't be asked (a failed lookup
/// must not read as "not on Steam").
fn signals(data_dir: &Path, game: &Value) -> Option<Vec<Signal>> {
    let title = game["title"].as_str().unwrap_or("");
    let mut out: Vec<Signal> = vec![];
    let steam = crate::prices::steam_checked(title)?;
    if let (Some(pct), Some(n)) = (steam["percent"].as_f64(), steam["count"].as_f64()) {
        // 10 reviews say little, 1000 say a lot
        let w = ((n + 1.0).log10() / 3.0).min(1.0) * 3.0;
        out.push(("steam", format!("{pct:.0}% of {n:.0} reviews"), pct, w));
    }
    out.push(if steam.is_null() { ("steamPresence", "not on Steam".into(), 35.0, 0.5) } else { ("steamPresence", "on Steam".into(), 65.0, 0.5) });
    if let Some(slug) = game["appName"].as_str().and_then(|a| store_slug(data_dir, a)) {
        if let Some((s, n)) = opencritic(&slug) {
            out.push(("opencritic", format!("{s:.0} from {n:.0} critics"), s, (n / 20.0).min(1.0) * 2.5));
        }
    }
    if let Some(r) = game["namespace"].as_str().and_then(epic_rating) {
        out.push(("epic", format!("{r:.1} / 5"), ((r - 2.5) / 2.5 * 100.0).clamp(0.0, 100.0), 1.5));
    }
    let epic = crate::prices::epic_for(title);
    // a normal price (free-to-play games have none: no price signal)
    if let Some(p) = epic["original"].as_str().and_then(price_units).filter(|p| *p > 0.0) {
        let s = if p >= 20.0 { 70.0 } else if p >= 10.0 { 55.0 } else { 35.0 };
        out.push(("price", epic["original"].as_str().unwrap_or("").to_string(), s, 0.5));
    }
    Some(out)
}

/// A game's score, from the week's cache or worked out now: `{ score, evidence, verdict, signals, at }`;
/// verdict "hide" / "keep" / "unknown" (not enough evidence).
pub fn score(state: &State, game: &Value) -> Value {
    let app = game["appName"].as_str().unwrap_or("");
    let dir = state.data_dir.join("quality");
    let file = dir.join(format!("{}.json", crate::launch::file_name(app)));
    if let Some(v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        if v["v"] == json!(SCORE_VERSION) && crate::accounts::now().saturating_sub(v["at"].as_u64().unwrap_or(0)) < CACHE_SECS {
            return v;
        }
    }
    let Some(sig) = signals(&state.data_dir, game) else {
        // asked again on the next pass (nothing cached)
        return json!({ "score": null, "evidence": 0, "verdict": "unknown", "signals": [], "at": 0 });
    };
    let (s, evidence) = combine(&sig);
    let verdict = verdict(s, evidence);
    let v = json!({
        "score": s.map(|s| s.round()),
        "evidence": (evidence * 10.0).round() / 10.0,
        "verdict": verdict,
        "signals": sig.iter().map(|(src, what, sc, w)| json!({ "source": src, "what": what, "score": sc.round(), "weight": (w * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
        "at": crate::accounts::now(),
        "v": SCORE_VERSION,
    });
    let _ = std::fs::create_dir_all(&dir);
    let _ = crate::sys::write_atomic(&file, v.to_string());
    v
}

// ---- free games: order history ----

/// Reads the order history of the account whose website session is in Steam's browser now, in the
/// hidden page (Epic's own address, the account's cookies), and keeps `{ freeNs, paidNs, at }` in
/// `data\orders\<id>.json`. Namespaces from $0 orders are free, from any other order paid.
pub fn read_orders(state: &State, account: &str) -> Result<usize, String> {
    // only this account's own session (never another's orders filed under it)
    // a path on the account site the page landed on (Epic moved it to accounts.epicgames.com)
    const URL: &str = "/account/v2/payment/ajaxGetOrderHistory?sortDir=DESC&sortBy=DATE&locale=en-US";
    let target = crate::hidden::open(state, "free-orders", "https://accounts.epicgames.com/account/personal")?;
    let result = (|| {
        let a = state.cdp.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }), None)?;
        let session = a["sessionId"].as_str().unwrap_or_default().to_string();
        // wait for the page (same origin as the order history), then page through it
        let js = format!(
            r#"(async () => {{ try {{
  // the page starts blank: wait (30 s at most) until it is on Epic's site and loaded
  for (let i = 0; i < 120 && !(/epicgames\.com$/.test(location.hostname) && document.readyState === 'complete'); i++) await new Promise((r) => setTimeout(r, 250));
  if (!/epicgames\.com$/.test(location.hostname)) return JSON.stringify({{ error: 'not on Epic: ' + location.hostname }});
  const free = new Set(), paid = new Set(); let token = '', pages = 0, orders = 0;
  for (; pages < 60; pages++) {{
    const r = await fetch(location.origin + {url:?} + (token ? '&nextPageToken=' + encodeURIComponent(token) : ''), {{ credentials: 'include', headers: {{ 'X-Requested-With': 'XMLHttpRequest' }} }});
    if (!r.ok) return JSON.stringify({{ error: 'HTTP ' + r.status + ' at ' + location.hostname, pages }});
    const body = await r.text();
    let j;
    try {{ j = JSON.parse(body); }} catch (e) {{ return JSON.stringify({{ error: 'not JSON (' + (r.headers.get('content-type') || '?') + ', ' + body.length + ' bytes, at ' + location.hostname + ')', pages }}); }}
    for (const o of (j.orders || [])) {{
      orders++;
      // {{ amount, currency }} (an item's amount is its normal price: a giveaway is a $39.99 item in a $0 order)
      const amt = (x) => (x && typeof x === 'object' ? (typeof x.amount === 'number' ? x.amount : NaN) : (typeof x === 'number' ? x : NaN));
      const zero = amt(o.total) === 0 && (o.subtotal == null || amt(o.subtotal) === 0);
      for (const it of (o.items || [])) {{
        if (!it || !it.namespace || it.giftRecipient) continue; // a gift sent to someone else isn't this account's
        (zero ? free : paid).add(String(it.namespace));
      }}
    }}
    if (!j.nextPageToken || !(j.orders || []).length) {{ pages++; break; }}
    token = j.nextPageToken;
  }}
  return JSON.stringify({{ free: [...free], paid: [...paid], pages, orders }});
}} catch (e) {{ return JSON.stringify({{ error: String(e).slice(0, 120) }}); }} }})()"#,
            url = URL
        );
        // the page navigates from blank to Epic's: until it has, evaluating can fail ("Cannot find default
        // execution context"), so it is asked until it's on Epic and loaded (30 s at most)
        let ready = "(/epicgames\\.com$/.test(location.hostname) && document.readyState === 'complete')";
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < until {
            let ok = state.cdp.call("Runtime.evaluate", json!({ "expression": ready, "returnByValue": true }), Some(&session)).ok().is_some_and(|r| r["result"]["value"] == json!(true));
            if ok {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        // only this account's own session (never another's orders filed under it), checked once Epic's
        // page has loaded: a kept "remember me" session gets its fresh tokens from that page
        match crate::login::web_session_owner(&state.cdp) {
            Some(o) if o.eq_ignore_ascii_case(account) => {}
            Some(_) => {
                let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
                return Err("the store session in Steam's browser is another account's".to_string());
            }
            None => {
                let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
                return Err("couldn't tell whose store session is in Steam's browser".to_string());
            }
        }
        let r = state.cdp.call("Runtime.evaluate", json!({ "expression": js, "returnByValue": true, "awaitPromise": true }), Some(&session));
        let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
        let r = r?;
        let v: Value = r["result"]["value"].as_str().and_then(|s| serde_json::from_str(s).ok()).ok_or_else(|| format!("no answer from the page ({})", r["exceptionDetails"]["text"].as_str().or(r["result"]["description"].as_str()).unwrap_or("?")))?;
        if let Some(e) = v["error"].as_str() {
            return Err(e.to_string());
        }
        Ok(v)
    })();
    crate::hidden::close(state, "free-orders");
    let v = result?;
    let dir = state.data_dir.join("orders");
    let _ = std::fs::create_dir_all(&dir);
    let n = v["orders"].as_u64().unwrap_or(0) as usize;
    let _ = crate::sys::write_atomic(dir.join(format!("{account}.json")), json!({ "freeNs": v["free"], "paidNs": v["paid"], "at": crate::accounts::now(), "orders": n }).to_string());
    log(&format!("free games: order history read for {}…: {n} orders, {} pages", &account[..account.len().min(6)], v["pages"]));
    Ok(n)
}

fn orders_at(state: &State, account: &str) -> Option<u64> {
    let f = state.data_dir.join("orders").join(format!("{account}.json"));
    std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["at"].as_u64())
}

/// Whether an account's order history is due a read (never, or more than a day ago), not within 6 hours
/// of a read that failed (no store sign-in, Epic refusing).
pub fn orders_due(state: &State, account: &str) -> bool {
    let failed = std::fs::read_to_string(state.data_dir.join("orders").join(format!("{account}.fail"))).ok().and_then(|t| t.trim().parse::<u64>().ok());
    if failed.is_some_and(|f| crate::accounts::now().saturating_sub(f) < 6 * 3600) {
        return false;
    }
    orders_at(state, account).is_none_or(|at| crate::accounts::now().saturating_sub(at) > 86_400)
}

pub fn note_orders_failed(state: &State, account: &str) {
    let dir = state.data_dir.join("orders");
    let _ = std::fs::create_dir_all(&dir);
    let _ = crate::sys::write_atomic(dir.join(format!("{account}.fail")), crate::accounts::now().to_string());
}

/// Signed-in accounts whose order history the hider still needs (none read in the last 3 days): their
/// names, for the Free games page. While any is missing, nothing is hidden.
pub fn missing_orders(state: &State) -> Vec<String> {
    let nicknames = crate::accounts::nicknames(&state.data_dir);
    let list: Vec<(String, String)> = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().map(|a| (a.id.clone(), crate::accounts::shown_name(&nicknames, &a.id, &a.display_name))).collect();
    list.into_iter().filter(|(id, _)| orders_at(state, id).is_none_or(|at| crate::accounts::now().saturating_sub(at) > 3 * 86_400)).map(|(_, n)| n).collect()
}

/// Epic play time on any account (Epic's own hours, also from the Epic Games Launcher).
fn played_on_epic(g: &Value) -> bool {
    g["epicPlaytime"].as_f64().is_some_and(|m| m > 0.0) || g["epicPlaytimeBy"].as_object().is_some_and(|m| m.values().any(|v| v.as_f64().is_some_and(|x| x > 0.0)))
}

/// Namespaces that were free for some signed-in account and bought by none (every signed-in account's
/// history read).
struct Free {
    free: std::collections::HashSet<String>,
    paid: std::collections::HashSet<String>,
    /// Signed-in accounts whose history is read (in the last 3 days).
    read: std::collections::HashSet<String>,
}

fn free_namespaces(state: &State) -> Free {
    let mut f = Free { free: Default::default(), paid: Default::default(), read: Default::default() };
    let ids: Vec<String> = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().map(|a| a.id.clone()).collect();
    for id in ids {
        let Some(v) = std::fs::read_to_string(state.data_dir.join("orders").join(format!("{id}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        if v["at"].as_u64().is_none_or(|at| crate::accounts::now().saturating_sub(at) > 3 * 86_400) {
            continue;
        }
        f.free.extend(v["freeNs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)));
        f.paid.extend(v["paidNs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)));
        f.read.insert(id);
    }
    f
}

/// A library game that was free: some owner got it in a $0 order, no owner bought it, and every account
/// that owns it has its history read (an unread account only holds back the games it owns: it might
/// have bought them).
fn is_free(g: &Value, f: &Free) -> bool {
    let Some(ns) = g["namespace"].as_str() else { return false };
    let owners: Vec<&str> = g["owners"].as_array().into_iter().flatten().filter_map(|o| o.as_str()).collect();
    f.free.contains(ns) && !f.paid.contains(ns) && !owners.is_empty() && owners.iter().all(|o| f.read.contains(*o))
}

/// The library's free Epic games (same rule as the hider: $0 or claimed, bought by no signed-in account,
/// every owner's history read) that are not installed and have no Epic play time: `[{ appName, title }]`.
/// For "Hide free games you've never played" (user, 2026-12-13: "can you make an option for egs to hide
/// games with no playtime" → "no only free ones"); the UI also checks Steam's own play time.
pub fn free_unplayed(state: &State) -> Value {
    let free = free_namespaces(state);
    let lib = crate::rpc::read_library(state);
    let out: Vec<Value> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["appName"].is_string() && is_free(g, &free) && !g["installed"].is_object() && !played_on_epic(g))
        .map(|g| json!({ "appName": g["appName"], "title": g["title"] }))
        .collect();
    json!(out)
}

/// The library's free Epic games that score low enough to hide: `[{ appName, title, score, … }]`. The
/// UI hides them in Steam (never installed or played ones, never ones the person unhid). Scores are
/// worked out a few at a time in the background (`refresh`); unscored games aren't listed yet.
pub fn hide_list(state: &State) -> Value {
    let free = free_namespaces(state);
    let lib = crate::rpc::read_library(state);
    let mut out = vec![];
    for g in lib["games"].as_array().into_iter().flatten() {
        let Some(app) = g["appName"].as_str() else { continue };
        if !is_free(g, &free) || g["installed"].is_object() || played_on_epic(g) {
            continue;
        }
        let f = state.data_dir.join("quality").join(format!("{}.json", crate::launch::file_name(app)));
        let Some(q) = std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        let v = verdict(q["score"].as_f64(), q["evidence"].as_f64().unwrap_or(0.0));
        out.push(json!({ "appName": app, "title": g["title"], "score": q["score"], "evidence": q["evidence"], "verdict": v, "signals": q["signals"] }));
    }
    json!(out)
}

/// Scores the free games not scored this week, a few seconds apart (public lookups). Runs in its own
/// thread after order histories are read.
static REFRESHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn refresh(state: &State) {
    // one scorer at a time (a pass that starts while one still runs leaves it to that one)
    if REFRESHING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            REFRESHING.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let _done = Done;
    let free = free_namespaces(state);
    if free.free.is_empty() {
        return;
    }
    let lib = crate::rpc::read_library(state);
    let mut n = 0;
    for g in lib["games"].as_array().into_iter().flatten() {
        if g["namespace"].as_str().is_none() {
            continue;
        }
        if !is_free(g, &free) || g["installed"].is_object() || played_on_epic(g) {
            continue;
        }
        let app = g["appName"].as_str().unwrap_or("");
        let f = state.data_dir.join("quality").join(format!("{}.json", crate::launch::file_name(app)));
        let fresh = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|v| v["v"] == json!(SCORE_VERSION)).and_then(|v| v["at"].as_u64()).is_some_and(|at| crate::accounts::now().saturating_sub(at) < CACHE_SECS);
        if fresh {
            continue;
        }
        let _ = score(state, g);
        n += 1;
        std::thread::sleep(Duration::from_secs(2));
    }
    if n > 0 {
        log(&format!("free games: scored {n} free game(s)"));
        state.emit("free.hideList", hide_list(state));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scores_need_evidence() {
        // only presence and price: no verdict
        let (s, e) = super::combine(&[("steamPresence", String::new(), 35.0, 0.5), ("price", String::new(), 35.0, 0.5)]);
        assert_eq!(s, Some(35.0));
        assert!(e < super::MIN_EVIDENCE);
        // well-reviewed on Steam: kept
        let (s, e) = super::combine(&[("steam", String::new(), 92.0, 3.0), ("steamPresence", String::new(), 65.0, 0.5), ("price", String::new(), 35.0, 0.5)]);
        assert!(s.unwrap() > super::HIDE_BELOW && e >= super::MIN_EVIDENCE);
        // poorly reviewed and cheap: hidden
        let (s, e) = super::combine(&[("steam", String::new(), 41.0, 2.4), ("epic", String::new(), 40.0, 1.5), ("price", String::new(), 35.0, 0.5)]);
        assert!(s.unwrap() < super::HIDE_BELOW && e >= super::MIN_EVIDENCE);
    }

    #[test]
    fn free_needs_every_owners_history() {
        use serde_json::json;
        let f = super::Free { free: ["nsA".into(), "nsB".into()].into(), paid: ["nsB".into()].into(), read: ["a1".into()].into() };
        // free for a1 (read), only a1 owns it
        assert!(super::is_free(&json!({ "namespace": "nsA", "owners": ["a1"] }), &f));
        // also owned by a2, whose history isn't read: might have been bought there
        assert!(!super::is_free(&json!({ "namespace": "nsA", "owners": ["a1", "a2"] }), &f));
        // bought by someone
        assert!(!super::is_free(&json!({ "namespace": "nsB", "owners": ["a1"] }), &f));
        // no owners (a kept install of a removed account)
        assert!(!super::is_free(&json!({ "namespace": "nsA", "owners": [] }), &f));
    }

    #[test]
    fn prices() {
        assert_eq!(super::price_units("$19.99"), Some(19.99));
        assert_eq!(super::price_units("19,99 €"), Some(19.99));
        assert_eq!(super::price_units("$1,299.00"), Some(1299.0));
    }
}
