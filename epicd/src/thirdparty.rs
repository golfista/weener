//! Epic games installed by other launchers, for the guide's import (user, 2026-12-16: "in the Steam
//! Deck and Linux devices specifically, for the Epic Games Launcher import, do also Heroic, because a
//! lot of people use Heroic Games Launcher and other third-party ones, so try to include all of
//! those"). Two kinds:
//!
//! - **legendary's install list** (`installed.json`, native paths): Heroic (its own legendary, normal
//!   and Flatpak), legendary itself (also what Unifideck and Rare use), legendary's Flatpak (Junk
//!   Store), Rare's Flatpak; Heroic and legendary on Windows too;
//! - **the Epic Games Launcher inside Wine/Proton** (its `*.item` manifests in a prefix, Windows
//!   paths turned into this PC's): Steam's Proton prefixes (NonSteamLaunchers, the launcher added to
//!   Steam), Lutris, Bottles, `~/.wine`, `~/Games/*`.
//!
//! The games come back in [`crate::egl::scan`]'s shape plus `source` (where they were found). They are
//! imported in place with `legendary import` (nothing copied), so the other launcher keeps working.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

static STEAM_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Steam's folder (its Proton prefixes and other libraries are found from it).
pub fn init(steam: &Path) {
    let _ = STEAM_DIR.set(steam.to_path_buf());
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Where legendary-style install lists live, with the name the guide shows.
fn legendary_lists() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    let Some(h) = home() else { return out };
    if cfg!(windows) {
        if let Some(a) = std::env::var_os("APPDATA").map(PathBuf::from) {
            out.push(("Heroic", a.join("heroic").join("legendaryConfig").join("legendary").join("installed.json")));
        }
        out.push(("legendary", h.join(".config").join("legendary").join("installed.json")));
        return out;
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| h.join(".config"));
    let flat = |id: &str| h.join(".var").join("app").join(id).join("config");
    out.push(("Heroic", config.join("heroic").join("legendaryConfig").join("legendary").join("installed.json")));
    out.push(("Heroic", flat("com.heroicgameslauncher.hgl").join("heroic").join("legendaryConfig").join("legendary").join("installed.json")));
    // legendary's own folder: legendary, Unifideck, Rare (not Flatpak)
    out.push(("legendary", config.join("legendary").join("installed.json")));
    // Junk Store runs legendary's Flatpak
    out.push(("legendary", flat("com.github.derrod.legendary").join("legendary").join("installed.json")));
    out.push(("Rare", flat("io.github.dummerle.rare").join("legendary").join("installed.json")));
    out
}

/// legendary's `installed.json` → games (base games whose folder exists).
pub fn from_legendary_list(text: &str, source: &str, exists: &dyn Fn(&Path) -> bool) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    let Some(map) = v.as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for (app, g) in map {
        let path = g["install_path"].as_str().unwrap_or_default();
        if g["is_dlc"] == json!(true) || path.is_empty() || !exists(Path::new(path)) {
            continue;
        }
        out.push(json!({
            "appName": g["app_name"].as_str().unwrap_or(app),
            "title": g["title"],
            "installLocation": path,
            "installSize": g["install_size"],
            "version": g["version"],
            "namespace": Value::Null,
            "catalogItemId": Value::Null,
            "source": source,
        }));
    }
    out
}

/// Wine/Proton prefixes that may hold the Epic Games Launcher, with the name the guide shows.
fn prefixes() -> Vec<(&'static str, PathBuf)> {
    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    if cfg!(windows) {
        return out;
    }
    let Some(h) = home() else { return out };
    // Steam's Proton prefixes, in every Steam library (the SD card's too)
    if let Some(steam) = STEAM_DIR.get() {
        let mut libs = vec![steam.clone()];
        if let Ok(t) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
            libs.extend(library_paths(&t));
        }
        libs.sort();
        libs.dedup();
        for lib in libs {
            for e in std::fs::read_dir(lib.join("steamapps").join("compatdata")).into_iter().flatten().flatten() {
                out.push(("Proton", e.path().join("pfx")));
            }
        }
    }
    // Lutris: each game's settings name its prefix
    for e in std::fs::read_dir(h.join(".local/share/lutris/games")).into_iter().flatten().flatten() {
        if let Ok(t) = std::fs::read_to_string(e.path()) {
            for line in t.lines() {
                if let Some(p) = line.trim().strip_prefix("prefix:") {
                    let p = p.trim().trim_matches(|c| c == '\'' || c == '"');
                    if !p.is_empty() {
                        out.push(("Lutris", PathBuf::from(p.replace("~/", &format!("{}/", h.display())))));
                    }
                }
            }
        }
    }
    for e in std::fs::read_dir(h.join("Games")).into_iter().flatten().flatten() {
        out.push(("Lutris", e.path()));
    }
    for bottles in [h.join(".local/share/bottles/bottles"), h.join(".var/app/com.usebottles.bottles/data/bottles/bottles")] {
        for e in std::fs::read_dir(bottles).into_iter().flatten().flatten() {
            out.push(("Bottles", e.path()));
        }
    }
    out.push(("Wine", h.join(".wine")));
    out
}

