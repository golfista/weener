//! epicd — weener's out-of-process daemon.
//!
//! Started by the loader inside steam.exe with the parent ends of a private CDP pipe to
//! Steam's UI process (steamwebhelper). It attaches to the `SharedJSContext` target (the
//! hidden page that runs Steam's whole React UI, desktop and Big Picture), injects the UI
//! bundle at document start, and serves the UI's requests over the `__weener_ipc` binding.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod accounts;
mod addon;
mod addons;
mod ask;
mod avatar;
mod cloud;
mod crash;
mod freegames;
mod gameenv;
mod quality;
mod art;
mod cdp;
mod cdpws;
mod thirdparty;
mod tabmaster;
mod proton;
mod feedback;
mod dev;
mod dlproxy;
mod eac;
mod eos;
mod egl;
mod hidden;
mod jobs;
mod lan;
mod launch;
mod launchtext;
mod legendary;
mod libscan;
mod links;
mod msg;
mod news;
mod orphans;
mod outside;
mod played;
mod prehash;
mod prereqs;
mod prices;
mod presetid;
mod sdl;
mod secret;
mod shared;
mod seed;
mod stats;
mod storedata;
#[allow(dead_code)]
mod shortcutsvdf;
mod login;
mod rpc;
mod state;
mod social;
mod olsocial;
mod eula;
mod storepage;
mod update;
mod wallet;
mod uri;
mod sac;
mod sgdb;
mod steamas;
mod steamscope;
mod space;
mod winapps;
mod winapps_entry;
mod sys;

use std::fs::File;
use std::io::Write;
#[cfg(windows)]
use std::os::windows::io::FromRawHandle;
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use serde_json::{Value, json};

use cdp::Cdp;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The version as weener shows it: as is from 0.12.0-alpha on (user, 2026-12-14: "we are doing
/// versions now as normally required, 0.12.1 for example", "i mean it still alpha"); older ones in
/// their old form, "alpha0.11.00".
pub fn version_label() -> String {
    label_of(VERSION)
}

/// "0.12.1-alpha" stays "0.12.1-alpha"; an older "0.10.1-alpha" → "alpha0.10.01" (its label then).
pub fn label_of(version: &str) -> String {
    let (num, pre) = version.split_once('-').unwrap_or((version, ""));
    let mut p = num.split('.');
    let (a, b, c) = (p.next().unwrap_or("0"), p.next().unwrap_or("0"), p.next().unwrap_or("0"));
    let old = (a.parse::<u64>().unwrap_or(0), b.parse::<u64>().unwrap_or(0)) < (0, 12);
    if pre.is_empty() || !old {
        return version.to_string();
    }
    format!("{pre}{a}.{b}.{:0>2}", c)
}
const UI_BUNDLE: &str = include_str!("../../ui/dist/weener.js");
const IPC_BINDING: &str = "__weener_ipc";
const SHARED_JS_CONTEXT: &str = "SharedJSContext";

pub static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
/// When this epicd started: the start-up lines say how many ms after it they happened (the log's
/// whole seconds can't show what weener adds to Steam's start).
static STARTED: OnceLock<std::time::Instant> = OnceLock::new();

/// Milliseconds since this epicd started.
fn since_start() -> u128 {
    STARTED.get().map(|t| t.elapsed().as_millis()).unwrap_or(0)
}
/// weener's UI said hello since the last injection.
pub static UI_HELLO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Args {
    /// The loader's private pipe (Windows; Linux with the LD_PRELOAD loader).
    cdp_read: Option<usize>,
    cdp_write: Option<usize>,
    /// Steam's local debug port instead of the pipe (Linux and the Steam Deck, like Decky; cdpws.rs).
    cdp_port: Option<u16>,
    steam_dir: PathBuf,
    /// weener's own folder: <Steam>/weener with the loader; with the debug port, epicd's own folder
    /// (~/.local/share/weener on Linux) unless given.
    weener_dir: PathBuf,
    webhelper_pid: u32,
    /// Millennium's end of the debugging pipe, when both mods are installed (M7).
    guest: Option<(usize, usize)>,
    /// The local network sockets steam.exe opened for weener (loader/src/lan.rs).
    lan: Option<(usize, usize)>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let (mut r, mut w, mut dir, mut pid) = (None, None, None, 0);
    let (mut port, mut wdir): (Option<u16>, Option<PathBuf>) = (None, None);
    let (mut gr, mut gw): (Option<usize>, Option<usize>) = (None, None);
    let (mut lt, mut lu): (Option<usize>, Option<usize>) = (None, None);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cdp-read" => r = it.next().and_then(|v| v.parse().ok()),
            "--cdp-write" => w = it.next().and_then(|v| v.parse().ok()),
            "--steam-dir" => dir = it.next().map(PathBuf::from),
            "--cdp-port" => port = it.next().and_then(|v| v.parse().ok()),
            "--weener-dir" => wdir = it.next().map(PathBuf::from),
            "--webhelper-pid" => pid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--guest-read" => gr = it.next().and_then(|v| v.parse().ok()),
            "--guest-write" => gw = it.next().and_then(|v| v.parse().ok()),
            "--lan-tcp" => lt = it.next().and_then(|v| v.parse().ok()),
            "--lan-udp" => lu = it.next().and_then(|v| v.parse().ok()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if port.is_none() && (r.is_none() || w.is_none()) {
        return Err("--cdp-read and --cdp-write (or --cdp-port) missing".into());
    }
    // With the debug port nothing hands epicd Steam's folder: Steam's usual Linux home.
    let steam_dir = match dir {
        Some(d) => d,
        None if port.is_some() => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share").join("Steam")).ok_or("--steam-dir missing")?,
        None => return Err("--steam-dir missing".into()),
    };
    let weener_dir = match wdir {
        Some(d) => d,
        None if port.is_some() => std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())).ok_or("--weener-dir missing")?,
        None => steam_dir.join("weener"),
    };
    Ok(Args { cdp_read: r, cdp_write: w, cdp_port: port, steam_dir, weener_dir, webhelper_pid: pid, guest: gr.zip(gw), lan: lt.zip(lu) })
}

/// A log is moved to `<name>.1` (replacing the last one) when it passes this size, so a log never grows
/// past about twice it and the last 2 MB of history are kept (epicd.log was 3.1 MB and never trimmed;
/// performance review 2026-12-15 #10).
const LOG_MAX: u64 = 2 * 1024 * 1024;

