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

use crate::cloud::Outcome;
use crate::legendary::{Legendary, last_error};
use crate::log;

/// Linux: Steam's folder, the game's Proton (its pick in Properties → Compatibility, else weener's) and its
/// own prefix (`data/prefixes/<AppName>`, created).
#[cfg(target_os = "linux")]
fn proton_setup(data: &Path, app: &str) -> Result<(PathBuf, crate::proton::Tool, Option<PathBuf>, PathBuf), String> {
    let settings: Value = crate::sys::read_json_or_bak(&data.join("gamesettings.json")).map(|s| s[app].clone()).unwrap_or(Value::Null);
    let steam = crate::proton::steam_dir();
    let tools = crate::proton::installed(&steam);
    let tool = crate::proton::choose(&tools, settings["compatTool"].as_str(), settings["compatToolLabel"].as_str())
        .ok_or("no Proton is installed.\n\nInstall Proton Experimental from Steam's library (Tools), then press Play again.")?;
    // The Steam Linux Runtime this Proton needs; Steam is asked to install a missing one.
    let runtime = crate::proton::runtime(&steam, &tool).map_err(|r| {
        let _ = Command::new("steam").arg(format!("steam://install/{}", r.app_id)).spawn();
        format!("{} needs {}, which isn't installed. Steam has been asked to install it: when it's done, press Play again.", tool.display, r.name())
    })?;
    let prefix = data.join("prefixes").join(file_name(app));
    let _ = std::fs::create_dir_all(&prefix);
    Ok((steam, tool, runtime, prefix))
}

/// What this PC's own program wants in the game's environment (gameenv.rs); `opts`: the person's launch options.
#[cfg(target_os = "linux")]
fn game_env(data: &Path, app: &str, dir: &Path, opts: &[(String, String)]) -> crate::gameenv::GameEnv {
    crate::gameenv::for_game(data, app, dir, |k| opts.iter().any(|(o, _)| o == k) || std::env::var_os(k).is_some())
}

/// A game's prerequisite (VC++ redistributables…): on Linux in the game's own Proton prefix, as Steam
/// runs a Proton game's install scripts; elsewhere as before.
fn run_prereq(pre: &crate::prereqs::Prereq, data: &Path, app: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let _ = (data, app);
        if !pre.exe.is_file() {
            return Err(format!("{} is missing from the game's folder", pre.exe.display()));
        }
        let (steam, tool, runtime, prefix) = proton_setup(data, app)?;
        let mut argv = vec![pre.exe.to_string_lossy().into_owned()];
        argv.extend(split_args(&pre.args));
        let (cmd, env) = crate::proton::command(&steam, &tool, runtime.as_deref(), &prefix, &pre.dir, &argv);
        let more = game_env(data, app, &pre.dir, &[]);
        let status = Command::new(&cmd[0]).args(&cmd[1..]).envs(env).envs(more.first).envs(more.last).current_dir(&pre.dir).status().map_err(|e| e.to_string())?;
        // 3010/1641: done, a restart is wanted; 1638: a newer version is already installed
        return match status.code() {
            Some(0 | 3010 | 1641 | 1638) => Ok(()),
            code => Err(format!("it ended with code {}", code.map(|c| c.to_string()).unwrap_or_else(|| "none".into()))),
        };
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (data, app);
        crate::prereqs::run(pre)
    }
}

