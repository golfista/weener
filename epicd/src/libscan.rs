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

/// Every game's manifest in Steam's library folders.
pub fn manifests(steam: &Path) -> Vec<PathBuf> {
    let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("weenermanifest_") && n.ends_with(".json"));
    library_folders(steam).iter().filter_map(|l| std::fs::read_dir(epic_dir(l)).ok()).flat_map(|d| d.flatten().map(|e| e.path())).filter(named).collect()
}

fn manifest_file(epic: &Path, app: &str) -> PathBuf {
    epic.join(format!("weenermanifest_{}.json", crate::launch::file_name(app)))
}

fn list_file(epic: &Path, app: &str) -> PathBuf {
    epic.join(format!("weenerfiles_{}.json", crate::launch::file_name(app)))
}

/// Epic's own files of an installed build that are on disk at their size: `[["relative/path", size], ...]`.
/// Saves, mods and logs in the folder, a mod in place of Epic's file, and parts not installed aren't in it.
fn own_files(root: &Path, files: &Value) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = files
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["filename"].as_str()?.replace('\\', "/"), f["file_size"].as_u64()?)))
        .filter(|(f, size)| crate::lan::safe_join(root, f).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.is_file() && m.len() == *size))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Beside the manifest, on a PC whose own program hands finished games on to the other people there
/// (shared.rs; user, 2027-01-01: "remember the game files need to share", "same for other egs games"): which
/// files are Epic's, `weenerfiles_<AppName>.json` `{ appName, version, files }`. Not there while a job
/// changes the game. An add-on's files that the game's own build doesn't list aren't in it: not
/// everybody who owns the game owns the add-on.
pub fn write_file_list(state: &State, cfg: &Path, app: &str) {
    if !crate::shared::on() {
        return;
    }
    let (root, version, files) = match crate::lan::installed_files(state, cfg, app) {
        Ok(f) => f,
        Err(e) => return crate::log(&format!("{app}: no list of its files: {e}")),
    };
    let Some(epic) = library_epic_dir(&library_folders(&state.steam_dir), &root) else { return };
    let list = own_files(&root, &files);
    if !list.is_empty() {
        let _ = crate::sys::write_atomic(list_file(&epic, app), json!({ "appName": app, "version": version, "files": list }).to_string());
    }
}

/// The game is about to change: its list goes until the job is done.
pub fn drop_file_list(state: &State, app: &str) {
    if crate::shared::on() {
        for l in library_folders(&state.steam_dir) {
            let _ = std::fs::remove_file(list_file(&epic_dir(&l), app));
        }
    }
}

/// What the library folders say about an app that isn't installed there after all.
pub fn drop_notes(state: &State, app: &str) {
    for l in library_folders(&state.steam_dir) {
        let epic = epic_dir(&l);
        let _ = std::fs::remove_file(manifest_file(&epic, app));
        let _ = std::fs::remove_file(list_file(&epic, app));
    }
}

/// The lists of games installed before there were any, or whose list is of another build.
fn write_missing_lists(state: &Arc<State>, lib: &Value) {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::SeqCst;
    if !crate::shared::on() || BUSY.swap(true, SeqCst) {
        return;
    }
    let (state, lib) = (state.clone(), lib.clone());
    std::thread::spawn(move || {
        let libraries = library_folders(&state.steam_dir);
        for g in lib["games"].as_array().into_iter().flatten().filter(|g| !g["launchVia"].is_string()) {
            let i = &g["installed"];
            let (Some(app), Some(path), Some(account)) = (g["appName"].as_str(), i["path"].as_str(), i["accountId"].as_str()) else { continue };
            let Some(epic) = library_epic_dir(&libraries, Path::new(path)) else { continue };
            let has = std::fs::read_to_string(list_file(&epic, app)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
            let changing = || state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().any(|j| j.app_name == app && matches!(j.state.as_str(), "queued" | "running" | "paused"));
            if has.is_some_and(|h| h["version"] == i["version"]) || changing() {
                continue;
            }
            let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(account);
            write_file_list(&state, &cfg, app);
            // (a job that began meanwhile had dropped the list)
            if changing() {
                drop_file_list(&state, app);
            }
        }
        BUSY.store(false, SeqCst);
    });
}

/// The `steamapps\epic` folder an install path is directly in, if it's in a Steam library.
fn library_epic_dir(libraries: &[PathBuf], install: &Path) -> Option<PathBuf> {
    let parent = install.parent()?;
    libraries.iter().map(|l| epic_dir(l)).find(|e| e.to_string_lossy().eq_ignore_ascii_case(&parent.to_string_lossy()))
}

/// Writes (or refreshes) the manifest of every Epic game installed in a Steam library folder.
pub fn write_manifests(state: &Arc<State>, lib: &Value) {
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
                if let Some(app) = m["appName"].as_str() {
                    let _ = std::fs::remove_file(list_file(&epic, app));
                }
                crate::log(&format!("library folder: removed the manifest of {} (folder gone)", m["appName"].as_str().unwrap_or("?")));
            }
        }
    }
    write_missing_lists(state, lib);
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
                crate::addons::import(state, &cfg, app, &folder)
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
    fn only_epics_files_at_their_size_are_listed() {
        let d = std::env::temp_dir().join(format!("weener-ownfiles-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Game/Content")).unwrap();
        for (f, n) in [("Game/a.pak", 3), ("Game/Content/b.pak", 5), ("Game/modded.pak", 9), ("Game/save.sav", 4)] {
            std::fs::write(d.join(f), vec![0u8; n]).unwrap();
        }
        std::fs::write(d.join("outside"), b"123").unwrap();
        let f = |n: &str, s: u64| serde_json::json!({ "filename": n, "file_size": s, "sha_hash": "x", "install_tags": [] });
        let files = serde_json::json!([f("Content/b.pak", 5), f("a.pak", 3), f("modded.pak", 8), f("not-installed.pak", 7), f("../outside", 3)]);
        assert_eq!(super::own_files(&d.join("Game"), &files), [("Content/b.pak".to_string(), 5), ("a.pak".to_string(), 3)]);
        let _ = std::fs::remove_dir_all(d);
    }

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
