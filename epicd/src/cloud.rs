//! Epic cloud-save state for Steam's cloud status, like Steam Cloud (user, 2026-12-11: "steam cloud
//! status said unknown in some games … parity with an actual steam game synced and not").
//!
//! Each game's record is `data\cloud\<AppName>.json`: `{ lastSync, direction, ok, message, state,
//! syncedAt, conflict }`. `epicd launch` writes it after each sync (down before a session, up after
//! it); the check here writes it for games weener hasn't synced yet and keeps it current: legendary
//! compares the local save folder with Epic's newest cloud save without moving anything
//! (`sync-saves --skip-upload --skip-download`). `state`: "synced" (Steam's Up to date), "outofsync"
//! (one side is newer: Steam's Out of sync), "conflict" (both sides changed since the last sync:
//! Steam's Conflict, status 9, and its Cloud Conflict dialog), "unknown" (legendary can't work out the
//! save folder). A failed sync stays failed until a check finds both sides equal or a sync works,
//! like Steam's Sync failed.
//!
//! Conflicts (user, 2026-12-15: "the cloud save conflict dialog"): legendary alone moves whichever
//! side is newer (`check_savegame_state`: the newest mtime of any file under the save folder against
//! the cloud save's date, which is the uploader's newest file mtime written into the manifest's name;
//! under 60 s apart = same; `download_saves` sets every file's mtime to that date and
//! `--force-download` first deletes the folder's matching files), so a save changed on both sides was
//! overwritten silently. weener never lets it decide that: every sync first looks (both skip flags),
//! then moves a side only when the other did not change since `base` (the folder's newest mtime right
//! after the last sync that left both equal; the cloud save has that date then); with both changed,
//! nothing moves and `conflict: { local, cloud }` (Unix seconds) feeds Steam's dialog. `decide` is the rule.
//!
//! `--accept-path`: legendary runs with `-y`, which skips any game whose save folder isn't set yet;
//! this lets it set the folder it computes from the game's metadata (as the Epic launcher does).
//! Without it every sync of such a game was skipped while recorded as done.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::legendary::Legendary;
use crate::log;
use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    Synced,
    OutOfSync,
    /// Both the local saves and Epic's cloud save changed since the last sync: the person decides
    /// (Steam's Cloud Conflict dialog, status 9).
    Conflict,
    Unknown,
}

impl Found {
    fn name(self) -> &'static str {
        match self {
            Found::Synced => "synced",
            Found::OutOfSync => "outofsync",
            Found::Conflict => "conflict",
            Found::Unknown => "unknown",
        }
    }
}

/// Which side legendary says is newer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Newer {
    Local,
    Cloud,
}

/// What legendary's `sync-saves` log says about one game it checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub app: String,
    pub found: Found,
    pub newer: Option<Newer>,
    /// The local save folder's newest file / Epic's cloud save, Unix seconds (UTC); None = "N/A".
    pub local: Option<i64>,
    pub cloud: Option<i64>,
    /// legendary printed both dates (it does only when one side is newer).
    pub dates: bool,
}

/// "2026-12-09 04:04:37" (legendary's UTC date) -> Unix seconds; "N/A" -> None.
fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    let (d, t) = s.split_once(' ')?;
    crate::rpc::iso_to_unix(&format!("{d}T{t}Z"))
}

/// What legendary's `sync-saves` log says about each game it checked.
pub fn parse_checks(stderr: &str) -> Vec<Check> {
    let mut out: Vec<Check> = Vec::new();
    let mut date_lines: Vec<u8> = Vec::new();
    for line in stderr.lines() {
        let l = line.trim();
        // [cli] INFO: Checking "Astro Duel 2" (e3c0d11648554383b33da58d075fd101)
        if let Some(rest) = l.split("INFO: Checking \"").nth(1) {
            if let Some(app) = rest.rsplit_once(" (").map(|(_, a)| a.trim_end_matches(')').to_string()) {
                out.push(Check { app, found: Found::Unknown, newer: None, local: None, cloud: None, dates: false });
                date_lines.push(0);
            }
            continue;
        }
        let (Some(cur), Some(dl)) = (out.last_mut(), date_lines.last_mut()) else { continue };
        if l.contains("is up to date") || l.contains("No cloud or local savegame found") {
            cur.found = Found::Synced;
        } else if l.contains("\" is newer") {
            cur.found = Found::OutOfSync;
            cur.newer = if l.contains("INFO: Local save for") { Some(Newer::Local) } else { Some(Newer::Cloud) };
        } else if let Some(v) = l.split("- Cloud save date:").nth(1) {
            cur.cloud = parse_date(v);
            *dl += 1;
        } else if let Some(v) = l.split("- Local save date:").nth(1) {
            cur.local = parse_date(v);
            *dl += 1;
        }
        cur.dates = *dl >= 2;
    }
    out
}

/// What legendary's `sync-saves` log says about each game it checked (without the dates).
pub fn parse(stderr: &str) -> Vec<(String, Found)> {
    parse_checks(stderr).into_iter().map(|c| (c.app, c.found)).collect()
}

/// legendary's own slack: newest-file times under a minute apart are the same save.
pub const SAME_AGE: i64 = 60;
/// A side's date after a sync is known to a few seconds (file systems round times).
const LOCAL_SLACK: i64 = 5;
/// The cloud save's date after a sync is the folder's newest mtime within legendary's own minute.
const CLOUD_SLACK: i64 = SAME_AGE + 5;
/// Records from before `base`: the time of a sync, with a wide margin.
const SINCE_SLACK: i64 = 120;

