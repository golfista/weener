//! A game's owned add-ons at install and import. legendary's `--with-dlcs` takes every one of them,
//! also programs of their own: installing Fortnite brought the Unreal Editor for Fortnite along
//! (26 GB), and taking over a Fortnite folder "found" the editor by one file both builds have and
//! then downloaded the rest of it (found 2027-01-01, before an install on a Linux PC with 61 GB free).
//! Epic marks such programs `addons/launchable` (also Fortnite's modes, which need no files). They are
//! installed only when the person ticks them in Steam's DLC list, and taken over only when their
//! program is really in the folder.
//!
//! The editor still came down when Fortnite was started with the person's other Epic account: that start
//! registered the game for the account with every add-on, and the check after the next start fetched what was
//! missing (26 GB; a streaming PC, 2027-01-01; on Windows too). Now the other account gets the add-ons the first
//! one has (`same_as`), and a program registered that way whose files aren't there is forgotten, not fetched
//! (`settle`).

use crate::legendary::Legendary;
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

/// Whether an add-on's own program is in the game's folder (Epic names its processes; None: it names none).
fn program_there(cfg: &Path, addon: &str, dir: &Path) -> Option<bool> {
    let meta = read(&cfg.join("metadata").join(format!("{addon}.json"))).unwrap_or(Value::Null);
    let exe = meta["metadata"]["customAttributes"]["DlcProcessNames"]["value"].as_str().and_then(|v| v.split(',').next()).map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty())?;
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
    Some(find(dir, &exe, 4))
}

/// Of the files only the add-on has (name, size), nearly all are in the folder, by number and by size: an older
/// build of it counts, a download that was stopped doesn't.
fn nearly_all(own: &[(String, u64)], on_disk: impl Fn(&str) -> Option<u64>) -> bool {
    let (mut n, mut bytes) = (0, 0);
    for (f, size) in own {
        if let Some(len) = on_disk(f) {
            n += 1;
            bytes += len.min(*size);
        }
    }
    let total: u64 = own.iter().map(|(_, s)| s).sum();
    !own.is_empty() && n * 10 >= own.len() * 9 && bytes as f64 >= total as f64 * 0.9
}

/// Whether a program of its own is installed in the game's folder. None: it can't be told.
fn really_there(state: &State, cfg: &Path, game: &str, addon: &str, dir: &Path) -> Option<bool> {
    if !program_there(cfg, addon, dir)? {
        return Some(false);
    }
    let game = crate::lan::files_of(state, cfg, game)?;
    let own: Vec<(String, u64)> = crate::lan::files_of(state, cfg, addon)?.into_iter().filter(|(f, _)| !game.contains_key(f)).map(|(f, (_, size))| (f, size)).collect();
    if own.is_empty() {
        return None;
    }
    Some(nearly_all(&own, |f| crate::lan::safe_join(dir, f).and_then(|p| std::fs::metadata(p).ok()).filter(|m| m.is_file()).map(|m| m.len())))
}

/// Programs of their own that were only registered with `game` in this account (unchecked: an install the person
/// chose has no such mark) and whose files aren't there: forgotten, so no check or update fetches them. Returns
/// those that can't be told: left alone this time. Only while no legendary works for this account.
pub fn settle(state: &State, cfg: &Path, game: &str) -> Vec<String> {
    let installed = read(&cfg.join("installed.json")).unwrap_or(Value::Null);
    let Some(dir) = installed[game]["install_path"].as_str() else { return Vec::new() };
    let mut unknown = Vec::new();
    for (addon, r) in installed.as_object().into_iter().flatten() {
        let same = addon != game && r["is_dlc"] == Value::Bool(true) && r["needs_verification"] == Value::Bool(true) && r["install_path"].as_str() == Some(dir);
        if !same || !read(&cfg.join("metadata").join(format!("{addon}.json"))).is_some_and(|m| launchable(&m)) {
            continue;
        }
        match really_there(state, cfg, game, addon, Path::new(dir)) {
            Some(true) => {}
            None => {
                crate::log(&format!("{game}: whether {addon} is installed can't be told; left alone"));
                unknown.push(addon.clone());
            }
            Some(false) => {
                let gone = forget(cfg, addon);
                crate::log(&format!("{game}: {addon} was registered with it but isn't installed{}", if gone { "; forgotten, nothing is downloaded" } else { "; couldn't be forgotten" }));
                if gone { crate::libscan::drop_notes(state, addon) } else { unknown.push(addon.clone()) }
            }
        }
    }
    unknown
}

