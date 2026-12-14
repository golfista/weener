//! `com.epicgames.launcher://` links (the Epic website's "Launch" buttons, Fortnite islands,
//! game pages that "open the launcher") handled by weener instead of the Epic Games Launcher
//! (user, 2026-12-08): the game starts through Steam (`steam://rungameid/…`, so Steam counts
//! play time and shows the overlay), with the link's extra launch parameters (an island code)
//! handed to that one launch; store links open in Steam's browser.
//!
//! Windows: epicd registers itself for the link type under HKCU\Software\Classes (the current
//! user only). The Epic Games Launcher's own registration (machine-wide) is left untouched, so
//! removing weener's key hands the links back to it (tools\uninstall.ps1 does).
//!
//! Link shapes (Epic's): `apps/<namespace>%3A<catalogItemId>%3A<AppName>?action=launch&silent=true`,
//! `apps/<AppName>?action=launch|install`, `store/<path>`; anything else just brings Steam forward.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::log;

pub const SCHEME: &str = "com.epicgames.launcher";

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a link asks for.
#[derive(Debug, PartialEq)]
pub enum Request {
    /// Launch (or install) the game `app` (AppName or catalog item id), with extra launch args.
    App { app: String, action: String, args: Vec<String> },
    /// An Epic store page.
    Store(String),
    /// The Epic Games Launcher's library ("store/library", "library"): Steam's library.
    Library,
    Other,
}

pub fn parse(url: &str) -> Request {
    let rest = url.strip_prefix(&format!("{SCHEME}://")).or_else(|| url.strip_prefix(&format!("{SCHEME}:"))).unwrap_or(url);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let path = path.trim_matches('/');
    let params: Vec<(String, String)> = query.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').map(|(k, v)| (percent_decode(k), percent_decode(v))).unwrap_or((percent_decode(p), String::new()))).collect();
    if let Some(id) = path.strip_prefix("apps/") {
        let id = percent_decode(id);
        // "<namespace>:<catalogItemId>:<AppName>" or just the AppName.
        let app = id.rsplit(':').next().unwrap_or(&id).to_string();
        let action = params.iter().find(|(k, _)| k == "action").map(|(_, v)| v.to_lowercase()).unwrap_or_else(|| "launch".into());
        // Everything except Epic's own switches is for the game (e.g. an island to join).
        let mut args = Vec::new();
        for (k, v) in &params {
            match k.as_str() {
                "action" | "silent" | "label" => {}
                // Each `arg=` is one command-line argument, passed as is (what the Epic Games
                // Launcher does; fortnite.com islands: arg=-IslandOverride=<island>&arg=-src=0…).
                "arg" => args.push(v.clone()),
                "args" | "params" | "launchArgs" => args.extend(crate::launch::split_args_pub(v)),
                _ if v.is_empty() => args.push(format!("-{k}")),
                _ => args.push(format!("-{k}={v}")),
            }
        }
        return Request::App { app, action, args };
    }
    if path == "library" || path == "store/library" || path.starts_with("library/") || path.starts_with("store/library/") {
        return Request::Library;
    }
    if let Some(p) = path.strip_prefix("store/") {
        let page = percent_decode(p);
        return Request::Store(format!("https://store.epicgames.com/{}", page.trim_start_matches('/')));
    }
    Request::Other
}

fn steam_exe(weener_dir: &Path) -> PathBuf {
    weener_dir.parent().map(|s| s.join("steam.exe")).unwrap_or_else(|| PathBuf::from("steam.exe"))
}

fn open_steam(weener_dir: &Path, steam_url: &str) {
    let _ = std::process::Command::new(steam_exe(weener_dir)).arg(steam_url).spawn();
}

/// A launcher link's argument that may reach the game: Fortnite's island switches, with a value
/// of letters, digits and . _ - : only.
fn allowed_link_arg(a: &str) -> bool {
    let Some((k, v)) = a.split_once('=') else { return false };
    let key_ok = ["-IslandOverride", "-src", "-pl"].iter().any(|x| x.eq_ignore_ascii_case(k));
    key_ok && !v.is_empty() && v.len() <= 128 && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c))
}

