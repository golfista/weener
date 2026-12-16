//! Support-A-Creator, applied the way fortnite.com's Item Shop applies it (user, 2026-12-08;
//! CLAUDE.md 2.7b), straight from epicd with the website sign-in Steam's browser holds (its
//! fortnite.com cookies, read over CDP). No Epic sign-in of weener's own, no page opened:
//!   GET  /item-shop/resources/get-support-a-creator.data   → csrfToken, current affiliateName
//!   GET  /item-shop/resources/support-a-creator/validate.data?creatorCode=…  → success
//!   POST /item-shop/support-a-creator/submit.data  creatorCode=…&csrfToken=…  (form)
//! Answers are React Router "turbo-stream" arrays (`field` below reads one value out).
//! Cookies and the token are never logged.

use crate::state::State;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

const SITE: &str = "https://www.fortnite.com";

/// One named value out of a turbo-stream array: objects map `_<index of key>` → index of value.
fn field(arr: &[Value], name: &str) -> Option<Value> {
    for o in arr {
        let Some(m) = o.as_object() else { continue };
        for (k, v) in m {
            let (Some(i), Some(j)) = (k.strip_prefix('_').and_then(|n| n.parse::<usize>().ok()), v.as_i64()) else { continue };
            if j >= 0 && arr.get(i).and_then(Value::as_str) == Some(name) {
                return arr.get(j as usize).cloned();
            }
        }
    }
    None
}

struct Site {
    agent: ureq::Agent,
    cookie: String,
    ua: String,
}

impl Site {
    fn open(state: &Arc<State>) -> Result<Site, String> {
        let all = state.cdp.call("Storage.getCookies", json!({}), None)?;
        let cookie = all["cookies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| {
                let d = c["domain"].as_str().unwrap_or("");
                d == "fortnite.com" || d.ends_with(".fortnite.com")
            })
            .filter_map(|c| Some(format!("{}={}", c["name"].as_str()?, c["value"].as_str()?)))
            .collect::<Vec<_>>()
            .join("; ");
        if cookie.is_empty() {
            return Err(crate::msg::err("sacNotSignedIn", json!({}), "Steam's browser isn't signed in to fortnite.com"));
        }
        // Steam's own browser identity (its cookies go with it).
        let ua = state.cdp.call("Browser.getVersion", json!({}), None).ok().and_then(|v| v["userAgent"].as_str().map(str::to_string)).unwrap_or_default();
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
        Ok(Site { agent, cookie, ua })
    }

    fn get(&self, path: &str) -> Result<Vec<Value>, String> {
        let mut r = self.agent.get(&format!("{SITE}{path}")).header("Cookie", &self.cookie).header("User-Agent", &self.ua).header("Accept", "*/*").call().map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(crate::msg::err("sacHttp", json!({ "status": status }), format!("fortnite.com answered HTTP {status}")));
        }
        serde_json::from_str::<Vec<Value>>(text.lines().next().unwrap_or("")).map_err(|_| "unexpected answer from fortnite.com".to_string())
    }

    fn post(&self, path: &str, form: &[(&str, &str)]) -> Result<Vec<Value>, String> {
        let body = form.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
        let mut r = self
            .agent
            .post(&format!("{SITE}{path}"))
            .header("Cookie", &self.cookie)
            .header("User-Agent", &self.ua)
            .header("Content-Type", "application/x-www-form-urlencoded;charset=UTF-8")
            .header("Origin", SITE)
            .header("Referer", &format!("{SITE}/item-shop"))
            .send(body)
            .map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(crate::msg::err("sacHttp", json!({ "status": status }), format!("fortnite.com answered HTTP {status}")));
        }
        serde_json::from_str::<Vec<Value>>(text.lines().next().unwrap_or("")).map_err(|_| "unexpected answer from fortnite.com".to_string())
    }

    /// The csrf token and the creator supported now (None: nobody).
    fn status(&self) -> Result<(String, Option<String>), String> {
        let a = self.get("/item-shop/resources/get-support-a-creator.data?_routes=routes%2Fitem-shop.resources.get-support-a-creator")?;
        let token = field(&a, "csrfToken").and_then(|v| v.as_str().map(str::to_string)).ok_or("fortnite.com sent no token (signed out of the website?)")?;
        let current = field(&a, "affiliateName").and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty());
        Ok((token, current))
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The creator the signed-in website account supports now.
pub fn current(state: &Arc<State>) -> Result<Option<String>, String> {
    with_site(state, |site| site.status().map(|(_, c)| c))
}

/// fortnite.com keeps its own sign-in, apart from epicgames.com's (an account switch or add left it
/// signed out: "fortnite.com sent no token", 2026-12-09). Opening fortnite.com while epicgames.com
/// is signed in renews it by itself: a hidden page of Steam's browser loads the Item Shop, then
/// closes, and the step runs once more.
fn with_site<T>(state: &Arc<State>, f: impl Fn(&Site) -> Result<T, String>) -> Result<T, String> {
    let first = Site::open(state).and_then(|s| f(&s));
    match first {
        Err(e) if e.contains("no token") || e.contains("isn't signed in to fortnite.com") => {
            crate::log("support-a-creator: renewing fortnite.com's sign-in");
            renew_session(state);
            Site::open(state).and_then(|s| f(&s))
        }
        other => other,
    }
}

