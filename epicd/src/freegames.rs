//! Free games, claimed for you (alpha0.11.00; CLAUDE.md 2.12; user, 2026-12-13: "automatic claiming
//! for free games, forking this but using our methods for every account":
//! https://github.com/spin311/epic-free-games-claim, GPL-3.0, whose checkout steps this follows).
//!
//! - The list: weener's server (`/api/free`: Epic's giveaways and Steam's free-to-keep games, with
//!   start and end times); Epic's own public list when the server doesn't answer.
//! - Epic: every signed-in Epic account (unless switched off), one at a time with a random pause of
//!   minutes between accounts (user: "make sure it has a random delay when doing diff accounts"). The
//!   claim runs on the game's store page in Steam's invisible web view (hidden.rs) with that account's
//!   saved website session (Steam's browser has one cookie jar: the account's session goes in for the
//!   claim and the active account's comes back after). Only free checkouts are completed: "Place
//!   Order" is pressed only when the order total reads $0 / Free; payment details are never touched.
//!   A captcha, an age gate or Epic's security check is never answered by weener: the game waits as
//!   "needs you" and the UI offers to open it in Steam's browser.
//! - Steam: free-to-keep games (a -100% discount, never free-to-play or free weekends) for the signed-in
//!   Steam account, through the game's own "Add to Account" form on Steam's store.
//! - Only while the PC is idle (user: "nothing is running/intensive in the computer (like a game, 3d
//!   app, etc)"): no game running (an Epic one through weener, or a Steam one), no full-screen app other
//!   than Steam itself, CPU and graphics card not busy.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::State;
use crate::{log, login};

const SERVER_LIST: &str = "https://stats.cantv.us/api/free";
const EPIC_LIST: &str = "https://store-site-backend-static-ipv4.ak.epicgames.com/freeGamesPromotions?locale=en-US&country=US&allowCountries=US";
/// How often the list is looked at when nothing is known to change sooner.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// Waiting for the PC to be idle: looked at again after this.
const BUSY_RETRY: Duration = Duration::from_secs(5 * 60);
/// A claim that failed (not one that needs the person) is tried again after this, at most 3 times a day.
const FAILED_RETRY_SECS: u64 = 3 * 3600;
/// The random pause between two accounts (user, 2026-12-13), in seconds.
const BETWEEN_ACCOUNTS: (u64, u64) = (3 * 60, 9 * 60);
/// Between two games on the same account.
const BETWEEN_GAMES: (u64, u64) = (20, 70);

/// Real claims (checkout, account sessions swapped). Off until the user OKs the first real claims on
/// their accounts (CLAUDE.md 1.5): until then a pass only logs what it would claim.
const CLAIMS_LIVE: bool = true; // user OK 2026-12-13: "Yes, all 3 accounts"

static RUNNING: AtomicBool = AtomicBool::new(false);
static RUN_NOW: AtomicBool = AtomicBool::new(false);
static BUSY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn now() -> u64 {
    crate::accounts::now()
}

fn settings(state: &State) -> Value {
    std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

/// On by default (user, 2026-12-13).
fn enabled(s: &Value) -> bool {
    s["freeGames"] != json!(false)
}
fn steam_enabled(s: &Value) -> bool {
    enabled(s) && s["freeGamesSteam"] != json!(false)
}
fn account_enabled(s: &Value, id: &str) -> bool {
    enabled(s) && !s["freeGamesOff"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)))
}

fn results_file(state: &State) -> std::path::PathBuf {
    state.data_dir.join("freegames.json")
}
fn read_results(state: &State) -> Value {
    std::fs::read_to_string(results_file(state)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}
fn write_results(state: &State, v: &Value) {
    let _ = std::fs::write(results_file(state), serde_json::to_string_pretty(v).unwrap_or_default());
}
fn record(state: &State, store: &str, who: &str, key: &str, title: &str, outcome: &Outcome) {
    let mut v = read_results(state);
    let prev_tries = v[store][who][key]["tries"].as_u64().unwrap_or(0);
    let tries = if matches!(outcome, Outcome::Failed(_)) { prev_tries + 1 } else { prev_tries };
    v[store][who][key] = json!({ "title": title, "state": outcome.state(), "detail": outcome.detail(), "at": now(), "tries": tries });
    write_results(state, &v);
    state.emit("free.changed", status(state));
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Added to the account by weener.
    Claimed,
    /// Already on the account.
    Owned,
    /// Something only the person can do (captcha, age gate, Epic's security check, a sign-in).
    NeedsYou(String),
    /// Not offered to this account (region).
    Unavailable,
    /// Didn't work this time; tried again later.
    Failed(String),
}

impl Outcome {
    fn state(&self) -> &'static str {
        match self {
            Outcome::Claimed => "claimed",
            Outcome::Owned => "owned",
            Outcome::NeedsYou(_) => "needsYou",
            Outcome::Unavailable => "unavailable",
            Outcome::Failed(_) => "failed",
        }
    }
    fn detail(&self) -> String {
        match self {
            Outcome::NeedsYou(d) | Outcome::Failed(d) => d.clone(),
            _ => String::new(),
        }
    }
}

// ---- the list ----

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

/// Epic's and Steam's free games: weener's server first, Epic's own list when it doesn't answer.
pub fn list() -> Option<Value> {
    let a = agent();
    if let Some(v) = a.get(SERVER_LIST).call().ok().filter(|r| r.status() == 200).and_then(|mut r| r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())) {
        if v["epic"].is_array() {
            return Some(v);
        }
    }
    log("free games: weener's server didn't answer; reading Epic's list directly");
    let epic: Value = a.get(EPIC_LIST).call().ok().filter(|r| r.status() == 200).and_then(|mut r| r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()))?;
    let now_ms = now() * 1000;
    Some(json!({ "epic": epic_from_promotions(&epic, now_ms), "steam": [], "at": now_ms, "nextChange": null }))
}

