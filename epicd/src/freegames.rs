//! Free games: what weener itself does for them, all open source (CLAUDE.md 2.12). The claiming is a
//! separate, closed-source add-on people opt into (user, 2026-12-13: "make the free games claimer not be
//! bundled with weener … closed source and people need to opt in"; addon.rs runs it). This file is the
//! part of weener the add-on goes through, so cookies, sessions and Steam's browser stay with epicd:
//!
//! - The list: weener's server (`/api/free`: Epic's giveaways and Steam's free-to-keep games, with
//!   start and end times); Epic's own public list when the server doesn't answer. The Free games page
//!   shows it with or without the add-on.
//! - The results (`data\freegames.json`), written for the add-on (`record`), read by the page and the
//!   claims in Steam's bell (ui/src/epic/freeClaimNotes.ts).
//! - Whether the PC is idle (user: "nothing is running/intensive in the computer (like a game, 3d app,
//!   etc)"): no game running (an Epic one through weener, or a Steam one), no full-screen app other than
//!   Steam itself, CPU and graphics card not busy.
//! - An account's store session in Steam's browser (Steam's browser has one cookie jar: another
//!   account's session goes in and the active account's comes back after), under the swap lock that
//!   account switches, sign-ins and removals take (`pause_claims`).
//! - Steam's invisible web view (hidden.rs) driven with a step script; clicks are real mouse events
//!   (`cdp_click`). A captcha, an age gate or a security check is never answered: the add-on records
//!   it as "needs you" and the page offers to open it in Steam's browser.
//! - Each account's order history (which games were free, for the hiders; quality.rs), read on its own
//!   schedule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::State;
use crate::{log, login};

const SERVER_LIST: &str = "https://stats.cantv.us/api/free";
const EPIC_LIST: &str = "https://store-site-backend-static-ipv4.ak.epicgames.com/freeGamesPromotions?locale=en-US&country=US&allowCountries=US";

/// Order histories looked at this often (each is read at most once a day; quality::orders_due).
const ORDERS_EVERY: Duration = Duration::from_secs(10 * 60);

fn now() -> u64 {
    crate::accounts::now()
}