/// `libraryfolders.vdf`'s library paths (Steam's text format: `"path"  "/run/media/…"`).
pub fn library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("\"path\"")?;
            let v = rest.trim().trim_matches('"');
            (!v.is_empty()).then(|| PathBuf::from(v.replace("\\\\", "\\")))
        })
        .collect()
}

/// A Windows path inside a Wine prefix → this PC's path: `C:\…` under `drive_c`, other letters through
/// the prefix's `dosdevices` links (`Z:` is usually `/`).
pub fn prefix_path(prefix: &Path, win: &str) -> Option<PathBuf> {
    let w = win.replace('\\', "/");
    let (drive, rest) = w.split_once(':')?;
    if drive.len() != 1 {
        return None;
    }
    let letter = drive.to_ascii_lowercase();
    let rest = rest.trim_start_matches('/');
    let base = if letter == "c" { prefix.join("drive_c") } else { prefix.join("dosdevices").join(format!("{letter}:")) };
    Some(if rest.is_empty() { base } else { base.join(rest) })
}

/// The Epic Games Launcher's manifests in one prefix → games.
fn from_prefix(prefix: &Path, source: &str) -> Vec<Value> {
    let dir = prefix.join("drive_c/ProgramData/Epic/EpicGamesLauncher/Data/Manifests");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("item") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        if let Some(g) = from_manifest(text.trim_start_matches('\u{feff}'), prefix, source) {
            out.push(g);
        }
    }
    out
}

/// One `*.item` manifest of a launcher in a prefix → a game (complete base games whose folder exists).
pub fn from_manifest(text: &str, prefix: &Path, source: &str) -> Option<Value> {
    let m: Value = serde_json::from_str(text).ok()?;
    if m["bIsIncompleteInstall"] == json!(true) {
        return None;
    }
    let app = m["AppName"].as_str()?;
    let main = m["MainGameAppName"].as_str().unwrap_or_default();
    if !main.is_empty() && main != app {
        return None;
    }
    let loc = prefix_path(prefix, m["InstallLocation"].as_str()?)?;
    if !loc.is_dir() {
        return None;
    }
    Some(json!({
        "appName": app,
        "title": m["DisplayName"],
        "installLocation": loc.to_string_lossy(),
        "installSize": m["InstallSize"],
        "version": m["AppVersionString"],
        "namespace": m["CatalogNamespace"],
        "catalogItemId": m["CatalogItemId"],
        "source": format!("Epic Games Launcher ({source})"),
    }))
}

/// Every game the other launchers have, first find first (a game in two places is listed once).
pub fn scan() -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut push = |g: Value| {
        if !out.iter().any(|x| x["appName"] == g["appName"]) {
            out.push(g);
        }
    };
    let mut seen_lists: Vec<PathBuf> = Vec::new();
    for (source, list) in legendary_lists() {
        // ~/.config may be the same folder by two names
        let real = std::fs::canonicalize(&list).unwrap_or(list.clone());
        if seen_lists.contains(&real) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(&list) else { continue };
        seen_lists.push(real);
        for g in from_legendary_list(&t, source, &|p| p.is_dir()) {
            push(g);
        }
    }
    for (source, prefix) in prefixes() {
        for g in from_prefix(&prefix, source) {
            push(g);
        }
    }
    out
}

