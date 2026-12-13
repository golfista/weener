//! Epic sign-in.
//!
//! Two ways, both ending at Epic's `/id/api/redirect` page, which shows JSON containing a
//! one-time `authorizationCode` that `legendary auth --code` exchanges for a login:
//! - **In Steam:** the UI shows Epic's login in Steam's main-window browser (the one the Store
//!   uses). epicd finds the redirect page among the CDP targets and reads the code.
//! - **In your browser (Chrome…):** for Google/Apple/console sign-in, which embedded browsers
//!   often can't do. The page opens in the system browser; the user copies it (Ctrl+A,
//!   Ctrl+C) and epicd picks the code up from the clipboard. The clipboard is read only while
//!   a sign-in is waiting, and only an Epic authorization code is taken from it.
//!
//! The password never passes through weener.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cdp::Cdp;
use crate::log;

/// legendary's Epic client: login, then redirect to the page that shows the authorization code.
pub const LOGIN_URL: &str = "https://www.epicgames.com/id/login?redirectUrl=https%3A%2F%2Fwww.epicgames.com%2Fid%2Fapi%2Fredirect%3FclientId%3D34a02cf8f4414e29b15921876da36f9a%26responseType%3Dcode";

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

const ACCOUNT_API: &str = "https://account-public-service-prod.ol.epicgames.com/account/api/oauth";

/// A one-time exchange code (valid a few minutes, single use) from an account's legendary login
/// in `cfg`. None if the saved token has expired (refresh it with a legendary command first).
pub fn exchange_code(cfg: &std::path::Path) -> Option<String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let token = user["access_token"].as_str()?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let mut res = agent.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {token}")).call().ok()?;
    let status = res.status().as_u16();
    let v: Value = serde_json::from_str(&res.body_mut().read_to_string().ok()?).ok()?;
    crate::log(&format!("epic exchange code: HTTP {status} {}", v["errorCode"].as_str().unwrap_or("")));
    v["code"].as_str().map(str::to_string)
}

/// Cookies on Epic's domains that stay when the website session is cleared: Cloudflare's pass
/// (so no new challenge) and Epic's device id (so no new-device check).
const KEEP_COOKIES: &[&str] = &["cf_clearance", "__cf_bm", "_cfuvid", "EPIC_DEVICE"];

/// Signs Steam's browser out of Epic's website (an account switch, or the active account
/// signing out) by expiring its Epic cookies. Returns how many were removed.
pub fn clear_web_session(cdp: &Cdp) -> Result<usize, String> {
    let all = cdp.call("Storage.getCookies", json!({}), None)?;
    let gone: Vec<Value> = all["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            let domain = c["domain"].as_str().unwrap_or("");
            (domain == "epicgames.com" || domain.ends_with(".epicgames.com")) && !KEEP_COOKIES.contains(&c["name"].as_str().unwrap_or(""))
        })
        .map(|c| {
            let mut x = json!({ "name": c["name"], "value": "", "domain": c["domain"], "path": c["path"], "secure": c["secure"], "httpOnly": c["httpOnly"], "expires": 1 });
            if let Some(s) = c["sameSite"].as_str() {
                x["sameSite"] = json!(s);
            }
            if !c["partitionKey"].is_null() {
                x["partitionKey"] = c["partitionKey"].clone();
            }
            x
        })
        .collect();
    if !gone.is_empty() {
        cdp.call("Storage.setCookies", json!({ "cookies": gone }), None)?;
    }
    Ok(gone.len())
}

fn is_epic_session_cookie(c: &Value) -> bool {
    let domain = c["domain"].as_str().unwrap_or("");
    (domain == "epicgames.com" || domain.ends_with(".epicgames.com")) && !KEEP_COOKIES.contains(&c["name"].as_str().unwrap_or("")) && !c["value"].as_str().unwrap_or("").is_empty()
}