/// Moves `path` to `<path>.1` when it is over `max` bytes. Whoever still has it open keeps writing to the
/// moved file (Rust opens files shareable for delete); a failed move is not tried again before the next check.
fn rotate_log(path: &std::path::Path, max: u64) -> bool {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > max) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        return std::fs::rename(path, old).is_ok();
    }
    false
}

pub fn log(msg: &str) {
    let Some(path) = LOG_PATH.get() else { return };
    // the size is looked at on the first line and then every 64th (a stat per line isn't needed)
    static LINES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 64 == 0 {
        rotate_log(path, LOG_MAX);
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        // One write per line: writeln! on an unbuffered file issues a write per piece, and lines
        // from different threads interleaved (found by the second-PC tester, 2026-12-09).
        let line = format!("[{secs}] {msg}\n");
        let _ = f.write_all(line.as_bytes());
    }
}

fn main() {
    // Crash reports (crash.rs): weener's folder is this program's own.
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_path_buf())) {
        crash::init(&dir);
    }
    crash::install_panic_hook();
    // `epicd.exe launch <AppName>`: Steam's Play button for an Epic game.
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("launch") {
        let app = argv.get(2).cloned().unwrap_or_default();
        std::process::exit(launch::main(&app));
    }
    // `epicd steam-as <pid>`: connected to Steam as Spacewar while an Epic game runs (steamas.rs).
    if argv.get(1).map(String::as_str) == Some("steam-as") {
        let pid: u32 = argv.get(2).and_then(|p| p.parse().ok()).unwrap_or(0);
        if let Some(logs) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("logs").join("launch.log"))) {
            let _ = LOG_PATH.set(logs);
        }
        log(&format!("steam-as: telling Steam friends you're in game (Spacewar, app {}, for {} s)", steamas::APP_ID, steamas::HOLD_SECS));
        let code = steamas::run(pid);
        log(&format!("steam-as: ended ({})", match code { 0 => "done", 2 => "couldn't load Steam's steamclient64.dll", 4 => "Steam's client interface missing", 5 | 6 => "Steam didn't accept the connection", _ => "error" }));
        std::process::exit(code);
    }
    // `epicd uri <link>`: an Epic launcher link (com.epicgames.launcher://…), see uri.rs.
    // Apply preset ids to one account folder + data folder (for copies; the real run needs Steam
    // closed): epicd preset-ids-apply <userdataacct> <weenerdata> <backup dir>
    if argv.get(1).map(String::as_str) == Some("preset-ids-apply") {
        let (Some(acct), Some(data), Some(backup)) = (argv.get(2), argv.get(3), argv.get(4)) else {
            eprintln!("usage: epicd preset-ids-apply <acct dir> <data dir> <backup dir>");
            return;
        };
        let (acct, data) = (std::path::Path::new(acct), std::path::Path::new(data));
        let lib: serde_json::Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let top = std::fs::read(acct.join("config").join("shortcuts.vdf")).ok().and_then(|b| shortcutsvdf::parse(&b).ok()).unwrap_or_default();
        let ids: Vec<u32> = shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
        // weener's shortcuts in this account (what they launch), not the shared shortcuts.json
        let weener = shortcutsvdf::weener_games(&top);
        let plan = presetid::plan(&ids, &weener, &lib);
        match presetid::apply(acct, data, std::path::Path::new(backup), &plan) {
            Ok(s) => println!("{s}"),
            Err(e) => eprintln!("failed: {e}"),
        }
        return;
    }
    // After Steam exits: Epic shortcuts added since (new purchases) get their preset ids, with the
    // same backed-up carry-over (CLAUDE.md §10). Changes nothing when nothing needs moving.
    if argv.get(1).map(String::as_str) == Some("preset-ids-on-exit") {
        let steam = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        let data = steam.join("weener").join("data");
        let _ = LOG_PATH.set(steam.join("weener").join("logs").join("launch.log"));
        // While this step runs, a Steam started again waits for it (the loader reads this lock), so it
        // reads the shared ids, not the old ones (a restart within 2 s needed a second restart).
        let lock = data.join("presetids-exit.lock");
        // Line 1: this step's process; line 2: the Steam it waits for. A new steam.exe waits only once
        // that Steam has exited (not while it still runs: a web helper restart, a steam:// link).
        // A tasklist that can't run is "unknown", not "Steam has exited": the step rewrote Steam's files
        // while Steam still ran (review 2026-12-15 R7). Tried a few times, then given up.
        let Some(closing) = (0..5).find_map(|i| {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            steam_pids()
        }) else {
            log("preset ids after Steam exit: couldn't list Steam's processes; not touching Steam's files");
            return;
        };
        let _ = sys::write_atomic(&lock, format!("{}\n{}", std::process::id(), closing.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",")));
        struct Unlock(std::path::PathBuf);
        impl Drop for Unlock {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let unlock = Unlock(lock);
        // Wait for this Steam to exit fully (it writes shortcuts.vdf as it closes): its own process,
        // so a Steam started again meanwhile doesn't keep this step waiting.
        let started = std::time::Instant::now();
        // (a failed listing counts as "still running")
        let still_running = || steam_pids().is_none_or(|now| now.iter().any(|p| closing.contains(p)));
        while still_running() && started.elapsed() < std::time::Duration::from_secs(180) {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if still_running() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let lib: serde_json::Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // (no preset ids any more: Steam's own, presetid::ENABLED)
        for dir in std::fs::read_dir(steam.join("userdata")).into_iter().flatten().flatten().filter(|_| presetid::ENABLED) {
            let Ok(b) = std::fs::read(dir.path().join("config").join("shortcuts.vdf")) else { continue };
            let Ok(top) = shortcutsvdf::parse(&b) else { continue };
            let ids: Vec<u32> = shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
            // weener's shortcuts in this account (what they launch), not the shared shortcuts.json
            let weener = shortcutsvdf::weener_games(&top);
            let plan = presetid::plan(&ids, &weener, &lib);
            if !plan.iter().any(|c| c.2 != c.3) {
                continue;
            }
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let backup = data.join(format!("backup-presetids-{stamp}"));
            let r = presetid::apply(&dir.path(), &data, &backup, &plan);
            log(&format!("preset ids after Steam exit ({}): {}", dir.path().display(), r.unwrap_or_else(|e| e)));
        }
        drop(unlock); // (before weener's own restart below: that Steam mustn't wait for it)
        // weener's Restart Steam (the button by Steam's announcements, or Restart Now in its prompt):
        // Steam was closed so the ids could be applied first; now it starts again. Only for a
        // restart asked for in the last 10 minutes: an ordinary exit stays an exit.
        let flag = data.join("restart-steam.json");
        let asked = std::fs::read_to_string(&flag).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["at"].as_u64()).unwrap_or(0);
        let _ = std::fs::remove_file(&flag);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if asked > 0 && now.saturating_sub(asked) < 600 {
            let exe = steam.join("steam.exe");
            // Out of Steam's job when Windows allows it; a job that forbids breaking away refuses
            // with "Access is denied" (user, 2026-12-12: "restart steam closed it and did not opened
            // it again"), so then a plain start, and last Explorer, which starts it outside any job.
            let attempts: [(&str, u32); 2] = [("detached, out of the job", 0x0000_0008 | 0x0100_0000), ("detached", 0x0000_0008)];
            let mut started = false;
            for (how, flags) in attempts {
                let mut cmd = std::process::Command::new(&exe);
                cmd.current_dir(&steam);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(flags);
                }
                #[cfg(not(windows))]
                let _ = flags;
                match cmd.spawn() {
                    Ok(_) => {
                        log(&format!("Steam restarted (weener's Restart Steam; {how})"));
                        started = true;
                        break;
                    }
                    Err(e) => log(&format!("couldn't start Steam again ({how}): {e}")),
                }
            }
            #[cfg(windows)]
            if !started {
                match crate::sys::windows_command("explorer.exe").arg(&exe).spawn() {
                    Ok(_) => log("Steam restarted through Explorer (weener's Restart Steam)"),
                    Err(e) => log(&format!("couldn't start Steam again (Explorer): {e}")),
                }
            }
            #[cfg(not(windows))]
            let _ = started;
        }
        return;
    }
    // At install, Steam closed: Fortnite, Unreal Editor for Fortnite, Rocket League and Fall Guys
    // in Steam's shortcuts with their shared ids (seed.rs).
    // The installer, with Steam closed: the newest signed release replaces the setup's own files.
    if argv.get(1).map(String::as_str) == Some("install-latest") {
        let steam = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        let paths = update::Paths { weener: steam.join("weener"), steam };
        println!("{}", update::install_latest(&paths, VERSION));
        return;
    }
    if argv.get(1).map(String::as_str) == Some("seed-shortcuts") {
        let steam = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        println!("{}", seed::seed(&steam));
        return;
    }
    // Dry run of preset shortcut ids (CLAUDE.md §10): prints the plan, changes nothing.
    if argv.get(1).map(String::as_str) == Some("preset-ids") {
        let steam = argv.get(2).map(std::path::PathBuf::from).or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().and_then(|w| w.parent()).map(|p| p.to_path_buf()))).unwrap_or_default();
        let data = steam.join("weener").join("data");
        let lib: serde_json::Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for dir in std::fs::read_dir(steam.join("userdata")).into_iter().flatten().flatten() {
            let Ok(b) = std::fs::read(dir.path().join("config").join("shortcuts.vdf")) else { continue };
            let Ok(top) = shortcutsvdf::parse(&b) else { continue };
            let ids: Vec<u32> = shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
            // weener's shortcuts in this account (what they launch), not the shared shortcuts.json
            let weener = shortcutsvdf::weener_games(&top);
            let plan = presetid::plan(&ids, &weener, &lib);
            let moving = plan.iter().filter(|c| c.2 != c.3).count();
            println!("{}: {} shortcuts, {} weener games, {} would move", dir.path().display(), ids.len(), plan.len(), moving);
            // The ones that would move, then a few that stay as they are.
            for (app, title, old, new) in plan.iter().filter(|c| c.2 != c.3).chain(plan.iter().filter(|c| c.2 == c.3).take(3)) {
                println!("  {title} ({app}): {old} -> {new}");
            }
        }
        return;
    }
    if argv.get(1).map(String::as_str) == Some("uri") {
        std::process::exit(uri::main(argv.get(2).map(String::as_str).unwrap_or_default()));
    }
    // `epicd eos-launcher-test <account folder> [friend id]` (user-approved test, 2026-12-09):
    // the launcher's own EOS sign-in; status codes go to <weener>\logs\eos-launcher-test.log.
    if argv.get(1).map(String::as_str) == Some("eos-launcher-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        if let Some(logs) = cfg.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|w| w.join("logs").join("eos-launcher-test.log")) {
            let _ = LOG_PATH.set(logs);
        }
        let r = eos::launcher_test(&cfg, argv.get(3).map(String::as_str));
        log(&format!("eos launcher test: {}", match &r { Ok(()) => "done".to_string(), Err(e) => format!("failed: {e}") }));
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    // `epicd eula-test <account folder> <AppName> <out file>` (dev): the agreements a launch of that
    // game would show for that account (eula.rs), written to <out file>; read only, nothing accepted.
    if argv.get(1).map(String::as_str) == Some("eula-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        let weener = cfg.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|w| w.to_path_buf()).unwrap_or_default();
        let _ = LOG_PATH.set(weener.join("logs").join("eula-test.log"));
        let legendary = legendary::Legendary { exe: weener.join("legendary").join(sys::exe("legendary")) };
        let items = eula::pending(&cfg, argv.get(3).map(String::as_str).unwrap_or(""), &legendary);
        let account = cfg.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let ok = argv.get(4).is_some_and(|out| std::fs::write(out, serde_json::json!({ "account": account, "items": items }).to_string()).is_ok());
        std::process::exit(if ok { 0 } else { 1 });
    }
    // `epicd social-data-test <account folder> <friend id>` (user-approved 2026-12-14): chat history,
    // last online and interactions, read once; field names and counts to <weener>\logs\social-data-test.log.
    if argv.get(1).map(String::as_str) == Some("social-data-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        if let Some(logs) = cfg.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|w| w.join("logs").join("social-data-test.log")) {
            let _ = LOG_PATH.set(logs);
        }
        let r = olsocial::data_test(&cfg, argv.get(3).map(String::as_str).unwrap_or(""));
        log(&format!("social data test: {}", match &r { Ok(()) => "done".to_string(), Err(e) => format!("failed: {e}") }));
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    // `epicd social-ol-test <account folder> [seconds] [hybrid]` (user-approved 2026-12-14): Epic's launcher's
    // own social connection, listen only; message types and counts go to <weener>\logs\social-ol-test.log.
    if argv.get(1).map(String::as_str) == Some("social-ol-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        if let Some(logs) = cfg.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|w| w.join("logs").join("social-ol-test.log")) {
            let _ = LOG_PATH.set(logs);
        }
        let secs = argv.get(3).and_then(|s| s.parse().ok()).unwrap_or(90);
        let r = olsocial::listen_test(&cfg, secs, argv.get(4).map(String::as_str) == Some("hybrid"));
        log(&format!("social-ol test: {}", match &r { Ok(()) => "done".to_string(), Err(e) => format!("failed: {e}") }));
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    // `epicd eos-idtoken-test <account folder>` (user-approved test, 2026-12-10): the launcher's EOS
    // sign-in with `scope=openid` added, to see whether Epic returns an ID token (for the stats
    // service's player check); status codes and the ID token's claim names go to
    // <weener>\logs\eos-idtoken-test.log, never a token or the account id.
    if argv.get(1).map(String::as_str) == Some("eos-idtoken-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        if let Some(logs) = cfg.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|w| w.join("logs").join("eos-idtoken-test.log")) {
            let _ = LOG_PATH.set(logs);
        }
        let r = eos::idtoken_test(&cfg);
        log(&format!("eos id token test: {}", match &r { Ok(()) => "done".to_string(), Err(e) => format!("failed: {e}") }));
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    // `epicd stats-proof-test <account folder> <test /beat url>` (2026-12-10): gets Epic's proof the way
    // the stats heartbeat does and sends test heartbeats to a TEST copy of the stats service (two
    // install ids with the real proof, one with a tampered one). Prints status codes only.
    if argv.get(1).map(String::as_str) == Some("stats-proof-test") {
        let cfg = std::path::PathBuf::from(argv.get(2).cloned().unwrap_or_default());
        let url = argv.get(3).cloned().unwrap_or_default();
        let user: serde_json::Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let Some(legendary) = user["access_token"].as_str() else { println!("no login"); std::process::exit(1) };
        let (proof, _) = match eos::stats_id_token(legendary) { Ok(p) => p, Err(e) => { println!("proof failed: {e}"); std::process::exit(1) } };
        println!("proof: got one ({} chars)", proof.len());
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let tampered = { let mut p: Vec<char> = proof.chars().collect(); let i = p.len() - 5; p[i] = if p[i] == 'A' { 'B' } else { 'A' }; p.into_iter().collect::<String>() };
        for (id, pr, what) in [("a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1", proof.as_str(), "real proof, install 1"), ("b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2", proof.as_str(), "real proof, install 2"), ("c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3", tampered.as_str(), "tampered proof")] {
            let body = serde_json::json!({ "id": id, "v": "test", "game": "Fortnite", "ns": "fn", "item": "4fe75bbc5a674f4f9b356b5c90567da5", "proof": pr });
            let st = agent.post(&url).header("Content-Type", "application/json").send(body.to_string()).map(|r| r.status().as_u16()).unwrap_or(0);
            println!("{what}: HTTP {st}");
        }
        std::process::exit(0);
    }
    // `epicd eac-check`: prints which Easy Anti-Cheat for Linux requirements this PC is missing.
    if argv.get(1).map(String::as_str) == Some("eac-check") {
        match eac::check_before_launch("Fortnite", "Fortnite") {
            Ok(()) if cfg!(target_os = "linux") => println!("All Easy Anti-Cheat for Linux requirements are met."),
            Ok(()) => println!("Only needed on Linux."),
            Err(m) => println!("{m}"),
        }
        std::process::exit(0);
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("epicd: {e}");
            std::process::exit(2);
        }
    };
    let weener_dir = args.weener_dir.clone();
    let _ = std::fs::create_dir_all(weener_dir.join("logs"));
    let _ = LOG_PATH.set(weener_dir.join("logs").join("epicd.log"));
    let _ = STARTED.set(std::time::Instant::now());
    log(&format!("epicd {} ({VERSION}) started (pid {}, webhelper pid {})", version_label(), std::process::id(), args.webhelper_pid));

    // Self-update (update.rs): roll back a new version that keeps failing, put a downloaded
    // update in place. Replacing epicd.exe means exiting: the loader starts the new one.
    let dev_mode = weener_dir.join("dev").exists();
    let update_paths = || update::Paths { steam: args.steam_dir.clone(), weener: weener_dir.clone() };
    if !dev_mode {
        if update::guard_start(&update_paths(), VERSION) {
            std::process::exit(0);
        }
        // only when Steam starts: an epicd restart during a session never swaps versions; the
        // Restart Steam button turns orange while an update waits (ui/src/steam/restart.ts)
        let fresh = update::new_steam_session(&update_paths(), args.webhelper_pid);
        match if fresh { update::apply_staged(&update_paths(), VERSION) } else { Ok(update::Outcome::Nothing) } {
            Ok(update::Outcome::Applied { version, restart }) => {
                log(&format!("applied weener {version}{}", if restart { "; restarting epicd" } else { " (new loader from the next Steam start)" }));
                if restart {
                    std::process::exit(0);
                }
            }
            Ok(update::Outcome::Nothing) => {}
            Err(e) => log(&format!("update not applied: {e}")),
        }
    }

    // The CDP pipe ends the loader handed over (Windows handles / Unix file descriptors).
    // Kept to epicd: nothing it starts inherits the loader's pipes or sockets.
    #[cfg(windows)]
    for h in [args.cdp_read, args.cdp_write, args.guest.map(|g| g.0), args.guest.map(|g| g.1), args.lan.map(|l| l.0), args.lan.map(|l| l.1)].into_iter().flatten() {
        sys::no_inherit(h);
    }
    let (cdp, events) = match (args.cdp_port, args.cdp_read.zip(args.cdp_write)) {
        (Some(port), _) => {
            // One epicd per weener folder: a second one (started twice by hand, by two supervisors, or in
            // another container with the same home) leaves. The lock is taken only once Steam answers:
            // one that waits where no Steam runs must not keep out the one beside the running Steam.
            let (r, w) = cdpws::connect(port);
            #[cfg(unix)]
            if !sys::single_instance(&weener_dir.join("data").join("epicd.lock")) {
                log("another epicd is already running for this weener folder; exiting");
                return;
            }
            log(&format!("connected to Steam's debug port {port} (+{} ms)", since_start()));
            Cdp::start(r, w)
        }
        (None, Some((r, w))) => {
            #[cfg(windows)]
            let (read, write) = unsafe { (File::from_raw_handle(r as _), File::from_raw_handle(w as _)) };
            #[cfg(unix)]
            let (read, write) = unsafe { (File::from_raw_fd(r as _), File::from_raw_fd(w as _)) };
            Cdp::start(read, write)
        }
        (None, None) => unreachable!("parse_args checks the connection"),
    };
    // Millennium shares the pipe: relay its messages (the loader keeps its ends open, so a
    // restarted epicd picks the relay up again).
    if let Some((gr, gw)) = args.guest {
        #[cfg(windows)]
        let (gread, gwrite) = unsafe { (File::from_raw_handle(gr as _), File::from_raw_handle(gw as _)) };
        #[cfg(unix)]
        let (gread, gwrite) = unsafe { (File::from_raw_fd(gr as _), File::from_raw_fd(gw as _)) };
        cdp.start_guest(gread, gwrite);
        log("relaying Millennium's CDP client");
    }

    let mut ui = UiSource::new(&weener_dir, dev_mode);
    log(&format!("UI bundle read (+{} ms)", since_start()));
    // The pipe outlives epicd (steam.exe holds it), so a previous epicd's session is still
    // attached on this connection, with its injected script. Detach it first.
    let session_file = weener_dir.join("data").join("cdp-session.txt");
    if let Ok(old) = std::fs::read_to_string(&session_file) {
        for s in old.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let _ = cdp.call("Target.detachFromTarget", json!({ "sessionId": s }), None);
        }
    }
    // Steam's UI first, everything else after (user, 2026-12-16: "do everything to make boot faster"):
    // the sooner the bundle is in, the likelier it runs before Steam's own code, so regular Steam
    // (webpack) needn't be reloaded once (~0.6 s on the second PC's desktop start). The rest of
    // epicd's start (network, Epic sign-ins, files) used to come before this and took up to a second.
    // The UI document is attached the moment Steam's browser announces it (attach_on_create);
    // with Millennium sharing the pipe, or when that doesn't work out, the usual attach.
    // With the debug port Steam is already up when epicd connects: nothing to catch at creation.
    let early = if args.guest.is_none() && args.cdp_port.is_none() { attach_on_create(&cdp, &events, &ui.source) } else { None };
    let mut first = early.or_else(|| {
        attach_shared_js_context(&cdp).map(|s| {
            let id = inject(&cdp, &s, &ui.source);
            (s, id)
        })
    });

    update::start_checker(update_paths(), VERSION, dev_mode);
    if dev_mode {
        dev::serve(cdp.clone());
        log("dev control pipe enabled: \\\\.\\pipe\\weener-dev");
    }
    let state = Arc::new(state::State::new(cdp.clone(), weener_dir.clone(), args.steam_dir.clone(), args.webhelper_pid));
    egl::init(&state.data_dir);
    thirdparty::init(&args.steam_dir);
    log(&format!("legendary {}", if state.legendary.available() { "found" } else { "missing" }));
    // weener can't work without writing its data folder (settings, launch steps, art); say so loudly
    {
        let probe = state.data_dir.join(".write-test");
        if std::fs::write(&probe, b"").is_err() {
            log(&format!("PROBLEM: weener can't write {} (Steam's user has no write access there; reinstall weener or give Users modify rights on <Steam>\\weener)", state.data_dir.display()));
        }
        let _ = std::fs::remove_file(&probe);
    }
    jobs::start_worker(state.clone());
    // installs an earlier weener imported without checking them (jobs::check_import)
    jobs::check_unverified(state.clone());
    // Steam's local network game transfer and remote downloads for Epic games (lan.rs).
    match args.lan {
        Some((tcp, udp)) => lan::start(state.clone(), tcp, udp),
        None => log("local network: no sockets from the loader (an older loader); local transfers are off"),
    }
    rpc::start_launch_watch(state.clone());
    sac::start_daily(state.clone());
    // Steam's cloud status for Epic games kept current in the background (cloud.rs)
    cloud::start_background(state.clone());
    stats::start(state.clone());
    // New library art from weener's art server (art.rs).
    art::start_watch(state.clone());
    // Downloads of other people on this PC (shared.rs).
    shared::start(state.clone());
    // An account question from before this start is over (ask.rs).
    ask::close(&state.data_dir, None);
    // weener's accounts for that program (outside.rs).
    outside::start(state.clone());
    freegames::start(state.clone());
    addon::start(state.clone());
    // Epic launcher links open through weener (user, 2026-12-08).
    uri::register();
    storepage::start(state.clone());
    // Epic friends: the friends list and launcher presence (social.rs, XMPP), and friends'
    // presence and chat from Epic Online Services (eos.rs; the user approved its sign-in chain).
    social::start(state.clone());
    // What Epic friends play, for "Friends who play" (played.rs).
    played::start();
    eos::start(state.clone());

    loop {
        let (session, mut script_id) = match first.take() {
            Some(f) => f,
            None => {
                let Some(session) = attach_shared_js_context(&cdp) else {
                    log("CDP pipe closed; exiting");
                    spawn_preset_ids_on_exit();
                    return;
                };
                let id = inject(&cdp, &session, &ui.source);
                (session, id)
            }
        };
        *state.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.clone());
        update::mark_healthy(&update_paths(), VERSION);
        let _ = crate::sys::write_atomic(&session_file, &session);
        // Bring the library up to date on every attach (owned games, installs, launcher installs).
        rpc::refresh_library_async(state.clone());
        rpc::start_refresh_timer(state.clone());

        // Stay attached until Steam tears the target down (UI restart) or the pipe closes.
        loop {
            // Dev: toolsdev-epicd.ps1 asks for a restart with a file (it can't stop an epicd that
            // runs as administrator, when Steam does; user runs Steam elevated often, 2026-12-09).
            // The loader starts the new epicd.exe right away.
            if dev_mode {
                let flag = weener_dir.join("dev-restart");
                if flag.exists() {
                    let _ = std::fs::remove_file(&flag);
                    log("dev: restart requested; exiting (the loader starts the new epicd)");
                    std::process::exit(0);
                }
            }
            if ui.changed() {
                log("dev: UI bundle changed on disk; reloading Steam's UI");
                if let Some(id) = script_id.take() {
                    let _ = cdp.call("Page.removeScriptToEvaluateOnNewDocument", json!({ "identifier": id }), Some(&session));
                }
                script_id = cdp
                    .call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": ui.source }), Some(&session))
                    .ok()
                    .and_then(|r| r["identifier"].as_str().map(str::to_string));
                let _ = cdp.call("Page.reload", json!({}), Some(&session));
            }
            match events.recv_timeout(Duration::from_secs(if dev_mode { 1 } else { 5 })) {
                Ok(ev) => {
                    let method = ev.get("method").and_then(Value::as_str).unwrap_or("");
                    let ev_session = ev.pointer("/params/sessionId").and_then(Value::as_str);
                    if method == "Target.detachedFromTarget" && ev_session == Some(session.as_str()) {
                        log("SharedJSContext detached; re-attaching");
                        break;
                    }
                    // Session events carry `sessionId` at the top level (flatten mode);
                    // Target.* events name the session inside `params`.
                    let from_session = ev.get("sessionId").and_then(Value::as_str);
                    if method == "Runtime.bindingCalled" && from_session == Some(session.as_str()) && ev.pointer("/params/name").and_then(Value::as_str) == Some(IPC_BINDING) {
                        let payload = ev.pointer("/params/payload").and_then(Value::as_str).unwrap_or("").to_string();
                        rpc::handle(state.clone(), payload);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if cdp.is_closed() {
                        log("CDP pipe closed; exiting");
            spawn_preset_ids_on_exit();
                        return;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    log("CDP pipe closed; exiting");
            spawn_preset_ids_on_exit();
                    return;
                }
            }
        }
    }
}

