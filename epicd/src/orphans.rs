//! Installed games of a removed Epic account stay in the library, the way Steam keeps an installed
//! game whose licence is gone (user, 2026-12-11: installed games stay, "with a purchase button like
//! steam"). With no signed-in owner the UI shows Steam's Purchase state (ownership.ts); once an
//! account that owns the game is signed in, it is registered with that account in place
//! (`legendary import`, nothing downloaded). Kept in `data\orphan-installs.json`:
//! { AppName: <the game's library entry, installed = { source: "orphan", path, version, size }> }.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

fn file(data: &Path) -> PathBuf {
    data.join("orphan-installs.json")
}

pub fn load(data: &Path) -> Map<String, Value> {
    std::fs::read_to_string(file(data)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

fn save(data: &Path, map: &Map<String, Value>) {
    if map.is_empty() {
        let _ = std::fs::remove_file(file(data));
    } else {
        let _ = crate::sys::write_atomic(file(data), Value::Object(map.clone()).to_string());
    }
}

fn installed_list(cfg: &Path) -> Map<String, Value> {
    std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// Called before a removed account's folder is deleted: its installed games that no remaining
/// account has installed are kept (a DLC only when it has its own library entry, like Unreal
/// Editor for Fortnite). Returns how many were kept.
pub fn keep_from(data: &Path, cfg: &Path, others: &[PathBuf], lib: &Value) -> usize {
    let elsewhere: HashSet<String> = others.iter().flat_map(|c| installed_list(c).into_iter().map(|(k, _)| k)).collect();
    let mut map = load(data);
    let mut kept = 0;
    for (app, i) in installed_list(cfg) {
        if elsewhere.contains(&app) {
            continue;
        }
        let Some(path) = i["install_path"].as_str().filter(|p| Path::new(p).is_dir()) else { continue };
        let entry = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app.as_str())).cloned();
        if entry.is_none() && i["is_dlc"].as_bool() == Some(true) {
            continue; // plays inside its base game
        }
        let mut g = entry.unwrap_or_else(|| json!({ "appName": app, "title": i["title"].as_str().unwrap_or(&app), "images": {} }));
        if let Some(o) = g.as_object_mut() {
            for k in ["epicPlaytime", "epicPlaytimeBy", "preorder"] {
                o.remove(k);
            }
        }
        g["owners"] = json!([]);
        g["installed"] = json!({
            "source": "orphan",
            "path": path,
            "version": i["version"],
            "size": g["installed"]["size"].as_u64().or(i["install_size"].as_u64()),
        });
        map.insert(app, g);
        kept += 1;
    }
    save(data, &map);
    kept
}

/// Puts the kept installs into a freshly built library: a game no signed-in account lists comes
/// back as it was (no owners), a game an account owns but hasn't installed shows as installed
/// (it is registered with that account right after, `pending`). A kept game whose folder is gone,
/// or that an account has installed again, is forgotten.
pub fn merge(data: &Path, games: &mut BTreeMap<String, Value>) {
    let mut map = load(data);
    let before = map.len();
    map.retain(|app, g| {
        if !g["installed"]["path"].as_str().is_some_and(|p| Path::new(p).is_dir()) {
            return false;
        }
        match games.get_mut(app) {
            Some(entry) if entry["installed"]["accountId"].is_string() => false,
            Some(entry) => {
                if entry["installed"].is_null() || entry["installed"]["source"].as_str() == Some("orphan") {
                    entry["installed"] = g["installed"].clone();
                }
                true
            }
            None => {
                games.insert(app.clone(), g.clone());
                true
            }
        }
    });
    if map.len() != before {
        save(data, &map);
    }
}

/// Kept installs that a signed-in account owns again: (AppName, folder, owners).
pub fn pending(lib: &Value) -> Vec<(String, String, Vec<String>)> {
    lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["installed"]["source"].as_str() == Some("orphan"))
        .filter_map(|g| {
            let owners: Vec<String> = g["owners"].as_array()?.iter().filter_map(|o| o.as_str().map(str::to_string)).collect();
            if owners.is_empty() {
                return None;
            }
            Some((g["appName"].as_str()?.to_string(), g["installed"]["path"].as_str()?.to_string(), owners))
        })
        .collect()
}

/// The game is registered with an account again, or uninstalled: no longer kept.
pub fn forget(data: &Path, app: &str) {
    let mut map = load(data);
    if map.remove(app).is_some() {
        save(data, &map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("weener-orphans-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn keeps_only_games_no_other_account_installed() {
        let root = tmp("keep");
        let data = root.join("data");
        let gone = root.join("gone");
        let other = root.join("other");
        let game_dir = root.join("games").join("A");
        let b_dir = root.join("games").join("B");
        for d in [&data, &gone, &other, &game_dir, &b_dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let p = |d: &PathBuf| d.to_string_lossy().to_string();
        std::fs::write(gone.join("installed.json"), json!({
            "A": { "install_path": p(&game_dir), "version": "1", "install_size": 5, "title": "Game A" },
            "B": { "install_path": p(&b_dir), "version": "2" },
            "D": { "install_path": p(&game_dir), "is_dlc": true },
        }).to_string()).unwrap();
        std::fs::write(other.join("installed.json"), json!({ "B": { "install_path": p(&b_dir) } }).to_string()).unwrap();
        let lib = json!({ "games": [ { "appName": "A", "title": "Game A", "owners": ["gone"], "epicPlaytime": 9, "installed": { "accountId": "gone", "size": 7 } } ] });
        assert_eq!(keep_from(&data, &gone, &[other.clone()], &lib), 1);
        let kept = load(&data);
        assert_eq!(kept["A"]["owners"], json!([]));
        assert_eq!(kept["A"]["installed"]["source"], json!("orphan"));
        assert_eq!(kept["A"]["installed"]["size"], json!(7));
        assert!(kept["A"].get("epicPlaytime").is_none());

        // Back in a library nobody owns it in; then owned again; then installed by an account.
        let mut games = BTreeMap::new();
        merge(&data, &mut games);
        assert_eq!(games["A"]["installed"]["source"], json!("orphan"));
        let mut games = BTreeMap::from([("A".to_string(), json!({ "appName": "A", "owners": ["new"], "installed": null }))]);
        merge(&data, &mut games);
        let lib = json!({ "games": games.values().cloned().collect::<Vec<_>>() });
        assert_eq!(pending(&lib), vec![("A".to_string(), p(&game_dir), vec!["new".to_string()])]);
        let mut games = BTreeMap::from([("A".to_string(), json!({ "appName": "A", "owners": ["new"], "installed": { "accountId": "new" } }))]);
        merge(&data, &mut games);
        assert!(load(&data).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