pub fn main(url: &str) -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let weener_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let _ = crate::LOG_PATH.set(weener_dir.join("logs").join("launch.log"));
    let data = weener_dir.join("data");
    let req = parse(url);
    log(&format!("epic link: {req:?}"));
    match req {
        Request::App { app, action, args } => {
            let library: Value = std::fs::read_to_string(data.join("library.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            // By name, or by folder: a game asking the launcher to check its files after a crash
            // ("apps/<its Binaries folder>?action=verify", Fortnite 2026-12-09) names its folder.
            let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_ascii_lowercase();
            let by_path = |x: &&Value| {
                let Some(dir) = x["installed"]["path"].as_str() else { return false };
                let dir = norm(dir);
                let dir = dir.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(dir);
                let want = norm(&app);
                let want = format!("/{}", want.split_once(':').map(|(_, r)| r).unwrap_or(&want).trim_start_matches('/'));
                app.contains('/') && (want == dir || want.starts_with(&format!("{dir}/")))
            };
            let game = library["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(&app) || x["catalogItemId"].as_str() == Some(&app)).or_else(|| g.iter().find(by_path)));
            let Some(game) = game else {
                log(&format!("epic link: {app} isn't in weener's library; opening Steam"));
                open_steam(&weener_dir, "steam://open/games");
                return 0;
            };
            let app_name = game["appName"].as_str().unwrap_or(&app).to_string();
            let shortcuts: Value = std::fs::read_to_string(data.join("shortcuts.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let map = if shortcuts["map"].is_object() { &shortcuts["map"] } else { &shortcuts };
            let Some(app_id) = map[&app_name]["appId"].as_u64() else {
                open_steam(&weener_dir, "steam://open/games");
                return 0;
            };
            if action == "verify" || action == "repair" {
                // Steam's Verify integrity (a repair: damaged files download again), started by
                // epicd, which runs with Steam; Steam's library opens on the game.
                let dir = data.join("launch");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("verify.txt"), &app_name);
                log(&format!("epic link: checking {app_name}'s files"));
                open_steam(&weener_dir, &format!("steam://nav/games/details/{app_id}"));
                return 0;
            }
            if action == "uninstall" {
                // From Windows' Installed apps (winapps.rs): Steam's own uninstall confirm, shown by
                // weener's UI once Steam is up (epicd reads the request).
                if !game["installed"].is_null() {
                    let dir = data.join("launch");
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(dir.join("uninstall.txt"), &app_name);
                    log(&format!("epic link: uninstall {app_name} asked for"));
                }
                open_steam(&weener_dir, "steam://open/main");
                return 0;
            }
            if action == "install" || game["installed"].is_null() {
                // Steam's own install flow (weener's install dialog for Epic games).
                open_steam(&weener_dir, &format!("steam://install/{app_id}"));
                return 0;
            }
            // Already running (weener's launch file exists): Steam won't start a second copy, and
            // arguments kept for "the next launch" would send a later, unrelated launch there.
            let running = data.join("launch").join(format!("{}.json", crate::launch::file_name(&app_name))).exists();
            if running {
                log(&format!("epic link: {app_name} is already running; nothing passed"));
                open_steam(&weener_dir, &format!("steam://rungameid/{}", (app_id << 32) | 0x0200_0000));
                return 0;
            }
            // Only the switches Epic's website links use (fortnite.com islands), with plain values:
            // a link can't hand a game arbitrary command-line switches (security review, 2026-12-09:
            // -ExecCmds, -ini:, log paths, -AUTH_…). Everything else is dropped and logged.
            let (args, dropped): (Vec<String>, Vec<String>) = args.into_iter().partition(|a| allowed_link_arg(a));
            if !dropped.is_empty() {
                log(&format!("epic link: {} argument(s) not passed to the game: {}", dropped.len(), dropped.iter().map(|d| d.split('=').next().unwrap_or("")).collect::<Vec<_>>().join(" ")));
            }
            if !args.is_empty() {
                // Handed to the next launch of this game only (epicd launch reads and deletes it).
                let dir = data.join("launch");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join(format!("{}.args", crate::launch::file_name(&app_name))), args.join("\n"));
            }
            let game_id = (app_id << 32) | 0x0200_0000;
            open_steam(&weener_dir, &format!("steam://rungameid/{game_id}"));
        }
        Request::Store(page) => {
            // epicd (running with Steam) opens it in Steam's browser.
            let _ = std::fs::create_dir_all(data.join("launch"));
            let _ = std::fs::write(data.join("launch").join("open-url.txt"), page);
            open_steam(&weener_dir, "steam://open/main");
        }
        Request::Library => open_steam(&weener_dir, "steam://nav/library"),
        Request::Other => open_steam(&weener_dir, "steam://open/main"),
    }
    0
}

/// Makes this epicd the handler for Epic launcher links for the current Windows user (once;
/// rewritten if it points elsewhere, e.g. after the Steam folder moved).
pub fn register() {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else { return };
        let command = format!("\"{}\" uri \"%1\"", exe.display());
        let key = format!("HKCU\\Software\\Classes\\{SCHEME}");
        let current = std::process::Command::new("reg")
            .args(["query", &format!("{key}\\shell\\open\\command"), "/ve"])
            .creation_flags_hidden()
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if current.contains(&command) {
            return;
        }
        let run = |args: &[&str]| {
            let _ = std::process::Command::new("reg").args(args).creation_flags_hidden().output();
        };
        run(&["add", &key, "/ve", "/d", "URL:Epic Games Launcher (weener)", "/f"]);
        run(&["add", &key, "/v", "URL Protocol", "/d", "", "/f"]);
        run(&["add", &format!("{key}\\shell\\open\\command"), "/ve", "/d", &command, "/f"]);
        log("Epic launcher links now open through weener (HKCU)");
    }
}

#[cfg(windows)]
trait HiddenExt {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}
#[cfg(windows)]
impl HiddenExt for std::process::Command {
    fn creation_flags_hidden(&mut self) -> &mut Self {
        crate::sys::hide_window(self);
        self
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn link_args_allow_list() {
        assert!(super::allowed_link_arg("-IslandOverride=1234-5678-9012"));
        assert!(super::allowed_link_arg("-src=0"));
        assert!(!super::allowed_link_arg("-ExecCmds=quit"));
        assert!(!super::allowed_link_arg("-IslandOverride=a b"));
        assert!(!super::allowed_link_arg("-AUTH_PASSWORD=x"));
    }

    use super::*;

    #[test]
    fn launch_links() {
        assert_eq!(
            parse("com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true"),
            Request::App { app: "Fortnite".into(), action: "launch".into(), args: vec![] }
        );
        assert_eq!(parse("com.epicgames.launcher://apps/Sugar?action=install"), Request::App { app: "Sugar".into(), action: "install".into(), args: vec![] });
        let Request::App { args, .. } = parse("com.epicgames.launcher://apps/Fortnite?action=launch&silent=true&params=-island%3D1234-5678-9012") else { panic!() };
        assert_eq!(args, vec!["-island=1234-5678-9012".to_string()]);
        // fortnite.com's island links.
        let Request::App { args, .. } = parse("com.epicgames.launcher://apps/fn%3A4fe75bbc5a674f4f9b356b5c90567da5%3AFortnite?action=launch&silent=true&arg=-IslandOverride%3Dexperience_blitz&arg=-src%3D0&arg=-pl%3D02") else { panic!() };
        assert_eq!(args, vec!["-IslandOverride=experience_blitz", "-src=0", "-pl=02"]);
        assert_eq!(parse("com.epicgames.launcher://store/p/fortnite"), Request::Store("https://store.epicgames.com/p/fortnite".into()));
        assert_eq!(parse("com.epicgames.launcher://library"), Request::Library);
        assert_eq!(parse("com.epicgames.launcher://store/library?sort=PurchaseDate&collectionId=ALL"), Request::Library);
        assert_eq!(parse("com.epicgames.launcher://settings"), Request::Other);
    }
}