/// Waits for the SharedJSContext target and attaches to it (flattened session).
fn attach_shared_js_context(cdp: &Cdp) -> Option<String> {
    // Dev testing only: `<weener>\dev-noattach` keeps epicd away from Steam's UI (tells weener's
    // loader apart from its UI when a Steam problem is traced).
    if LOG_PATH.get().and_then(|p| p.parent()).and_then(|p| p.parent()).is_some_and(|w| w.join("dev-noattach").exists()) {
        log("dev-noattach: not attaching to Steam's UI");
        while !cdp.is_closed() {
            std::thread::sleep(Duration::from_secs(1));
        }
        return None;
    }
    let mut announced = false;
    loop {
        if cdp.is_closed() {
            return None;
        }
        match cdp.call("Target.getTargets", json!({}), None) {
            Ok(res) => {
                let target = res["targetInfos"].as_array().and_then(|ts| ts.iter().find(|t| t["title"] == SHARED_JS_CONTEXT)).cloned();
                if let Some(t) = target {
                    let id = t["targetId"].as_str().unwrap_or_default().to_string();
                    match cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) {
                        Ok(r) => {
                            if let Some(s) = r["sessionId"].as_str() {
                                log(&format!("attached to SharedJSContext (session {s}, +{} ms)", since_start()));
                                return Some(s.to_string());
                            }
                        }
                        Err(e) => log(&format!("attach failed: {e}")),
                    }
                } else if !announced {
                    log(&format!("waiting for SharedJSContext (+{} ms)", since_start()));
                    announced = true;
                }
            }
            Err(e) => {
                if cdp.is_closed() {
                    return None;
                }
                log(&format!("Target.getTargets failed: {e}"));
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Sets up the IPC binding, registers the UI bundle to run at document start of every future
/// load, and makes sure it runs in the current document.
///
/// The bundle hooks Steam's element creation, so it must run before Steam renders its main
/// window. If epicd attaches after that (late attach), Steam's UI is reloaded once so the
/// bundle runs at document start; otherwise it is evaluated right away.
fn inject(cdp: &Cdp, session: &str, bundle: &str) -> Option<String> {
    // Dev testing only: `<weener>\dev-nobundle` attaches as usual but injects no UI bundle.
    let bundle = if LOG_PATH.get().and_then(|p| p.parent()).and_then(|p| p.parent()).is_some_and(|w| w.join("dev-nobundle").exists()) {
        log("dev-nobundle: attached without the UI bundle");
        "0"
    } else {
        bundle
    };
    // In one go: at a fresh start they have to be in before Steam's UI document commits (second PC:
    // one request at a time missed it by 70–200 ms, 2026-12-16). Runtime.enable before the binding: a
    // binding added before it, while the target was still its first blank page, was missing in
    // Steam's document once (second PC, 2026-12-16: the UI had no way to epicd for that start).
    let r = cdp.call_batch(
        &[
            ("Runtime.enable", json!({})),
            ("Runtime.addBinding", json!({ "name": IPC_BINDING })),
            ("Page.addScriptToEvaluateOnNewDocument", json!({ "source": bundle })),
            ("Page.enable", json!({})),
        ],
        session,
        Duration::from_secs(15),
    );
    for e in r.iter().filter_map(|x| x.as_ref().err()) {
        log(e);
    }
    let mut script_id = r.get(2).and_then(|x| x.as_ref().ok()).and_then(|v| v["identifier"].as_str()).map(str::to_string);
    if script_id.is_none() {
        // (e.g. a Page domain that wants enabling first: Page.enable came after it)
        script_id = match cdp.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": bundle }), Some(session)) {
            Ok(r) => r["identifier"].as_str().map(str::to_string),
            Err(e) => {
                log(&format!("addScriptToEvaluateOnNewDocument failed: {e}"));
                None
            }
        };
    }
    log(&format!("binding and UI bundle registered (+{} ms)", since_start()));

    // `webpack`: Steam's stable client (a webpack build) has already run its runtime in this document.
    // weener has to see its modules being run (ui/src/steam/modules.ts), so like a late attach the UI
    // is reloaded once and the bundle runs at document start (stable Steam, second PC, 2026-12-12).
    let probe = "JSON.stringify({ ui: !!(window.__weener && window.__weener.bootedAt), main: !!(window.g_PopupManager && g_PopupManager.GetExistingPopup('SP Desktop_uid0')), webpack: !!(window.webpackChunksteamui && window.webpackChunksteamui.push !== Array.prototype.push) })";
    let state = cdp
        .call("Runtime.evaluate", json!({ "expression": probe, "returnByValue": true }), Some(session))
        .ok()
        .and_then(|r| r["result"]["value"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()))
        .unwrap_or(Value::Null);
    let (ui_loaded, main_window, webpack_ran) = (state["ui"] == json!(true), state["main"] == json!(true), state["webpack"] == json!(true));

    if ui_loaded {
        log(&format!("UI bundle already running in this document (+{} ms)", since_start()));
    } else if main_window || webpack_ran {
        log(&format!(
            "{} (+{} ms)",
            if main_window {
                "Steam's main window already exists: reloading Steam's UI once so weener loads first"
            } else {
                "Steam's webpack UI already started: reloading Steam's UI once so weener loads first"
            },
            since_start()
        ));
        if let Err(e) = cdp.call("Page.reload", json!({}), Some(session)) {
            log(&format!("Page.reload failed: {e}"));
        }
    } else {
        match cdp.call("Runtime.evaluate", json!({ "expression": bundle }), Some(session)) {
            Ok(r) if r.get("exceptionDetails").is_some() => log(&format!("UI bundle threw: {}", r["exceptionDetails"])),
            Ok(_) => {
                log(&format!("UI bundle injected before Steam's main window (+{} ms)", since_start()));
                watch_hello();
            }
            Err(e) => log(&format!("Runtime.evaluate failed: {e}")),
        }
    }
    // The binding has to be in the document Steam runs (see above): added again when it isn't.
    let has_binding = cdp
        .call("Runtime.evaluate", json!({ "expression": format!("typeof window.{IPC_BINDING}"), "returnByValue": true }), Some(session))
        .ok()
        .map(|r| r["result"]["value"] == json!("function"));
    if has_binding == Some(false) {
        log("the UI's way to epicd was missing in Steam's document; adding it again");
        let _ = cdp.call("Runtime.addBinding", json!({ "name": IPC_BINDING }), Some(session));
    }
    script_id
}

/// A UI that never says hello (0.10.05 on a friend's PC, 2026-12-12): said in the log.
fn watch_hello() {
    UI_HELLO.store(false, std::sync::atomic::Ordering::SeqCst);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(75));
        if !UI_HELLO.load(std::sync::atomic::Ordering::SeqCst) {
            log("PROBLEM: weener's UI didn't start within 75 s (no hello); see \"UI error\" lines above");
            crash::ask_and_report("ui-no-start", "weener's UI didn't start within 75 s (no hello)");
        }
    });
}