/// The cookie as `Storage.setCookies` takes it back. Host-only cookies (no leading dot) are set
/// by URL so they stay host-only.
fn cookie_param(c: &Value) -> Value {
    let domain = c["domain"].as_str().unwrap_or("");
    let path = c["path"].as_str().unwrap_or("/");
    let mut x = json!({ "name": c["name"], "value": c["value"], "path": path, "secure": c["secure"], "httpOnly": c["httpOnly"] });
    if domain.starts_with('.') {
        x["domain"] = json!(domain);
    } else {
        x["url"] = json!(format!("https://{domain}{path}"));
    }
    if c["session"].as_bool() != Some(true) {
        if let Some(e) = c["expires"].as_f64().filter(|e| *e > 0.0) {
            x["expires"] = json!(e);
        }
    }
    for k in ["sameSite", "priority", "sourceScheme", "partitionKey"] {
        if !c[k].is_null() {
            x[k] = c[k].clone();
        }
    }
    x
}

/// File in an account's folder holding its Epic website session from Steam's browser, so a
/// switch (or an abandoned "add account") brings that account's store sign-in back instead of
/// signing the website in again. Same folder and protection as legendary's own login.
const WEB_SESSION_FILE: &str = "web-session.json";

/// Keeps Steam's browser's current Epic website session in `account_dir` (if it is signed in).
pub fn save_web_session(cdp: &Cdp, account_dir: &Path) -> Result<bool, String> {
    if !web_signed_in(cdp)? {
        return Ok(false);
    }
    let all = cdp.call("Storage.getCookies", json!({}), None)?;
    let keep: Vec<Value> = all["cookies"].as_array().into_iter().flatten().filter(|c| is_epic_session_cookie(c)).cloned().collect();
    if keep.is_empty() {
        return Ok(false);
    }
    // Only this account's own session (security review, 2026-12-09): a website signed in to
    // another account is never kept under this one.
    let id = account_dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if let Some(owner) = session_owner(&keep).filter(|o| !o.eq_ignore_ascii_case(id)) {
        log(&format!("web session belongs to another account ({}…), not kept", &owner[..owner.len().min(6)]));
        return Ok(false);
    }
    crate::secret::write(&account_dir.join(WEB_SESSION_FILE), &serde_json::to_vec(&keep).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Signs Steam's browser out of Epic's website locally (no logout request, so a saved session
/// stays valid) and puts back the session kept for `account_dir`, if any. True if restored.
pub fn restore_web_session(cdp: &Cdp, account_dir: &Path) -> Result<bool, String> {
    clear_web_session(cdp)?;
    let Some(mut saved) = crate::secret::read(&account_dir.join(WEB_SESSION_FILE)).and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok()) else {
        return Ok(false);
    };
    saved.retain(is_epic_session_cookie);
    let id = account_dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if session_owner(&saved).is_some_and(|o| !o.eq_ignore_ascii_case(id)) {
        return Ok(false);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let cookies: Vec<Value> = saved.iter().filter(|c| c["session"].as_bool() == Some(true) || c["expires"].as_f64().is_none_or(|e| e <= 0.0 || e > now)).map(cookie_param).collect();
    if cookies.is_empty() {
        return Ok(false);
    }
    cdp.call("Storage.setCookies", json!({ "cookies": cookies }), None)?;
    web_signed_in(cdp)
}

/// The Epic account a website session belongs to: the "sub" of its EPIC_EG1 token (a JWT,
/// "eg1~<header>.<payload>.<signature>"), read locally. None when the session has none.
fn session_owner(cookies: &[Value]) -> Option<String> {
    use base64::Engine;
    let v = cookies.iter().find(|c| c["name"].as_str() == Some("EPIC_EG1"))?["value"].as_str()?;
    let jwt = v.strip_prefix("eg1~").unwrap_or(v);
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let p: Value = serde_json::from_slice(&bytes).ok()?;
    p["sub"].as_str().map(str::to_string)
}

/// Cookies that mean Steam's browser is signed in to Epic's website or store.
const SIGNED_IN_COOKIES: &[&str] = &["EPIC_SSO", "EPIC_SSO_RM", "EPIC_BEARER_TOKEN", "EPIC_EG1", "REFRESH_EPIC_EG1"];

/// Whether Steam's browser holds an Epic website/store sign-in (read locally, no network).
pub fn web_signed_in(cdp: &Cdp) -> Result<bool, String> {
    let all = cdp.call("Storage.getCookies", json!({}), None)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    Ok(all["cookies"].as_array().into_iter().flatten().any(|c| {
        let domain = c["domain"].as_str().unwrap_or("");
        let expires = c["expires"].as_f64().unwrap_or(-1.0);
        (domain == "epicgames.com" || domain.ends_with(".epicgames.com"))
            && SIGNED_IN_COOKIES.contains(&c["name"].as_str().unwrap_or(""))
            && !c["value"].as_str().unwrap_or("").is_empty()
            && (expires < 0.0 || expires > now)
    }))
}

/// Epic's website page that signs the browser in with an exchange code, then opens `redirect`.
pub fn web_session_url(code: &str, redirect: &str) -> String {
    format!("https://www.epicgames.com/id/exchange?exchangeCode={}&redirectUrl={}", url_encode(code), url_encode(redirect))
}

/// How long sign-in waits once no sign-in page is open, and the error it ends with then.
const ABANDON_AFTER: Duration = Duration::from_secs(6); // was 20: WEENER's buttons stayed grey that long after leaving (2026-12-09)
pub const ABANDONED: &str = "Sign-in was left";
/// Cancel the sign-in under way (its Cancel, or a new "Add Epic account" starting over).
pub static CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Pages of Epic's sign-in and of the sign-in providers its buttons lead to.
fn on_sign_in_page(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let path = &rest[host.len()..];
    let under = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    // Epic's sign-in itself (www.epicgames.com/id/…, its anti-bot check), not the rest of Epic's
    // sites: an add left on the Epic Games Store waited 15 minutes, the store signed out (2026-12-09).
    ((host == "www.epicgames.com" || host == "epicgames.com") && (path.starts_with("/id/") || path.starts_with("/site/privacypolicy") || path.starts_with("/site/eula") || path.contains("/privacypolicy") || path.contains("/eula")))
        || host.ends_with(".ecosec.on.epicgames.com")
        || under("hcaptcha.com")
        || host == "challenges.cloudflare.com"
        || (host == "steamcommunity.com" && path.starts_with("/openid"))
        || ["google.com", "live.com", "microsoftonline.com", "microsoft.com", "xbox.com", "sony.com", "sonyentertainmentnetwork.com", "playstation.com", "nintendo.com", "nintendo.net", "apple.com", "facebook.com", "go.com", "disney.com", "lego.com"]
            .iter()
            .any(|d| under(d))
}

/// Cancel: pages still on Epic's sign-in go to the Epic Games Store before the previous account's
/// website session comes back, so the sign-in page doesn't go on to show that account's code (user,
/// 2026-12-09). Only Epic's sign-in pages (www.epicgames.com/id/…); other Epic pages, such as the
/// account's details, are left alone (they reload with the account put back).
fn leave_sign_in_pages(cdp: &Cdp) {
    let Ok(t) = cdp.call("Target.getTargets", json!({}), None) else { return };
    for p in t["targetInfos"].as_array().into_iter().flatten() {
        let (Some(id), Some(url)) = (p["targetId"].as_str(), p["url"].as_str()) else { continue };
        let sign_in = ["https://www.epicgames.com/id/", "https://epicgames.com/id/"].iter().any(|s| url.starts_with(s));
        if p["type"].as_str() != Some("page") || !sign_in {
            continue;
        }
        if let Ok(a) = cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) {
            if let Some(sid) = a["sessionId"].as_str() {
                let _ = cdp.call("Page.navigate", json!({ "url": "https://store.epicgames.com/" }), Some(sid));
                let _ = cdp.call("Target.detachFromTarget", json!({ "sessionId": sid }), None);
            }
        }
    }
}

const REDIRECT_PREFIX: &str = "https://www.epicgames.com/id/api/redirect";
/// Epic's redirect page for the launcher client: with the website signed in, it answers with the code.
pub const REDIRECT_URL: &str = "https://www.epicgames.com/id/api/redirect?clientId=34a02cf8f4414e29b15921876da36f9a&responseType=code";

/// Waits (up to `timeout`) for an authorization code from either sign-in path.
/// Epic's redirect page shows the authorization code (full access to the account) as text. Every
/// sign-in tab gets a script that keeps that page invisible from its first paint (user,
/// 2026-12-08); epicd still reads the code from the page's text.
const HIDE_CODE_PAGE: &str = "(()=>{if(location.href.startsWith('https://www.epicgames.com/id/api/redirect')){const s=document.createElement('style');s.textContent='html,body{visibility:hidden!important;background:#171d25!important}';(document.head||document.documentElement).appendChild(s);}})()";

/// The sessions that keep the code page hidden, detached when sign-in ends.
struct CodePageGuard<'a> {
    cdp: &'a Cdp,
    sessions: std::collections::HashMap<String, String>,
}

impl CodePageGuard<'_> {
    fn cover(&mut self, targets: &Value) {
        for t in targets["targetInfos"].as_array().into_iter().flatten() {
            let (Some(id), Some(url)) = (t["targetId"].as_str(), t["url"].as_str()) else { continue };
            // Steam's desktop browser is a "page"; Big Picture's web view may not be (its code page
            // stayed visible there, 2026-12-09): every kind but workers and the browser itself.
            let kind = t["type"].as_str().unwrap_or("");
            if matches!(kind, "service_worker" | "shared_worker" | "worker" | "browser") || self.sessions.contains_key(id) || !on_sign_in_page(url) {
                continue;
            }
            let Ok(a) = self.cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) else { continue };
            let Some(session) = a["sessionId"].as_str().map(str::to_string) else { continue };
            let _ = self.cdp.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": HIDE_CODE_PAGE }), Some(&session));
            // ...and the page already shown (it was the redirect page when found).
            let _ = self.cdp.call("Runtime.evaluate", json!({ "expression": HIDE_CODE_PAGE }), Some(&session));
            self.sessions.insert(id.to_string(), session);
        }
    }
}

