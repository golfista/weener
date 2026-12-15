//! Epic cloud-save state for Steam's cloud status, like Steam Cloud (user, 2026-12-11: "steam cloud
//! status said unknown in some games … parity with an actual steam game synced and not").
//!
//! Each game's record is `data\cloud\<AppName>.json`: `{ lastSync, direction, ok, message, state }`.
//! `epicd launch` writes it after each sync (down before a session, up after it); the check here
//! writes it for games weener hasn't synced yet and keeps it current: legendary compares the local
//! save folder with Epic's newest cloud save without moving anything (`sync-saves --skip-upload
//! --skip-download`). `state`: "synced" (Steam's Up to date), "outofsync" (one side is newer:
//! Steam's Out of sync), "unknown" (legendary can't work out the save folder). A failed sync stays
//! failed until a check finds both sides equal or a sync works, like Steam's Sync failed.
//!
//! `--accept-path`: legendary runs with `-y`, which skips any game whose save folder isn't set yet;
//! this lets it set the folder it computes from the game's metadata (as the Epic launcher does).
//! Without it every sync of such a game was skipped while recorded as done.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::log;
use crate::state::State;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    Synced,
    OutOfSync,
    Unknown,
}

impl Found {
    fn name(self) -> &'static str {
        match self {
            Found::Synced => "synced",
            Found::OutOfSync => "outofsync",
            Found::Unknown => "unknown",
        }
    }
}

/// What legendary's `sync-saves` log says about each game it checked.
pub fn parse(stderr: &str) -> Vec<(String, Found)> {
    let mut out: Vec<(String, Found)> = Vec::new();
    for line in stderr.lines() {
        let l = line.trim();
        // [cli] INFO: Checking "Astro Duel 2" (e3c0d11648554383b33da58d075fd101)
        if let Some(rest) = l.split("INFO: Checking \"").nth(1) {
            if let Some(app) = rest.rsplit_once(" (").map(|(_, a)| a.trim_end_matches(')').to_string()) {
                out.push((app, Found::Unknown));
            }
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        if l.contains("is up to date") || l.contains("No cloud or local savegame found") {
            cur.1 = Found::Synced;
        } else if l.contains("\" is newer") {
            cur.1 = Found::OutOfSync;
        }
    }
    out
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn record_path(data: &Path, app: &str) -> PathBuf {
    data.join("cloud").join(format!("{}.json", crate::launch::file_name(app)))
}

/// Writes the record of a sync weener ran (launch, or Steam's Retry).
pub fn record_sync(data: &Path, app: &str, direction: &str, ok: bool, message: &str, found: Found) {
    let _ = std::fs::create_dir_all(data.join("cloud"));
    let rec = json!({ "lastSync": now(), "direction": direction, "ok": ok, "message": message, "state": found.name() });
    let _ = crate::sys::write_atomic(record_path(data, app), rec.to_string());
}

/// Writes what a check found. A failure already recorded stays until both sides are equal.
fn record_check(data: &Path, app: &str, found: Found) -> bool {
    let path = record_path(data, app);
    let old: Value = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    if old["ok"] == json!(false) && found != Found::Synced {
        return false;
    }
    if old["state"].as_str() == Some(found.name()) && old["ok"] != json!(false) {
        return false;
    }
    let _ = std::fs::create_dir_all(data.join("cloud"));
    let rec = json!({
        "lastSync": old["lastSync"].as_u64().unwrap_or_else(now),
        "direction": old["direction"].as_str().unwrap_or("check"),
        "ok": true,
        "message": "",
        "state": found.name(),
    });
    let _ = crate::sys::write_atomic(&path, rec.to_string());
    true
}

/// Whether legendary is free to touch the accounts' install lists (no game session syncing or
/// running, no job running): a check sets save folders under legendary's lock.
fn quiet(state: &State) -> bool {
    !crate::eos::game_running(state) && !state.jobs.lock().unwrap().jobs.iter().any(|j| j.state == "running")
}

/// Account folders with installed games.
fn account_configs(state: &State) -> Vec<PathBuf> {
    let a = state.accounts.lock().unwrap();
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
            match state.legendary.run(&cfg, &["sync-saves", "--skip-upload", "--skip-download", "--accept-path"]) {
                Ok(o) if o.ok => {
                    let found = parse(&o.stderr);
                    for (app, f) in &found {
                        if record_check(&state.data_dir, app, *f) {
                            changed += 1;
                        }
                    }
                    // A cloud-save game of this account legendary said nothing about gets a record
                    // too (unknown), so its play bar doesn't ask for another check.
                    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
                    for app in cloud_games(&state).into_iter().filter(|a| installed.get(a).is_some() && !found.iter().any(|(f, _)| f == a)) {
                        if !record_path(&state.data_dir, &app).exists() && record_check(&state.data_dir, &app, Found::Unknown) {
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

/// Steam's Retry on an Epic game's cloud status (Out of sync / Sync failed): a real sync, newer
/// saves going whichever way they need to, then the record says what it found.
pub fn sync_now(state: Arc<State>, app: String) -> Result<(), String> {
    if !quiet(&state) {
        return Err("busy".into());
    }
    let cfg = account_configs(&state)
        .into_iter()
        .find(|c| std::fs::read_to_string(c.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.get(&app).is_some()))
        .ok_or("not installed")?;
    std::thread::spawn(move || {
        state.emit("cloud.changed", json!({ "checking": true, "appName": app }));
        let (ok, message, found) = match state.legendary.run(&cfg, &["sync-saves", "--accept-path", &app]) {
            Ok(o) if o.ok => {
                // After a sync, a second look says whether both sides now match.
                let after = state.legendary.run(&cfg, &["sync-saves", "--skip-upload", "--skip-download", "--accept-path", &app]).ok().filter(|o| o.ok);
                let f = after.and_then(|o| parse(&o.stderr).into_iter().find(|(a, _)| *a == app).map(|(_, f)| f)).unwrap_or(Found::Synced);
                (true, String::new(), f)
            }
            Ok(o) => (false, crate::legendary::last_error(&o.stderr), Found::Unknown),
            Err(e) => (false, e, Found::Unknown),
        };
        log(&format!("cloud sync (Steam's Retry) for {app}: ok={ok} {message}"));
        record_sync(&state.data_dir, &app, "both", ok, &message, found);
        state.emit("cloud.changed", json!({ "checking": false, "appName": app }));
    });
    Ok(())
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
        assert!(!record_check(&d, "g", Found::OutOfSync));
        assert!(record_check(&d, "g", Found::Synced));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(record_path(&d, "g")).unwrap()).unwrap();
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["state"], json!("synced"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