/// Takes an add-on out of the account's install list. No file of it is deleted.
fn forget(cfg: &Path, addon: &str) -> bool {
    let _lock = crate::legendary::AccountLock::take(cfg);
    let file = cfg.join("installed.json");
    let Some(mut v) = read(&file) else { return false };
    if v.as_object_mut().and_then(|m| m.remove(addon)).is_none() {
        return false;
    }
    serde_json::to_string_pretty(&v).ok().is_some_and(|t| crate::sys::write_atomic(&file, t).is_ok())
}

/// The game's folder has just been registered with a second account of the person (`cfg`; a start with it): the
/// add-ons the first one (`from`) has installed there and the second owns too, which parts of the game are there,
/// and that it was checked.
pub fn same_as(legendary: &Legendary, from: &Path, cfg: &Path, app: &str) {
    let theirs = read(&from.join("installed.json")).unwrap_or(Value::Null);
    let Some(dir) = theirs[app]["install_path"].as_str() else { return };
    let (content, programs) = owned(cfg, app);
    for a in content.iter().chain(&programs).filter(|a| theirs[a.as_str()]["install_path"].as_str() == Some(dir)) {
        if let Err(e) = register_with(legendary, cfg, a, Path::new(dir)) {
            crate::log(&format!("{app}: add-on {a} not registered: {e}"));
        }
    }
    crate::sdl::copy_parts(from, cfg, app);
    for (a, r) in theirs.as_object().into_iter().flatten().filter(|(_, r)| r["install_path"].as_str() == Some(dir)) {
        crate::jobs::adopt_checked(cfg, a, r);
    }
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
    for a in content.iter().chain(programs.iter().filter(|a| really_there(state, cfg, app, a, dir) == Some(true))) {
        if let Err(e) = register(state, cfg, a, dir) {
            crate::log(&format!("{app}: add-on {a} not registered: {e}"));
        }
    }
    Ok(out)
}

/// Registers one add-on whose files are in its game's folder.
pub fn register(state: &State, cfg: &Path, addon: &str, dir: &Path) -> Result<(), String> {
    register_with(&state.legendary, cfg, addon, dir)
}