pub fn settings(state: &State) -> Value {
    std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

fn results_file(state: &State) -> std::path::PathBuf {
    state.data_dir.join("freegames.json")
}
pub fn read_results(state: &State) -> Value {
    std::fs::read_to_string(results_file(state)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}
fn write_results(state: &State, v: &Value) {
    let _ = crate::sys::write_atomic(results_file(state), serde_json::to_string_pretty(v).unwrap_or_default());
}

/// What the add-on found for one game and one account (`store` epic/steam, `who` an Epic account id or
/// "me" for Steam): claimed, owned, needsYou, unavailable or failed, with a claimed game's picture and
/// page (`image`, `link`) for the entry weener puts in Steam's notification list.
pub fn record(state: &State, store: &str, who: &str, key: &str, title: &str, outcome: &str, detail: &str, extra: &Value) -> Result<(), String> {
    if !matches!(store, "epic" | "steam") || !matches!(outcome, "claimed" | "owned" | "needsYou" | "unavailable" | "failed") || key.is_empty() || key.len() > 200 || who.len() > 64 {
        return Err("bad result".into());
    }
    let mut v = read_results(state);
    let prev_tries = v[store][who][key]["tries"].as_u64().unwrap_or(0);
    let tries = if outcome == "failed" { prev_tries + 1 } else { prev_tries };
    let detail: String = detail.chars().take(200).collect();
    let title: String = title.chars().take(200).collect();
    let mut entry = json!({ "title": title, "state": outcome, "detail": detail, "at": now(), "tries": tries });
    if outcome == "claimed" {
        for k in ["image", "link"] {
            if let Some(s) = extra[k].as_str().filter(|s| s.starts_with("https://") && s.len() < 1000) {
                entry[k] = json!(s);
            }
        }
    }
    v[store][who][key] = entry;
    write_results(state, &v);
    state.emit("free.changed", status(state));
    Ok(())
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

/// The "needs you" detail for an account without a kept store sign-in (matched exactly: a gate's text
/// may also say "sign in").
pub const SIGN_IN: &str = "sign in to the Epic Games Store";

fn short(id: &str) -> &str {
    id.get(..6).unwrap_or(id)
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
    crate::sys::hide_window(crate::sys::windows_command("powershell").args(["-NoProfile", "-NonInteractive", "-Command", PS]))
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

pub fn aborted() -> bool {
    ABORT.load(Ordering::SeqCst)
}

/// Sleeps `secs`, a second at a time; false if a pause was asked for meanwhile.
pub fn nap(secs: u64) -> bool {
    for _ in 0..secs {
        if aborted() {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    !aborted()
}

/// A real mouse click at (x, y) over CDP: a short path in (Epic's buttons react to hover), then press
/// and release. Checked 2026-12-13 in the hidden page (1280×800, focus emulated): the button gets
/// trusted mousemove/down/up/click, and a click on Epic's Get works. Steam answers mouse input in a
/// never-shown view slowly (0.5–1 s per move measured), so the path is short and each event waits at
/// most 3 s: a mouse path of dozens of moves once ate a claim's whole 150 s ("failed loading").
/// False when an event got no answer.
fn cdp_click(cdp: &crate::cdp::Cdp, session: &str, x: f64, y: f64) -> bool {
    let send = |ev: Value| cdp.call_for("Input.dispatchMouseEvent", ev, Some(session), Duration::from_secs(3)).is_ok();
    let at = |v: f64, hi: f64| v.clamp(1.0, hi).round() as u64;
    let (sx, sy) = (x - 30.0 - random_between((0, 40)) as f64, y + 15.0 + random_between((0, 25)) as f64);
    for i in 1..=3 {
        let t = i as f64 / 3.0;
        if !send(json!({ "type": "mouseMoved", "x": at(sx + (x - sx) * t, 1279.0), "y": at(sy + (y - sy) * t, 799.0), "buttons": 0 })) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(random_between((20, 50))));
    }
    let (cx, cy) = (at(x, 1279.0), at(y, 799.0));
    if !send(json!({ "type": "mousePressed", "x": cx, "y": cy, "button": "left", "buttons": 1, "clickCount": 1 })) {
        return false;
    }
    std::thread::sleep(Duration::from_millis(random_between((40, 90))));
    send(json!({ "type": "mouseReleased", "x": cx, "y": cy, "button": "left", "buttons": 0, "clickCount": 1 }))
}

/// Where the button the step chose (`W._btn`) is right now, in the page's coordinates, and whether a
/// click there reaches it (nothing on top). Brought into view first when it's outside. The step's own
/// position can be stale by the time the click goes (Epic's pages move while they load).
const AIM: &str = r#"(() => {
  const W = window.__weenerClaim; const b = W && W._btn;
  if (!b || !b.isConnected) return JSON.stringify({ hit: false, why: 'gone' });
  const pos = () => { const r = b.getBoundingClientRect(); let x = r.left + r.width / 2, y = r.top + r.height / 2, w = b.ownerDocument.defaultView;
    while (w && w !== window.top) { try { const f = w.frameElement; if (!f) break; const fr = f.getBoundingClientRect(); x += fr.left; y += fr.top; } catch (e) { break; } w = w.parent; }
    return { r, x, y }; };
  let p = pos();
  if (p.y < 0 || p.y > innerHeight - 2 || p.x < 0 || p.x > innerWidth - 2) { b.scrollIntoView({ block: 'center', inline: 'center' }); p = pos(); }
  const top = b.ownerDocument.elementFromPoint(p.r.left + p.r.width / 2, p.r.top + p.r.height / 2);
  const hit = !!top && (top === b || b.contains(top));
  return JSON.stringify({ hit, x: Math.round(p.x), y: Math.round(p.y), why: hit ? '' : 'covered' });
})()"#;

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
    // The hidden page is a never-shown 2×2 view ("hidden", no focus): CDP mouse input at a button's
    // position landed outside it and did nothing (bo's Get, 2026-12-13: "noCheckout"). A desktop-sized,
    // focused page for the claim, still never shown (checked 2026-12-13: trusted move/down/up/click
    // reach a button at 1280×800, and a click on Epic's Get works).
    let _ = state.cdp.call("Emulation.setDeviceMetricsOverride", json!({ "width": 1280, "height": 800, "deviceScaleFactor": 1, "mobile": false }), Some(&session));
    let _ = state.cdp.call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }), Some(&session));
    let until = Instant::now() + limit;
    let mut last = json!({ "kind": "loading" });
    let mut steps: Vec<String> = vec![];
    while Instant::now() < until {
        if aborted() {
            last = json!({ "kind": "aborted", "final": true });
            steps.push("aborted".into());
            break;
        }
        crate::hidden::mute_session(state, &session);
        let r = state.cdp.call("Runtime.evaluate", json!({ "expression": step, "returnByValue": true, "awaitPromise": true }), Some(&session));
        if let Some(v) = r.ok().and_then(|r| r["result"]["value"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok())) {
            if v["kind"] == json!("clck") {
                let x = v["x"].as_f64().unwrap_or(0.0);
                let y = v["y"].as_f64().unwrap_or(0.0);
                let detail = v["detail"].as_str().unwrap_or("");
                // aimed again just before the click: the step's position may be stale by now
                let aim = state.cdp.call("Runtime.evaluate", json!({ "expression": AIM, "returnByValue": true }), Some(&session)).ok().and_then(|r| r["result"]["value"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok())).unwrap_or(Value::Null);
                let (x, y) = (aim["x"].as_f64().unwrap_or(x), aim["y"].as_f64().unwrap_or(y));
                let why = if aim["hit"] != json!(true) { aim["why"].as_str().unwrap_or("not found").to_string() } else if !cdp_click(&state.cdp, &session, x, y) { "no answer".into() } else { String::new() };
                if !why.is_empty() {
                    // the step tries that button again (a few times at most)
                    let _ = state.cdp.call("Runtime.evaluate", json!({ "expression": "(()=>{const W=window.__weenerClaim;if(W){W.misses=(W.misses||0)+1;W.retry=1;if(W._label)W.clicked=W.clicked.filter(l=>l!==W._label);}})()" }), Some(&session));
                    steps.push(format!("click({detail}) missed: {why}"));
                    last = v;
                    continue;
                }
                steps.push(format!("click({detail})"));
                last = v;
                continue;
            }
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
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
    log(&format!("free games: steps: {}", steps.join(" → ")));
    last
}


// ---- the run ----

fn random_between((lo, hi): (u64, u64)) -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    lo + u64::from_le_bytes(b) % (hi - lo + 1)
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
    // looked at again under the lock: a swap that was running meanwhile has put the session back itself
    if !swap_marker(state).exists() {
        return;
    }
    drop(SessionBack { state });
    if !swap_marker(state).exists() {
        log("free games: a claim was interrupted; the active account's store session is back");
    }
}

