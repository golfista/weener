//! The free games claimer add-on (user, 2026-12-13: "make the free games claimer not be bundled with
//! weener and we will make the free games claimer closed source and people need to opt in"; CLAUDE.md
//! 2.12). weener itself stays open source; the claimer is a separate program, `weener-claimer.exe`, that
//! weener downloads from weener's server only after the person turns it on (Free games page, setting
//! `freeGamesClaimer`, off by default) and runs as its own process.
//!
//! - Trust: the server's `claimer.json` names the version and the program's SHA-256 and size; its
//!   signature (`claimer.json.sig`, Ed25519 with weener's release key, the same key as weener's own
//!   updates, compiled into epicd) and the program's hash are checked after every download and before
//!   every start. An add-on manifest carries `"addon": "claimer"` and can't pass for a weener update (or
//!   the other way round: update.rs accepts only its own file names).
//! - What it's trusted on is the signature: it's a native program running with the person's rights, and
//!   the step scripts it sends run inside Epic's and Steam's store pages (which can read those pages'
//!   cookies). It never gets Steam's debug pipe and epicd hands it no cookies, tokens or session files.
//!   epicd starts it with two anonymous pipes (its stdin and stdout; nothing any other process can
//!   reach) and answers its requests, one JSON object per line: the giveaway list, the accounts,
//!   whether the PC is idle, an account's store session in Steam's browser
//!   (freegames::account_session, under the same lock account switches take), a step script run in
//!   Steam's invisible web view on Epic's or Steam's store only, Epic's quick purchase
//!   (freegames::quick_purchase; the token stays in epicd), results. epicd sends it
//!   `{"event":"claimNow"}` when the person presses Claim now; it exits when its stdin closes (epicd
//!   gone) and is stopped when the person turns it off.
//! - Updates: the server's manifest is looked at every 6 hours; a newer, verified version replaces the
//!   program and the add-on restarts.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::freegames::{self, SessionError};
use crate::log;
use crate::state::State;

const SERVER: &str = "https://stats.cantv.us/addons/claimer/";
const MANIFEST: &str = "claimer.json";
const EXE: &str = "weener-claimer.exe";
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 3600);
/// The host side of the add-on protocol (bumped on incompatible changes).
const API: u32 = 1;

/// Turned on by the person (off by default; earlier installs had claiming on by default, but without
/// the add-on that now means off until it's turned on).
pub fn opted_in(settings: &Value) -> bool {
    settings["freeGamesClaimer"] == json!(true)
}

fn dir(state: &State) -> std::path::PathBuf {
    state.weener_dir.join("addons").join("claimer")
}

// ---- state for the page ----

struct AddonState {
    state: &'static str,
    version: Option<String>,
    error: Option<String>,
}
static STATUS: Mutex<AddonState> = Mutex::new(AddonState { state: "off", version: None, error: None });
static PROGRESS: Mutex<Option<Value>> = Mutex::new(None);
static TO_ADDON: Mutex<Option<Arc<Mutex<ChildStdin>>>> = Mutex::new(None);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn set_status(state: &State, s: &'static str, version: Option<String>, error: Option<String>) {
    {
        let mut st = STATUS.lock().unwrap_or_else(|e| e.into_inner());
        st.state = s;
        if version.is_some() {
            st.version = version;
        }
        st.error = error;
    }
    if s != "running" {
        *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    state.emit("free.changed", freegames::status(state));
}

/// `{ state: off|downloading|starting|running|error, version, error }` for the Free games page.
pub fn state_json() -> Value {
    let st = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = json!({ "state": st.state, "version": st.version, "error": null });
    if let Some(e) = &st.error {
        crate::msg::put(&mut v, "error", e);
    }
    v
}

/// What the add-on last said it's doing (running, doing, waiting, lastCheck, nextCheck), while it runs.
pub fn progress() -> Value {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(Value::Null)
}

/// Settings changed or the person asked for something: the supervisor looks again now.
pub fn wake() {
    let (m, c) = &WAKE;
    *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
    c.notify_all();
}

fn sleep_or_wake(d: Duration) {
    let (m, c) = &WAKE;
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let (mut g, _) = c.wait_timeout_while(g, d, |w| !*w).unwrap_or_else(|e| e.into_inner());
    *g = false;
}

/// Claim now: told to the add-on when it runs.
pub fn claim_now() {
    send_event("claimNow");
}

fn send_event(name: &str) {
    if let Some(w) = TO_ADDON.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let _ = write_line(&w, &json!({ "event": name }));
    }
}