/// Epic's public promotions answer, as the server lists it (stats/src/index.ts `epicFree`).
pub fn epic_from_promotions(json: &Value, now_ms: u64) -> Vec<Value> {
    let mut out = vec![];
    for e in json["data"]["Catalog"]["searchStore"]["elements"].as_array().into_iter().flatten() {
        let (Some(title), Some(ns), Some(id)) = (e["title"].as_str(), e["namespace"].as_str(), e["id"].as_str()) else { continue };
        let promos = |k: &str| -> Vec<Value> {
            e["promotions"][k].as_array().into_iter().flatten().flat_map(|x| x["promotionalOffers"].as_array().cloned().unwrap_or_default()).filter(|o| o["discountSetting"]["discountPercentage"] == json!(0)).collect()
        };
        let (cur, up) = (promos("promotionalOffers"), promos("upcomingPromotionalOffers"));
        let Some(pick) = cur.first().or(up.first()) else { continue };
        let ms = |k: &str| pick[k].as_str().and_then(crate::rpc::iso_to_unix).and_then(|s| u64::try_from(s).ok()).map(|s| s * 1000);
        let (Some(start), Some(end)) = (ms("startDate"), ms("endDate")) else { continue };
        if end < now_ms {
            continue;
        }
        let current = !cur.is_empty() && start <= now_ms;
        if current && e["price"]["totalPrice"]["discountPrice"] != json!(0) {
            continue;
        }
        let maps: Vec<&Value> = e["catalogNs"]["mappings"].as_array().into_iter().flatten().chain(e["offerMappings"].as_array().into_iter().flatten()).collect();
        let mapping = maps.into_iter().find(|m| m["pageSlug"].as_str().is_some_and(|s| !s.is_empty()));
        let slug = mapping.and_then(|m| m["pageSlug"].as_str()).map(str::to_string).or_else(|| e["productSlug"].as_str().filter(|s| !s.is_empty()).map(|s| s.trim_end_matches("/home").to_string()));
        let slug = slug.filter(|s| s.len() <= 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let page = if mapping.is_some_and(|m| m["pageType"] == json!("bundle")) { "bundles" } else { "p" };
        out.push(json!({ "ns": ns, "id": id, "title": title, "slug": slug, "page": page, "start": start, "end": end, "upcoming": !current,
            "originalPrice": e["price"]["totalPrice"]["originalPrice"], "currency": e["price"]["totalPrice"]["currencyCode"], "offerType": e["offerType"] }));
    }
    out
}

/// Giveaways running now that have a store page.
fn current_epic(list: &Value) -> Vec<Value> {
    let now_ms = now() * 1000;
    list["epic"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["slug"].is_string() && g["start"].as_u64().is_some_and(|s| s <= now_ms) && g["end"].as_u64().is_some_and(|e| e > now_ms))
        .cloned()
        .collect()
}

fn epic_key(g: &Value) -> String {
    format!("{}:{}", g["ns"].as_str().unwrap_or(""), g["id"].as_str().unwrap_or(""))
}

/// The "needs you" detail for an account without a kept store sign-in (matched exactly: a gate's text
/// may also say "sign in").
pub const SIGN_IN: &str = "sign in to the Epic Games Store";

fn short(id: &str) -> &str {
    id.get(..6).unwrap_or(id)
}

/// Whether a game still needs a try for an account: not done, not waiting for the person, and a failure
/// only after a pause (3 tries a day at most).
fn due(prev: &Value) -> bool {
    match prev["state"].as_str() {
        None => true,
        Some("claimed" | "owned" | "unavailable" | "needsYou") => false,
        _ => {
            let at = prev["at"].as_u64().unwrap_or(0);
            let tries = prev["tries"].as_u64().unwrap_or(0);
            now().saturating_sub(at) > FAILED_RETRY_SECS && (tries < 3 || now().saturating_sub(at) > 86_400)
        }
    }
}

/// What's waiting: (account id, game) for Epic, games for Steam.
fn pending(state: &State, list: &Value, force: bool) -> (Vec<(String, Value)>, Vec<Value>) {
    let s = settings(state);
    let results = read_results(state);
    let accounts: Vec<(String, std::path::PathBuf)> = {
        let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
        a.list.iter().map(|x| (x.id.clone(), a.config_dir(&x.id))).collect()
    };
    let mut epic = vec![];
    for (id, dir) in accounts.iter().filter(|(id, _)| account_enabled(&s, id)) {
        // its store sign-in kept since (the Free games page's "Sign in for …"): what waited for it is due
        let session_at = std::fs::metadata(dir.join("web-session.json")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        for g in current_epic(list) {
            let prev = &results["epic"][id][epic_key(&g)];
            let waiting = prev["state"] == json!("needsYou");
            let retry = waiting && (force || (prev["detail"].as_str() == Some(SIGN_IN) && session_at > prev["at"].as_u64().unwrap_or(0)));
            if due(prev) || retry {
                epic.push((id.clone(), g));
            }
        }
    }
    let steam = if steam_enabled(&s) {
        list["steam"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|g| {
                let p = &results["steam"]["me"][g["appid"].to_string()];
                g["appid"].as_u64().is_some() && (due(p) || (force && p["state"] == json!("needsYou")))
            })
            .cloned()
            .collect()
    } else {
        vec![]
    };
    (epic, steam)
}

/// "Finish in Steam's browser" done (the Free games page's Switch back): what waited for the person on
/// that account is looked at again on the next pass (when Steam's browser has left Epic's site).
pub fn recheck(state: &State, id: &str) {
    let mut v = read_results(state);
    if let Some(m) = v["epic"][id].as_object_mut() {
        for r in m.values_mut() {
            if r["state"] == json!("needsYou") {
                r["state"] = json!("failed");
                r["at"] = json!(0);
                r["tries"] = json!(0);
            }
        }
    }
    write_results(state, &v);
}

// ---- is the PC idle? ----

/// Why a claim has to wait now, if it does.
pub fn busy_reason(state: &State) -> Option<String> {
    // an Epic game started through weener: its launch file names the launcher's pid (a stale file of a
    // launcher that's gone doesn't count)
    let launching = std::fs::read_dir(state.data_dir.join("launch")).into_iter().flatten().flatten().any(|e| {
        e.path().extension().is_some_and(|x| x == "json")
            && std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["pid"].as_u64()).is_some_and(|pid| crate::sys::process_alive(pid as u32))
    });
    if launching {
        return Some("an Epic game is running".into());
    }
    let steam_game = crate::social::steam_game();
    if !steam_game.is_empty() {
        return Some(format!("{steam_game} is running"));
    }
    #[cfg(windows)]
    {
        if let Some(r) = fullscreen_app() {
            return Some(r);
        }
        let cpu = cpu_busy_percent(Duration::from_secs(2));
        if cpu > 60 {
            return Some(format!("the PC is busy (CPU {cpu}%)"));
        }
        let gpu = gpu_busy_percent();
        if gpu > 30 {
            return Some(format!("the graphics card is busy ({gpu}%)"));
        }
    }
    None
}

#[cfg(windows)]
fn fullscreen_app() -> Option<String> {
    use windows_sys::Win32::UI::Shell::SHQueryUserNotificationState;
    let mut s = 0;
    if unsafe { SHQueryUserNotificationState(&mut s) } != 0 {
        return None;
    }
    // 2 busy (a full-screen app), 3 a Direct3D full-screen game, 4 presentation mode
    if !matches!(s, 2..=4) {
        return None;
    }
    // Steam itself in full screen (Big Picture) doesn't count
    let exe = foreground_exe().unwrap_or_default().to_ascii_lowercase();
    if exe.ends_with("steamwebhelper.exe") || exe.ends_with("steam.exe") {
        return None;
    }
    Some(if s == 3 { "a full-screen game is running".into() } else { "a full-screen app is open".into() })
}

#[cfg(windows)]
fn foreground_exe() -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(windows)]
fn cpu_busy_percent(over: Duration) -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let read = || -> Option<(u64, u64)> {
        let (mut idle, mut kernel, mut user) = (FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        // kernel time includes idle time
        Some((t(idle), t(kernel) + t(user)))
    };
    let Some((i0, t0)) = read() else { return 0 };
    std::thread::sleep(over);
    let Some((i1, t1)) = read() else { return 0 };
    let (di, dt) = (i1.saturating_sub(i0), t1.saturating_sub(t0));
    if dt == 0 { 0 } else { 100 - (di * 100 / dt).min(100) }
}