/// Account `id`'s store session in Steam's browser, under the swap lock, until dropped: then the active
/// account's goes back (when it was swapped) and the lock is released.
pub struct AccountSession {
    swapped: Option<Arc<State>>,
    _swap: std::sync::MutexGuard<'static, ()>,
}
impl Drop for AccountSession {
    fn drop(&mut self) {
        if let Some(st) = self.swapped.take() {
            drop(SessionBack { state: &st });
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum SessionError {
    /// Steam's browser is on Epic's site or a sign-in is going on: later.
    Busy,
    /// The account has no store sign-in kept (the Free games page's "Sign in for …").
    NoSession,
    /// An account switch or sign-in asked everything to stop.
    Aborted,
}

pub fn account_session(state: &Arc<State>, id: &str) -> Result<AccountSession, SessionError> {
    let swap = SWAP.lock().unwrap_or_else(|e| e.into_inner());
    if aborted() {
        return Err(SessionError::Aborted);
    }
    let (dir, active_dir, is_active, known) = {
        let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
        let active = a.active().map(|x| x.id.clone());
        (a.config_dir(id), active.as_ref().map(|x| a.config_dir(x)), active.as_deref() == Some(id), a.list.iter().any(|x| x.id == id))
    };
    if !known {
        return Err(SessionError::NoSession);
    }
    if is_active {
        if !login::web_signed_in(&state.cdp).unwrap_or(false) {
            return Err(SessionError::NoSession);
        }
        return Ok(AccountSession { swapped: None, _swap: swap });
    }
    // never swap sessions while the person is on Epic's site in Steam's browser: tried again later
    if browser_on_epic(state) {
        return Err(SessionError::Busy);
    }
    // the active account's own session is kept (it may have been renewed) before it goes out
    if let Some(ad) = &active_dir {
        let _ = login::save_web_session(&state.cdp, ad);
    }
    // a marker while another account's session is in: if epicd stops before putting the active
    // account's back, the next start does (restore_after_interrupted_swap)
    let _ = crate::sys::write_atomic(swap_marker(state), id);
    let s = AccountSession { swapped: Some(state.clone()), _swap: swap };
    if !matches!(login::restore_web_session(&state.cdp, &dir), Ok(true)) {
        return Err(SessionError::NoSession); // `s` puts the active account's session back
    }
    Ok(s)
}

/// Opens `url` in the hidden page called `name`, runs `step` there (see drive) and closes it.
pub fn drive_page(state: &State, name: &str, url: &str, step: &str, limit: Duration) -> Value {
    let target = match crate::hidden::open(state, name, url) {
        Ok(t) => t,
        Err(e) => return json!({ "kind": "error", "detail": e, "final": true }),
    };
    let r = drive(state, &target, step, limit);
    crate::hidden::close(state, name);
    r
}

/// Reads one account's order history under its store session (nothing claimed).
fn read_orders_for(state: &Arc<State>, id: &str) {
    match account_session(state, id) {
        Ok(_s) => {
            if let Err(e) = crate::quality::read_orders(state, id) {
                log(&format!("free games: couldn't read the order history of {}…: {e}", short(id)));
                crate::quality::note_orders_failed(state, id);
            }
        }
        Err(SessionError::NoSession) => {
            log(&format!("free games: no store sign-in kept for {}…; its order history waits", short(id)));
            crate::quality::note_orders_failed(state, id);
        }
        Err(_) => {}
    }
}

/// At start: an interrupted swap is undone; then every signed-in account's order history when due
/// (for the hiders), while the PC is idle, one account at a time. The claiming itself is the add-on's.
pub fn start(state: Arc<State>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(20));
        restore_after_interrupted_swap(&state);
        std::thread::sleep(Duration::from_secs(160));
        loop {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                restore_after_interrupted_swap(&state);
                if settings(&state)["freeGamesHideSlop"] == json!(false) {
                    return;
                }
                let ids: Vec<String> = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().map(|a| a.id.clone()).collect();
                let due: Vec<String> = ids.into_iter().filter(|id| crate::quality::orders_due(&state, id)).collect();
                if due.is_empty() || busy_reason(&state).is_some() {
                    return;
                }
                for id in &due {
                    read_orders_for(&state, id);
                }
                crate::quality::refresh(&state);
                state.emit("free.hideList", crate::quality::hide_list(&state));
                state.emit("free.changed", status(&state));
            }));
            if r.is_err() {
                log("free games: an order-history pass failed; trying again later");
            }
            std::thread::sleep(ORDERS_EVERY);
        }
    });
}