fn write_line(w: &Mutex<ChildStdin>, v: &Value) -> std::io::Result<()> {
    let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(format!("{v}\n").as_bytes())?;
    w.flush()
}

// ---- the program: verified download, checked before each start ----

#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub sha256: String,
    pub size: u64,
}

/// Checks the signature over the manifest's exact bytes, then reads it: only an add-on manifest for the
/// claimer, naming exactly its program.
pub fn verify_manifest(bytes: &[u8], sig_b64: &str, key: &[u8; 32]) -> Result<Manifest, String> {
    let vk = ed25519_dalek::VerifyingKey::from_bytes(key).map_err(|e| format!("bad key: {e}"))?;
    let sig = base64::engine::general_purpose::STANDARD.decode(sig_b64.trim()).map_err(|e| format!("bad signature encoding: {e}"))?;
    let sig = ed25519_dalek::Signature::try_from(&sig[..]).map_err(|e| format!("bad signature: {e}"))?;
    vk.verify_strict(bytes, &sig).map_err(|_| "signature does not match".to_string())?;
    let m: Value = serde_json::from_slice(bytes).map_err(|e| format!("bad manifest: {e}"))?;
    let files = m["files"].as_object().ok_or("manifest without files")?;
    if m["addon"] != json!("claimer") || files.len() != 1 {
        return Err("not the claimer's manifest".into());
    }
    let f = &files.get(EXE).ok_or("manifest doesn't name the claimer")?;
    let (Some(version), Some(sha256), Some(size)) = (m["version"].as_str(), f["sha256"].as_str(), f["size"].as_u64()) else {
        return Err("incomplete manifest".into());
    };
    if version.is_empty() || version.len() > 40 || sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("odd manifest".into());
    }
    Ok(Manifest { version: version.into(), sha256: sha256.to_ascii_lowercase(), size })
}

fn key() -> Result<[u8; 32], String> {
    crate::update::release_key().ok_or_else(|| "no release key in this build".to_string())
}

fn check_program(bytes: &[u8], m: &Manifest) -> Result<(), String> {
    if bytes.len() as u64 != m.size || crate::update::sha256_hex(bytes) != m.sha256 {
        return Err("the program doesn't match its signed manifest".into());
    }
    Ok(())
}

/// The installed add-on, verified now: its manifest (signature) and program (size, SHA-256).
fn installed(state: &State) -> Result<Manifest, String> {
    let d = dir(state);
    let bytes = std::fs::read(d.join(MANIFEST)).map_err(|_| "not downloaded".to_string())?;
    let sig = std::fs::read_to_string(d.join(format!("{MANIFEST}.sig"))).map_err(|_| "not downloaded".to_string())?;
    let m = verify_manifest(&bytes, &sig, &key()?)?;
    check_program(&std::fs::read(d.join(EXE)).map_err(|_| "program missing".to_string())?, &m)?;
    Ok(m)
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).http_status_as_error(false).build().into();
    let mut r = agent.get(url).header("User-Agent", &format!("weener/{}", crate::version_label())).call().map_err(|e| format!("couldn't reach weener's server: {e}"))?;
    if r.status() != 200 {
        return Err(format!("weener's server answered HTTP {}", r.status().as_u16()));
    }
    r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| format!("download failed: {e}"))
}

