//! A game's owned add-ons at install and import. legendary's `--with-dlcs` takes every one of them,
//! also programs of their own: installing Fortnite brought the Unreal Editor for Fortnite along
//! (26 GB), and taking over a Fortnite folder "found" the editor by one file both builds have and
//! then downloaded the rest of it (found 2027-01-01, before an install on a Linux PC with 61 GB free).
//! Epic marks such programs `addons/launchable` (also Fortnite's modes, which need no files). They are
//! installed only when the person ticks them in Steam's DLC list, and taken over only when their
//! program is really in the folder.

use crate::state::State;
use serde_json::Value;
use std::path::Path;

fn read(p: &Path) -> Option<Value> {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// The add-ons the account of `cfg` owns for a game with something to download, as legendary lists
/// them: (content, programs of their own).
pub fn owned(cfg: &Path, app: &str) -> (Vec<String>, Vec<String>) {
    let meta = |a: &str| read(&cfg.join("metadata").join(format!("{a}.json")));
    let Some(id) = meta(app).and_then(|m| m["metadata"]["id"].as_str().map(str::to_string)) else { return Default::default() };
    let assets = read(&cfg.join("assets.json")).unwrap_or(Value::Null);
    let (mut content, mut programs) = (Vec::new(), Vec::new());
    for a in assets["Windows"].as_array().into_iter().flatten().filter_map(|x| x["app_name"].as_str()) {
        let Some(m) = meta(a).filter(|m| m["metadata"]["mainGameItem"]["id"].as_str() == Some(id.as_str())) else { continue };
        if launchable(&m) { programs.push(a.to_string()) } else { content.push(a.to_string()) }
    }
    (content, programs)
}

fn launchable(meta: &Value) -> bool {
    meta["metadata"]["categories"].as_array().into_iter().flatten().any(|c| c["path"].as_str() == Some("addons/launchable"))
}

/// Whether an add-on's own program is in the game's folder (Epic names its processes).
fn program_there(cfg: &Path, addon: &str, dir: &Path) -> bool {
    let meta = read(&cfg.join("metadata").join(format!("{addon}.json"))).unwrap_or(Value::Null);
    let Some(exe) = meta["metadata"]["customAttributes"]["DlcProcessNames"]["value"].as_str().and_then(|v| v.split(',').next()).map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()) else { return false };
    fn find(dir: &Path, exe: &str, depth: u32) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else { return false };
        let mut subs = Vec::new();
        for e in entries.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => subs.push(e.path()),
                Ok(t) if t.is_file() && e.file_name().to_string_lossy().to_ascii_lowercase() == exe => return true,
                _ => {}
            }
        }
        depth > 0 && subs.iter().any(|d| find(d, exe, depth - 1))
    }
    find(dir, &exe, 4)
}

/// Registers a game folder that is already on disk with its add-ons (`legendary import`): an add-on
/// that is a program of its own only when that program is there.
pub fn import(state: &State, cfg: &Path, app: &str, dir: &Path) -> Result<crate::legendary::Output, String> {
    let folder = dir.to_string_lossy().into_owned();
    let (content, programs) = owned(cfg, app);
    if programs.is_empty() {
        return state.legendary.run(cfg, &["import", app, &folder, "--with-dlcs"]);
    }
    let out = state.legendary.run(cfg, &["import", app, &folder, "--skip-dlcs"])?;
    if !out.ok {
        return Ok(out);
    }
    for a in content.iter().chain(programs.iter().filter(|a| program_there(cfg, a, dir))) {
        if let Err(e) = register(state, cfg, a, dir) {
            crate::log(&format!("{app}: add-on {a} not registered: {e}"));
        }
    }
    Ok(out)
}

/// Registers one add-on whose files are in its game's folder.
pub fn register(state: &State, cfg: &Path, addon: &str, dir: &Path) -> Result<(), String> {
    let o = state.legendary.run(cfg, &["import", addon, &dir.to_string_lossy(), "--skip-dlcs"])?;
    if o.ok { Ok(()) } else { Err(crate::legendary::last_error(&o.stderr)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// By hand, real data, only read: WEENER_DATA = a weener data folder.
    #[test]
    #[ignore]
    fn real_programs() {
        let data = std::path::PathBuf::from(std::env::var("WEENER_DATA").expect("WEENER_DATA"));
        for (n, acct) in std::fs::read_dir(data.join("accounts")).unwrap().flatten().enumerate() {
            let cfg = acct.path();
            let games: Vec<String> = read(&cfg.join("assets.json")).unwrap_or(Value::Null)["Windows"].as_array().into_iter().flatten().filter_map(|x| x["app_name"].as_str().map(str::to_string)).collect();
            for g in &games {
                let (content, programs) = owned(&cfg, g);
                if !programs.is_empty() {
                    println!("account {n}: {g}: with the game {content:?}; left out {programs:?}");
                }
            }
            println!("account {n}: {} items looked at", games.len());
        }
    }

    #[test]
    fn programs_are_told_from_content() {
        let dir = std::env::temp_dir().join(format!("weener-addons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("metadata")).unwrap();
        let put = |a: &str, v: Value| std::fs::write(dir.join("metadata").join(format!("{a}.json")), v.to_string()).unwrap();
        let addon = |game: &str, cat: &str| json!({ "metadata": { "mainGameItem": { "id": game }, "categories": [{ "path": cat }, { "path": "addons" }] } });
        put("Game", json!({ "metadata": { "id": "g1" } }));
        put("Content", addon("g1", "hidden"));
        let mut editor = addon("g1", "addons/launchable");
        editor["metadata"]["customAttributes"]["DlcProcessNames"]["value"] = json!("Editor-Win64.exe,Crash.exe");
        put("Editor", editor);
        put("Mode", addon("g1", "addons/launchable"));
        put("Other", addon("g2", "addons"));
        put("NotOwned", addon("g1", "addons"));
        let list: Vec<Value> = ["Game", "Content", "Editor", "Mode", "Other"].iter().map(|a| json!({ "app_name": a })).collect();
        std::fs::write(dir.join("assets.json"), json!({ "Windows": list }).to_string()).unwrap();
        assert_eq!(owned(&dir, "Game"), (vec!["Content".to_string()], vec!["Editor".to_string(), "Mode".to_string()]));
        assert_eq!(owned(&dir, "Other"), (vec![], vec![]));
        // the editor counts as there only with its program, not for a file it shares with the game
        let game = dir.join("game");
        std::fs::create_dir_all(game.join("A").join("Win64")).unwrap();
        std::fs::write(game.join("shared.dll"), b"x").unwrap();
        assert!(!program_there(&dir, "Editor", &game) && !program_there(&dir, "Mode", &game));
        std::fs::write(game.join("A").join("Win64").join("editor-win64.EXE"), b"x").unwrap();
        assert!(program_there(&dir, "Editor", &game) && !program_there(&dir, "Mode", &game));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
