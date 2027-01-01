//! What a PC's own program (a game streaming PC with several people, shared.rs) wants in a game's environment:
//! `"_env": { "NAME": "value" }` in its shared file. That PC loads a small Vulkan layer of its own (a frame rate
//! limit) into every session; its variable switches the layer off for a game.
//!
//! The layer must never be in a game with an anti-cheat (found inside Fortnite's protected process, 2027-01-01):
//! for those the variable is always set, whatever the file says or if it can't be read, and after everything else.
//!
//! Only names that switch something off (`DISABLE_…`) or limit the frame rate are taken from the file: a variable
//! such as LD_PRELOAD would put code into the game.
//!
//! `epicd launch` is started by Steam, without weener's own environment: weener leaves the shared file's path
//! in `data/shared-file`.

use serde_json::Value;
use std::path::Path;

const NO_LAYER: &str = "DISABLE_MIKU_FPS";
const LIMITS: [&str; 2] = ["DXVK_FRAME_RATE", "VKD3D_FRAME_RATE"];
const PATH_FILE: &str = "shared-file";
const FILE_MAX: u64 = 256 * 1024;

type Env = Vec<(String, String)>;

/// For one game: what it starts with (the person's launch options win over it), and what is set after them.
#[derive(Debug, Default, PartialEq)]
pub struct GameEnv {
    pub first: Env,
    pub last: Env,
}

/// The shared file's path for the launcher (weener's start).
pub fn note_path(data: &Path, shared: Option<&Path>) {
    let f = data.join(PATH_FILE);
    let _ = match shared {
        Some(p) => crate::sys::write_atomic(&f, p.to_string_lossy().as_bytes()),
        None => std::fs::remove_file(&f),
    };
}

fn off_switch(name: &str) -> bool {
    name.strip_prefix("DISABLE_").is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
}