/// The server's current manifest, verified (not the program).
fn latest() -> Result<(Vec<u8>, String, Manifest), String> {
    let bytes = get(&format!("{SERVER}{MANIFEST}"), 64 * 1024)?;
    let sig = String::from_utf8(get(&format!("{SERVER}{MANIFEST}.sig"), 4096)?).map_err(|_| "bad signature file".to_string())?;
    let m = verify_manifest(&bytes, &sig, &key()?)?;
    Ok((bytes, sig, m))
}

/// Downloads and installs the server's version (the program first, then the manifest that vouches for
/// it); nothing is written unless everything checks out.
fn download(state: &State, bytes: &[u8], sig: &str, m: &Manifest) -> Result<(), String> {
    let program = get(&format!("{SERVER}{EXE}"), 64 * 1024 * 1024)?;
    check_program(&program, m)?;
    let d = dir(state);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let tmp = d.join(format!("{EXE}.new"));
    std::fs::write(&tmp, &program).map_err(|e| format!("couldn't save the add-on: {e}"))?;
    std::fs::rename(&tmp, d.join(EXE)).map_err(|e| format!("couldn't save the add-on: {e}"))?;
    crate::sys::write_atomic(d.join(MANIFEST), bytes).map_err(|e| e.to_string())?;
    crate::sys::write_atomic(d.join(format!("{MANIFEST}.sig")), sig).map_err(|e| e.to_string())?;
    log(&format!("free games: claimer add-on {} downloaded and checked", m.version));
    Ok(())
}

// ---- the supervisor ----

static STOP: AtomicBool = AtomicBool::new(false);

/// Runs the add-on while the person has it turned on: downloads it when missing, checks for a newer
/// version every 6 hours, restarts it after a crash (not more than a few times an hour).
pub fn start(state: Arc<State>) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let mut last_update_check: Option<Instant> = None;
        let mut crashes: Vec<Instant> = vec![];
        loop {
            if !opted_in(&freegames::settings(&state)) {
                if STATUS.lock().unwrap_or_else(|e| e.into_inner()).state != "off" {
                    set_status(&state, "off", None, None);
                }
                sleep_or_wake(Duration::from_secs(60));
                continue;
            }
            // the installed copy, or the server's when there is none or a check is due
            let have = installed(&state);
            let due = last_update_check.is_none_or(|t| t.elapsed() > UPDATE_EVERY);
            if have.is_err() || due {
                if have.is_err() {
                    set_status(&state, "downloading", None, None);
                }
                last_update_check = Some(Instant::now());
                match latest() {
                    Ok((bytes, sig, m)) => {
                        let current = have.as_ref().ok().map(|h| h.version.clone());
                        if have.is_err() || current.as_deref().is_some_and(|c| crate::update::newer(&m.version, c)) {
                            if let Err(e) = download(&state, &bytes, &sig, &m) {
                                log(&format!("free games: couldn't get the claimer add-on: {e}"));
                            }
                        }
                    }
                    Err(e) => log(&format!("free games: couldn't check the claimer add-on: {e}")),
                }
            }
            let m = match installed(&state) {
                Ok(m) => m,
                Err(e) => {
                    log(&format!("free games: claimer add-on not usable: {e}"));
                    set_status(&state, "error", None, Some(e));
                    last_update_check = None;
                    sleep_or_wake(Duration::from_secs(10 * 60));
                    continue;
                }
            };
            crashes.retain(|t| t.elapsed() < Duration::from_secs(3600));
            if crashes.len() >= 4 {
                set_status(&state, "error", Some(m.version.clone()), Some(crate::msg::err("addonStopped", json!({}), "the add-on stopped several times; trying again later")));
                sleep_or_wake(Duration::from_secs(30 * 60));
                crashes.clear();
                continue;
            }
            set_status(&state, "starting", Some(m.version.clone()), None);
            let started = Instant::now();
            let ended = run_once(&state, &m);
            match ended {
                Ended::Stopped => {}
                Ended::Exited(why) => {
                    log(&format!("free games: claimer add-on ended: {why}"));
                    if started.elapsed() < Duration::from_secs(600) {
                        crashes.push(Instant::now());
                    }
                    set_status(&state, "starting", None, None);
                    sleep_or_wake(Duration::from_secs(30));
                }
                Ended::Failed(e) => {
                    log(&format!("free games: claimer add-on couldn't start: {e}"));
                    crashes.push(Instant::now());
                    set_status(&state, "error", None, Some(e));
                    sleep_or_wake(Duration::from_secs(120));
                }
            }
            // an update check due while it ran: the loop above downloads, this restarts it
        }
    });
}