/// The graphics card's 3D engines right now, in percent. Windows' performance classes through CIM (their
/// names aren't translated, unlike Get-Counter's paths, which fail on a non-English Windows).
#[cfg(windows)]
fn gpu_busy_percent() -> u64 {
    const PS: &str = "$s = Get-CimInstance -ClassName Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine -ErrorAction SilentlyContinue | Where-Object { $_.Name -like '*engtype_3D' }; if ($s) { [int](($s | Measure-Object UtilizationPercentage -Sum).Sum) } else { 0 }";
    crate::sys::hide_window(std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", PS]))
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok())
        .unwrap_or(0)
}

// ---- Steam's browser and the account sessions ----

/// Steam's own browser on one of Epic's sites, a sign-in going on, or not known (Steam's UI reloading,
/// its browser manager missing): an account's session can't be swapped in now.
fn browser_on_epic(state: &State) -> bool {
    if login::sign_in_active() {
        return true;
    }
    let Ok(r) = state.eval("(()=>{try{const m=window.MainWindowBrowserManager;return m?String(m.m_URL||''):null}catch(e){return null}})()") else { return true };
    let Some(url) = r["result"]["value"].as_str() else { return true };
    let host = url.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#', ':']).next()).unwrap_or("").to_ascii_lowercase();
    let under = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    under("epicgames.com") || under("fortnite.com") || under("unrealengine.com")
}

/// Held while another account's store session is in Steam's browser. Anything that changes the store
/// session (switching, adding or removing an account, reading the active account's orders) takes it
/// with `pause_claims`, which asks a claim in progress to stop at its next step and waits until the
/// active account's session is back.
static SWAP: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ABORT: AtomicBool = AtomicBool::new(false);

pub fn pause_claims() -> std::sync::MutexGuard<'static, ()> {
    ABORT.store(true, Ordering::SeqCst);
    let g = SWAP.lock().unwrap_or_else(|e| e.into_inner());
    ABORT.store(false, Ordering::SeqCst);
    g
}

fn aborted() -> bool {
    ABORT.load(Ordering::SeqCst)
}

/// Sleeps `secs`, a second at a time; false if a pause was asked for meanwhile.
fn nap(secs: u64) -> bool {
    for _ in 0..secs {
        if aborted() {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    !aborted()
}

/// While another account's session is in: on drop (also on a panic) the active account's session goes
/// back, read fresh at that moment, and the marker goes only once that worked.
struct SessionBack<'a> {
    state: &'a State,
}
impl Drop for SessionBack<'_> {
    fn drop(&mut self) {
        let dir = {
            let a = self.state.accounts.lock().unwrap_or_else(|e| e.into_inner());
            a.active().map(|x| a.config_dir(&x.id))
        };
        let ok = match dir {
            Some(d) => login::restore_web_session(&self.state.cdp, &d).is_ok(),
            None => login::clear_web_session(&self.state.cdp).is_ok(),
        };
        if ok {
            let _ = std::fs::remove_file(swap_marker(self.state));
        } else {
            log("free games: couldn't put the active account's store session back; tried again on the next pass");
        }
    }
}