/// Could this new target be Steam's UI document (SharedJSContext)? It is a page of its own (no
/// opener: Steam's windows are about:blank pages opened by it) on steamloopback.host, or not yet
/// navigated. Checked again by its title once it runs (attach_on_create).
fn ui_candidate(info: &Value) -> bool {
    if info["title"] == SHARED_JS_CONTEXT {
        return true;
    }
    let url = info["url"].as_str().unwrap_or("");
    info["type"] == "page" && info["openerId"].as_str().unwrap_or("").is_empty() && (url.is_empty() || url == "about:blank" || url.starts_with("https://steamloopback.host/"))
}

/// Fresh Steam start (user, 2026-12-16: "do everything to make boot faster"). Steam's UI document is
/// created ~0.2 s after the web helper starts and on regular Steam (webpack) has run Steam's code by
/// ~0.3 s; polling every 500 ms attached at 0.6–0.8 s, so Steam's UI was reloaded once (second PC:
/// ~0.6 s more to the desktop library). Steam's browser announces each new target
/// (Target.setDiscoverTargets, which holds nothing back) and epicd attaches and injects the moment the
/// UI document appears; inject() still reloads once when Steam's code got there first.
/// Holding new targets at their start (Target.setAutoAttach with waitForDebuggerOnStart) was tried
/// first: it froze regular Steam's start on the second PC every time (no login window, 2026-12-16),
/// so it is not used. None: nothing found within 20 s, or not the UI document (the usual attach follows).
fn attach_on_create(cdp: &Cdp, events: &std::sync::mpsc::Receiver<Value>, bundle: &str) -> Option<(String, Option<String>)> {
    if LOG_PATH.get().and_then(|p| p.parent()).and_then(|p| p.parent()).is_some_and(|w| w.join("dev-noattach").exists() || w.join("dev-nowatch").exists()) {
        return None;
    }
    if let Err(e) = cdp.call("Target.setDiscoverTargets", json!({ "discover": true }), None) {
        log(&format!("watching for Steam's UI document isn't possible ({e}); attaching the usual way"));
        return None;
    }
    log(&format!("watching for SharedJSContext (+{} ms)", since_start()));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut found: Option<(String, String)> = None;
    // Also looked for every 250 ms, in case the announcements don't come.
    let mut next_look = std::time::Instant::now() + Duration::from_millis(250);
    while found.is_none() && std::time::Instant::now() < deadline && !cdp.is_closed() {
        let info = match events.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) if ev["method"] == "Target.targetCreated" || ev["method"] == "Target.targetInfoChanged" => ev["params"]["targetInfo"].clone(),
            _ if std::time::Instant::now() >= next_look => {
                next_look = std::time::Instant::now() + Duration::from_millis(250);
                match cdp.call("Target.getTargets", json!({}), None) {
                    Ok(t) => t["targetInfos"].as_array().and_then(|ts| ts.iter().find(|t| t["title"] == SHARED_JS_CONTEXT)).cloned().unwrap_or(Value::Null),
                    Err(_) => Value::Null,
                }
            }
            _ => continue,
        };
        let info = &info;
        if !ui_candidate(info) {
            continue;
        }
        let Some(id) = info["targetId"].as_str() else { continue };
        match cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) {
            Ok(r) => {
                if let Some(s) = r["sessionId"].as_str() {
                    log(&format!("attached to SharedJSContext as it appeared ({}, session {s}, +{} ms)", info["url"].as_str().filter(|u| !u.is_empty()).unwrap_or("no address yet"), since_start()));
                    found = Some((s.to_string(), id.to_string()));
                }
            }
            Err(e) => log(&format!("attach failed: {e}")),
        }
    }
    let _ = cdp.call("Target.setDiscoverTargets", json!({ "discover": false }), None);
    let Some((session, target_id)) = found else {
        log("SharedJSContext wasn't announced within 20 s; attaching the usual way");
        return None;
    };
    let script_id = inject(cdp, &session, bundle);
    // Make sure it was Steam's UI document: its title says so once its page has loaded. Looked for
    // up to 40 s (a slow first start after a Steam update); only if it never shows is the page
    // attached first kept (review 2026-12-16: kept after 10 s, a wrong page was never left).
    let until = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < until && !cdp.is_closed() {
        if let Ok(t) = cdp.call("Target.getTargets", json!({}), None) {
            if let Some(ui) = t["targetInfos"].as_array().and_then(|ts| ts.iter().find(|t| t["title"] == SHARED_JS_CONTEXT)) {
                if ui["targetId"].as_str() == Some(target_id.as_str()) {
                    // The binding was added while this was still its first blank page: checked again
                    // in Steam's own document now that it has loaded (review 2026-12-16).
                    let ok = cdp
                        .call("Runtime.evaluate", json!({ "expression": format!("typeof window.{IPC_BINDING}"), "returnByValue": true }), Some(&session))
                        .ok()
                        .map(|r| r["result"]["value"] == json!("function"));
                    if ok == Some(false) {
                        log("the UI's way to epicd was missing in Steam's document; adding it again");
                        let _ = cdp.call("Runtime.addBinding", json!({ "name": IPC_BINDING }), Some(&session));
                    }
                    return Some((session, script_id));
                }
                log("the page attached first wasn't SharedJSContext; attaching the usual way");
                let _ = cdp.call("Target.detachFromTarget", json!({ "sessionId": session }), None);
                return None;
            }
        }
        std::thread::sleep(Duration::from_millis(if std::time::Instant::now() + Duration::from_secs(30) < until { 25 } else { 250 }));
    }
    log("no SharedJSContext title within 40 s; keeping the page attached first");
    Some((session, script_id))
}