impl Drop for CodePageGuard<'_> {
    fn drop(&mut self) {
        for s in self.sessions.values() {
            let _ = self.cdp.call("Target.detachFromTarget", json!({ "sessionId": s }), None);
        }
    }
}

/// Steam's main browser address as the UI last reported it during a sign-in (`accounts.browserUrl`).
/// Steam can stop listing its browser pages as debug targets (main PC, 2026-12-12: none after a Steam
/// restart, so a sign-in waited forever; likely the friend's "stuck with the login after setup"); the
/// address still says where the person is.
static BROWSER_URL: std::sync::Mutex<Option<(String, Instant)>> = std::sync::Mutex::new(None);

pub fn note_browser_url(url: &str) {
    *BROWSER_URL.lock().unwrap_or_else(|e| e.into_inner()) = Some((url.to_string(), Instant::now()));
}

fn browser_url() -> Option<String> {
    BROWSER_URL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(3)).map(|(u, _)| u.clone())
}

/// Epic's redirect page as Steam's browser would load it: the same address, with Steam's browser's
/// epicgames.com cookies and its own identity (the user approved this way of reading the code when
/// the page itself can't be read, 2026-12-12). Only Epic's own redirect address, and only while
/// Steam's browser is on it.
fn redirect_with_browser_session(cdp: &Cdp, url: &str) -> Option<String> {
    if !url.starts_with(REDIRECT_PREFIX) {
        return None;
    }
    let all = cdp.call("Storage.getCookies", json!({}), None).ok()?;
    let cookie = all["cookies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            let d = c["domain"].as_str().unwrap_or("");
            d == "epicgames.com" || d == ".epicgames.com" || d == "www.epicgames.com" || d == ".www.epicgames.com"
        })
        .filter_map(|c| Some(format!("{}={}", c["name"].as_str()?, c["value"].as_str()?)))
        .collect::<Vec<_>>()
        .join("; ");
    if cookie.is_empty() {
        return None;
    }
    let ua = cdp.call("Browser.getVersion", json!({}), None).ok().and_then(|v| v["userAgent"].as_str().map(str::to_string)).unwrap_or_default();
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(30))).http_status_as_error(false).build().into();
    let mut res = agent.get(url).header("Cookie", &cookie).header("User-Agent", &ua).header("Accept", "application/json, text/plain, */*").call().ok()?;
    let status = res.status().as_u16();
    let text = res.body_mut().read_to_string().ok()?;
    log(&format!("sign-in: read Epic's code page with Steam's browser session (HTTP {status})"));
    Some(text)
}