/// For the Free games page: the add-on's state and what it's doing, what happened per account, and
/// which accounts' order histories the hider still needs.
pub fn status(state: &State) -> Value {
    let s = settings(state);
    let results = read_results(state);
    let off = |id: &str| s["freeGamesOff"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)));
    let nicknames = crate::accounts::nicknames(&state.data_dir);
    let accounts: Vec<Value> = state
        .accounts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .list
        .iter()
        .map(|a| json!({ "id": a.id, "name": crate::accounts::shown_name(&nicknames, &a.id, &a.display_name), "active": a.active, "on": !off(&a.id), "results": results["epic"][&a.id] }))
        .collect();
    let mut v = json!({
        "enabled": crate::addon::opted_in(&s),
        "steamOn": s["freeGamesSteam"] != json!(false),
        "accounts": accounts,
        "steam": results["steam"]["me"],
        "addon": crate::addon::state_json(),
        "hiderNeeds": crate::quality::missing_orders(state),
    });
    // what the add-on says it's doing (running, doing, waiting, lastCheck, nextCheck)
    if let Some(o) = crate::addon::progress().as_object() {
        for (k, x) in o {
            v[k] = x.clone();
        }
    }
    v
}

/// Reads one account's order history now (its session in and out, nothing claimed), in the background;
/// the hider's list follows. For the Free games page and testing.
pub fn read_orders_now(state: &Arc<State>, id: &str) {
    let (state, id) = (state.clone(), id.to_string());
    std::thread::spawn(move || {
        // due now (a failed read's pause and the day's wait don't apply to an asked-for read)
        let _ = std::fs::remove_file(state.data_dir.join("orders").join(format!("{id}.fail")));
        let f = state.data_dir.join("orders").join(format!("{id}.json"));
        if let Some(mut v) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            v["at"] = json!(0);
            let _ = crate::sys::write_atomic(&f, v.to_string());
        }
        read_orders_for(&state, &id);
        crate::quality::refresh(&state);
        state.emit("free.hideList", crate::quality::hide_list(&state));
        state.emit("free.changed", status(&state));
    });
}