/// The UI bundle: embedded at build time, or in dev mode `weener\ui\weener.js` when present
/// (watched for changes, so a UI rebuild reloads Steam's UI without restarting Steam).
struct UiSource {
    source: String,
    dev_file: Option<PathBuf>,
    modified: Option<std::time::SystemTime>,
}

impl UiSource {
    fn new(weener_dir: &std::path::Path, dev_mode: bool) -> Self {
        let dev_file = dev_mode.then(|| weener_dir.join("ui").join("weener.js")).filter(|p| p.exists());
        let mut s = UiSource { source: UI_BUNDLE.to_string(), dev_file, modified: None };
        if let Some(p) = &s.dev_file {
            if let Ok(src) = std::fs::read_to_string(p) {
                s.source = src;
                s.modified = std::fs::metadata(p).and_then(|m| m.modified()).ok();
                log(&format!("dev: using UI bundle from {}", p.display()));
            }
        }
        s
    }

    fn changed(&mut self) -> bool {
        let Some(p) = &self.dev_file else { return false };
        let Ok(m) = std::fs::metadata(p).and_then(|m| m.modified()) else { return false };
        if Some(m) == self.modified {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200)); // let the writer finish
        match std::fs::read_to_string(p) {
            Ok(src) if !src.is_empty() => {
                self.source = src;
                self.modified = Some(m);
                true
            }
            _ => false,
        }
    }
}