pub fn main(app: &str) -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let weener_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let _ = crate::LOG_PATH.set(weener_dir.join("logs").join("launch.log"));
    log(&format!("launch {app}"));
    match run(app, &weener_dir) {
        Ok(()) => 0,
        Err(msg) => {
            let (text, known) = crate::launchtext::shown(&weener_dir.join("data"), &msg);
            let msg = crate::msg::english(&msg);
            log(&format!("launch {app} failed: {msg}"));
            if known {
                crate::sys::error_box("weener", &text);
            } else {
                // the error, and whether to send a report of it
                crate::crash::ask_after_error("weener", &msg, "launch", &format!("launch {app} failed: {msg}"));
            }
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
    /// Steam's Cloud Conflict dialog: keep the local saves / the cloud save.
    KeepLocal,
    KeepRemote,
    Cancel,
}

impl Steps {
    fn new(data: &Path, app: &str) -> Steps {
        let dir = data.join("launch");
        let _ = std::fs::create_dir_all(&dir);
        let name = crate::launch::file_name(app);
        let s = Steps { file: dir.join(format!("{name}.json")), stop: dir.join(format!("{name}.stop")), app: app.to_string() };
        let _ = std::fs::remove_file(&s.stop);
        // an answer left from an earlier launch must not answer this one's first dialog (review 2026-12-15 R3)
        let _ = std::fs::remove_file(s.stop.with_extension("choice"));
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
            Some(c) if c == "keeplocal" => Choice::KeepLocal,
            Some(c) if c == "keepremote" => Choice::KeepRemote,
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

/// The phases in which a launch waits for the person's answer (Steam's dialogs): `<AppName>.choice`
/// is read only then.
const WAITING_PHASES: [&str; 6] = ["chooseaccount", "eula", "launchoption", "prereqsfailed", "cloudfailed", "cloudconflict"];

/// A launch's own file (`data/launch/<AppName>.json`): the launcher's process id and its phase, while
/// the launch is there.
pub fn launch_state(data: &Path, app: &str) -> Option<(u32, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(data.join("launch").join(format!("{}.json", file_name(app)))).ok()?).ok()?;
    Some((v["pid"].as_u64()? as u32, v["phase"].as_str().unwrap_or("").to_string()))
}

/// Whether the launch waits for an answer now. `launch.choice` writes its file only then: an answer
/// left on disk by a second click answered the next launch's first dialog at once (review 2026-12-15 R3).
pub fn waiting_for_answer(data: &Path, app: &str) -> bool {
    launch_state(data, app).is_some_and(|(_, phase)| WAITING_PHASES.contains(&phase.as_str()))
}

/// The 30 s STOP fallback (rpc `launch.stop`) acts only if the launch it was pressed for is still
/// there (same launcher process) and its `.stop` file is still unanswered: the launcher removes the
/// file when it ends the game, and a new launch has another process id (review 2026-12-15 B2).
pub fn stop_still_pending(data: &Path, app: &str, launcher_pid: u32) -> bool {
    launch_state(data, app).is_some_and(|(pid, _)| pid == launcher_pid) && data.join("launch").join(format!("{}.stop", file_name(app))).exists()
}

fn run(entry: &str, weener_dir: &Path) -> Result<(), String> {
    let data = weener_dir.join("data");
    // Steam's launching state and its dialogs belong to the entry Steam started (a mode such as
    // Fortnite Festival is its own Steam game); everything else plays its game.
    let steps = Steps::new(&data, entry);
    steps.set("starting");
    let library: Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| crate::msg::err("launchNotReady", json!({}), "weener's library isn't ready yet. Try again in a moment."))?;
    let find = |a: &str| library["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(a)));
    let not_owned = |a: &str| crate::msg::err("launchNotOwned", json!({ "game": a }), format!("{a} isn't in your Epic library."));
    let mut game = find(entry).ok_or_else(|| not_owned(entry))?;
    // A game's mode (Festival, LEGO Fortnite…; rpc add_launch_modes): its base game, with the
    // mode's arguments.
    let mut mode_args: Vec<String> = Vec::new();
    let mut app = entry;
    if let Some(base) = game["launchVia"].as_str() {
        mode_args = split_args(game["launchArgs"].as_str().unwrap_or(""));
        log(&format!("{}: plays {base} with {}", game["title"].as_str().unwrap_or(entry), mode_args.join(" ")));
        game = find(base).ok_or_else(|| not_owned(base))?;
        app = game["appName"].as_str().unwrap_or(base);
    }
    let title = game["title"].as_str().unwrap_or(app);
    if game["installed"]["source"].as_str() == Some("launcher") {
        return Err(crate::msg::err(
            "launchFromLauncher",
            json!({ "game": title }),
            format!("{title} is still installed by the Epic Games Launcher.\n\nSign in to an Epic account that owns it in Steam Settings → weener: weener takes it over by itself. Nothing is downloaded again."),
        ));
    }
    if game["installed"]["source"].as_str() == Some("orphan") {
        return Err(crate::msg::err(
            "launchOtherAccount",
            json!({ "game": title }),
            format!("{title} belongs to an Epic account that isn't signed in on this PC.\n\nSign in to an Epic account that owns it in Steam Settings → weener (nothing is downloaded again), or buy it on the Epic Games Store."),
        ));
    }
    let installer = game["installed"]["accountId"].as_str().ok_or_else(|| {
        // (a copy somebody else on this PC left here is taken over by weener within seconds: shared.rs)
        if cfg!(target_os = "linux") && data.join("shared-file").exists() && crate::shared::copy_there(&crate::proton::steam_dir(), app) {
            return crate::msg::err("launchBeingAdded", json!({ "game": title }), format!("{title} is being added to your library. Try again in a moment."));
        }
        crate::msg::err("launchNotInstalled", json!({ "game": title }), format!("{title} isn't installed yet. Press Install on its page in Steam."))
    })?;
    // Linux: Easy Anti-Cheat games need EAC Linux v2's requirements; say which one is missing.
    crate::eac::check_before_launch(app, title)?;
    let legendary = Legendary { exe: weener_dir.join("legendary").join(crate::sys::exe("legendary")) };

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
            let out = legendary.run(&cfg, &["import", app, path, "--skip-dlcs"])?;
            if !out.ok {
                return Err(format!("Couldn't use {title} with your active Epic account: {}", last_error(&out.stderr)));
            }
            crate::addons::same_as(&legendary, &data.join("accounts").join(installer), &cfg, app);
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
    // The game's prerequisites, once, before its first launch (Steam's "Running install script"); on
    // Linux inside the game's Proton prefix.
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(pre) = crate::prereqs::pending(&cfg, app) {
        loop {
            steps.set_detail("prereqs", &pre.name);
            log(&format!("{title}: installing its prerequisites ({})", pre.name));
            match run_prereq(&pre, &data, app) {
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
                        Choice::Continue | Choice::KeepLocal | Choice::KeepRemote => break,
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
    // Linux: legendary finds the save folder inside the game's Proton prefix (proton.rs)
    #[cfg(target_os = "linux")]
    if let Ok((steam, tool, runtime, prefix)) = proton_setup(&data, app) {
        // The first launch on this PC: Proton makes the prefix before anything else, so legendary knows
        // where the save folder is and the cloud save comes down before the game starts (without it, the
        // game started fresh and its first saves conflicted with the cloud's; Astro Duel 2, 2026-12-16).
        if !prefix.join("pfx").join("drive_c").is_dir() {
            log(&format!("{title}: making its Proton prefix ({})", tool.display));
            let game_dir = PathBuf::from(game["installed"]["path"].as_str().unwrap_or("."));
            let (cmd, env) = crate::proton::command(&steam, &tool, runtime.as_deref(), &prefix, &game_dir, &["cmd.exe".to_string(), "/c".to_string(), "exit".to_string()]);
            let more = game_env(&data, app, &game_dir, &[]);
            match Command::new(&cmd[0]).args(&cmd[1..]).envs(env).envs(more.first).envs(more.last).current_dir(&game_dir).status() {
                Ok(_) if prefix.join("pfx").join("drive_c").is_dir() => {}
                Ok(s) => log(&format!("{title}: the prefix wasn't made ({s})")),
                Err(e) => log(&format!("{title}: the prefix wasn't made ({e})")),
            }
        }
        crate::proton::set_wine_prefix(&cfg, app, &prefix.join("pfx"));
    }
    let cloud = game["cloudSaves"].as_bool().unwrap_or(false) && settings["cloudSync"].as_bool() != Some(false);
    if cloud {
        steps.set("syncing");
        let mut outcome = cloud_sync(&legendary, &cfg, &data, app, Direction::Down);
        loop {
            match outcome.clone() {
                Outcome::Done(_) => break,
                // Like Steam when Steam Cloud fails before a launch: Steam's own "Unable to sync" dialog (the
                // UI shows it from this step); Play anyway continues, Retry syncs again, Cancel stops.
                Outcome::Failed(_) => {
                    steps.set("cloudfailed");
                    match steps.wait_choice() {
                        Choice::Continue | Choice::KeepLocal | Choice::KeepRemote => break,
                        Choice::Retry => {
                            steps.set("syncing");
                            outcome = cloud_sync(&legendary, &cfg, &data, app, Direction::Down);
                        }
                        Choice::Cancel => {
                            log(&format!("{title}: launch cancelled (cloud sync failed)"));
                            return Ok(());
                        }
                    }
                }
                // Both the local saves and Epic's cloud save changed since the last sync (user, 2026-12-15:
                // "the cloud save conflict dialog"): nothing moved. Steam's own Cloud Conflict dialog (its
                // "SynchronizingCloud" / "cloudconflict" request, Local save vs Cloud save with their times)
                // picks the side that wins, then the launch goes on; Cancel stops it.
                Outcome::Conflict(l, c) => {
                    steps.set_detail("cloudconflict", &format!("{},{}", l.unwrap_or(0), c.unwrap_or(0)));
                    let keep_local = match steps.wait_choice() {
                        Choice::KeepLocal => true,
                        Choice::KeepRemote => false,
                        // (Steam's dialog has no other button) play on; the session's upload asks again
                        Choice::Continue | Choice::Retry => break,
                        Choice::Cancel => {
                            log(&format!("{title}: launch cancelled (cloud save conflict)"));
                            return Ok(());
                        }
                    };
                    steps.set("syncing");
                    outcome = cloud_resolve(&legendary, &cfg, &data, app, keep_local);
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
    // Linux: legendary would put plain `wine` in front; weener runs the game through Proton (proton.rs).
    if cfg!(target_os = "linux") {
        largs.push("--no-wine");
    }
    let out = legendary.run(&cfg, &largs)?;
    if !out.ok {
        if crate::legendary::network_crash(&out.stderr) {
            let why = last_error(&out.stderr);
            log(&format!("{title}: {why}"));
            return Err(crate::msg::err("launchUnreachable", json!({ "game": title }), format!("Couldn't start {title}: Epic couldn't be reached.\n\nCheck your internet connection and press Play again.")));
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

    // Linux and the Steam Deck: the Windows game through Proton, as Steam runs one (proton.rs).
    #[cfg(target_os = "linux")]
    let (argv, proton_env) = {
        let (steam, tool, runtime, prefix) = proton_setup(&data, app).map_err(|e| format!("Couldn't start {title}: {e}"))?;
        log(&format!("{title}: running through {} ({}) in {}", tool.display, tool.name, runtime.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "no runtime".into())));
        let game_dir = PathBuf::from(p["game_directory"].as_str().unwrap_or("."));
        crate::proton::command(&steam, &tool, runtime.as_deref(), &prefix, &game_dir, &argv)
    };
    #[cfg(not(target_os = "linux"))]
    let proton_env: Vec<(String, String)> = Vec::new();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(&cwd);
    for (k, v) in &proton_env {
        cmd.env(k, v);
    }
    // This PC's own program (gameenv.rs): the person's options below win, but never over what an anti-cheat needs.
    #[cfg(target_os = "linux")]
    let own = game_env(&data, app, Path::new(game["installed"]["path"].as_str().filter(|p| !p.is_empty()).or(p["game_directory"].as_str()).unwrap_or("")), &opt_env);
    #[cfg(target_os = "linux")]
    cmd.envs(own.first.iter().cloned());
    if let Some(env) = p["environment"].as_object() {
        for (k, v) in env {
            if let Some(v) = v.as_str() {
                cmd.env(k, v);
            }
        }
    }
    #[cfg(target_os = "linux")]
    for (k, v) in crate::proton::workarounds(app, crate::proton::nvidia(), |k| opt_env.iter().any(|(o, _)| o == k) || std::env::var_os(k).is_some()) {
        log(&format!("{title}: {k}={v} (a graphics crash on NVIDIA)"));
        cmd.env(k, v);
    }
    for (k, v) in &opt_env {
        cmd.env(k, v);
    }
    #[cfg(target_os = "linux")]
    {
        cmd.envs(own.last.iter().cloned());
        let names = |e: &[(String, String)]| e.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        if !own.first.is_empty() || !own.last.is_empty() {
            log(&format!("{title}: this PC's own environment: {}{}", names(&own.first), if own.last.is_empty() { String::new() } else { format!("; anti-cheat: {}", names(&own.last)) }));
        }
    }
    log(&format!("starting {} (cwd {})", argv[0], cwd.display()));
    if steps.stop_requested() {
        log(&format!("{title}: launch cancelled"));
        return Ok(());
    }
    let started_ms = now_ms();
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {title}: {e}"))?;
    steps.set("running");

    // Steam's STOP ends the game at once, as Steam does for its own games (Steam's code calls
    // TerminateApp(game, false), and Big Picture's confirm says "Any unsaved data will be lost"; user,
    // 2026-12-15: "make the stop button behave like steam's"). Before, weener asked the game's windows
    // to close and ended it after 20 s. This launcher lives on: saves still go up and the play time
    // is still reported once the game is gone.
    let install_dir = game["installed"]["path"].as_str().filter(|p| !p.is_empty()).map(PathBuf::from);
    let playing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let watcher = {
        let playing = playing.clone();
        let closer = session.closer();
        let stop = steps.stop.clone();
        let file = steps.file.clone();
        let app = app.to_string();
        std::thread::spawn(move || {
            let mut ended = false;
            while playing.load(std::sync::atomic::Ordering::SeqCst) {
                if !ended && stop.exists() {
                    ended = true;
                    let v = json!({ "appName": app, "phase": "stopping", "pid": std::process::id(), "at": now_ms() as u64 / 1000 });
                    let _ = crate::sys::write_atomic(&file, v.to_string());
                    log(&format!("stop requested: ended {} process(es)", closer.end_game()));
                }
                // (a process the game starts right after, e.g. its crash reporter, goes too)
                if ended && stop.exists() {
                    closer.end_game();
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
    // STOP pressed, and the launcher found nothing left in its job: a game that left the job (a bootstrapper
    // that hands over to another process tree) still runs from the install folder. The launcher knows this is
    // the launch STOP was meant for, so it ends those here instead of leaving it to rpc's 30 s fallback, which
    // can't tell by then (the launch file is gone). Not while another launch is live: UEFN and the Fortnite
    // modes share Fortnite's folder (review 2026-12-15 B2).
    if steps.stop_requested() && !other_launch_alive(&data) {
        if let Some(dir) = &install_dir {
            let n = crate::sys::end_processes_in(dir);
            if n > 0 {
                log(&format!("{title}: stop requested; ended {n} process(es) still running from its folder"));
            }
        }
    }
    log(&format!("{title} closed"));
    steps.set("finishing");
    let ended_ms = now_ms();
    // ...and new saves go up after it closes.
    if cloud {
        let _ = cloud_sync(&legendary, &cfg, &data, app, Direction::Up);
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

/// Looks at the game's saves and moves a side only when the other did not change since the last
/// sync (cloud.rs `sync`; a conflict moves nothing), recording the outcome in `data\cloud\<app>.json`
/// (`{ lastSync, direction, ok, message, state, ... }`), which the game page reads for Steam's cloud
/// status. A failed sync never blocks playing (like Steam Cloud's "play anyway").
/// Turned off by `"cloudSync": false` in `data\settings.json` (Settings -> Epic Games).
fn cloud_sync(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, dir: Direction) -> Outcome {
    use crate::cloud::{Found, Mode};
    let settings: Option<Value> = std::fs::read_to_string(data.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    if settings.as_ref().and_then(|s| s["cloudSync"].as_bool()) == Some(false) {
        return Outcome::Done(Found::Synced);
    }
    let (mode, name) = match dir {
        Direction::Down => (Mode::Down, "down"),
        Direction::Up => (Mode::Up, "up"),
    };
    // (Testing: an empty `data\launch\<AppName>.cloudfail` file makes the next sync fail once,
    // recorded like a real failure.)
    let forced = data.join("launch").join(format!("{}.cloudfail", file_name(app)));
    let outcome = if std::fs::remove_file(&forced).is_ok() {
        Outcome::Failed("(test failure)".to_string())
    } else {
        // (a game whose save folder legendary can't work out stays unknown; the sync tries once when
        // Epic was just found unreachable, review 2026-12-15 R12: cloud.rs)
        crate::cloud::sync(legendary, cfg, data, app, mode)
    };
    log(&format!("cloud sync {name} for {app}: {}", crate::cloud::describe(&outcome)));
    crate::cloud::record_outcome(data, app, name, &outcome);
    outcome
}

/// The person's answer to Steam's Cloud Conflict dialog: the saves they kept go up (Local save) or
/// come down (Cloud save), whichever side is older.
fn cloud_resolve(legendary: &Legendary, cfg: &Path, data: &Path, app: &str, keep_local: bool) -> Outcome {
    let outcome = crate::cloud::resolve(legendary, cfg, data, app, keep_local);
    let name = if keep_local { "up" } else { "down" };
    log(&format!("cloud conflict for {app}, kept the {} saves: {}", if keep_local { "local" } else { "cloud" }, crate::cloud::describe(&outcome)));
    crate::cloud::record_outcome(data, app, name, &outcome);
    outcome
}
#[cfg(test)]
mod stop_tests {
    use super::*;

    fn launch_dir(name: &str) -> (PathBuf, PathBuf) {
        let data = std::env::temp_dir().join(format!("weener-stop-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let dir = data.join("launch");
        std::fs::create_dir_all(&dir).unwrap();
        (data, dir)
    }

    #[test]
    fn stop_fallback_only_for_the_same_launch_with_its_stop_file() {
        let (data, dir) = launch_dir("stop");
        let file = dir.join("Fortnite.json");
        std::fs::write(&file, r#"{"appName":"Fortnite","phase":"running","pid":4242,"at":1}"#).unwrap();
        // no .stop file: the launcher already ended the game
        assert!(!stop_still_pending(&data, "Fortnite", 4242));
        std::fs::write(dir.join("Fortnite.stop"), b"").unwrap();
        assert!(stop_still_pending(&data, "Fortnite", 4242));
        // the person started the game again: another launcher process owns the file
        std::fs::write(&file, r#"{"appName":"Fortnite","phase":"starting","pid":777,"at":9}"#).unwrap();
        assert!(!stop_still_pending(&data, "Fortnite", 4242));
        // the launch is gone altogether
        std::fs::remove_file(&file).unwrap();
        assert!(!stop_still_pending(&data, "Fortnite", 4242));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn choice_is_taken_only_while_a_dialog_waits() {
        let (data, dir) = launch_dir("choice");
        assert!(!waiting_for_answer(&data, "Fortnite"));
        std::fs::write(dir.join("Fortnite.json"), r#"{"phase":"running","pid":1}"#).unwrap();
        assert!(!waiting_for_answer(&data, "Fortnite"));
        std::fs::write(dir.join("Fortnite.json"), r#"{"phase":"eula","pid":1}"#).unwrap();
        assert!(waiting_for_answer(&data, "Fortnite"));
        // a new launch removes an answer left on disk
        std::fs::write(dir.join("Fortnite.choice"), "continue").unwrap();
        let _steps = Steps::new(&data, "Fortnite");
        assert!(!dir.join("Fortnite.choice").exists());
        let _ = std::fs::remove_dir_all(&data);
    }
}

/// Whether another launch than this one is running (its launch file names a live launcher process).
fn other_launch_alive(data: &Path) -> bool {
    std::fs::read_dir(data.join("launch")).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).any(|e| {
        std::fs::read_to_string(e.path())
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v["pid"].as_u64())
            .is_some_and(|pid| pid as u32 != std::process::id() && crate::sys::process_alive(pid as u32))
    })
}