/// Runs `step` (a script returning a JSON string) in a hidden page until it says it's finished, `limit`
/// passes, or a pause is asked for (`{ kind: "aborted" }`). Returns the last answer.
fn drive(state: &State, target: &str, step: &str, limit: Duration) -> Value {
    let Ok(a) = state.cdp.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }), None) else {
        return json!({ "kind": "error", "detail": "couldn't reach the hidden page" });
    };
    let session = a["sessionId"].as_str().unwrap_or_default().to_string();
    let until = Instant::now() + limit;
    let mut last = json!({ "kind": "loading" });
    let mut steps: Vec<String> = vec![];
    while Instant::now() < until {
        if aborted() {
            last = json!({ "kind": "aborted", "final": true });
            steps.push("aborted".into());
            break;
        }
        let r = state.cdp.call("Runtime.evaluate", json!({ "expression": step, "returnByValue": true, "awaitPromise": true }), Some(&session));
        if let Some(v) = r.ok().and_then(|r| r["result"]["value"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok())) {
            let k = format!("{}{}", v["kind"].as_str().unwrap_or("?"), v["detail"].as_str().map(|d| format!(" {d}")).unwrap_or_default());
            if steps.last() != Some(&k) {
                steps.push(k);
            }
            if v["final"] == json!(true) {
                last = v;
                break;
            }
            last = v;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
    let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
    log(&format!("free games: steps: {}", steps.join(" → ")));
    last
}

// ---- Epic ----

/// The claim on an Epic store page, one step per call (see drive). Follows spin311's
/// epic.content.ts / epicPageState.ts: the buy button ("Get" / "In Library"), Epic's gates, then the
/// checkout's dialogs ("Device not supported" → Continue; "I accept" (EU withdrawal consent), "Add to
/// library", "Place Order", each pressed once) until Epic says the order is done.
/// - "Add to library" and "Place Order" only with the checkout's total read as $0 / Free twice in a row
///   (waiting up to 10 s for it); no total shown: the person's to finish.
/// - A captcha, an age gate or a security check that doesn't clear by itself in 20 s stops the claim.
const EPIC_STEP: &str = r#"(async () => {
  const W = window.__weenerClaim || (window.__weenerClaim = { phase: 'page', clicked: [], since: Date.now(), zero: 0 });
  const out = (kind, extra) => JSON.stringify(Object.assign({ kind, phase: W.phase }, extra || {}));
  const frames = () => { const d = []; for (const f of document.querySelectorAll('iframe')) { try { if (f.contentDocument && f.contentDocument.body) d.push(f.contentDocument); } catch (e) {} } return d; };
  const docs = () => [...frames(), document];
  const text = (el) => ((el && el.textContent) || '').replace(/\s+/g, ' ').trim();
  const visible = (el, min) => { const r = el.getBoundingClientRect(); return r.width > (min || 2) && r.height > (min || 2); };
  const click = (el) => { const r = el.getBoundingClientRect(); const o = { bubbles: true, cancelable: true, view: el.ownerDocument.defaultView, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 };
    for (const t of ['pointerover','pointerenter','mouseover','pointerdown','mousedown','pointerup','mouseup']) el.dispatchEvent(new (t.startsWith('pointer') ? PointerEvent : MouseEvent)(t, o)); el.click(); };
  const buttons = (d) => [...d.querySelectorAll('button, [role=button]')].filter((b) => visible(b) && !b.disabled);
  const byText = (label) => { for (const d of docs()) for (const b of buttons(d)) if (text(b).toLowerCase() === label) return b; return null; };
  const captcha = () => docs().some((d) => [...d.querySelectorAll('iframe')].some((f) => /hcaptcha|captcha|arkoselabs|funcaptcha|talon/i.test(f.src || '') && visible(f, 50)));
  if (/^just a moment/i.test(document.title.trim()) || document.querySelector('.cf_challenge_container, #challenge-form, #challenge-running')) {
    W.cf = W.cf || Date.now();
    return Date.now() - W.cf > 20000 ? out('securityCheck', { final: true }) : out('loading', { detail: 'security check' });
  }
  if (/\/id\/login/.test(location.pathname)) return out('signedOut', { final: true });
  if (W.phase === 'page') {
    if (!/(^|\.)epicgames\.com$/.test(location.hostname)) return Date.now() - W.since > 45000 ? out('noButton', { final: true, detail: 'not on Epic' }) : out('loading');
    const gate = document.querySelector('section[data-testid="content-gate"]');
    if (gate) return /unavailable in your (platform or )?region/i.test(text(gate) + ' ' + (gate.getAttribute('aria-label') || '')) ? out('unavailable', { final: true }) : out('gate', { final: true, detail: text(gate).slice(0, 80) });
    if (document.querySelector('[data-testid="content-gate-loading"]')) return out('loading');
    const buy = [...document.querySelectorAll('button[class*="_sidebarBuyButton_"], [data-testid="purchase-cta-button"]')].find((b) => visible(b));
    const label = text(buy).toLowerCase();
    if (!buy) return Date.now() - W.since > 45000 ? out('noButton', { final: true, detail: document.title.slice(0, 60) }) : out('loading');
    if (/^(in library|owned)$/.test(label)) return out('owned', { final: true });
    if (label === 'get' || label === 'free') { W.phase = 'checkout'; W.at = Date.now(); click(buy); return out('clicked', { detail: 'Get' }); }
    if (label === 'loading' || !label) return Date.now() - W.since > 45000 ? out('noButton', { final: true }) : out('loading');
    return out('otherButton', { final: true, detail: label.slice(0, 40) });
  }
  // the checkout: Epic's purchase dialog / frame (nothing counts as done before it showed)
  const checkout = () => !!document.querySelector('[role="dialog"] iframe, iframe[src*="purchase"], iframe[src*="checkout"], #webPurchaseContainer') || frames().some((d) => /purchase|checkout/i.test((d.location && d.location.href) || ''));
  if (checkout()) W.sawCheckout = true;
  if (captcha()) return out('captcha', { final: true });
  if (W.sawCheckout) {
    const boxes = [...frames().map((d) => d.body), ...document.querySelectorAll('[role="dialog"]')];
    if (boxes.some((b) => /thanks for your order|thank you for (your order|buying)|order (is )?complete/i.test(text(b)))) return out('done', { final: true });
    if (W.clicked.length && !checkout()) return out('closed', { final: true, detail: W.clicked.join(', ') });
  }
  if (!W.sawCheckout && Date.now() - W.at > 30000) return out('noCheckout', { final: true });
  const cont = byText('continue');
  if (cont && docs().some((d) => /device not supported|not compatible/i.test(text(d.body)))) { click(cont); return out('clicked', { detail: 'Continue (device not supported)' }); }
  // the order's total, from the checkout frame first: the first "Total" label's row
  const total = () => {
    for (const d of docs()) for (const el of d.querySelectorAll('span, div, p, dt, td, h2, h3, h4')) {
      if (el.children.length === 0 && /^total$/i.test(text(el))) {
        const row = el.parentElement;
        const t = text(row).replace(/^total/i, '').trim();
        return t || text(row && row.parentElement).replace(/^total/i, '').trim();
      }
    }
    return null;
  };
  for (const label of ['i accept', 'add to library', 'place order']) {
    if (W.clicked.includes(label)) continue;
    const b = byText(label);
    if (!b) continue;
    if (label !== 'i accept') {
      // only a free order: $0 / Free read twice in a row
      const t = total();
      const zero = t != null && /^(free|[^\d]{0,4}0(?:[.,]00)?[^\d]{0,4})$/i.test(t);
      W.firstConfirm = W.firstConfirm || Date.now();
      if (!zero) {
        W.zero = 0;
        if (Date.now() - W.firstConfirm < 10000) return out('waiting', { detail: 'total' });
        return out('notFree', { final: true, detail: t == null ? 'no total shown' : t.slice(0, 30) });
      }
      if (++W.zero < 2) return out('waiting', { detail: 'total 0' });
    }
    W.clicked.push(label); click(b); W.at = Date.now();
    return out('clicked', { detail: label });
  }
  if (Date.now() - (W.at || W.since) > 60000) return out('timeout', { final: true, detail: (W.clicked.join(', ') || 'Get') });
  return out('waiting');
})()"#;