fn renew_session(state: &Arc<State>) {
    // Headless: an invisible Steam web view (hidden.rs), never a window.
    if crate::hidden::open(state, "fortnite", &format!("{SITE}/item-shop?lang=en-US")).is_err() {
        return;
    }
    std::thread::sleep(Duration::from_secs(8));
    crate::hidden::close(state, "fortnite");
}

/// Applies `code` (or refreshes it, so Epic's 14 days start again). Returns the creator now set.
pub fn apply(state: &Arc<State>, code: &str) -> Result<String, String> {
    let code = code.trim();
    if code.is_empty() {
        return Err(crate::msg::err("sacNoCode", json!({}), "no creator code"));
    }
    // One at a time: the site's form toggles when a code is submitted twice, so two applies running side by
    // side (after a sign-in, the daily one, the UI's) could leave the code removed (review 2026-12-15, 2.7).
    static APPLYING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = APPLYING.lock().unwrap_or_else(|e| e.into_inner());
    with_site(state, |site| apply_on(site, code))
}

fn apply_on(site: &Site, code: &str) -> Result<String, String> {
    let v = site.get(&format!("/item-shop/resources/support-a-creator/validate.data?creatorCode={}&_routes=routes%2Fitem-shop.resources.support-a-creator.validate", enc(code)))?;
    if field(&v, "success") != Some(Value::Bool(true)) {
        return Err(crate::msg::err("sacNotACode", json!({ "code": code }), format!("\"{code}\" isn't a creator code")));
    }
    // Submitting the code the account already supports takes it off (the site's form is a
    // toggle then): a refresh is take-off + put-back, each with a fresh token.
    for _ in 0..3 {
        let (token, now) = site.status()?;
        let same = now.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(code));
        let r = site.post("/item-shop/support-a-creator/submit.data", &[("creatorCode", code), ("csrfToken", &token)])?;
        if field(&r, "success") != Some(Value::Bool(true)) {
            return Err(crate::msg::err("sacRejected", json!({}), "fortnite.com didn't accept the code"));
        }
        let (_, after) = site.status()?;
        if let Some(a) = after.filter(|a| a.eq_ignore_ascii_case(code)) {
            crate::log(&format!("support-a-creator: {} {a}", if same { "refreshed" } else { "applied" }));
            return Ok(a);
        }
    }
    Err(crate::msg::err("sacNotKept", json!({}), "fortnite.com didn't keep the code"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    #[test]
    fn reads_turbo_stream_fields() {
        let a: Vec<serde_json::Value> = serde_json::from_value(json!([{"_1":2},"data",{"_3":4,"_1":5},"success",true,{"_6":7},"affiliateName","golfista"])).unwrap();
        assert_eq!(super::field(&a, "success"), Some(json!(true)));
        assert_eq!(super::field(&a, "affiliateName"), Some(json!("golfista")));
        assert_eq!(super::field(&a, "csrfToken"), None);
    }
}

/// Right after an Epic sign-in: the saved code goes on at once when automatic entry is on and it
/// hasn't been applied today (a code saved before any account was signed in: the guide's Apply, user
/// 2026-12-12). Waits a little for the website session to settle.
pub fn apply_after_sign_in(state: Arc<State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15));
        let settings: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let code = settings["creatorCode"].as_str().unwrap_or("").trim().to_string();
        if settings["creatorCodeAuto"].as_bool() != Some(true) || code.is_empty() {
            return;
        }
        let file = state.data_dir.join("sac.json");
        let last = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["at"].as_u64()).unwrap_or(0);
        let now = crate::accounts::now();
        if now.saturating_sub(last) < 24 * 3600 {
            return;
        }
        match apply(&state, &code) {
            Ok(_) => {
                let _ = crate::sys::write_atomic(&file, json!({ "at": now }).to_string());
            }
            Err(e) => crate::log(&format!("support-a-creator after sign-in: {e}")),
        }
    });
}

/// When the person turned it on (WEENER → Settings or the guide): the saved code is applied once a
/// day (Epic ends a code 14 days after it was entered), checked hourly. Last run in
/// `data\sac.json` (time only).
pub fn start_daily(state: Arc<State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(90)); // after start-up settles
        loop {
            let settings: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
            let code = settings["creatorCode"].as_str().unwrap_or("").trim().to_string();
            if settings["creatorCodeAuto"].as_bool() == Some(true) && !code.is_empty() {
                let file = state.data_dir.join("sac.json");
                let last = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["at"].as_u64()).unwrap_or(0);
                let now = crate::accounts::now();
                if now.saturating_sub(last) >= 24 * 3600 {
                    match apply(&state, &code) {
                        Ok(_) => {
                            let _ = crate::sys::write_atomic(&file, json!({ "at": now }).to_string());
                        }
                        Err(e) => crate::log(&format!("support-a-creator: daily apply skipped: {e}")),
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(3600));
        }
    });
}