/// The file's variables; None: it isn't readable as such a file.
fn wanted(text: &str) -> Option<Env> {
    let v: Value = serde_json::from_str(text).ok()?;
    let all = v.as_object()?;
    let plain = |s: &str| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    Some(
        all.get("_env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .filter(|(k, v)| off_switch(k) && plain(v) || LIMITS.contains(&k.as_str()) && v.len() <= 7 && v.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.0))
            .collect(),
    )
}

/// An Easy Anti-Cheat or BattlEye folder within a few levels of the game's folder. Also true when that can't be
/// told (a folder that can't be read, or far too many).
fn anti_cheat(dir: &Path) -> bool {
    let (mut level, mut seen) = (vec![dir.to_path_buf()], 0);
    for _ in 0..6 {
        let mut below = Vec::new();
        for d in &level {
            let Ok(entries) = std::fs::read_dir(d) else { return true };
            for e in entries {
                let Ok(e) = e else { return true };
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                let Ok(kind) = e.file_type() else { return true };
                // (a linked folder counts by its name, and isn't followed)
                if (kind.is_dir() || kind.is_symlink()) && (name.starts_with("easyanticheat") || name.starts_with("battleye")) {
                    return true;
                }
                if kind.is_dir() {
                    below.push(e.path());
                    seen += 1;
                }
            }
            if seen > 50_000 {
                return true;
            }
        }
        level = below;
    }
    false
}

/// `shared`: None on a PC without such a file; else its text, or None when it can't be read.
fn make(shared: Option<Option<&str>>, protected: bool, set: impl Fn(&str) -> bool) -> GameEnv {
    let off = || (NO_LAYER.to_string(), "1".to_string());
    let listed = shared.map(|t| t.and_then(wanted));
    let mut env = GameEnv::default();
    match listed {
        Some(Some(list)) => env.first = list.into_iter().filter(|(k, _)| !LIMITS.contains(&k.as_str()) || !set(k)).collect(),
        Some(None) => env.first.push(off()),
        None => {}
    }
    if protected {
        env.last = env.first.iter().filter(|(k, _)| off_switch(k) && k != NO_LAYER).cloned().collect();
        env.last.push(off());
    }
    env
}

/// The environment for a game of this PC. `set`: what the person or Steam already set (a frame rate of theirs stays).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn for_game(data: &Path, app: &str, dir: &Path, set: impl Fn(&str) -> bool) -> GameEnv {
    let path = std::fs::read_to_string(data.join(PATH_FILE));
    let text = path.as_ref().ok().and_then(|p| {
        let small = std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= FILE_MAX);
        if small { std::fs::read_to_string(p).ok() } else { None }
    });
    let shared = match &path {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(text.as_deref()),
    };
    make(shared, crate::eac::EAC_GAMES.contains(&app) || anti_cheat(dir), set)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(e: &Env) -> Vec<(&str, &str)> {
        e.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    #[test]
    fn only_off_switches_and_frame_rates_are_taken() {
        let t = r#"{"Game":{"state":"done"},"_env":{"DISABLE_MIKU_FPS":"1","VKD3D_FRAME_RATE":"60","DXVK_FRAME_RATE":"60","LD_PRELOAD":"/tmp/x.so","VK_INSTANCE_LAYERS":"x",
            "WINEDLLOVERRIDES":"x","DISABLE_":"1","DISABLE_x":"1","DISABLE_A":"a b","DISABLE_B":1,"DISABLE_C":""}}"#;
        assert_eq!(pairs(&wanted(t).unwrap()), [("DISABLE_MIKU_FPS", "1"), ("DXVK_FRAME_RATE", "60"), ("VKD3D_FRAME_RATE", "60")]);
        assert_eq!(wanted(r#"{"_env":{"DXVK_FRAME_RATE":"fast","VKD3D_FRAME_RATE":"inf"}}"#), Some(vec![]));
        assert_eq!(wanted("{}"), Some(vec![]));
        assert_eq!((wanted("no json"), wanted("[]")), (None, None));
    }

    #[test]
    fn a_protected_game_never_gets_the_layer() {
        let off = [("DISABLE_MIKU_FPS", "1")];
        let none = |_: &str| false;
        // whatever the file says, without one, and with one that can't be read
        for shared in [None, Some(None), Some(Some("broken")), Some(Some("{}")), Some(Some(r#"{"_env":{"DISABLE_MIKU_FPS":"0"}}"#))] {
            assert_eq!(pairs(&make(shared, true, none).last), off, "{shared:?}");
        }
        assert_eq!(pairs(&make(Some(Some(r#"{"_env":{"DISABLE_OTHER":"1","DXVK_FRAME_RATE":"60"}}"#)), true, none).last), [("DISABLE_OTHER", "1"), ("DISABLE_MIKU_FPS", "1")]);
        // another game: as the file says; off when it can't be read; nothing on other PCs
        assert_eq!(make(None, false, none), GameEnv::default());
        assert_eq!(make(Some(Some("{}")), false, none), GameEnv::default());
        assert_eq!(pairs(&make(Some(None), false, none).first), off);
        // the person's own frame rate stays
        let e = make(Some(Some(r#"{"_env":{"DXVK_FRAME_RATE":"60","VKD3D_FRAME_RATE":"60","DISABLE_MIKU_FPS":"1"}}"#)), false, |k| k == "DXVK_FRAME_RATE");
        assert_eq!(pairs(&e.first), [("DISABLE_MIKU_FPS", "1"), ("VKD3D_FRAME_RATE", "60")]);
    }

    #[test]
    fn anti_cheats_are_found_by_their_folder() {
        let d = std::env::temp_dir().join(format!("weener-anticheat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("plain/Binaries/Win64")).unwrap();
        std::fs::create_dir_all(d.join("eac/Game/Binaries/Win64/EasyAntiCheat")).unwrap();
        std::fs::create_dir_all(d.join("be/BattlEye")).unwrap();
        assert!(!anti_cheat(&d.join("plain")));
        assert!(anti_cheat(&d.join("eac")) && anti_cheat(&d.join("be")));
        assert!(anti_cheat(&d.join("missing")), "can't be told: as if there were one");
        // the path weener leaves for the launcher
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let none = |_: &str| false;
        let shared = d.join("shared.json");
        assert_eq!(for_game(&data, "Game", &d.join("plain"), none), GameEnv::default());
        note_path(&data, Some(&shared));
        assert_eq!(pairs(&for_game(&data, "Game", &d.join("plain"), none).first), [("DISABLE_MIKU_FPS", "1")]);
        std::fs::write(&shared, r#"{"_env":{"VKD3D_FRAME_RATE":"60"}}"#).unwrap();
        assert_eq!(pairs(&for_game(&data, "Game", &d.join("plain"), none).first), [("VKD3D_FRAME_RATE", "60")]);
        assert_eq!(pairs(&for_game(&data, "Fortnite", &d.join("plain"), none).last), [("DISABLE_MIKU_FPS", "1")]);
        note_path(&data, None);
        assert_eq!(for_game(&data, "Game", &d.join("plain"), none), GameEnv::default());
        let _ = std::fs::remove_dir_all(&d);
    }
}
