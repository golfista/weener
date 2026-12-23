//! Epic games in Steam's library folders, the way Steam finds its own (user, 2026-12-08: "if i put
//! a sd card from one pc to another will egs games show").
//!
//! Steam knows what a library folder holds from its `steamapps\appmanifest_<appid>.acf` files, so a
//! drive or SD card moved to another PC shows its games there at once. weener does the same for
//! Epic games installed in a Steam library (`<library>\steamapps\epic\<Game>`): each gets a
//! `weenermanifest_<AppName>.json` next to its folder. On any PC, weener reads Steam's library
//! folders, and a manifest whose game isn't installed here is taken over in place (`legendary
//! import`, nothing is downloaded) for a signed-in account that owns the game.
//!
//! Installing into a folder that already holds the game (Steam's "discovering existing files")
//! takes those files over and repairs them instead of downloading everything (jobs.rs).

use crate::state::State;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A folder name from a manifest: one name, nothing that leaves the library's `steamapps\epic` (no
/// separators, `..` or drive letters). Manifests sit on drives and SD cards that move between PCs
/// (review 2026-12-15 R9).
pub fn safe_dir_name(d: &str) -> Option<&str> {
    let bad = d.is_empty() || d == "." || d == ".." || d.contains(['/', '\\', ':']) || d.ends_with(['.', ' ']);
    (!bad).then_some(d)
}

/// Steam's library folders, from `<Steam>\steamapps\libraryfolders.vdf` (the Steam folder first).
pub fn library_folders(steam: &Path) -> Vec<PathBuf> {
    let mut out = vec![steam.to_path_buf()];
    let text = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("\"path\"") {
            let v = rest.trim().trim_matches('"').replace("\\\\", "\\");
            let p = PathBuf::from(v);
            if !out.iter().any(|x| x.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
                out.push(p);
            }
        }
    }
    out
}

fn epic_dir(library: &Path) -> PathBuf {
    library.join("steamapps").join("epic")
}

fn manifest_file(epic: &Path, app: &str) -> PathBuf {
    epic.join(format!("weenermanifest_{}.json", crate::launch::file_name(app)))
}

/// The `steamapps\epic` folder an install path is directly in, if it's in a Steam library.
fn library_epic_dir(libraries: &[PathBuf], install: &Path) -> Option<PathBuf> {
    let parent = install.parent()?;
    libraries.iter().map(|l| epic_dir(l)).find(|e| e.to_string_lossy().eq_ignore_ascii_case(&parent.to_string_lossy()))
}

/// Writes (or refreshes) the manifest of every Epic game installed in a Steam library folder.
pub fn write_manifests(state: &State, lib: &Value) {
    let steam = state.steam_dir.as_path();
    let libraries = library_folders(steam);
    for g in lib["games"].as_array().into_iter().flatten() {
        let (Some(app), Some(path)) = (g["appName"].as_str(), g["installed"]["path"].as_str()) else { continue };
        // a game's mode (rpc add_launch_modes) is its base game's install, not one of its own
        if g["launchVia"].is_string() {
            continue;
        }
        let install = PathBuf::from(path);
        let Some(epic) = library_epic_dir(&libraries, &install) else { continue };
        let m = json!({
            "appName": app,
            "title": g["title"],
            "installDir": install.file_name().map(|f| f.to_string_lossy().to_string()),
            "version": g["installed"]["version"],
            "namespace": g["namespace"],
            "catalogItemId": g["catalogItemId"],
        });
        let file = manifest_file(&epic, app);
        let text = m.to_string();
        if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
            let _ = crate::sys::write_atomic(&file, text);
        }
    }
    // Like Steam's appmanifest: a manifest whose game folder is gone (moved to another drive,
    // uninstalled) is removed. One whose folder is there stays, even for a game not installed
    // here (a drive from another PC).
    for library in &libraries {
        let epic = epic_dir(library);
        let Ok(entries) = std::fs::read_dir(&epic) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("weenermanifest_") || !name.ends_with(".json") {
                continue;
            }
            let Some(m) = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
            // (a manifest with an unsafe name is left alone: it is neither trusted nor deleted)
            let Some(dir) = m["installDir"].as_str().and_then(safe_dir_name) else { continue };
            if !epic.join(dir).is_dir() {
                let _ = std::fs::remove_file(e.path());
                crate::log(&format!("library folder: removed the manifest of {} (folder gone)", m["appName"].as_str().unwrap_or("?")));
            }
        }
    }
}