/// Reads the store page's buy button only (never clicks): "owned" when it says In Library.
const EPIC_STEP_READ_ONLY: &str = r#"(() => {
  const text = (el) => ((el && el.textContent) || '').replace(/\s+/g, ' ').trim();
  const W = window.__weenerRead || (window.__weenerRead = { since: Date.now() });
  if (!/(^|\.)epicgames\.com$/.test(location.hostname)) return JSON.stringify(Date.now() - W.since > 45000 ? { kind: 'unknown', final: true } : { kind: 'loading' });
  const buy = [...document.querySelectorAll('button[class*="_sidebarBuyButton_"], [data-testid="purchase-cta-button"]')].find((b) => b.getBoundingClientRect().width > 2);
  const label = text(buy).toLowerCase();
  if (/^(in library|owned)$/.test(label)) return JSON.stringify({ kind: 'owned', final: true });
  if (label && label !== 'loading') return JSON.stringify({ kind: 'notOwned', final: true, detail: label });
  return JSON.stringify(Date.now() - W.since > 45000 ? { kind: 'unknown', final: true } : { kind: 'loading' });
})()"#;

/// Claims one Epic giveaway for one account; None when a pause was asked for (nothing recorded). The
/// account's website session must already be in Steam's browser (see claim_account).
fn claim_epic_game(state: &State, g: &Value) -> Option<Outcome> {
    let (Some(slug), page) = (g["slug"].as_str(), g["page"].as_str().unwrap_or("p")) else { return Some(Outcome::Failed("no store page".into())) };
    if !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') || !matches!(page, "p" | "bundles") {
        return Some(Outcome::Failed("odd store page".into()));
    }
    let url = format!("https://store.epicgames.com/en-US/{page}/{slug}?lang=en-US");
    let target = match crate::hidden::open(state, "free-claim", &url) {
        Ok(t) => t,
        Err(e) => return Some(Outcome::Failed(e)),
    };
    let r = drive(state, &target, EPIC_STEP, Duration::from_secs(150));
    crate::hidden::close(state, "free-claim");
    let kind = r["kind"].as_str().unwrap_or("").to_string();
    let detail = r["detail"].as_str().unwrap_or("").to_string();
    Some(match kind.as_str() {
        "aborted" => return None,
        // a finished (or closed) checkout counts only when the store page, loaded again, says "In Library"
        "done" | "closed" => {
            if !nap(5) {
                return None;
            }
            let Ok(t) = crate::hidden::open(state, "free-check", &url) else { return Some(Outcome::Failed("couldn't check the store page".into())) };
            let v = drive(state, &t, EPIC_STEP_READ_ONLY, Duration::from_secs(60));
            crate::hidden::close(state, "free-check");
            match v["kind"].as_str() {
                Some("owned") => Outcome::Claimed,
                Some("aborted") => return None,
                _ => Outcome::Failed(format!("checkout ended ({kind}) but the game isn't in the library")),
            }
        }
        "owned" => Outcome::Owned,
        "unavailable" => Outcome::Unavailable,
        "captcha" => Outcome::NeedsYou("captcha".into()),
        "securityCheck" => Outcome::NeedsYou("security check".into()),
        "gate" => Outcome::NeedsYou(format!("Epic asks first: {detail}")),
        "signedOut" => Outcome::NeedsYou(SIGN_IN.into()),
        "notFree" => Outcome::NeedsYou(format!("the order isn't free ({detail})")),
        k => Outcome::Failed(format!("{k} {detail}").trim().to_string()),
    })
}