/// What both sides looked like when they were last equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Baseline {
    /// weener never synced this game.
    None,
    /// Only the time of the last good sync is known (records from before `base`).
    Since(i64),
    /// The save folder's newest mtime right after the last sync (the cloud save has that date).
    At(i64),
}

/// What to do about one game's saves.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Both sides are the same (or neither has saves).
    Same,
    /// legendary can't work out the save folder (it skips the game).
    Unknown,
    /// Only the cloud save changed since the last sync: download it.
    Download,
    /// Only the local saves changed (or the cloud has none): upload them.
    Upload,
    /// Both changed since the last sync (or, with no sync on record, both exist and differ): the
    /// person picks. (local, cloud) times, Unix seconds.
    Conflict(Option<i64>, Option<i64>),
}

impl Plan {
    pub fn found(&self) -> Found {
        match self {
            Plan::Same => Found::Synced,
            Plan::Unknown => Found::Unknown,
            Plan::Download | Plan::Upload => Found::OutOfSync,
            Plan::Conflict(..) => Found::Conflict,
        }
    }
}

/// The decision, from legendary's check, what both sides looked like at the last sync and the save
/// folder's newest mtime now (`local_now`, read here; legendary's printed local date is skewed by an
/// hour when a daylight-saving change lies between the file and now). legendary alone moves whichever
/// side is newer, which overwrites a save that changed on the other side too; this never lets it
/// decide a conflict.
pub fn decide(c: &Check, base: Baseline, local_now: Option<i64>) -> Plan {
    match c.found {
        Found::Synced => Plan::Same,
        Found::Unknown => Plan::Unknown,
        Found::OutOfSync | Found::Conflict => {
            // legendary says a side is newer but its dates can't be read: don't guess
            let Some(newer) = c.newer.filter(|_| c.dates) else { return Plan::Conflict(c.local, c.cloud) };
            match (c.local, c.cloud) {
                (None, None) => Plan::Conflict(None, None),
                (None, Some(_)) => Plan::Download,
                (Some(_), None) => Plan::Upload,
                (Some(printed), Some(cl)) => {
                    let l = local_now.unwrap_or(printed);
                    let (lc, cc) = match base {
                        Baseline::None => (true, true),
                        Baseline::Since(s) => (l > s + SINCE_SLACK, cl > s + SINCE_SLACK),
                        Baseline::At(b) => ((l - b).abs() > LOCAL_SLACK, (cl - b).abs() > CLOUD_SLACK),
                    };
                    // the side that changed since the last equal sync wins, whatever legendary
                    // thinks is newer (a clock skew or a restored older save must not be overwritten)
                    if lc && cc {
                        Plan::Conflict(Some(l), Some(cl))
                    } else if lc {
                        Plan::Upload
                    } else if cc {
                        Plan::Download
                    } else if newer == Newer::Local {
                        Plan::Upload
                    } else {
                        Plan::Download
                    }
                }
            }
        }
    }
}

/// The newest mtime of any file under the game's save folder (Unix seconds), as legendary's
/// `check_savegame_state` walks it; None when the folder isn't set or has no files.
pub fn local_newest(cfg: &Path, app: &str) -> Option<i64> {
    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let dir = installed[app]["save_path"].as_str().filter(|p| !p.is_empty())?;
    newest_mtime(Path::new(dir))
}

fn newest_mtime(dir: &Path) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else if let Some(m) = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()) {
                best = best.max(Some(m.as_secs() as i64));
            }
        }
    }
    best
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn record_path(data: &Path, app: &str) -> PathBuf {
    data.join("cloud").join(format!("{}.json", crate::launch::file_name(app)))
}