/// Signs one account's store session in without the person, in a hidden page (user, 2026-12-13: "i
/// thought it auto signed in", then "Try auto sign-in, bo only"): a one-time exchange code from that
/// account's legendary login opens Epic's exchange page, which signs the website in and goes on to the
/// store; once the session names that account it is kept under it, and the active account's session
/// comes back. Asked for one account at a time (CLAUDE.md 1.5: the exchange-code sign-in stays off
/// for everything else); afterwards the account's legendary login is checked. Logs HTTP status and
/// outcome only.
pub fn web_sign_in_now(state: &Arc<State>, id: &str) {
    let (state, id) = (state.clone(), id.to_string());
    std::thread::spawn(move || {
        let kept = {
            let _swap = SWAP.lock().unwrap_or_else(|e| e.into_inner());
            web_sign_in(&state, &id)
        };
        match &kept {
            Ok(()) => log(&format!("free games: store sign-in for {}… done and kept", short(&id))),
            Err(e) => log(&format!("free games: store sign-in for {}… didn't work: {e}", short(&id))),
        }
        // the account's own login is still good (Epic revoked one once during exchange tests, 1.5)
        let dir = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&id);
        let st = state.legendary.run(&dir, &["status", "--json"]);
        let signed_in = st.as_ref().ok().and_then(|o| serde_json::from_str::<Value>(&o.stdout).ok()).map(|v| v["account"].as_str().is_some_and(|a| !a.is_empty() && !a.contains("not logged in")));
        log(&format!("free games: {}…'s Epic login after the store sign-in: {}", short(&id), match signed_in { Some(true) => "still signed in", Some(false) => "SIGNED OUT", None => "couldn't check" }));
        if kept.is_ok() {
            recheck(&state, &id);
            crate::addon::claim_now();
        }
        state.emit("free.changed", status(&state));
    });
}