enum Ended {
    /// Turned off, or a newer version to start.
    Stopped,
    Exited(String),
    Failed(String),
}

fn spawn(state: &State, m: &Manifest) -> Result<Child, String> {
    let exe = dir(state).join(EXE);
    // checked once more right before it starts
    check_program(&std::fs::read(&exe).map_err(|e| e.to_string())?, m)?;
    let mut cmd = Command::new(&exe);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir(dir(state));
    crate::sys::hide_window(&mut cmd);
    cmd.spawn().map_err(|e| e.to_string())
}

/// Runs the add-on until it exits, the person turns it off, or 6 hours pass (an update check).
fn run_once(state: &Arc<State>, m: &Manifest) -> Ended {
    let mut child = match spawn(state, m) {
        Ok(c) => c,
        Err(e) => return Ended::Failed(e),
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Ended::Failed("no pipes".into());
    };
    let to_addon = Arc::new(Mutex::new(stdin));
    *TO_ADDON.lock().unwrap_or_else(|e| e.into_inner()) = Some(to_addon.clone());
    let (tx, rx) = channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if line.len() > 256 * 1024 {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    set_status(state, "running", Some(m.version.clone()), None);
    log(&format!("free games: claimer add-on {} running", m.version));
    STOP.store(false, Ordering::SeqCst);
    let begun = Instant::now();
    let mut session: Option<freegames::AccountSession> = None;
    let ended = loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(req) => {
                let id = req["id"].clone();
                let reply = match handle(state, &req, &mut session) {
                    Ok(v) => json!({ "id": id, "result": v }),
                    Err(e) => json!({ "id": id, "error": e }),
                };
                if write_line(&to_addon, &reply).is_err() {
                    break Ended::Exited("its input closed".into());
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Ended::Exited(child.try_wait().ok().flatten().map(|s| s.to_string()).unwrap_or_else(|| "its output closed".into())),
        }
        // an account switch or sign-in waits for the session: it goes back at once
        if freegames::aborted() {
            session = None;
        }
        if STOP.swap(false, Ordering::SeqCst) || !opted_in(&freegames::settings(state)) {
            break Ended::Stopped;
        }
        if begun.elapsed() > UPDATE_EVERY {
            break Ended::Stopped;
        }
    };
    drop(session);
    *TO_ADDON.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = child.kill();
    let _ = child.wait();
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if matches!(ended, Ended::Stopped) {
        log("free games: claimer add-on stopped");
    }
    ended
}

fn str_param<'a>(p: &'a Value, k: &str) -> Result<&'a str, String> {
    p[k].as_str().ok_or_else(|| format!("{k} missing"))
}