fn read_record(data: &Path, app: &str) -> Value {
    std::fs::read_to_string(record_path(data, app)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

/// When weener last finished a sync that left both sides equal (Unix seconds). Records from before
/// this field: the time of a successful sync that found the game in sync.
pub fn synced_at(data: &Path, app: &str) -> Option<i64> {
    synced_at_of(&read_record(data, app))
}

/// What both sides looked like at the last sync that left them equal.
pub fn baseline(data: &Path, app: &str) -> Baseline {
    let r = read_record(data, app);
    if let Some(b) = r["base"].as_i64() {
        return Baseline::At(b);
    }
    synced_at_of(&r).map_or(Baseline::None, Baseline::Since)
}

/// Remembers the save folder's newest mtime now as what both sides look like (a sync just left them equal).
fn store_base(data: &Path, cfg: &Path, app: &str) {
    let Some(b) = local_newest(cfg, app) else { return };
    let mut r = read_record(data, app);
    if !r.is_object() {
        r = json!({});
    }
    r["base"] = json!(b);
    write_record(data, app, r);
}

fn synced_at_of(r: &Value) -> Option<i64> {
    if let Some(s) = r["syncedAt"].as_i64() {
        return Some(s);
    }
    let legacy = r["ok"] == json!(true) && matches!(r["direction"].as_str(), Some("up" | "down" | "both")) && matches!(r["state"].as_str(), None | Some("synced"));
    legacy.then(|| r["lastSync"].as_i64()).flatten()
}

fn write_record(data: &Path, app: &str, rec: Value) {
    let _ = std::fs::create_dir_all(data.join("cloud"));
    let _ = crate::sys::write_atomic(record_path(data, app), rec.to_string());
}

/// `{ conflict: { local, cloud } }` for a conflict record (what Steam's dialog shows), else nothing.
fn conflict_json(found: Found, sides: Option<(Option<i64>, Option<i64>)>) -> Value {
    match (found, sides) {
        (Found::Conflict, Some((l, c))) => json!({ "local": l, "cloud": c }),
        _ => Value::Null,
    }
}

/// Writes the record of a sync weener ran (launch, or Steam's Retry). `syncedAt` moves only when the
/// sync left both sides equal.
pub fn record_sync(data: &Path, app: &str, direction: &str, ok: bool, message: &str, found: Found) {
    record_sync_with(data, app, direction, ok, message, found, None);
}

pub fn record_sync_with(data: &Path, app: &str, direction: &str, ok: bool, message: &str, found: Found, sides: Option<(Option<i64>, Option<i64>)>) {
    let old = read_record(data, app);
    let synced = if ok && found == Found::Synced { Some(now() as i64) } else { synced_at_of(&old) };
    let mut rec = json!({ "lastSync": now(), "direction": direction, "ok": ok, "message": message, "state": found.name() });
    if let Some(s) = synced {
        rec["syncedAt"] = json!(s);
    }
    if let Some(b) = old["base"].as_i64() {
        rec["base"] = json!(b);
    }
    let c = conflict_json(found, sides);
    if !c.is_null() {
        rec["conflict"] = c;
    }
    write_record(data, app, rec);
}

/// Writes what a check found. A failure already recorded stays until both sides are equal (or in
/// conflict, which the person can act on).
fn record_check(data: &Path, app: &str, found: Found, sides: Option<(Option<i64>, Option<i64>)>) -> bool {
    let old = read_record(data, app);
    if old["ok"] == json!(false) && found != Found::Synced && found != Found::Conflict {
        return false;
    }
    let conflict = conflict_json(found, sides);
    if old["state"].as_str() == Some(found.name()) && old["ok"] != json!(false) && old["conflict"] == conflict {
        return false;
    }
    let mut rec = json!({
        "lastSync": old["lastSync"].as_u64().unwrap_or_else(now),
        "direction": old["direction"].as_str().unwrap_or("check"),
        "ok": true,
        "message": "",
        "state": found.name(),
    });
    if let Some(s) = synced_at_of(&old) {
        rec["syncedAt"] = json!(s);
    }
    if let Some(b) = old["base"].as_i64() {
        rec["base"] = json!(b);
    }
    if !conflict.is_null() {
        rec["conflict"] = conflict;
    }
    write_record(data, app, rec);
    true
}

/// A game's recorded conflict, for Steam's dialog: `{ local, cloud }` Unix seconds, 0 = unknown.
pub fn conflict_times(data: &Path, app: &str) -> Value {
    let r = read_record(data, app);
    json!({ "local": r["conflict"]["local"].as_i64().unwrap_or(0), "cloud": r["conflict"]["cloud"].as_i64().unwrap_or(0) })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// Before a session: only newer cloud saves come down.
    Down,
    /// After a session: only newer local saves go up.
    Up,
    /// Steam's Retry: either way.
    Both,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The saves are as equal as this mode can make them (Synced), or what is left to do (OutOfSync).
    Done(Found),
    /// Both sides changed since the last sync: nothing was moved; the person decides (local, cloud).
    Conflict(Option<i64>, Option<i64>),
    Failed(String),
}

/// Records a sync's outcome the way Steam shows it (cloud status).
pub fn record_outcome(data: &Path, app: &str, direction: &str, o: &Outcome) {
    match o {
        Outcome::Done(f) => record_sync(data, app, direction, true, "", *f),
        Outcome::Conflict(l, c) => record_sync_with(data, app, direction, true, "", Found::Conflict, Some((*l, *c))),
        Outcome::Failed(m) => record_sync(data, app, direction, false, m, Found::Unknown),
    }
}

/// `sync-saves` with the account's tries: once when Epic was just found unreachable (a launch that
/// can't sync anyway shouldn't wait over a minute; review 2026-12-15 R12).
fn run_saves(legendary: &Legendary, cfg: &Path, args: &[&str]) -> Result<crate::legendary::Output, String> {
    if crate::legendary::network_down() {
        legendary.run_no_retry(cfg, args)
    } else {
        legendary.run(cfg, args)
    }
}

fn transfer(legendary: &Legendary, cfg: &Path, args: &[&str]) -> Outcome {
    match run_saves(legendary, cfg, args) {
        Ok(o) if o.ok => Outcome::Done(Found::Synced),
        Ok(o) => Outcome::Failed(crate::legendary::last_error(&o.stderr)),
        Err(e) => Outcome::Failed(e),
    }
}

/// The date in a cloud save's manifest name (`…/manifests/2026.12.16-12.30.05.manifest`), Unix seconds
/// read as UTC, as legendary names them.
pub fn manifest_date(name: &str) -> Option<i64> {
    let base = name.rsplit('/').next()?.strip_suffix(".manifest")?;
    let (date, time) = base.split_once('-')?;
    let iso = format!("{}T{}Z", date.replace('.', "-"), time.replace('.', ":"));
    crate::rpc::iso_to_unix(&iso)
}

/// The newest cloud save of a game, straight from Epic's save service with the account's sign-in (one
/// request; legendary's own check takes seconds to start and sign in): Ok(None) = no cloud save. Errors
/// (no sign-in, an expired one, Epic not answering) fall back to legendary's check.
fn cloud_newest(cfg: &Path, app: &str) -> Result<Option<i64>, String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no sign-in")?;
    let (id, token) = (user["account_id"].as_str().ok_or("no account id")?, user["access_token"].as_str().ok_or("no token")?);
    if user["expires_at"].as_str().and_then(crate::eos::chrono_left).is_none_or(|left| left < 120) {
        return Err("sign-in expiring".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(8))).build().into();
    let url = format!("https://datastorage-public-service-liveegs.live.use1a.on.epicgames.com/api/v1/access/egstore/savesync/{id}/{app}/manifests/");
    let mut res = agent.get(&url).header("Authorization", &format!("bearer {token}")).call().map_err(|e| e.to_string())?;
    let body: Value = serde_json::from_str(&res.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let files = body["files"].as_object().ok_or("no file list")?;
    Ok(files.keys().filter_map(|k| manifest_date(k)).max())
}

/// What the quick check found before legendary is asked (user, 2026-12-16: "syncing cloud takes way too
/// long too, can you make it only sync when it detects changes?").
#[derive(Debug, PartialEq)]
pub enum Quick {
    /// Neither side changed since the last sync that left them equal: nothing to do.
    Unchanged,
    /// Only the local saves changed and the cloud is still the last synced one: upload straight away.
    UploadOnly,
    /// Anything else (no record, the cloud changed, a check failed): legendary's full check.
    Full,
}

/// The rule, from the record (`base`), the save folder's newest time now and Epic's newest cloud save
/// (asked only when it matters). Pure, unit-tested.
pub fn quick_rule(base: Baseline, local: Option<i64>, mode: Mode, cloud: &dyn Fn() -> Result<Option<i64>, String>) -> Quick {
    let Baseline::At(b) = base else { return Quick::Full };
    let Some(l) = local else { return Quick::Full };
    let local_same = (l - b).abs() <= LOCAL_SLACK;
    // after a session with nothing written: nothing to upload, and the cloud can wait for the next look
    if mode == Mode::Up && local_same {
        return Quick::Unchanged;
    }
    let cloud_same = matches!(cloud(), Ok(Some(c)) if (c - b).abs() <= CLOUD_SLACK);
    match (local_same, cloud_same) {
        (true, true) => Quick::Unchanged,
        (false, true) if mode != Mode::Down => Quick::UploadOnly,
        _ => Quick::Full,
    }
}

/// Looks at one game's saves (legendary moves nothing: both skip flags) and moves them only where
/// one side alone changed. A conflict moves nothing and is reported. `--accept-path`: legendary runs
/// with `-y`, which skips any game whose save folder isn't set yet; this lets it set the folder it
/// computes from the game's metadata, as the Epic launcher does.
pub fn sync(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, mode: Mode) -> Outcome {
    // Only when something changed: the record and Epic's newest cloud save tell first (seconds saved at
    // every launch and exit); legendary runs only to move a save or when that can't be told.
    match quick_rule(baseline(data, app), local_newest(cfg, app), mode, &|| cloud_newest(cfg, app)) {
        Quick::Unchanged => {
            log(&format!("cloud saves for {app}: unchanged since the last sync"));
            return Outcome::Done(Found::Synced);
        }
        Quick::UploadOnly => {
            let o = transfer(legendary, cfg, &["sync-saves", "--skip-download", "--accept-path", app]);
            if o == Outcome::Done(Found::Synced) {
                store_base(data, cfg, app);
            }
            return o;
        }
        Quick::Full => {}
    }
    let o = match run_saves(legendary, cfg, &["sync-saves", "--skip-upload", "--skip-download", "--accept-path", app]) {
        Ok(o) if o.ok => o,
        Ok(o) => return Outcome::Failed(crate::legendary::last_error(&o.stderr)),
        Err(e) => return Outcome::Failed(e),
    };
    // a game legendary didn't check (no cloud saves for it) has nothing to sync
    let Some(check) = parse_checks(&o.stderr).into_iter().find(|c| c.app == app) else { return Outcome::Done(Found::Synced) };
    let after = |o: Outcome| {
        if o == Outcome::Done(Found::Synced) {
            store_base(data, cfg, app);
        }
        o
    };
    match decide(&check, baseline(data, app), local_newest(cfg, app)) {
        Plan::Same => after(Outcome::Done(Found::Synced)),
        Plan::Unknown => Outcome::Done(Found::Unknown),
        Plan::Conflict(l, c) => Outcome::Conflict(l, c),
        Plan::Upload if mode == Mode::Down => Outcome::Done(Found::OutOfSync),
        Plan::Download if mode == Mode::Up => Outcome::Done(Found::OutOfSync),
        Plan::Upload => after(transfer(legendary, cfg, &["sync-saves", "--skip-download", "--accept-path", app])),
        Plan::Download => after(transfer(legendary, cfg, &["sync-saves", "--skip-upload", "--accept-path", app])),
    }
}

/// The person's answer to a conflict (Steam's dialog): keep the local saves (they go up) or the
/// cloud save (it comes down), whichever is older.
pub fn resolve(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, keep_local: bool) -> Outcome {
    let o = if keep_local {
        transfer(legendary, cfg, &["sync-saves", "--skip-download", "--force-upload", "--accept-path", app])
    } else {
        transfer(legendary, cfg, &["sync-saves", "--skip-upload", "--force-download", "--accept-path", app])
    };
    if o == Outcome::Done(Found::Synced) {
        store_base(data, cfg, app);
    }
    o
}


/// Whether legendary is free to touch the accounts' install lists (no game session syncing or
/// running, no job running): a check sets save folders under legendary's lock.
fn quiet(state: &State) -> bool {
    !crate::eos::game_running(state) && !state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().any(|j| j.state == "running")
}

/// Account folders with installed games.
fn account_configs(state: &State) -> Vec<PathBuf> {
    let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
    a.list.iter().map(|x| a.config_dir(&x.id)).filter(|d| d.join("installed.json").exists()).collect()
}

/// Installed games with Epic cloud saves, from weener's library.
fn cloud_games(state: &State) -> Vec<String> {
    let lib: Value = std::fs::read_to_string(state.library_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["cloudSaves"].as_bool() == Some(true) && g["installed"].is_object())
        .filter_map(|g| g["appName"].as_str().map(str::to_string))
        .collect()
}

static CHECKING: AtomicBool = AtomicBool::new(false);
static LAST_CHECK: AtomicU64 = AtomicU64::new(0);

pub fn checking() -> bool {
    CHECKING.load(SeqCst)
}

/// Checks every installed game's saves in the background, at most every `min_gap` seconds.
pub fn check_async(state: Arc<State>, min_gap: u64) {
    if now().saturating_sub(LAST_CHECK.load(SeqCst)) < min_gap || !quiet(&state) || CHECKING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        state.emit("cloud.changed", json!({ "checking": true }));
        let mut changed = 0;
        for cfg in account_configs(&state) {
            if !quiet(&state) {
                break;
            }
            // The quick check first, game by game (Epic's newest cloud save and the save folder's times,
            // a request each): only an account with a game that changed, or that can't be told that way,
            // gets legendary's full check (user, 2026-12-16: "cloud saves should be checked like a steam
            // game which i believe is on the background?").
            let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let mut full = false;
            for app in cloud_games(&state).into_iter().filter(|a| installed.get(a).is_some()) {
                match quick_rule(baseline(&state.data_dir, &app), local_newest(&cfg, &app), Mode::Both, &|| cloud_newest(&cfg, &app)) {
                    Quick::Unchanged => {
                        if record_check(&state.data_dir, &app, Found::Synced, None) {
                            changed += 1;
                        }
                    }
                    _ => full = true,
                }
            }
            if !full {
                continue;
            }
            match state.legendary.run(&cfg, &["sync-saves", "--skip-upload", "--skip-download", "--accept-path"]) {
                Ok(o) if o.ok => {
                    let found = parse_checks(&o.stderr);
                    for c in &found {
                        let plan = decide(c, baseline(&state.data_dir, &c.app), local_newest(&cfg, &c.app));
                        let sides = if let Plan::Conflict(l, cl) = &plan { Some((*l, *cl)) } else { None };
                        if record_check(&state.data_dir, &c.app, plan.found(), sides) {
                            changed += 1;
                        }
                    }
                    // A cloud-save game of this account legendary said nothing about gets a record
                    // too (unknown), so its play bar doesn't ask for another check.
                    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
                    for app in cloud_games(&state).into_iter().filter(|a| installed.get(a).is_some() && !found.iter().any(|c| c.app == *a)) {
                        if !record_path(&state.data_dir, &app).exists() && record_check(&state.data_dir, &app, Found::Unknown, None) {
                            changed += 1;
                        }
                    }
                }
                Ok(o) => log(&format!("cloud check failed: {}", crate::legendary::last_error(&o.stderr))),
                Err(e) => log(&format!("cloud check failed: {e}")),
            }
        }
        LAST_CHECK.store(now(), SeqCst);
        CHECKING.store(false, SeqCst);
        if changed > 0 {
            log(&format!("cloud check: {changed} game(s) changed"));
        }
        state.emit("cloud.changed", json!({ "checking": false }));
    });
}