/// The folder a game is installed to in a library's `steamapps\epic`, if one is there with files:
/// from its manifest, else the folder legendary would make (its metadata's FolderName).
pub fn existing_install(base: &Path, app: &str, cfg: &Path) -> Option<PathBuf> {
    let from_manifest = std::fs::read_to_string(manifest_file(base, app)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|m| m["installDir"].as_str().and_then(safe_dir_name).map(|d| base.join(d)));
    let from_metadata = std::fs::read_to_string(cfg.join("metadata").join(format!("{app}.json")))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|m| m["metadata"]["customAttributes"]["FolderName"]["value"].as_str().map(|d| base.join(d)));
    [from_manifest, from_metadata].into_iter().flatten().find(|d| std::fs::read_dir(d).map(|mut it| it.next().is_some()).unwrap_or(false))
}

/// Takes over Epic games found in Steam's library folders that aren't installed on this PC.
/// Returns how many were taken over.
pub fn import_found(state: &Arc<State>, lib: &Value) -> usize {
    let steam = state.steam_dir.as_path();
    let installed: Vec<&str> = lib["games"].as_array().into_iter().flatten().filter(|g| g["installed"].is_object()).filter_map(|g| g["appName"].as_str()).collect();
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    let mut taken = 0;
    for library in library_folders(steam) {
        let epic = epic_dir(&library);
        let Ok(entries) = std::fs::read_dir(&epic) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("weenermanifest_") || !name.ends_with(".json") {
                continue;
            }
            let Some(m) = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
            let (Some(app), Some(dir)) = (m["appName"].as_str(), m["installDir"].as_str().and_then(safe_dir_name)) else { continue };
            let folder = epic.join(dir);
            if installed.contains(&app) || !folder.is_dir() {
                continue;
            }
            // An account that owns the game (the active one first).
            let owners: Vec<String> = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).and_then(|g| g["owners"].as_array()).map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let Some(account) = active.clone().filter(|a| owners.contains(a)).or_else(|| owners.first().cloned()) else { continue };
            let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
            let result = {
                let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
                state.legendary.run(&cfg, &["import", app, &folder.to_string_lossy(), "--with-dlcs"])
            };
            match result {
                Ok(o) if o.ok => {
                    crate::log(&format!("library folder: took over {app} in {}", folder.display()));
                    crate::jobs::check_import(state, &account, app);
                    taken += 1;
                }
                Ok(o) => crate::log(&format!("library folder: couldn't take over {app}: {}", crate::legendary::last_error(&o.stderr))),
                Err(e) => crate::log(&format!("library folder: couldn't take over {app}: {e}")),
            }
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_library_folders() {
        let dir = std::env::temp_dir().join(format!("weener-libscan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("steamapps")).unwrap();
        std::fs::write(dir.join("steamapps").join("libraryfolders.vdf"), "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"Q:\\\\SteamLibrary\"\n\t}\n}\n").unwrap();
        let libs = super::library_folders(&dir);
        assert_eq!(libs.len(), 3);
        assert_eq!(libs[2].to_string_lossy(), "Q:\\SteamLibrary");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod safe_name_tests {
    #[test]
    fn manifest_folder_names_stay_inside_the_library() {
        assert_eq!(super::safe_dir_name("Fortnite"), Some("Fortnite"));
        assert_eq!(super::safe_dir_name("Rocket League"), Some("Rocket League"));
        for bad in ["", ".", "..", "..\\..\\X", "a/b", "C:\\Windows", "D:", "x\\y"] {
            assert_eq!(super::safe_dir_name(bad), None, "{bad}");
        }
    }
}