/// Steam is still running (steam.exe).
/// The running steam.exe processes' ids.
/// None when the list couldn't be read (tasklist missing, blocked, or failing);
/// "no steam.exe" is Some(empty): tasklist then prints its "INFO: No tasks" line.
fn steam_pids() -> Option<Vec<u32>> {
    let mut cmd = crate::sys::windows_command("tasklist");
    cmd.args(["/FI", "IMAGENAME eq steam.exe", "/FO", "CSV", "/NH"]);
    sys::hide_window(&mut cmd);
    let o = cmd.output().ok().filter(|o| o.status.success())?;
    // (exit 0 with nothing on stdout is "no steam.exe": the "INFO: No tasks" line can come on either stream)
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    // "steam.exe","12345","Console","1","123,456 K"
    Some(pids_from_tasklist(&out))
}

fn pids_from_tasklist(out: &str) -> Vec<u32> {
    out.lines().filter(|l| l.to_lowercase().starts_with("\"steam.exe\"")).filter_map(|l| l.split("\",\"").nth(1).and_then(|p| p.parse().ok())).collect()
}


/// Starts the after-exit preset-id pass, detached so it outlives Steam (and this process).
fn spawn_preset_ids_on_exit() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(steam) = exe.parent().and_then(|w| w.parent()).map(|p| p.to_path_buf()) else { return };
    // (Dev installs too: an epicd swap kills epicd, so it never gets here, and the helper below
    // only acts once Steam itself has exited.)
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("preset-ids-on-exit").arg(&steam);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // detached, no window, outside Steam's job
        cmd.creation_flags(0x0000_0008 | 0x0800_0000 | 0x0100_0000);
    }
    if cmd.spawn().is_err() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut c2 = std::process::Command::new(std::env::current_exe().unwrap_or_default());
            c2.arg("preset-ids-on-exit").arg(&steam).creation_flags(0x0000_0008 | 0x0800_0000);
            let _ = c2.spawn();
        }
    }
}