/// The background check every 10 minutes, as Steam keeps its own cloud status current (the quick check
/// makes it cheap: legendary runs only for a game whose saves changed).
pub fn start_background(state: Arc<State>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(600));
        check_async(state.clone(), 540);
    });
}

/// The account folder that has the game installed, when no session or job holds legendary.
fn config_for(state: &State, app: &str) -> Result<PathBuf, String> {
    if !quiet(state) {
        return Err("busy".into());
    }
    account_configs(state)
        .into_iter()
        .find(|c| std::fs::read_to_string(c.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.get(app).is_some()))
        .ok_or_else(|| "not installed".to_string())
}

/// Steam's Retry on an Epic game's cloud status (Out of sync / Sync failed): a sync, a side that
/// alone changed going the way it needs to, then the record says what it found. Both sides changed:
/// nothing moves, the status becomes Conflict (Steam's dialog asks).
pub fn sync_now(state: Arc<State>, app: String) -> Result<(), String> {
    let cfg = config_for(&state, &app)?;
    std::thread::spawn(move || {
        state.emit("cloud.changed", json!({ "checking": true, "appName": app }));
        let outcome = sync(&state.legendary, &cfg, &state.data_dir, &app, Mode::Both);
        log(&format!("cloud sync (Steam's Retry) for {app}: {}", describe(&outcome)));
        record_outcome(&state.data_dir, &app, "both", &outcome);
        state.emit("cloud.changed", json!({ "checking": false, "appName": app }));
    });
    Ok(())
}

