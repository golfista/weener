//! `epicd.exe launch <AppName>`: what Steam runs when you press Play on an Epic game.
//!
//! legendary works out the launch (`launch --json`): executable, arguments and, for online
//! games, a one-time Epic login code (exchange code), so games like Fortnite start already
//! signed in. We start the game ourselves inside a Windows job and wait until every process
//! in it has exited. Launchers that hand off to the real game and quit (Fortnite does) don't
//! end the session early, so Steam's playtime, "Playing" status and overlay stay correct.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use crate::legendary::{Legendary, last_error};
use crate::log;

pub fn main(app: &str) -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let weener_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let _ = crate::LOG_PATH.set(weener_dir.join("logs").join("launch.log"));
    log(&format!("launch {app}"));
    match run(app, &weener_dir) {
        Ok(()) => 0,
        Err(msg) => {
            log(&format!("launch {app} failed: {msg}"));
            // the error, and whether to send a report of it
            crate::crash::ask_after_error("weener", &msg, "launch", &format!("launch {app} failed: {msg}"));
            1
        }
    }
}

/// This launch's steps, for Steam's Launching / Stopping states: `data/launch/<AppName>.json`
/// (`{ appName, phase, pid, at }`), read by the daemon and shown through Steam's own game-action
/// UI. Phases: syncing (cloud saves down), starting, running, stopping (STOP pressed),
/// finishing (saves up, play time). The file goes when the launch ends. Steam's STOP asks to
/// close by creating `<AppName>.stop` next to it.
pub struct Steps {
    file: PathBuf,
    stop: PathBuf,
    app: String,
}

enum Choice {
    Continue,
    Retry,
    Cancel,
}