/// One request from the add-on.
fn handle(state: &Arc<State>, req: &Value, session: &mut Option<freegames::AccountSession>) -> Result<Value, String> {
    let p = &req["params"];
    match req["method"].as_str().unwrap_or("") {
        "hello" => Ok(json!({ "weener": crate::version_label(), "api": API })),
        "list" => Ok(freegames::list().unwrap_or(Value::Null)),
        // what to claim for: switches, accounts (with when each one's store sign-in was kept), results
        "config" => {
            let s = freegames::settings(state);
            let off = |id: &str| s["freeGamesOff"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(id)));
            let nicknames = crate::accounts::nicknames(&state.data_dir);
            let accounts: Vec<Value> = {
                let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                a.list
                    .iter()
                    .map(|x| {
                        let at = std::fs::metadata(a.config_dir(&x.id).join("web-session.json")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                        json!({ "id": x.id, "name": crate::accounts::shown_name(&nicknames, &x.id, &x.display_name), "active": x.active, "on": !off(&x.id), "sessionAt": at })
                    })
                    .collect()
            };
            Ok(json!({ "on": opted_in(&s), "steamOn": s["freeGamesSteam"] != json!(false), "accounts": accounts, "results": freegames::read_results(state), "signIn": freegames::SIGN_IN }))
        }
        "busy" => Ok(json!(freegames::busy_reason(state))),
        "progress" => {
            let mut v = json!({});
            for k in ["running", "doing", "waiting", "lastCheck", "nextCheck"] {
                let x = &p[k];
                let ok = x.is_null() || x.is_boolean() || x.is_u64() || x.as_str().is_some_and(|s| s.len() < 200);
                v[k] = if ok { x.clone() } else { Value::Null };
            }
            *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            state.emit("free.changed", freegames::status(state));
            Ok(json!(true))
        }
        "record" => {
            freegames::record(state, str_param(p, "store")?, str_param(p, "who")?, str_param(p, "key")?, p["title"].as_str().unwrap_or(""), str_param(p, "state")?, p["detail"].as_str().unwrap_or(""), p)?;
            Ok(json!(true))
        }
        // an Epic account's store session in Steam's browser until sessionEnd (or a pause)
        "session" => {
            *session = None;
            match freegames::account_session(state, str_param(p, "id")?) {
                Ok(s) => {
                    *session = Some(s);
                    Ok(json!(true))
                }
                Err(SessionError::Busy) => Err("busy".into()),
                Err(SessionError::NoSession) => Err("noSession".into()),
                Err(SessionError::Aborted) => Err("aborted".into()),
            }
        }
        "sessionEnd" => {
            *session = None;
            Ok(json!(true))
        }
        // a step script on a store page in the invisible view: Epic's store only with an account's
        // session in, Steam's store any time
        "drive" => {
            let url = str_param(p, "url")?;
            let epic = url.starts_with("https://store.epicgames.com/");
            if !drive_url_allowed(url) {
                return Err("only the store pages the claim flows use".into());
            }
            if epic && session.is_none() {
                return Err("no account session".into());
            }
            if freegames::aborted() {
                return Ok(json!({ "kind": "aborted", "final": true }));
            }
            let name = if p["name"] == json!("check") { "free-check" } else { "free-claim" };
            let limit = Duration::from_secs(p["limit"].as_u64().unwrap_or(60).clamp(5, 180));
            Ok(freegames::drive_page(state, name, url, str_param(p, "step")?, limit))
        }
        // Epic's quick purchase with the account's launcher login (the token stays here)
        "quickPurchase" => Ok(json!({ "status": freegames::quick_purchase(state, str_param(p, "id")?, str_param(p, "namespace")?, str_param(p, "offerId")?)? })),
        // a pause that ends early when an account switch needs the session (false then)
        "nap" => Ok(json!(freegames::nap(p["secs"].as_u64().unwrap_or(1).min(600)))),
        "log" => {
            let t: String = str_param(p, "text")?.chars().filter(|c| !c.is_control()).take(300).collect();
            log(&format!("free games: {t}"));
            Ok(json!(true))
        }
        "refreshLibrary" => {
            crate::rpc::refresh_library_async(state.clone());
            Ok(json!(true))
        }
        m => Err(format!("unknown request {m}")),
    }
}