/// Claims an account's pending giveaways and reads its order history when due: its website session in
/// (unless it's the active account), the claims, the active account's session back (SessionBack). Holds
/// SWAP throughout; stops at the next step when anything else needs the store session (pause_claims),
/// when Steam's browser goes to Epic's site or a sign-in starts.
fn claim_account(state: &Arc<State>, id: &str, games: &[Value]) {
    let _swap = SWAP.lock().unwrap_or_else(|e| e.into_inner());
    if aborted() {
        return;
    }
    let (dir, active_dir, is_active) = {
        let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
        let active = a.active().map(|x| x.id.clone());
        (a.config_dir(id), active.as_ref().map(|x| a.config_dir(x)), active.as_deref() == Some(id))
    };
    let mut back: Option<SessionBack> = None;
    if !is_active {
        // never swap sessions while the person is on Epic's site in Steam's browser: tried again later
        if browser_on_epic(state) {
            log(&format!("free games: {}… waits (Steam's browser is on Epic's site)", short(id)));
            return;
        }
        // the active account's own session is kept (it may have been renewed) before it goes out
        if let Some(ad) = &active_dir {
            let _ = login::save_web_session(&state.cdp, ad);
        }
        // a marker while another account's session is in: if epicd stops before putting the active
        // account's back, the next pass does (restore_after_interrupted_swap)
        let _ = std::fs::write(swap_marker(state), id);
        back = Some(SessionBack { state });
        if !matches!(login::restore_web_session(&state.cdp, &dir), Ok(true)) {
            log(&format!("free games: no store sign-in kept for {}…; it needs one sign-in to the Epic Games Store", short(id)));
            for g in games {
                record(state, "epic", id, &epic_key(g), g["title"].as_str().unwrap_or(""), &Outcome::NeedsYou(SIGN_IN.into()));
            }
            crate::quality::note_orders_failed(state, id);
            return; // `back` puts the active account's session back
        }
    } else if !login::web_signed_in(&state.cdp).unwrap_or(false) {
        for g in games {
            record(state, "epic", id, &epic_key(g), g["title"].as_str().unwrap_or(""), &Outcome::NeedsYou(SIGN_IN.into()));
        }
        return;
    }
    let mut claimed = false;
    for (i, g) in games.iter().enumerate() {
        if i > 0 && !nap(random_between(BETWEEN_GAMES)) {
            break;
        }
        // the person came to Epic's site or started a sign-in meanwhile: stop (the rest waits)
        if !is_active && (browser_on_epic(state) || aborted()) {
            break;
        }
        let title = g["title"].as_str().unwrap_or("");
        let Some(o) = claim_epic_game(state, g) else { break };
        log(&format!("free games: {title} for {}…: {} {}", short(id), o.state(), o.detail()));
        claimed |= o == Outcome::Claimed;
        record(state, "epic", id, &epic_key(g), title, &o);
    }
    if !aborted() && crate::quality::orders_due(state, id) && settings(state)["freeGamesHideSlop"] != json!(false) {
        if let Err(e) = crate::quality::read_orders(state, id) {
            log(&format!("free games: couldn't read the order history of {}…: {e}", short(id)));
            crate::quality::note_orders_failed(state, id);
        }
    }
    drop(back);
    if claimed {
        crate::rpc::refresh_library_async(state.clone());
    }
}

// ---- Steam ----

/// Steam's free-to-keep form on a game's store page (spin311's steamFreeLicense.ts): only on that game's
/// own page, only a form going to /freelicense/ whose purchase box shows -100%, sent with fetch so the
/// page stays until Steam has answered. Steam's age check is the person's (never answered by weener).
const STEAM_STEP: &str = r#"(async () => {
  const out = (kind, extra) => JSON.stringify(Object.assign({ kind, final: true }, extra || {}));
  const W = window.__weenerSteam || (window.__weenerSteam = { since: Date.now() });
  const want = '/app/' + __APPID__ + '/';
  if (location.hostname !== 'store.steampowered.com' || document.readyState !== 'complete') return Date.now() - W.since > 45000 ? out('failed', { detail: 'page didn\'t load' }) : JSON.stringify({ kind: 'loading' });
  if (/\/agecheck\//.test(location.pathname)) return out('ageCheck');
  if (!location.pathname.startsWith(want)) return out('failed', { detail: 'not the game\'s page' });
  if (document.querySelector('.game_area_already_owned')) return out('owned');
  if (__CHECK_ONLY__) return out('notOwned');
  const form = [...document.querySelectorAll('form[name^="add_to_cart_"]')].find((f) => (f.getAttribute('action') || '').includes('/freelicense/'));
  if (!form) return out('noForm');
  const box = form.closest('.game_area_purchase_game, .game_area_purchase_game_wrapper') || document;
  if (!/-100%/.test((box.textContent || ''))) return out('noForm', { detail: 'not free to keep' });
  const body = new URLSearchParams();
  for (const [k, v] of new FormData(form)) if (typeof v === 'string') body.append(k, v);
  try {
    const r = await fetch(form.getAttribute('action'), { method: 'POST', body, credentials: 'same-origin' });
    if (r.redirected && new URL(r.url).pathname.startsWith('/login')) return out('signedOut');
    return out(r.ok ? 'sent' : 'failed', { detail: String(r.status) });
  } catch (e) { return out('failed', { detail: String(e).slice(0, 60) }); }
})()"#;