fn register_with(legendary: &Legendary, cfg: &Path, addon: &str, dir: &Path) -> Result<(), String> {
    let o = legendary.run(cfg, &["import", addon, &dir.to_string_lossy(), "--skip-dlcs"])?;
    if o.ok { Ok(()) } else { Err(crate::legendary::last_error(&o.stderr)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stopped_download_is_no_install() {
        let own: Vec<(String, u64)> = (0..20).map(|i| (format!("f{i}"), if i == 19 { 1000 } else { 10 })).collect();
        let size = |f: &str| own.iter().find(|(n, _)| n == f).map(|(_, s)| *s);
        assert!(nearly_all(&own, size));
        assert!(nearly_all(&own, |f| size(f).map(|s| s * 97 / 100))); // an older build
        assert!(!nearly_all(&own, |f| size(f).filter(|s| *s < 1000))); // all but the big one
        assert!(!nearly_all(&own, |f| size(f).filter(|s| *s == 1000))); // only the big one
        assert!(!nearly_all(&[], |_| Some(1)));
    }

    /// Two accounts of one person and a game of parts, an add-on and an editor; legendary is a script that registers
    /// what it is told to and lists the files there are.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_second_account_never_brings_the_editor() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("weener-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (w, steam) = (root.join("weener"), root.join("steam"));
        let dir = steam.join("steamapps/epic/Game");
        std::fs::create_dir_all(dir.join("Bin")).unwrap();
        std::fs::create_dir_all(w.join("legendary")).unwrap();
        for f in ["a.pak", "NOTICES.txt", "content.pak"] {
            std::fs::write(dir.join(f), "0123456789").unwrap();
        }
        let rec = |dlc: bool, checked: bool| json!({ "install_path": dir, "version": "1", "is_dlc": dlc, "needs_verification": !checked, "install_tags": if checked && !dlc { json!(["", "hq"]) } else { json!([]) }, "install_size": if checked { 30 } else { 99 } });
        let account = |id: &str, installed: Value| {
            let cfg = w.join("data/accounts").join(id);
            std::fs::create_dir_all(cfg.join("metadata")).unwrap();
            std::fs::create_dir_all(cfg.join("manifests")).unwrap();
            for a in ["Game", "Content", "Editor"] {
                std::fs::write(cfg.join("manifests").join(format!("{a}_Windows_1.manifest")), "").unwrap();
            }
            let meta = |a: &str, m: Value| std::fs::write(cfg.join("metadata").join(format!("{a}.json")), json!({ "metadata": m }).to_string()).unwrap();
            meta("Game", json!({ "id": "g" }));
            meta("Content", json!({ "id": "c", "mainGameItem": { "id": "g" }, "categories": [{ "path": "addons" }] }));
            meta("Editor", json!({ "id": "e", "mainGameItem": { "id": "g" }, "categories": [{ "path": "addons/launchable" }], "customAttributes": { "DlcProcessNames": { "value": "Editor.exe" } } }));
            std::fs::write(cfg.join("assets.json"), json!({ "Windows": [{ "app_name": "Game" }, { "app_name": "Content" }, { "app_name": "Editor" }] }).to_string()).unwrap();
            std::fs::write(cfg.join("installed.json"), installed.to_string()).unwrap();
            cfg
        };
        let first = account("a1", json!({ "Game": rec(false, true), "Content": rec(true, true) }));
        std::fs::write(first.join("config.ini"), "[Game]\ninstall_tags = ,hq\n").unwrap();
        let second = account("b2", json!({ "Game": rec(false, false) }));
        let exe = w.join("legendary").join("legendary");
        // import: the record; list-files: by app
        std::fs::write(&exe, format!(r#"#!/bin/sh
while [ "$1" != import ] && [ "$1" != list-files ]; do shift; done
if [ "$1" = import ]; then echo "$2" >> {root}/imported; sed -i 's|^{{|{{"'"$2"'":{{"install_path":"{dir}","version":"1","is_dlc":true,"needs_verification":true,"install_tags":[],"install_size":99}},|' "$LEGENDARY_CONFIG_PATH/installed.json"; exit 0; fi
n='{{"filename":"NOTICES.txt","sha_hash":"n","file_size":10,"install_tags":[]}}'
case $2 in Game) echo "[$n,{{\"filename\":\"a.pak\",\"sha_hash\":\"a\",\"file_size\":10,\"install_tags\":[]}}]";;
Editor) echo "[$n,{{\"filename\":\"Bin/Editor.exe\",\"sha_hash\":\"e\",\"file_size\":10,\"install_tags\":[]}},{{\"filename\":\"big.pak\",\"sha_hash\":\"b\",\"file_size\":500,\"install_tags\":[]}}]";; *) echo "[]";; esac
"#, root = root.display(), dir = dir.display())).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (cdp, _) = crate::cdp::Cdp::start(std::io::empty(), std::io::sink());
        let state = State::new(cdp, w.clone(), steam.clone(), 0);
        let installed = |cfg: &Path| read(&cfg.join("installed.json")).unwrap();
        // the start with the second account: what the first has, checked, with its parts; no editor
        same_as(&state.legendary, &first, &second, "Game");
        assert_eq!(std::fs::read_to_string(root.join("imported")).unwrap(), "Content\n");
        let v = installed(&second);
        assert!(v["Editor"].is_null() && v["Content"]["needs_verification"] == json!(false));
        assert_eq!((&v["Game"]["needs_verification"], &v["Game"]["install_tags"], &v["Game"]["install_size"]), (&json!(false), &json!(["", "hq"]), &json!(30)));
        assert!(std::fs::read_to_string(second.join("config.ini")).unwrap().contains("install_tags = ,hq"));
        assert!(settle(&state, &second, "Game").is_empty());
        // registered by an earlier weener: forgotten, with its note in the library; also half downloaded
        let note = steam.join("steamapps/epic/weenermanifest_Editor.json");
        for part in [false, true] {
            if part {
                std::fs::write(dir.join("Bin/Editor.exe"), "0123456789").unwrap();
            }
            register(&state, &second, "Editor", &dir).unwrap();
            std::fs::write(&note, "{}").unwrap();
            assert!(installed(&second)["Editor"].is_object());
            assert!(settle(&state, &second, "Game").is_empty());
            let v = installed(&second);
            assert!(v["Editor"].is_null() && v["Content"].is_object() && v["Game"].is_object() && !note.exists(), "{part}");
        }
        assert!(dir.join("Bin/Editor.exe").exists(), "no file is deleted");
        // really there: stays, to be checked with the game
        std::fs::write(dir.join("big.pak"), vec![0u8; 500]).unwrap();
        register(&state, &second, "Editor", &dir).unwrap();
        assert!(settle(&state, &second, "Game").is_empty() && installed(&second)["Editor"].is_object());
        // its files can't be listed: left alone, and named
        std::fs::write(&exe, "#!/bin/sh\nexit 1\n").unwrap();
        assert_eq!(settle(&state, &second, "Game"), ["Editor"]);
        assert!(installed(&second)["Editor"].is_object());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// By hand, with the real legendary: registers a game with the person's other accounts as a start with them does
    /// (no game is started), and puts their lists back as they were. WEENER_DIR = a weener folder, WEENER_APP.
    #[test]
    #[ignore]
    fn real_second_account() {
        let dir = std::path::PathBuf::from(std::env::var("WEENER_DIR").expect("WEENER_DIR"));
        let app = std::env::var("WEENER_APP").expect("WEENER_APP");
        let legendary = Legendary { exe: dir.join("legendary").join(crate::sys::exe("legendary")) };
        let accounts: Vec<_> = std::fs::read_dir(dir.join("data").join("accounts")).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("user.json").exists()).collect();
        let list = |c: &Path| read(&c.join("installed.json")).unwrap_or(json!({}));
        let first = accounts.iter().find(|c| list(c)[&app].is_object()).expect("installed by nobody").clone();
        let path = list(&first)[&app]["install_path"].as_str().unwrap().to_string();
        for (n, cfg) in accounts.iter().enumerate().filter(|(_, c)| !list(c)[&app].is_object() && c.join("metadata").join(format!("{app}.json")).exists()) {
            let files = ["installed.json", "config.ini"].map(|f| cfg.join(f));
            let before = files.clone().map(|f| std::fs::read(f).ok());
            let t = std::time::Instant::now();
            let out = legendary.run(cfg, &["import", &app, &path, "--skip-dlcs"]);
            println!("account {n}: import {:?} after {:?}", out.map(|o| (o.ok, crate::legendary::last_error(&o.stderr))), t.elapsed());
            same_as(&legendary, &first, cfg, &app);
            for (a, r) in list(cfg).as_object().into_iter().flatten() {
                println!("  {}: dlc {}, unchecked {}, parts {}, size {}", &a[..a.len().min(16)], r["is_dlc"], r["needs_verification"], r["install_tags"].as_array().map_or(0, Vec::len), r["install_size"]);
            }
            println!("  owned {:?}; parts noted: {}; all done after {:?}", owned(cfg, &app).1, crate::sdl::chosen_tags(cfg, &app).map_or(0, |t| t.len()), t.elapsed());
            for (f, b) in files.iter().zip(before) {
                match b {
                    Some(b) => std::fs::write(f, b).unwrap(),
                    None => drop(std::fs::remove_file(f)),
                }
            }
        }
        for (a, r) in list(&first).as_object().into_iter().flatten().filter(|(_, r)| r["install_path"] == json!(path)) {
            println!("first account: {}: dlc {}, parts {}, size {}", &a[..a.len().min(16)], r["is_dlc"], r["install_tags"].as_array().map_or(0, Vec::len), r["install_size"]);
        }
    }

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
        assert!(program_there(&dir, "Editor", &game) != Some(true) && program_there(&dir, "Mode", &game) != Some(true));
        std::fs::write(game.join("A").join("Win64").join("editor-win64.EXE"), b"x").unwrap();
        assert!(program_there(&dir, "Editor", &game) == Some(true) && program_there(&dir, "Mode", &game) != Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