fn web_sign_in(state: &Arc<State>, id: &str) -> Result<(), String> {
    let (dir, active_dir) = {
        let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if !a.list.iter().any(|x| x.id == id) {
            return Err("no such account".into());
        }
        (a.config_dir(id), a.active().map(|x| a.config_dir(&x.id)))
    };
    if browser_on_epic(state) || login::sign_in_active() {
        return Err("Steam's browser is on Epic's site; try again later".into());
    }
    if let Some(ad) = &active_dir {
        let _ = login::save_web_session(&state.cdp, ad);
    }
    let _ = crate::sys::write_atomic(swap_marker(state), id);
    let _back = SessionBack { state };
    login::clear_web_session(&state.cdp)?;
    let code = match login::exchange_code(&dir) {
        Some(c) => c,
        None => {
            let _ = state.legendary.run(&dir, &["status", "--json"]);
            login::exchange_code(&dir).ok_or("couldn't get a sign-in code from Epic")?
        }
    };
    let url = login::web_session_url(&code, "https://store.epicgames.com/en-US/");
    crate::hidden::open(state, "free-signin", &url)?;
    let until = Instant::now() + Duration::from_secs(45);
    let mut owner = None;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1500));
        owner = login::web_session_owner(&state.cdp);
        if owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(id)) {
            break;
        }
    }
    // a moment for the store's own cookies after the redirect
    std::thread::sleep(Duration::from_secs(3));
    let saved = owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(id)) && matches!(login::save_web_session(&state.cdp, &dir), Ok(true));
    crate::hidden::close(state, "free-signin");
    if saved {
        Ok(())
    } else {
        Err(match owner {
            Some(_) => "the store signed in as another account".into(),
            None => "Epic's page didn't sign the store in".into(),
        })
    }
}

// ---- Epic's quick purchase (how Epic's own launcher claims) ----

const ORDERS_API: &str = "https://orderprocessor-public-service-ecomprod01.ol.epicgames.com/orderprocessor/api/shared/accounts";
const ACCOUNT_PUBLIC: &str = "https://account-public-service-prod.ol.epicgames.com/account/api/public/account";
const LAUNCHER_UA: &str = "EpicGamesLauncher/17.0.0-37218497+++Portal+Release-Live Windows/10.0.26100.1.256.64bit";
/// Epic's launcher names this on its orders (its sales channel and entitlement source).
const SALES_CHANNEL: &str = "Windows-Store-EGSLauncherV2";

static COUNTRIES: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

fn http() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

/// The account's launcher token from its legendary login, renewed first (a legendary command) when it
/// has less than 5 minutes left. Never logged.
fn launcher_token(state: &State, dir: &std::path::Path) -> Result<String, String> {
    let read = || -> Option<(String, i64)> {
        let u: Value = std::fs::read_to_string(dir.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
        let left = u["expires_at"].as_str().and_then(crate::rpc::iso_to_unix).map(|e| e - now() as i64).unwrap_or(0);
        Some((u["access_token"].as_str()?.to_string(), left))
    };
    if let Some((t, left)) = read() {
        if left > 300 {
            return Ok(t);
        }
    }
    let _ = state.legendary.run(dir, &["status", "--json"]);
    read().filter(|(_, left)| *left > 60).map(|(t, _)| t).ok_or_else(|| "the account's Epic login needs a sign-in".to_string())
}

/// The account's country (Epic's account service), once per account per run.
fn account_country(id: &str, token: &str) -> String {
    if let Some(c) = COUNTRIES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(id).cloned()) {
        return c;
    }
    let c = http()
        .get(&format!("{ACCOUNT_PUBLIC}/{id}"))
        .header("Authorization", &format!("bearer {token}"))
        .call()
        .ok()
        .filter(|r| r.status() == 200)
        .and_then(|mut r| r.body_mut().read_to_string().ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["country"].as_str().filter(|c| c.len() == 2 && c.chars().all(|x| x.is_ascii_alphabetic())).map(|c| c.to_ascii_uppercase()))
        .unwrap_or_else(|| "US".into());
    COUNTRIES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(id.to_string(), c.clone());
    c
}

/// Whether `(namespace, offer)` is a giveaway running now: in Epic's own free-games promotions (price 0,
/// `epic_from_promotions`), started and not ended. The quick purchase asks Epic's order service with the
/// account's login, so this is checked here, in open code, against Epic's list itself (not weener's
/// server's): the closed add-on isn't what keeps a paid offer out (review 2026-12-15, 1.7).
pub fn is_current_giveaway(list: &[Value], namespace: &str, offer: &str, now_ms: u64) -> bool {
    list.iter().any(|g| g["ns"].as_str() == Some(namespace) && g["id"].as_str() == Some(offer) && g["upcoming"] != json!(true) && g["start"].as_u64().is_some_and(|s| s <= now_ms) && g["end"].as_u64().is_some_and(|e| now_ms < e))
}