fn steam_step(appid: u64, check_only: bool) -> String {
    STEAM_STEP.replace("__APPID__", &appid.to_string()).replace("__CHECK_ONLY__", if check_only { "true" } else { "false" })
}

fn claim_steam_game(state: &State, g: &Value) -> Option<Outcome> {
    let Some(appid) = g["appid"].as_u64() else { return Some(Outcome::Failed("no app id".into())) };
    let url = format!("https://store.steampowered.com/app/{appid}/?l=english");
    let target = match crate::hidden::open(state, "free-claim", &url) {
        Ok(t) => t,
        Err(e) => return Some(Outcome::Failed(e)),
    };
    let r = drive(state, &target, &steam_step(appid, false), Duration::from_secs(60));
    crate::hidden::close(state, "free-claim");
    Some(match r["kind"].as_str().unwrap_or("") {
        "aborted" => return None,
        // Steam answered: claimed once the page, loaded again, says it's in the library
        "sent" => {
            if !nap(4) {
                return None;
            }
            let Ok(t) = crate::hidden::open(state, "free-check", &url) else { return Some(Outcome::Failed("couldn't check the store page".into())) };
            let v = drive(state, &t, &steam_step(appid, true), Duration::from_secs(60));
            crate::hidden::close(state, "free-check");
            if v["kind"] == json!("owned") { Outcome::Claimed } else { Outcome::Failed("Steam answered but the game isn't in the library".into()) }
        }
        "owned" => Outcome::Owned,
        "noForm" => Outcome::Unavailable,
        "ageCheck" => Outcome::NeedsYou("Steam's age check".into()),
        "signedOut" => Outcome::NeedsYou("sign in to Steam's store".into()),
        k => Outcome::Failed(format!("{k} {}", r["detail"].as_str().unwrap_or("")).trim().to_string()),
    })
}

// ---- the run ----

fn random_between((lo, hi): (u64, u64)) -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    lo + u64::from_le_bytes(b) % (hi - lo + 1)
}

fn set_busy(state: &State, why: Option<String>) {
    *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = why;
    state.emit("free.changed", status(state));
}

/// One pass: whatever is pending, if the PC is idle (`force`: the person asked, no idle check).
fn run(state: &Arc<State>, force: bool) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let _done = Done;
    restore_after_interrupted_swap(state);
    let Some(list) = list() else {
        set_busy(state, None);
        return;
    };
    if let Some(n) = list["nextChange"].as_u64() {
        *LAST_NEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(n);
    }
    let (epic, steam) = pending(state, &list, force);
    // every signed-in account's order history (which games were free, for the hider) when due
    let s = settings(state);
    let orders_due: Vec<String> = if s["freeGamesHideSlop"] != json!(false) {
        let ids: Vec<String> = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().map(|a| a.id.clone()).collect();
        ids.into_iter().filter(|id| crate::quality::orders_due(state, id)).collect()
    } else {
        vec![]
    };
    if epic.is_empty() && steam.is_empty() && orders_due.is_empty() {
        set_busy(state, None);
        return;
    }
    if !CLAIMS_LIVE {
        for (id, g) in &epic {
            log(&format!("free games (look only): would claim {} for {}…", g["title"].as_str().unwrap_or(""), short(id)));
        }
        set_busy(state, None);
        return;
    }
    let busy = |state: &State| -> Option<String> {
        if force {
            return None;
        }
        busy_reason(state)
    };
    if let Some(why) = busy(state) {
        log(&format!("free games: waiting ({why})"));
        set_busy(state, Some(why));
        return;
    }
    set_busy(state, None);
    // Steam's first (no session swap), then each Epic account, the active one first
    for g in &steam {
        let Some(o) = claim_steam_game(state, g) else { break };
        log(&format!("free games: {} on Steam: {} {}", g["title"].as_str().unwrap_or(""), o.state(), o.detail()));
        record(state, "steam", "me", &g["appid"].to_string(), g["title"].as_str().unwrap_or(""), &o);
    }
    let mut by_account: Vec<(String, Vec<Value>)> = orders_due.iter().map(|id| (id.clone(), vec![])).collect();
    for (id, g) in epic {
        match by_account.iter_mut().find(|(a, _)| *a == id) {
            Some((_, v)) => v.push(g),
            None => by_account.push((id, vec![g])),
        }
    }
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    by_account.sort_by_key(|(id, _)| Some(id) != active.as_ref());
    for (i, (id, games)) in by_account.iter().enumerate() {
        if i > 0 {
            let wait = random_between(BETWEEN_ACCOUNTS);
            log(&format!("free games: next account in {} min", wait / 60));
            std::thread::sleep(Duration::from_secs(wait));
            if let Some(why) = busy(state) {
                log(&format!("free games: waiting ({why})"));
                set_busy(state, Some(why));
                return;
            }
        }
        claim_account(state, id, games);
    }
    // the free games' scores (public lookups), in the background
    let st = state.clone();
    std::thread::spawn(move || crate::quality::refresh(&st));
}

fn swap_marker(state: &State) -> std::path::PathBuf {
    state.data_dir.join("free-swap")
}

/// epicd stopped (or a restore failed) while another account's store session was in Steam's browser:
/// the active account's goes back. At start and at the top of every pass, until it works.
fn restore_after_interrupted_swap(state: &State) {
    if !swap_marker(state).exists() {
        return;
    }
    let _swap = SWAP.lock().unwrap_or_else(|e| e.into_inner());
    drop(SessionBack { state });
    if !swap_marker(state).exists() {
        log("free games: a claim was interrupted; the active account's store session is back");
    }
}