/// Steam's Cloud Conflict dialog answered outside a launch (SteamClient.Cloud.ResolveAppSyncConflict
/// from the Conflict status): keep the local saves (they go up) or the cloud save (it comes down).
pub fn resolve_now(state: Arc<State>, app: String, keep_local: bool) -> Result<(), String> {
    let cfg = config_for(&state, &app)?;
    std::thread::spawn(move || {
        state.emit("cloud.changed", json!({ "checking": true, "appName": app }));
        let outcome = resolve(&state.legendary, &cfg, &state.data_dir, &app, keep_local);
        log(&format!("cloud conflict for {app} resolved (keep {}): {}", if keep_local { "local" } else { "cloud" }, describe(&outcome)));
        record_outcome(&state.data_dir, &app, if keep_local { "up" } else { "down" }, &outcome);
        state.emit("cloud.changed", json!({ "checking": false, "appName": app }));
    });
    Ok(())
}

/// For logs: never a path or a time of the person's saves, only the kind of outcome.
pub fn describe(o: &Outcome) -> String {
    match o {
        Outcome::Done(f) => format!("ok ({})", f.name()),
        Outcome::Conflict(..) => "conflict (both sides changed; nothing moved)".to_string(),
        Outcome::Failed(m) => format!("failed: {m}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legendary_log() {
        let log = r#"[Core] INFO: Trying to re-use existing login session...
[cli] INFO: Got 5 remote save game(s)
[cli] INFO: Checking "Astro Duel 2" (e3c0d11648554383b33da58d075fd101)
[cli] INFO: Computed save path: "C:\Users\x\AppData\Local\AstroDuel2_EOS"
[cli] INFO: Local save for "Astro Duel 2" is newer
[cli] INFO: - Cloud save date: N/A
[cli] INFO: Save game uploading is disabled, skipping...
[cli] INFO: Checking "Game (Deluxe)" (abc)
[cli] INFO: Save game for "Game (Deluxe)" is up to date, skipping...
[cli] INFO: Checking "Other" (def)
[cli] INFO: No cloud or local savegame found.
[cli] INFO: Checking "Weird" (ghi)
[cli] WARNING: Path contains unprocessed variables, please enter the correct path manually.
[cli] INFO: Checking "Remote" (jkl)
[cli] INFO: Cloud save for "Remote" is newer:
"#;
        let r = parse(log);
        assert_eq!(
            r,
            vec![
                ("e3c0d11648554383b33da58d075fd101".to_string(), Found::OutOfSync),
                ("abc".to_string(), Found::Synced),
                ("def".to_string(), Found::Synced),
                ("ghi".to_string(), Found::Unknown),
                ("jkl".to_string(), Found::OutOfSync),
            ]
        );
    }

    #[test]
    fn failure_stays_until_equal() {
        let d = std::env::temp_dir().join(format!("weener-cloud-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        record_sync(&d, "g", "up", false, "x", Found::Unknown);
        assert!(!record_check(&d, "g", Found::OutOfSync, None));
        assert!(record_check(&d, "g", Found::Synced, None));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(record_path(&d, "g")).unwrap()).unwrap();
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["state"], json!("synced"));
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- the conflict decision (no network: legendary's log lines and fake times) ----------------

    const LOG_LOCAL_NEWER: &str = "[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Local save for \"A\" is newer\n[cli] INFO: - Cloud save date: 2026-12-09 04:04:37\n[cli] INFO: - Local save date: 2026-12-15 19:31:59\n[cli] INFO: Save game uploading is disabled, skipping...\n";
    const LOG_CLOUD_NEWER: &str = "[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Cloud save for \"A\" is newer:\n[cli] INFO: - Cloud save date: 2026-12-09 04:04:37\n[cli] INFO: - Local save date: 2026-11-01 15:00:00\n[cli] INFO: Save game downloading is disabled, skipping...\n";

    fn check(log: &str) -> Check {
        parse_checks(log).into_iter().next().unwrap()
    }

    #[test]
    fn reads_dates_and_sides() {
        let c = check(LOG_LOCAL_NEWER);
        assert_eq!((c.found, c.newer, c.dates), (Found::OutOfSync, Some(Newer::Local), true));
        assert_eq!(c.cloud, crate::rpc::iso_to_unix("2026-12-09T04:04:37Z"));
        assert_eq!(c.local, crate::rpc::iso_to_unix("2026-12-15T19:31:59Z"));
        let c = check(LOG_CLOUD_NEWER);
        assert_eq!((c.found, c.newer), (Found::OutOfSync, Some(Newer::Cloud)));
        let na = "[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Cloud save for \"A\" is newer:\n[cli] INFO: - Cloud save date: 2026-12-09 04:04:37\n[cli] INFO: - Local save date: N/A\n";
        let c = check(na);
        assert_eq!((c.local, c.dates), (None, true));
        assert!(c.cloud.is_some());
    }

    fn at(s: &str) -> i64 {
        crate::rpc::iso_to_unix(s).unwrap()
    }

    #[test]
    fn neither_side_changed_nothing_moves() {
        let c = check("[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Save game for \"A\" is up to date, skipping...\n");
        assert_eq!(decide(&c, Baseline::At(at("2026-12-10T00:00:00Z")), None), Plan::Same);
        assert_eq!(decide(&c, Baseline::None, None), Plan::Same);
    }

    #[test]
    fn only_local_changed_uploads() {
        // equal on Dec 9 (the cloud save is from then); the local files were written Dec 15
        let c = check(LOG_LOCAL_NEWER);
        let base = Baseline::At(at("2026-12-09T04:04:37Z"));
        assert_eq!(decide(&c, base, Some(at("2026-12-15T19:31:59Z"))), Plan::Upload);
    }

    #[test]
    fn only_cloud_changed_downloads() {
        // equal on Nov 1 (the local files are from then); the cloud save was made Dec 9 elsewhere
        let c = check(LOG_CLOUD_NEWER);
        let base = Baseline::At(at("2026-11-01T15:00:00Z"));
        assert_eq!(decide(&c, base, Some(at("2026-11-01T15:00:00Z"))), Plan::Download);
    }

    #[test]
    fn a_changed_local_save_older_than_the_cloud_is_uploaded_not_overwritten() {
        // equal on Dec 9 (both sides from then); the person put back an older save (files dated
        // Nov 1) and the cloud didn't change: legendary calls the cloud newer, but only local changed
        let c = check(LOG_CLOUD_NEWER);
        let base = Baseline::At(at("2026-12-09T04:04:37Z"));
        assert_eq!(decide(&c, base, Some(at("2026-11-01T15:00:00Z"))), Plan::Upload);
    }

    #[test]
    fn both_changed_is_a_conflict_and_never_moves() {
        // equal on Nov 20; the cloud save changed Dec 9 AND the local files changed Dec 15
        let c = check(LOG_LOCAL_NEWER);
        let want = Plan::Conflict(Some(at("2026-12-15T19:31:59Z")), Some(at("2026-12-09T04:04:37Z")));
        assert_eq!(decide(&c, Baseline::At(at("2026-11-20T00:00:00Z")), Some(at("2026-12-15T19:31:59Z"))), want);
        // legendary's own rule would have uploaded and overwritten the Dec 9 cloud save
        assert_eq!(want.found(), Found::Conflict);
    }

    #[test]
    fn another_pc_that_played_offline_is_still_a_conflict() {
        // equal on Dec 10 (after a Dec 10 sync). The other PC played offline Dec 9 and uploaded later:
        // its save has Dec 9's date, older than our sync; a sync-time rule would call the cloud unchanged
        let c = check(LOG_LOCAL_NEWER); // cloud date Dec 9 04:04:37, local Dec 15
        let base = Baseline::At(at("2026-12-10T00:00:00Z"));
        assert!(matches!(decide(&c, base, Some(at("2026-12-15T19:31:59Z"))), Plan::Conflict(Some(_), Some(_))));
    }

    #[test]
    fn a_minute_of_slack_is_not_a_change() {
        // the cloud save is dated 40 s from the folder's newest file after our sync: the same save
        let c = check(LOG_LOCAL_NEWER);
        let base = Baseline::At(at("2026-12-09T04:04:37Z") + 40);
        assert_eq!(decide(&c, base, Some(at("2026-12-15T19:31:59Z"))), Plan::Upload);
        // and our own files untouched since the sync are not a change either
        let c = check(LOG_CLOUD_NEWER);
        let base = Baseline::At(at("2026-11-01T15:00:00Z") + 3);
        assert_eq!(decide(&c, base, Some(at("2026-11-01T15:00:00Z"))), Plan::Download);
    }

    #[test]
    fn records_from_before_use_the_time_of_the_sync() {
        let c = check(LOG_LOCAL_NEWER);
        assert_eq!(decide(&c, Baseline::Since(at("2026-12-10T00:00:00Z")), Some(at("2026-12-15T19:31:59Z"))), Plan::Upload);
        assert!(matches!(decide(&c, Baseline::Since(at("2026-11-20T00:00:00Z")), Some(at("2026-12-15T19:31:59Z"))), Plan::Conflict(..)));
    }

    #[test]
    fn no_sync_on_record_asks_when_both_exist() {
        assert!(matches!(decide(&check(LOG_LOCAL_NEWER), Baseline::None, None), Plan::Conflict(Some(_), Some(_))));
        assert!(matches!(decide(&check(LOG_CLOUD_NEWER), Baseline::None, None), Plan::Conflict(Some(_), Some(_))));
    }

    #[test]
    fn one_side_missing_is_not_a_conflict() {
        let cloud_only = "[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Cloud save for \"A\" is newer:\n[cli] INFO: - Cloud save date: 2026-12-09 04:04:37\n[cli] INFO: - Local save date: N/A\n";
        assert_eq!(decide(&check(cloud_only), Baseline::None, None), Plan::Download);
        let local_only = "[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Local save for \"A\" is newer\n[cli] INFO: - Cloud save date: N/A\n[cli] INFO: - Local save date: 2026-12-15 19:31:59\n";
        assert_eq!(decide(&check(local_only), Baseline::None, None), Plan::Upload);
    }

    #[test]
    fn unreadable_dates_are_asked_about_not_guessed() {
        let c = check("[cli] INFO: Checking \"A\" (a)\n[cli] INFO: Local save for \"A\" is newer\n");
        assert_eq!(decide(&c, Baseline::At(1), None), Plan::Conflict(None, None));
    }

    #[test]
    fn unknown_save_folder_stays_unknown() {
        let c = check("[cli] INFO: Checking \"A\" (a)\n[cli] WARNING: Path contains unprocessed variables, please enter the correct path manually.\n");
        assert_eq!(decide(&c, Baseline::None, None), Plan::Unknown);
    }

    #[test]
    fn reads_the_save_folders_newest_file() {
        let d = std::env::temp_dir().join(format!("weener-cloud-newest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let saves = d.join("saves");
        std::fs::create_dir_all(saves.join("sub")).unwrap();
        assert_eq!(newest_mtime(&saves), None);
        std::fs::write(saves.join("a.sav"), b"1").unwrap();
        std::fs::write(saves.join("sub").join("b.sav"), b"2").unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let n = newest_mtime(&saves).unwrap();
        assert!((now - n).abs() < 5);
        // the folder comes from the account's installed.json
        let cfg = d.join("cfg");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("installed.json"), json!({ "g": { "save_path": saves.to_string_lossy() }, "h": { "save_path": null } }).to_string()).unwrap();
        assert_eq!(local_newest(&cfg, "g"), Some(n));
        assert_eq!(local_newest(&cfg, "h"), None);
        assert_eq!(local_newest(&cfg, "missing"), None);
        // a sync's baseline is that time, and later records keep it
        store_base(&d, &cfg, "g");
        assert_eq!(baseline(&d, "g"), Baseline::At(n));
        record_outcome(&d, "g", "up", &Outcome::Failed("x".into()));
        assert_eq!(baseline(&d, "g"), Baseline::At(n));
        assert!(record_check(&d, "g", Found::Conflict, Some((Some(1), Some(2)))));
        assert_eq!(baseline(&d, "g"), Baseline::At(n));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn records_keep_the_baseline_and_the_conflict_times() {
        let d = std::env::temp_dir().join(format!("weener-cloud-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        // a record from before syncedAt: a successful sync counts as the baseline
        record_path(&d, "g").parent().map(std::fs::create_dir_all);
        std::fs::write(record_path(&d, "g"), r#"{"lastSync":1000,"direction":"down","ok":true,"message":"","state":"synced"}"#).unwrap();
        assert_eq!(synced_at(&d, "g"), Some(1000));
        // a check, a failed sync and a conflict don't move it; a sync that left both equal does
        assert!(record_check(&d, "g", Found::Conflict, Some((Some(5), Some(7)))));
        assert_eq!(synced_at(&d, "g"), Some(1000));
        assert_eq!(conflict_times(&d, "g"), json!({ "local": 5, "cloud": 7 }));
        record_outcome(&d, "g", "up", &Outcome::Failed("x".into()));
        assert_eq!(synced_at(&d, "g"), Some(1000));
        record_outcome(&d, "g", "both", &Outcome::Conflict(Some(9), Some(8)));
        assert_eq!(read_record(&d, "g")["state"], json!("conflict"));
        assert_eq!(synced_at(&d, "g"), Some(1000));
        record_outcome(&d, "g", "up", &Outcome::Done(Found::OutOfSync));
        assert_eq!(synced_at(&d, "g"), Some(1000));
        record_outcome(&d, "g", "up", &Outcome::Done(Found::Synced));
        assert!(synced_at(&d, "g").unwrap() > 1000);
        assert_eq!(conflict_times(&d, "g"), json!({ "local": 0, "cloud": 0 }));
        // a check that finds the same conflict again changes nothing
        assert!(record_check(&d, "g", Found::Conflict, Some((Some(1), Some(2)))));
        assert!(!record_check(&d, "g", Found::Conflict, Some((Some(1), Some(2)))));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod quick_tests {
    use super::*;

    #[test]
    fn manifest_names() {
        assert_eq!(manifest_date("acct/Sugar/manifests/1970.01.01-00.01.40.manifest"), Some(100));
        assert_eq!(manifest_date("2026.12.16-12.30.05.manifest"), crate::rpc::iso_to_unix("2026-12-16T12:30:05Z"));
        assert_eq!(manifest_date("acct/Sugar/data/abc.chunk"), None);
    }

    #[test]
    fn only_when_something_changed() {
        let b = Baseline::At(1000);
        let cloud_same = || Ok(Some(1010));
        let cloud_new = || Ok(Some(5000));
        let cloud_err = || Err("offline".to_string());
        let never = || -> Result<Option<i64>, String> { panic!("the cloud isn't asked when nothing local changed after a session") };
        // before a session
        assert_eq!(quick_rule(b, Some(1002), Mode::Down, &cloud_same), Quick::Unchanged);
        assert_eq!(quick_rule(b, Some(1002), Mode::Down, &cloud_new), Quick::Full);
        assert_eq!(quick_rule(b, Some(1002), Mode::Down, &cloud_err), Quick::Full);
        assert_eq!(quick_rule(b, Some(3000), Mode::Down, &cloud_same), Quick::Full);
        // after a session
        assert_eq!(quick_rule(b, Some(1001), Mode::Up, &never), Quick::Unchanged);
        assert_eq!(quick_rule(b, Some(3000), Mode::Up, &cloud_same), Quick::UploadOnly);
        assert_eq!(quick_rule(b, Some(3000), Mode::Up, &cloud_new), Quick::Full);
        // no record of an equal sync, or no local saves: legendary decides
        assert_eq!(quick_rule(Baseline::None, Some(1000), Mode::Down, &cloud_same), Quick::Full);
        assert_eq!(quick_rule(Baseline::Since(1000), Some(1000), Mode::Down, &cloud_same), Quick::Full);
        assert_eq!(quick_rule(b, None, Mode::Down, &cloud_same), Quick::Full);
    }
}