#[cfg(test)]
mod log_tests {
    #[test]
    fn a_big_log_is_moved_aside_once() {
        let dir = std::env::temp_dir().join(format!("weener-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("epicd.log");
        std::fs::write(&log, vec![b'x'; 100]).unwrap();
        assert!(!super::rotate_log(&log, 100), "at the limit it stays");
        std::fs::write(&log, vec![b'y'; 101]).unwrap();
        assert!(super::rotate_log(&log, 100));
        assert!(!log.exists());
        assert_eq!(std::fs::read(dir.join("epicd.log.1")).unwrap(), vec![b'y'; 101]);
        // the next one replaces the moved one
        std::fs::write(&log, vec![b'z'; 150]).unwrap();
        assert!(super::rotate_log(&log, 100));
        assert_eq!(std::fs::read(dir.join("epicd.log.1")).unwrap(), vec![b'z'; 150]);
        // a log that isn't there is nothing to move
        assert!(!super::rotate_log(&log, 100));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn label_matches_the_shown_version() {
        assert_eq!(super::version_label(), "0.12.10-alpha");
        assert_eq!(super::pids_from_tasklist("\"steam.exe\",\"1234\",\"Console\",\"1\",\"300,000 K\"\r\n\"steam.exe\",\"88\",\"Console\",\"1\",\"1 K\""), vec![1234, 88]);
        assert!(super::pids_from_tasklist("INFO: No tasks are running which match the specified criteria.").is_empty());
        assert_eq!(super::label_of("0.12.1-alpha"), "0.12.1-alpha");
        assert_eq!(super::label_of("1.0.0"), "1.0.0");
        assert_eq!(super::label_of("0.11.0-alpha"), "alpha0.11.00");
    }
}