/// The scheduler: at start (after a few minutes), every 10 minutes, at each giveaway's start, and when
/// the person asks (claim_now). Once per process.
pub fn start(state: Arc<State>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        restore_after_interrupted_swap(&state);
        // a few minutes after start (Steam is busy starting), unless the person asks first
        let first = Instant::now() + Duration::from_secs(180);
        while Instant::now() < first && !RUN_NOW.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(2));
        }
        loop {
            let s = settings(&state);
            let force = RUN_NOW.swap(false, Ordering::SeqCst);
            if enabled(&s) || force {
                // a panic in a pass doesn't end the scheduler (SessionBack still puts the session back)
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&state, force))).is_err() {
                    log("free games: a pass failed; trying again later");
                }
                state.emit("free.changed", status(&state));
            }
            // sooner when the list says something starts or ends sooner, or while waiting for idle
            let mut wait = if BUSY.lock().unwrap_or_else(|e| e.into_inner()).is_some() { BUSY_RETRY } else { CHECK_EVERY };
            let now_ms = now() * 1000;
            if let Some(next) = LAST_NEXT.lock().unwrap_or_else(|e| e.into_inner()).filter(|n| *n > now_ms) {
                wait = wait.min(Duration::from_millis(next.saturating_sub(now_ms).saturating_add(30_000)));
            }
            let until = Instant::now() + wait;
            while Instant::now() < until && !RUN_NOW.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    });
}

static LAST_NEXT: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

/// "Claim now" from the Free games page: runs at once, without waiting for the PC to be idle.
pub fn claim_now() {
    RUN_NOW.store(true, Ordering::SeqCst);
}

/// For the Free games page: what happened per account, what weener waits for, and which accounts'
/// order histories the hider still needs.
pub fn status(state: &State) -> Value {
    let s = settings(state);
    let results = read_results(state);
    let accounts: Vec<Value> = state
        .accounts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .list
        .iter()
        .map(|a| json!({ "id": a.id, "name": a.display_name, "active": a.active, "on": account_enabled(&s, &a.id), "results": results["epic"][&a.id] }))
        .collect();
    json!({
        "enabled": enabled(&s),
        "steamOn": steam_enabled(&s),
        "accounts": accounts,
        "steam": results["steam"]["me"],
        "running": RUNNING.load(Ordering::SeqCst),
        "waiting": *BUSY.lock().unwrap_or_else(|e| e.into_inner()),
        "hiderNeeds": crate::quality::missing_orders(state),
    })
}

/// Reads one account's order history now (its session in and out as for a claim, nothing claimed), in
/// the background; the hider's list follows. For the Free games page and testing.
pub fn read_orders_now(state: &Arc<State>, id: &str) {
    let (state, id) = (state.clone(), id.to_string());
    std::thread::spawn(move || {
        // due now (a failed read's pause and the day's wait don't apply to an asked-for read)
        let _ = std::fs::remove_file(state.data_dir.join("orders").join(format!("{id}.fail")));
        let f = state.data_dir.join("orders").join(format!("{id}.json"));
        if let Some(mut v) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            v["at"] = json!(0);
            let _ = std::fs::write(&f, v.to_string());
        }
        claim_account(&state, &id, &[]);
        crate::quality::refresh(&state);
        state.emit("free.hideList", crate::quality::hide_list(&state));
        state.emit("free.changed", status(&state));
    });
}

/// The list as the page shows it (fetched on demand).
pub fn list_for_ui() -> Value {
    let l = list().unwrap_or(json!({ "epic": [], "steam": [] }));
    if let Some(n) = l["nextChange"].as_u64() {
        *LAST_NEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(n);
    }
    l
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reads_epics_promotions() {
        let j = json!({ "data": { "Catalog": { "searchStore": { "elements": [
            { "title": "Free Now", "namespace": "ns1", "id": "o1", "offerType": "BASE_GAME", "productSlug": "free-now",
              "price": { "totalPrice": { "discountPrice": 0, "originalPrice": 1999, "currencyCode": "USD" } },
              "promotions": { "promotionalOffers": [ { "promotionalOffers": [ { "startDate": "2026-12-10T16:00:00.000Z", "endDate": "2026-12-17T16:00:00.000Z", "discountSetting": { "discountPercentage": 0 } } ] } ], "upcomingPromotionalOffers": [] } },
            { "title": "Half Off", "namespace": "ns2", "id": "o2", "productSlug": "half",
              "price": { "totalPrice": { "discountPrice": 999, "originalPrice": 1999 } },
              "promotions": { "promotionalOffers": [ { "promotionalOffers": [ { "startDate": "2026-12-10T16:00:00.000Z", "endDate": "2026-12-17T16:00:00.000Z", "discountSetting": { "discountPercentage": 50 } } ] } ] } },
            { "title": "Mystery", "namespace": "ns3", "id": "o3", "price": { "totalPrice": { "discountPrice": 0 } },
              "promotions": { "promotionalOffers": [], "upcomingPromotionalOffers": [ { "promotionalOffers": [ { "startDate": "2026-12-17T16:00:00.000Z", "endDate": "2026-12-18T16:00:00.000Z", "discountSetting": { "discountPercentage": 0 } } ] } ] } }
        ] } } } });
        // 2026-12-13
        let list = super::epic_from_promotions(&j, 1_797_150_000_000);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["title"], "Free Now");
        assert_eq!(list[0]["slug"], "free-now");
        assert_eq!(list[0]["upcoming"], false);
        assert_eq!(list[1]["title"], "Mystery");
        assert_eq!(list[1]["upcoming"], true);
        assert!(list[1]["slug"].is_null());
    }

    #[test]
    fn retries_only_failures_after_a_pause() {
        assert!(super::due(&serde_json::Value::Null));
        assert!(!super::due(&json!({ "state": "claimed" })));
        assert!(!super::due(&json!({ "state": "needsYou" })));
        assert!(!super::due(&json!({ "state": "failed", "at": super::now(), "tries": 1 })));
        assert!(super::due(&json!({ "state": "failed", "at": super::now() - 4 * 3600, "tries": 1 })));
    }
}