pub fn wait_for_code(cdp: &Cdp, timeout: Duration, on_terms: &dyn Fn(&str, &str)) -> Result<String, String> {
    let mut last_fallback = Instant::now() - Duration::from_secs(10);
    let mut terms_seen: std::collections::HashSet<String> = Default::default();
    let mut terms_shown = false;
    let deadline = Instant::now() + timeout;
    let mut guard = CodePageGuard { cdp, sessions: Default::default() };
    // Left alone: no page on Epic's sign-in (or one of the sign-in providers it sends people to)
    // for a while means the person went elsewhere.
    let mut last_on_login = Instant::now();
    while Instant::now() < deadline {
        if cdp.is_closed() {
            return Err("Steam closed".into());
        }
        if CANCEL.swap(false, std::sync::atomic::Ordering::SeqCst) {
            leave_sign_in_pages(cdp);
            return Err(ABANDONED.into());
        }
        // In-Steam sign-in: the redirect page in Steam's browser. Never closed by us: it is
        // Steam's own main-window browser; the UI navigates back afterwards.
        let targets = cdp.call("Target.getTargets", json!({}), None)?;
        guard.cover(&targets);
        let found = targets["targetInfos"].as_array().and_then(|ts| ts.iter().find(|t| t["url"].as_str().is_some_and(|u| u.starts_with(REDIRECT_PREFIX))).cloned());
        let ui_url = browser_url();
        if targets["targetInfos"].as_array().into_iter().flatten().any(|t| t["url"].as_str().is_some_and(on_sign_in_page)) || ui_url.as_deref().is_some_and(on_sign_in_page) {
            last_on_login = Instant::now();
        } else if last_on_login.elapsed() > ABANDON_AFTER {
            return Err(ABANDONED.into());
        }
        // The code page isn't a target, but Steam's browser is on it: read it with its session.
        let fallback = if found.is_none() && last_fallback.elapsed() > Duration::from_secs(2) {
            match ui_url.as_deref().filter(|u| u.starts_with(REDIRECT_PREFIX)) {
                Some(u) => {
                    last_fallback = Instant::now();
                    redirect_with_browser_session(cdp, u)
                }
                None => None,
            }
        } else {
            None
        };
        if found.is_none() && fallback.is_none() {
            terms_shown = false;
        }
        let page = match (&found, fallback) {
            (Some(t), _) => Some(read_page_text(cdp, t["targetId"].as_str().unwrap_or_default())?),
            (None, Some(text)) => Some(text),
            _ => None,
        };
        if let Some(text) = page {
            if let Some(code) = code_from_text(&text) {
                return Ok(code);
            }
            // Epic wants the account to accept updated terms first (the user approved accepting them
            // from weener, 2026-12-09): the UI asks, once per one-time continuation token.
            if let Some((action, continuation)) = terms_from_text(&text) {
                // Asked again when the page comes back (after reading the policy in Steam's browser).
                if terms_seen.insert(continuation.clone()) || !terms_shown {
                    log(&format!("sign-in: Epic asks the account to accept {action}"));
                    on_terms(&action, &continuation);
                }
                last_on_login = Instant::now();
                terms_shown = true;
            }
        }
        // The code is read only from Epic's redirect page in Steam's browser. The clipboard is never
        // read (security review, 2026-12-09: any program could put a code there and sign weener in
        // to another account).
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("Timed out waiting for Epic sign-in".into())
}

fn read_page_text(cdp: &Cdp, target_id: &str) -> Result<String, String> {
    let attached = cdp.call("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true }), None)?;
    let session = attached["sessionId"].as_str().unwrap_or_default().to_string();
    let text = cdp
        .call("Runtime.evaluate", json!({ "expression": "document.body ? document.body.textContent : ''", "returnByValue": true }), Some(&session))
        .ok()
        .and_then(|r| r["result"]["value"].as_str().map(str::to_string))
        .unwrap_or_default();
    let _ = cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
    Ok(text)
}

/// Epic's "corrective action required" answer on the redirect page: (action, continuation).
fn terms_from_text(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    let v: Value = serde_json::from_str(&t[t.find('{')?..=t.rfind('}')?]).ok()?;
    if v["errorCode"].as_str() != Some("errors.com.epicgames.oauth.corrective_action_required") {
        return None;
    }
    let m = if v["metadata"].is_object() { &v["metadata"] } else { &v };
    Some((m["correctiveAction"].as_str()?.to_string(), m["continuation"].as_str()?.to_string()))
}

/// Epic's launcher client (legendary's): an app token that belongs to no account.
const LAUNCHER_CLIENT: &str = "34a02cf8f4414e29b15921876da36f9a:daafbccc737745039dffe53d94fc76cf";
const LAUNCHER_UA: &str = "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";

/// Tells Epic the account accepted its updated Privacy Policy (or EULA), as Epic's own page does
/// when you press Accept: an app token of Epic's launcher (no account, client_credentials), then the
/// sign-in's one-time continuation token to Epic's corrections endpoint (as GameNative does). Only
/// after the person pressed Accept in Steam's dialog. Logs HTTP status only.
pub fn accept_terms(action: &str, continuation: &str) -> Result<(), String> {
    let endpoint = match action {
        "PRIVACY_POLICY_ACCEPTANCE" => "acceptPrivacyPolicy",
        "EULA_ACCEPTANCE" => "acceptEula",
        other => return Err(format!("Epic asks for {other}, which only epicgames.com can do")),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    use base64::Engine;
    let basic = base64::engine::general_purpose::STANDARD.encode(LAUNCHER_CLIENT);
    let mut r = agent
        .post(&format!("{ACCOUNT_API}/token"))
        .header("Authorization", &format!("basic {basic}"))
        .header("User-Agent", LAUNCHER_UA)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send("grant_type=client_credentials")
        .map_err(|e| e.to_string())?;
    log(&format!("terms: launcher token HTTP {}", r.status().as_u16()));
    let v: Value = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let token = v["access_token"].as_str().ok_or("Epic gave no launcher token")?.to_string();
    let r = agent
        .put(&format!("https://account-public-service-prod.ol.epicgames.com/account/api/public/corrections/{endpoint}"))
        .header("Authorization", &format!("bearer {token}"))
        .header("User-Agent", LAUNCHER_UA)
        .header("Content-Type", "application/json")
        .send(json!({ "continuation": continuation }).to_string())
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    log(&format!("terms: {endpoint} HTTP {status}"));
    if status >= 400 { Err(format!("Epic didn't take the acceptance (HTTP {status})")) } else { Ok(()) }
}

/// An Epic authorization code: from the redirect page's JSON, or a bare 32-hex-digit code.
fn code_from_text(text: &str) -> Option<String> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return v["authorizationCode"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
    }
    if let Some(i) = t.find("\"authorizationCode\"") {
        let rest = &t[i + 19..];
        let start = rest.find('"')? + 1;
        let end = rest[start..].find('"')? + start;
        let code = &rest[start..end];
        return (!code.is_empty()).then(|| code.to_string());
    }
    (t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit())).then(|| t.to_string())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_pages() {
        assert!(on_sign_in_page("https://www.epicgames.com/id/login?x=1"));
        assert!(on_sign_in_page("https://steamcommunity.com/openid/login?x"));
        assert!(on_sign_in_page("https://accounts.google.com/o/oauth2"));
        assert!(!on_sign_in_page("https://store.steampowered.com/"));
        assert!(!on_sign_in_page("https://steamcommunity.com/id/someone"));
        assert!(!on_sign_in_page("https://notepicgames.com/"));
        assert!(!on_sign_in_page("data:text/html,"));
    }

    #[test]
    fn cookies_restore_as_they_were() {
        let host_only = cookie_param(&json!({ "name": "A", "value": "1", "domain": "www.epicgames.com", "path": "/id", "secure": true, "httpOnly": true, "session": true, "expires": -1 }));
        assert_eq!(host_only["url"], "https://www.epicgames.com/id");
        assert!(host_only.get("domain").is_none() && host_only.get("expires").is_none());
        let domain = cookie_param(&json!({ "name": "B", "value": "2", "domain": ".epicgames.com", "path": "/", "secure": true, "httpOnly": false, "session": false, "expires": 2.0e9, "sameSite": "None" }));
        assert_eq!(domain["domain"], ".epicgames.com");
        assert_eq!(domain["expires"], 2.0e9);
        assert_eq!(domain["sameSite"], "None");
    }
}

#[cfg(test)]
mod terms_tests {
    #[test]
    fn reads_epics_corrective_action() {
        let t = r#"{"errorCode":"errors.com.epicgames.oauth.corrective_action_required","message":"Corrective action is required to continue.","metadata":{"correctiveAction":"PRIVACY_POLICY_ACCEPTANCE","continuation":"abc123"},"correlationId":"x"}"#;
        assert_eq!(super::terms_from_text(t), Some(("PRIVACY_POLICY_ACCEPTANCE".to_string(), "abc123".to_string())));
        assert_eq!(super::terms_from_text(r#"{"authorizationCode":"0123"}"#), None);
    }
}