/// The pages the add-on's step scripts may be opened on: Epic's store, and of Steam's store only the pages
/// the claim flows use (a game's page, the owned lists, the free-license form). This limits which page is
/// opened, not what a script does there: a script on one of these pages runs with Steam's store cookies and
/// can still fetch other store paths from the same origin. The signature on the add-on is what covers that
/// (review 2026-12-15, 1.7).
fn drive_url_allowed(url: &str) -> bool {
    if url.len() > 600 || url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '@') {
        return false;
    }
    if url.starts_with("https://store.epicgames.com/") {
        return true;
    }
    url.strip_prefix("https://store.steampowered.com/").is_some_and(|rest| ["app/", "dynamicstore/userdata/", "freelicense/"].iter().any(|p| rest.starts_with(p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;

    fn signed(v: &Value, k: &ed25519_dalek::SigningKey) -> (Vec<u8>, String) {
        let bytes = v.to_string().into_bytes();
        let sig = base64::engine::general_purpose::STANDARD.encode(k.sign(&bytes).to_bytes());
        (bytes, sig)
    }

    #[test]
    fn the_add_on_may_drive_only_known_store_pages() {
        assert!(drive_url_allowed("https://store.epicgames.com/en-US/p/some-game?lang=en-US"));
        assert!(drive_url_allowed("https://store.epicgames.com/purchase?offers=1-ns-offer"));
        assert!(drive_url_allowed("https://store.steampowered.com/app/1234/?l=english"));
        assert!(drive_url_allowed("https://store.steampowered.com/dynamicstore/userdata/"));
        assert!(drive_url_allowed("https://store.steampowered.com/freelicense/addfreelicense/"));
        // other Steam store paths (account, cart, login) stay out of reach
        assert!(!drive_url_allowed("https://store.steampowered.com/account/"));
        assert!(!drive_url_allowed("https://store.steampowered.com/cart/"));
        assert!(!drive_url_allowed("https://store.steampowered.com/"));
        assert!(!drive_url_allowed("https://store.steampowered.com.evil.com/app/1/"));
        assert!(!drive_url_allowed("https://store.steampowered.com/app/1/\\@evil.com"));
        assert!(!drive_url_allowed("http://store.epicgames.com/x"));
        assert!(!drive_url_allowed("https://evil.com/https://store.epicgames.com/"));
    }

    #[test]
    fn checks_the_claimer_manifest() {
        let k = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let pk = k.verifying_key().to_bytes();
        let good = json!({ "addon": "claimer", "version": "1.0.0", "files": { EXE: { "sha256": "a".repeat(64), "size": 3 } } });
        let (b, s) = signed(&good, &k);
        let m = verify_manifest(&b, &s, &pk).unwrap();
        assert_eq!(m.version, "1.0.0");
        assert!(check_program(b"abc", &m).is_err());
        let real = Manifest { version: "1".into(), sha256: crate::update::sha256_hex(b"abc"), size: 3 };
        assert!(check_program(b"abc", &real).is_ok());
        // changed bytes, another key, a weener update manifest, an extra file
        let mut t = b.clone();
        t[5] ^= 1;
        assert!(verify_manifest(&t, &s, &pk).is_err());
        let other = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let (b2, s2) = signed(&good, &other);
        assert!(verify_manifest(&b2, &s2, &pk).is_err());
        let update = json!({ "version": "0.11.0", "files": { "epicd.exe": { "sha256": "a".repeat(64), "size": 3 } } });
        let (b3, s3) = signed(&update, &k);
        assert!(verify_manifest(&b3, &s3, &pk).is_err());
        let extra = json!({ "addon": "claimer", "version": "1", "files": { EXE: { "sha256": "a".repeat(64), "size": 3 }, "epicd.exe": { "sha256": "a".repeat(64), "size": 3 } } });
        let (b4, s4) = signed(&extra, &k);
        assert!(verify_manifest(&b4, &s4, &pk).is_err());
    }
}