/// Epic's own list of giveaways, kept ten minutes.
fn epic_giveaways() -> Option<Vec<Value>> {
    static CACHE: std::sync::Mutex<Option<(u64, Vec<Value>)>> = std::sync::Mutex::new(None);
    if let Some((at, list)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if now().saturating_sub(*at) < 600 {
            return Some(list.clone());
        }
    }
    let epic: Value = agent().get(EPIC_LIST).call().ok().filter(|r| r.status() == 200).and_then(|mut r| r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()))?;
    let list = epic_from_promotions(&epic, now() * 1000);
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((now(), list.clone()));
    Some(list)
}

/// Epic's quick purchase for one offer and one account, as Epic's own launcher claims a free game (user,
/// 2026-12-13: "ok build it"; CLAUDE.md 2.12): the order service with the account's launcher login
/// (legendary's). Epic decides per order: `Ok(status)` is its `quickPurchaseStatus` (CHECKOUT when it
/// wants its checkout page, which the add-on then opens; nothing is added then), `Err` an HTTP error
/// with Epic's error code. Only free giveaways are asked for (the add-on's list). Logs status only.
pub fn quick_purchase(state: &State, id: &str, namespace: &str, offer: &str) -> Result<String, String> {
    let ok_id = |s: &str| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok_id(id) || !ok_id(namespace) || !ok_id(offer) {
        return Err("bad ids".into());
    }
    // Only a giveaway Epic lists as free right now; an unreachable list is no answer (the add-on falls back to the page).
    match epic_giveaways() {
        Some(list) if is_current_giveaway(&list, namespace, offer, now() * 1000) => {}
        Some(_) => {
            log(&format!("free games: quick purchase refused: {}… isn't a current free giveaway", short(offer)));
            return Err("not a current free giveaway".into());
        }
        None => return Err("couldn't check Epic's free games list".into()),
    }
    let dir = {
        let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if !a.list.iter().any(|x| x.id == id) {
            return Err("no such account".into());
        }
        a.config_dir(id)
    };
    let token = launcher_token(state, &dir)?;
    let country = account_country(id, &token);
    let body = json!({ "salesChannel": SALES_CHANNEL, "entitlementSource": SALES_CHANNEL, "returnSplitPaymentItems": false, "lineOffers": [{ "offerId": offer, "quantity": 1, "namespace": namespace }] });
    let mut r = http()
        .post(&format!("{ORDERS_API}/{id}/orders/quickPurchase?country={country}"))
        .header("Authorization", &format!("bearer {token}"))
        .header("User-Agent", LAUNCHER_UA)
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| format!("couldn't reach Epic: {e}"))?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let quick = v["quickPurchaseStatus"].as_str().unwrap_or("").to_string();
    let code = v["errorCode"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
    log(&format!("free games: quick purchase for {}…: HTTP {status} {}", short(id), if quick.is_empty() { &code } else { &quick }));
    if status == 200 && !quick.is_empty() {
        Ok(quick)
    } else {
        Err(format!("HTTP {status} {code}").trim().to_string())
    }
}

/// The list as the page shows it (fetched on demand).
pub fn list_for_ui() -> Value {
    list().unwrap_or(json!({ "epic": [], "steam": [] }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn only_a_running_giveaway_is_bought() {
        let list = vec![
            json!({ "ns": "n1", "id": "o1", "start": 1000, "end": 2000, "upcoming": false }),
            json!({ "ns": "n2", "id": "o2", "start": 3000, "end": 4000, "upcoming": true }),
        ];
        assert!(super::is_current_giveaway(&list, "n1", "o1", 1500));
        assert!(!super::is_current_giveaway(&list, "n1", "o1", 2000));
        assert!(!super::is_current_giveaway(&list, "n1", "o1", 999));
        assert!(!super::is_current_giveaway(&list, "n2", "o2", 3500), "upcoming");
        assert!(!super::is_current_giveaway(&list, "n1", "o2", 1500), "another namespace's offer");
        assert!(!super::is_current_giveaway(&[], "n1", "o1", 1500));
    }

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
}