impl Steps {
    fn new(data: &Path, app: &str) -> Steps {
        let dir = data.join("launch");
        let _ = std::fs::create_dir_all(&dir);
        let name = crate::launch::file_name(app);
        let s = Steps { file: dir.join(format!("{name}.json")), stop: dir.join(format!("{name}.stop")), app: app.to_string() };
        let _ = std::fs::remove_file(&s.stop);
        s
    }
    fn set(&self, phase: &str) {
        self.set_detail(phase, "");
    }
    /// A step with a detail Steam shows with it (the prerequisite being installed).
    fn set_detail(&self, phase: &str, detail: &str) {
        let v = json!({ "appName": self.app, "phase": phase, "detail": detail, "pid": std::process::id(), "at": now_ms() as u64 / 1000 });
        let _ = crate::sys::write_atomic(&self.file, v.to_string());
    }
    fn stop_requested(&self) -> bool {
        self.stop.exists()
    }
    /// Waits for Steam's answer to its cloud dialog: `<AppName>.choice` ("continue" or "retry"),
    /// or the stop file (Cancel).
    fn wait_choice(&self) -> Choice {
        match self.wait_answer() {
            None => Choice::Cancel,
            Some(c) if c == "retry" => Choice::Retry,
            Some(_) => Choice::Continue,
        }
    }
    /// The answer Steam's dialog gave (`<AppName>.choice`), or None on Cancel (the stop file).
    fn wait_answer(&self) -> Option<String> {
        let file = self.stop.with_extension("choice");
        loop {
            if self.stop.exists() {
                return None;
            }
            if let Ok(c) = std::fs::read_to_string(&file) {
                let _ = std::fs::remove_file(&file);
                return Some(c.trim().to_string());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(&self.stop);
    }
}

/// The launcher asks for the account itself when the setting is on, two or more signed-in accounts
/// own the game, and Steam's Play didn't just ask (its `launch.asked` mark, a minute at most).
fn ask_account_here(data: &Path, app: &str, owners: &[&str]) -> bool {
    let settings: Value = std::fs::read_to_string(data.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    // on by default (user, 2026-12-12); off only when turned off
    if settings["askAccountOnLaunch"] == json!(false) {
        return false;
    }
    let mark = data.join("launch").join(format!("{}.asked", file_name(app)));
    let asked = std::fs::read_to_string(&mark).ok().and_then(|t| t.trim().parse::<u64>().ok());
    let _ = std::fs::remove_file(&mark);
    if asked.is_some_and(|t| crate::accounts::now().saturating_sub(t) <= 60) {
        return false;
    }
    let accounts: Value = std::fs::read_to_string(data.join("accounts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!([]));
    let signed_in: Vec<&str> = accounts.as_array().into_iter().flatten().filter_map(|a| a["id"].as_str()).collect();
    owners.iter().filter(|o| signed_in.contains(o)).count() >= 2
}

/// File name for an AppName (same rule as the other per-game files).
pub fn file_name(app: &str) -> String {
    app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn run(entry: &str, weener_dir: &Path) -> Result<(), String> {
    let data = weener_dir.join("data");
    // Steam's launching state and its dialogs belong to the entry Steam started (a mode such as
    // Fortnite Festival is its own Steam game); everything else plays its game.
    let steps = Steps::new(&data, entry);
    steps.set("starting");
    let library: Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("weener's library isn't ready yet. Open the WEENER tab in Steam and try again.")?;
    let find = |a: &str| library["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(a)));
    let mut game = find(entry).ok_or_else(|| format!("{entry} isn't in your Epic library."))?;
    // A game's mode (Festival, LEGO Fortnite…; rpc add_launch_modes): its base game, with the
    // mode's arguments.
    let mut mode_args: Vec<String> = Vec::new();
    let mut app = entry;
    if let Some(base) = game["launchVia"].as_str() {
        mode_args = split_args(game["launchArgs"].as_str().unwrap_or(""));
        log(&format!("{}: plays {base} with {}", game["title"].as_str().unwrap_or(entry), mode_args.join(" ")));
        game = find(base).ok_or_else(|| format!("{base} isn't in your Epic library."))?;
        app = game["appName"].as_str().unwrap_or(base);
    }
    let title = game["title"].as_str().unwrap_or(app);
    if game["installed"]["source"].as_str() == Some("launcher") {
        return Err(format!(
            "{title} is still installed by the Epic Games Launcher.\n\nSign in to an Epic account that owns it in the WEENER tab: weener takes it over by itself, or use WEENER → Setup guide to move it into a Steam library. Nothing is downloaded again."
        ));
    }
    if game["installed"]["source"].as_str() == Some("orphan") {
        return Err(format!(
            "{title} belongs to an Epic account that isn't signed in on this PC.\n\nSign in to an Epic account that owns it in Steam Settings → weener (nothing is downloaded again), or buy it on the Epic Games Store."
        ));
    }
    let installer = game["installed"]["accountId"].as_str().ok_or_else(|| format!("{title} isn't installed yet. Press Install on its page in Steam."))?;
    // Linux: Easy Anti-Cheat games need EAC Linux v2's requirements; say which one is missing.
    crate::eac::check_before_launch(app, title)?;
    let legendary = Legendary { exe: weener_dir.join("legendary").join("legendary.exe") };

    // Play with the active Epic account (WEENER → Epic accounts) when it owns the game, so
    // switching accounts switches who's signed in; otherwise with the account that installed it.
    let owners: Vec<&str> = game["owners"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    // "Choose the Epic account when launching" for launches Steam's Play didn't ask for (desktop
    // shortcuts, steam://rungameid links; user, 2026-12-12): the UI shows Steam's Change account
    // window; the chosen account is active when this goes on, closing the window cancels.
    if ask_account_here(&data, entry, &owners) {
        steps.set("chooseaccount");
        if let Choice::Cancel = steps.wait_choice() {
            log(&format!("{title}: launch cancelled (no Epic account chosen)"));
            return Ok(());
        }
        steps.set("starting");
    }
    let accounts: Value = std::fs::read_to_string(data.join("accounts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!([]));
    let active = accounts.as_array().into_iter().flatten().find(|a| a["active"] == json!(true)).and_then(|a| a["id"].as_str());
    let account = play_account(active, installer, &owners);
    let cfg = data.join("accounts").join(account);
    if account != installer {
        // That account's legendary doesn't know this install yet: register it (no download).
        let known = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.get(app).is_some());
        if !known {
            let path = game["installed"]["path"].as_str().unwrap_or_default();
            log(&format!("registering {app} with the active account"));
            let out = legendary.run(&cfg, &["import", app, path])?;
            if !out.ok {
                return Err(format!("Couldn't use {title} with your active Epic account: {}", last_error(&out.stderr)));
            }
        }
    }
    log(&format!("{title}: playing as account {account}"));
    // The game's agreements this account hasn't accepted yet (eula.rs): Steam's own license dialog
    // (the UI raises Steam's "ShowEula" request from this step); I Agree records each with Epic and
    // continues, Cancel stops the launch. Asking Epic never blocks a launch: on any failure, nothing.
    let agreements = crate::eula::pending(&cfg, app, &legendary);
    if !agreements.is_empty() {
        let file = data.join("launch").join(format!("{}.agreements", file_name(entry)));
        let _ = crate::sys::write_atomic(&file, json!({ "account": account, "items": agreements }).to_string());
        steps.set("eula");
        let choice = steps.wait_choice();
        let _ = std::fs::remove_file(&file);
        if matches!(choice, Choice::Cancel) {
            log(&format!("{title}: launch cancelled (agreement not accepted)"));
            return Ok(());
        }
        steps.set("starting");
    }
    // The game's launch choices (Epic's catalog: "Launch without Anti-Cheat", "Launch in VR"…), in
    // Steam's own "choose how to launch" dialog (the UI raises Steam's "ShowLaunchOption" request
    // from this step; Steam's "don't ask again" remembers a pick). Cancel stops the launch.
    let mut choice_args: Vec<String> = Vec::new();
    let choices = crate::eula::launch_choices(&cfg, app);
    if choices.len() > 1 {
        let file = data.join("launch").join(format!("{}.options", file_name(entry)));
        let list: Vec<Value> = choices.iter().enumerate().map(|(i, (name, _))| json!({ "nIndex": i, "strDescription": name })).collect();
        let _ = crate::sys::write_atomic(&file, Value::Array(list).to_string());
        steps.set("launchoption");
        let answer = steps.wait_answer();
        let _ = std::fs::remove_file(&file);
        let Some(answer) = answer else {
            log(&format!("{title}: launch cancelled (no launch option chosen)"));
            return Ok(());
        };
        let (name, args) = answer.parse::<usize>().ok().and_then(|i| choices.get(i)).unwrap_or(&choices[0]);
        log(&format!("{title}: launching as \"{name}\""));
        choice_args = split_args(args);
        steps.set("starting");
    }
    // The game's prerequisites, once, before its first launch (Steam's "Running install script").
    #[cfg(windows)]
    if let Some(pre) = crate::prereqs::pending(&cfg, app) {
        loop {
            steps.set_detail("prereqs", &pre.name);
            log(&format!("{title}: installing its prerequisites ({})", pre.name));
            match crate::prereqs::run(&pre) {
                Ok(()) => {
                    crate::prereqs::mark_installed(&cfg, app);
                    break;
                }
                Err(e) => {
                    log(&format!("{title}: prerequisites failed: {e}"));
                    // Steam's "Install script failed" dialog: Continue plays anyway (asked again next
                    // launch), Cancel stops.
                    steps.set_detail("prereqsfailed", &pre.name);
                    match steps.wait_choice() {
                        Choice::Continue => break,
                        Choice::Retry => continue,
                        Choice::Cancel => {
                            log(&format!("{title}: launch cancelled (prerequisites failed)"));
                            return Ok(());
                        }
                    }
                }
            }
        }
        steps.set("starting");
    }
    // Easy Anti-Cheat, if the game ships it and Windows hasn't registered the game yet: installed
    // now, before the one-time sign-in code is made (prereqs::eac_pending). A failure doesn't stop
    // the launch: the game's own launcher tries again.
    #[cfg(windows)]
    if let Some(eac) = game["installed"]["path"].as_str().and_then(|p| crate::prereqs::eac_pending(std::path::Path::new(p))) {
        steps.set_detail("prereqs", &eac.name);
        log(&format!("{title}: installing Easy Anti-Cheat for it"));
        if let Err(e) = crate::prereqs::run(&eac) {
            log(&format!("{title}: Easy Anti-Cheat setup: {e}; the game's launcher will try"));
        }
        steps.set("starting");
    }
    // The game's own settings from Steam's Properties (launch options, Steam Cloud toggle).
    let settings: Value = crate::sys::read_json_or_bak(&data.join("gamesettings.json")).map(|s| s[app].clone()).unwrap_or(Value::Null);
    // Cloud saves, like Steam Cloud: newer saves come down before the game starts.
    let cloud = game["cloudSaves"].as_bool().unwrap_or(false) && settings["cloudSync"].as_bool() != Some(false);
    if cloud {
        steps.set("syncing");
        let mut ok = cloud_sync(&legendary, &cfg, &data, app, Direction::Down);
        // Like Steam when Steam Cloud fails before a launch: Steam's own "Unable to sync" dialog (the
        // UI shows it from this step); Play anyway continues, Retry syncs again, Cancel stops.
        while !ok {
            steps.set("cloudfailed");
            match steps.wait_choice() {
                Choice::Continue => break,
                Choice::Retry => {
                    steps.set("syncing");
                    ok = cloud_sync(&legendary, &cfg, &data, app, Direction::Down);
                }
                Choice::Cancel => {
                    log(&format!("{title}: launch cancelled (cloud sync failed)"));
                    return Ok(());
                }
            }
        }
        steps.set("starting");
    }
    // Cancelled from Steam (CANCEL while launching): stop before anything starts.
    if steps.stop_requested() {
        log(&format!("{title}: launch cancelled"));
        return Ok(());
    }
    // Instant launches, also on slow or high-ping connections (user, 2026-12-12: "make sure when steam
    // signs in it like loads anything it needs for the game to launch instantly"): weener checks every
    // game's latest build at each Steam start and hourly, so when the installed build is that one,
    // legendary's own check (a few round trips to Epic) is skipped. Only the one-time sign-in code is
    // fetched at launch (it lasts minutes and is used once, so it can't be made ahead).
    let current = game["latestVersion"].as_str().is_some_and(|l| Some(l) == game["installed"]["version"].as_str());
    let mut largs = vec!["launch", app, "--json"];
    if current {
        largs.push("--skip-version-check");
    }
    let out = legendary.run(&cfg, &largs)?;
    if !out.ok {
        if crate::legendary::network_crash(&out.stderr) {
            return Err(format!("Couldn't start {title}: Epic couldn't be reached ({}).\n\nCheck your internet connection and press Play again.", last_error(&out.stderr)));
        }
        return Err(format!("Couldn't start {title}: {}\n\nIf your Epic sign-in expired, sign in again in Steam Settings → weener.", last_error(&out.stderr)));
    }
    let mut p: Value = serde_json::from_str(out.stdout.trim()).map_err(|e| format!("Unexpected launch data from legendary: {e}"))?;
    // Without Epic's one-time sign-in code (legendary couldn't get it on a slow or dropping
    // connection) Fortnite's bootstrapper asks the Epic launcher to start it instead, and the game
    // never starts (a friend's PC, 2026-12-12): asked once more before the game starts.
    let has_code = |p: &Value| p["egl_parameters"].as_array().into_iter().flatten().any(|x| x.as_str().is_some_and(|s| s.starts_with("-AUTH_PASSWORD=")));
    if !has_code(&p) {
        log(&format!("{title}: Epic's sign-in code is missing; asking again"));
        std::thread::sleep(Duration::from_secs(3));
        if let Ok(again) = legendary.run(&cfg, &largs) {
            if let Ok(q) = serde_json::from_str::<Value>(again.stdout.trim()) {
                if again.ok && has_code(&q) {
                    p = q;
                }
            }
        }
        if !has_code(&p) {
            log(&format!("{title}: starting without Epic's sign-in code (Epic couldn't be reached)"));
        }
    }

    let strs = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect() };
    let mut argv = strs(&p["launch_command"]);
    let game_exe = PathBuf::from(p["game_directory"].as_str().unwrap_or_default()).join(p["game_executable"].as_str().unwrap_or_default());
    argv.push(game_exe.to_string_lossy().into_owned());
    argv.extend(strs(&p["game_parameters"]));
    // a mode's own arguments (-IslandOverride=…), as Epic's launcher adds them
    argv.extend(mode_args);
    argv.extend(strs(&p["egl_parameters"]));
    argv.extend(strs(&p["user_parameters"]));
    // The launch choice picked in Steam's chooser (Epic's catalog).
    argv.extend(choice_args);
    // Launch options typed in Steam's Properties → General, appended like Steam does; Steam's
    // "%command%" form keeps only what comes after it, and NAME=value before it sets the game's
    // environment (Steam's own launch options work the same way).
    let (opts, opt_env) = steam_launch_options(settings["launchOptions"].as_str().unwrap_or_default());
    argv.extend(opts);
    // One launch's extra arguments from an Epic link (e.g. an island to join), see uri.rs.
    let once = data.join("launch").join(format!("{}.args", file_name(app)));
    if let Ok(extra) = std::fs::read_to_string(&once) {
        let _ = std::fs::remove_file(&once);
        log(&format!("launch arguments from an Epic link: {}", extra.lines().collect::<Vec<_>>().join(" ")));
        argv.extend(extra.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
    }
    let cwd = p["working_directory"].as_str().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(p["game_directory"].as_str().unwrap_or(".")));

    // Everything we start from here on is one session, so we can wait for all of it.
    // Steam friends see you in game (as Spacewar, like Plutonium; steamas.rs) until this launcher
    // ends. Started before the launcher joins its game session: inside it, the session waited for the
    // helper while the helper waited for the launcher, and the launch never finished (second PC,
    // 2026-12-12: no saves synced, no play time reported).
    if crate::steamas::enabled(&data) {
        crate::steamas::spawn(std::process::id());
    }
    let session = crate::sys::GameSession::begin();
    if !session.active() {
        log("couldn't track the game session; falling back to waiting for the first process only");
    }

    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(&cwd);
    if let Some(env) = p["environment"].as_object() {
        for (k, v) in env {
            if let Some(v) = v.as_str() {
                cmd.env(k, v);
            }
        }
    }
    for (k, v) in &opt_env {
        cmd.env(k, v);
    }
    log(&format!("starting {} (cwd {})", argv[0], cwd.display()));
    if steps.stop_requested() {
        log(&format!("{title}: launch cancelled"));
        return Ok(());
    }
    let started_ms = now_ms();
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {title}: {e}"))?;
    steps.set("running");

    // Steam's STOP: close the game's windows the way a person would, then keep waiting for it.
    let playing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let watcher = {
        let playing = playing.clone();
        let closer = session.closer();
        let stop = steps.stop.clone();
        let file = steps.file.clone();
        let app = app.to_string();
        std::thread::spawn(move || {
            let mut asked: Option<std::time::Instant> = None;
            let mut ended = false;
            while playing.load(std::sync::atomic::Ordering::SeqCst) {
                // Still running 20 s after STOP: end the game here, so this launcher lives on to
                // sync saves up and report the play time (Steam's own terminate would end it too).
                if let Some(t) = asked {
                    if !ended && t.elapsed() > Duration::from_secs(20) {
                        ended = true;
                        log(&format!("the game didn't close; ended {} process(es)", closer.end_game()));
                    }
                }
                if asked.is_none() && stop.exists() {
                    asked = Some(std::time::Instant::now());
                    let v = json!({ "appName": app, "phase": "stopping", "pid": std::process::id(), "at": now_ms() as u64 / 1000 });
                    let _ = crate::sys::write_atomic(&file, v.to_string());
                    log(&format!("stop requested: asked {} window(s) to close", closer.close_windows()));
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        })
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    log(&format!("first process exited ({status}); waiting for the rest of the game"));

    session.wait_rest();
    playing.store(false, std::sync::atomic::Ordering::SeqCst);
    let _ = watcher.join();
    log(&format!("{title} closed"));
    steps.set("finishing");
    let ended_ms = now_ms();
    // ...and new saves go up after it closes.
    if cloud {
        cloud_sync(&legendary, &cfg, &data, app, Direction::Up);
    }
    // The session counts in the account's Epic play time (what Steam shows for Epic games).
    report_playtime(&legendary, &cfg, &data, app, started_ms, ended_ms);
    Ok(())
}

/// Splits a launch-options string into arguments; double quotes group words.
pub fn split_args_pub(s: &str) -> Vec<String> {
    split_args(s)
}

/// Steam's launch options: plain arguments, or "NAME=value … %command% args" (only the arguments
/// after %command% go to the game; NAME=value words before it are its environment; anything else
/// before it, a wrapper program, isn't run).
fn steam_launch_options(s: &str) -> (Vec<String>, Vec<(String, String)>) {
    let words = split_args(s);
    let Some(at) = words.iter().position(|w| w == "%command%") else { return (words, Vec::new()) };
    let env = words[..at]
        .iter()
        .filter_map(|w| w.split_once('='))
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    (words[at + 1..].to_vec(), env)
}

fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn splits_launch_options() {
        assert_eq!(super::split_args(r#"-dx12  -windowed "-name=a b" """#), ["-dx12", "-windowed", "-name=a b", ""]);
        assert!(super::split_args("   ").is_empty());
    }

    #[test]
    fn steam_command_form() {
        assert_eq!(super::steam_launch_options("-dx12 -windowed"), (vec!["-dx12".to_string(), "-windowed".into()], vec![]));
        assert_eq!(super::steam_launch_options("FOO=1 wrapper.exe %command% -dx11"), (vec!["-dx11".to_string()], vec![("FOO".to_string(), "1".to_string())]));
    }
}

/// Which Epic account plays: the active one when it owns the game, else the one that installed it.
fn play_account<'a>(active: Option<&'a str>, installer: &'a str, owners: &[&str]) -> &'a str {
    match active {
        Some(a) if owners.contains(&a) => a,
        _ => installer,
    }
}

#[cfg(test)]
mod account_tests {
    use super::play_account;
    #[test]
    fn switching_accounts_switches_who_plays() {
        // Active account owns the game: it plays (even though another account installed it).
        assert_eq!(play_account(Some("B"), "A", &["A", "B"]), "B");
        // Active account doesn't own it: the installing account plays.
        assert_eq!(play_account(Some("B"), "A", &["A"]), "A");
        // No active account recorded: the installing account plays.
        assert_eq!(play_account(None, "A", &["A"]), "A");
        // Active is the installer: unchanged.
        assert_eq!(play_account(Some("A"), "A", &["A", "B"]), "A");
    }
}

// ---- Play time: report the session to Epic, as the Epic Games Launcher does -----------------

/// A UUIDv4 kept for this weener install (Epic dedupes sessions on machineId+artifact+start).
fn machine_id(data: &Path) -> String {
    let file = data.join("machine-id");
    if let Some(id) = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string()).filter(|s| s.len() == 36) {
        return id;
    }
    use std::hash::{BuildHasher, Hasher};
    let rand = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.finish()
    };
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&rand().to_le_bytes());
    b[8..].copy_from_slice(&rand().to_le_bytes());
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let id = format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32]);
    let _ = crate::sys::write_atomic(&file, &id);
    id
}

/// Unix milliseconds -> "2026-12-07T10:35:04.134Z".
fn iso_ms(ms: u128) -> String {
    let (secs, milli) = ((ms / 1000) as i64, (ms % 1000) as u32);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil from days (Howard Hinnant).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{milli:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Adds this session to the account's Epic play time (PUT …/playtime/account/{id}/bulk, the
/// request the Epic Games Launcher sends when a game exits). The token is legendary's; it was
/// refreshed by the cloud sync or is refreshed here first if it's about to expire.
fn report_playtime(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, start_ms: u128, end_ms: u128) {
    if end_ms <= start_ms + 1000 {
        return;
    }
    let read_user = || std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(mut user) = read_user() else { return };
    let expires = user["expires_at"].as_str().and_then(|s| s.get(..19)).unwrap_or_default().to_string();
    if expires.is_empty() || expires.as_str() < iso_ms(now_ms() + 120_000).get(..19).unwrap_or_default() {
        let _ = legendary.run(cfg, &["status"]); // logs in again (refreshes the session)
        if let Some(u) = read_user() {
            user = u;
        }
    }
    let (Some(id), Some(token)) = (user["account_id"].as_str(), user["access_token"].as_str()) else { return };
    let body = json!({ "playtimeAddList": [{
        "machineId": machine_id(data),
        "artifactId": app,
        "startTime": iso_ms(start_ms),
        "endTime": iso_ms(end_ms),
        "startSegment": true,
        "endSegment": true,
    }] });
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
    let url = format!("https://library-service.live.use1a.on.epicgames.com/library/api/public/playtime/account/{id}/bulk");
    match agent.put(&url).header("Authorization", &format!("bearer {token}")).header("Content-Type", "application/json").send(body.to_string()) {
        Ok(r) => log(&format!("play time reported to Epic: {}s ({})", (end_ms - start_ms) / 1000, r.status())),
        Err(e) => log(&format!("couldn't report play time to Epic: {e}")),
    }
}

#[cfg(test)]
mod time_tests {
    #[test]
    fn iso() {
        assert_eq!(super::iso_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(super::iso_ms(1410393600_000 + 61_234), "2014-09-11T00:01:01.234Z");
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Down,
    Up,
}

/// Runs `legendary sync-saves` one way and records the outcome in `data\cloud\<app>.json`
/// (`{ lastSync, direction, ok, message, state }`, cloud.rs), which the game page reads for Steam's cloud
/// status. A failed sync never blocks playing (like Steam Cloud's "play anyway").
/// Turned off by `"cloudSync": false` in `data\settings.json` (Settings → Epic Games).
fn cloud_sync(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, dir: Direction) -> bool {
    let settings: Option<Value> = std::fs::read_to_string(data.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    if settings.as_ref().and_then(|s| s["cloudSync"].as_bool()) == Some(false) {
        return true;
    }
    let (flag, name) = match dir {
        Direction::Down => ("--skip-upload", "down"),
        Direction::Up => ("--skip-download", "up"),
    };
    // (Testing: an empty `data\launch\<AppName>.cloudfail` file makes the next sync fail once,
    // recorded like a real failure.)
    let forced = data.join("launch").join(format!("{}.cloudfail", file_name(app)));
    use crate::cloud::Found;
    let (ok, message, found) = if std::fs::remove_file(&forced).is_ok() {
        (false, "(test failure)".to_string(), Found::Unknown)
    } else {
        // --accept-path: a game whose save folder isn't set yet gets the one legendary computes
        // (with -y alone legendary skipped every such game and the sync counted as done; cloud.rs).
        match legendary.run(cfg, &["sync-saves", flag, "--accept-path", app]) {
            Ok(o) if o.ok => {
                // The newer side is what this sync moves; a save folder legendary can't work out stays unknown.
                let unknown = crate::cloud::parse(&o.stderr).into_iter().any(|(a, f)| a == app && f == Found::Unknown);
                (true, String::new(), if unknown { Found::Unknown } else { Found::Synced })
            }
            Ok(o) => (false, last_error(&o.stderr), Found::Unknown),
            Err(e) => (false, e, Found::Unknown),
        }
    };
    log(&format!("cloud sync {name} for {app}: ok={ok} {message}"));
    crate::cloud::record_sync(data, app, name, ok, &message, found);
    ok
}