/// Where the other launchers were found (for the guide): `[{ name, games }]`, one per launcher name.
pub fn found(games: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for g in games {
        let Some(s) = g["source"].as_str() else { continue };
        if s == "Epic Games Launcher" {
            continue;
        }
        match out.iter_mut().find(|x| x["name"].as_str() == Some(s)) {
            Some(x) => x["games"] = json!(x["games"].as_u64().unwrap_or(0) + 1),
            None => out.push(json!({ "name": s, "games": 1 })),
        }
    }
    out
}

/// After weener moved a game another launcher installed: that launcher's record follows it (legendary's
/// lists only; a launcher in a prefix keeps its old folder, as the Windows launcher's would without
/// egl::repoint).
pub fn repoint(app: &str, from: &Path, to: &Path) {
    for (_, list) in legendary_lists() {
        let Ok(t) = std::fs::read_to_string(&list) else { continue };
        let Ok(mut v) = serde_json::from_str::<Value>(&t) else { continue };
        let Some(g) = v.get_mut(app) else { continue };
        if g["install_path"].as_str().map(Path::new) != Some(from) {
            continue;
        }
        g["install_path"] = json!(to.to_string_lossy());
        if crate::sys::write_atomic(&list, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok() {
            crate::log(&format!("{app}: {} now points at its new folder", list.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legendary_list() {
        let t = r#"{
            "Sugar": { "app_name": "Sugar", "title": "Rocket League", "install_path": "/games/rl", "install_size": 5, "version": "1", "is_dlc": false },
            "Dlc1": { "app_name": "Dlc1", "title": "A DLC", "install_path": "/games/rl", "is_dlc": true },
            "Gone": { "app_name": "Gone", "title": "Moved away", "install_path": "/nowhere" }
        }"#;
        let g = from_legendary_list(t, "Heroic", &|p| p != Path::new("/nowhere"));
        assert_eq!(g.len(), 1);
        assert_eq!(g[0]["appName"], "Sugar");
        assert_eq!(g[0]["source"], "Heroic");
        assert_eq!(g[0]["installLocation"], "/games/rl");
        assert!(from_legendary_list("not json", "x", &|_| true).is_empty());
    }

    #[cfg(unix)] // prefixes are a Linux thing (and paths compare with / here)
    #[test]
    fn windows_paths_in_a_prefix() {
        let pfx = Path::new("/p/pfx");
        assert_eq!(prefix_path(pfx, r"C:\Program Files\Epic Games\Fortnite").unwrap(), Path::new("/p/pfx/drive_c/Program Files/Epic Games/Fortnite"));
        assert_eq!(prefix_path(pfx, r"Z:\home\deck\Games\X").unwrap(), Path::new("/p/pfx/dosdevices/z:/home/deck/Games/X"));
        assert_eq!(prefix_path(pfx, "D:/Games").unwrap(), Path::new("/p/pfx/dosdevices/d:/Games"));
        assert!(prefix_path(pfx, "relative/path").is_none());
    }

    #[test]
    fn library_folders() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/home/deck/.local/share/Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"/run/media/mmcblk0p1\"\n\t}\n}";
        assert_eq!(library_paths(vdf), vec![PathBuf::from("/home/deck/.local/share/Steam"), PathBuf::from("/run/media/mmcblk0p1")]);
    }

    #[test]
    fn manifest_in_a_prefix() {
        let dir = std::env::temp_dir().join(format!("weener-tp-{}", std::process::id()));
        let game = dir.join("drive_c").join("Games").join("Fall Guys");
        std::fs::create_dir_all(&game).unwrap();
        let m = r#"{ "AppName": "0a2d9f6403244d12969e11da6713137b", "DisplayName": "Fall Guys", "InstallLocation": "C:\\Games\\Fall Guys", "MainGameAppName": "0a2d9f6403244d12969e11da6713137b", "bIsIncompleteInstall": false }"#;
        let g = from_manifest(m, &dir, "Proton").unwrap();
        assert_eq!(g["source"], "Epic Games Launcher (Proton)");
        assert_eq!(Path::new(g["installLocation"].as_str().unwrap()), game.as_path());
        let dlc = m.replace("\"MainGameAppName\": \"0a2d9f6403244d12969e11da6713137b\"", "\"MainGameAppName\": \"other\"");
        assert!(from_manifest(&dlc, &dir, "Proton").is_none());
        let missing = m.replace("Fall Guys\",", "Nope\",");
        assert!(from_manifest(&missing, &dir, "Proton").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
