//! Shortcuts written while Steam is closed, at weener's install (user, 2026-12-09: "add fortnite,
//! rocket league, uefn, and fall guys, added to steam when installing weener to skip the restart on
//! those"). Steam picks a shortcut's id at random when weener adds one while it runs, and the shared
//! id (§10) only lands at the next Steam exit; these four are in Steam's shortcuts.vdf with their
//! shared ids before Steam ever starts, so they never need that restart.

use std::path::Path;

use serde_json::{Value, json};

use crate::shortcutsvdf::{self, Node};

/// (AppName, title, namespace, catalog item id): the Epic ids the shared shortcut id comes from.
pub const STARTERS: &[(&str, &str, &str, &str)] = &[
    ("Fortnite", "Fortnite", "fn", "4fe75bbc5a674f4f9b356b5c90567da5"),
    ("Fortnite_Studio", "Unreal Editor for Fortnite", "fn", "1e8bda5cfbb641b9a9aea8bd62285f73"),
    ("Sugar", "Rocket League®", "9773aa1aa54f4f7b80e44bef04986cea", "530145df28a24424923f5828cc9031a1"),
    ("0a2d9f6403244d12969e11da6713137b", "Fall Guys", "50118b7f954e450f8823df1614b24e80", "38ec4849ea4f4de6aa7b6fb0f2d278e1"),
];

/// A shortcut entry as Steam writes one ("Add a Non-Steam Game"), for weener's launcher.
fn entry(id: u32, title: &str, exe: &str, dir: &str, app: &str) -> Node {
    let s = |v: &str| Node::Str(v.as_bytes().to_vec());
    Node::Map(vec![
        ("appid".into(), Node::Int(id)),
        ("AppName".into(), s(title)),
        ("Exe".into(), s(exe)),
        ("StartDir".into(), s(dir)),
        ("icon".into(), s("")),
        ("ShortcutPath".into(), s("")),
        ("LaunchOptions".into(), s(&format!("launch {app}"))),
        ("IsHidden".into(), Node::Int(0)),
        ("AllowDesktopConfig".into(), Node::Int(1)),
        ("AllowOverlay".into(), Node::Int(1)),
        ("OpenVR".into(), Node::Int(0)),
        ("Devkit".into(), Node::Int(0)),
        ("DevkitGameID".into(), s("")),
        ("DevkitOverrideAppID".into(), Node::Int(0)),
        ("LastPlayTime".into(), Node::Int(0)),
        ("FlatpakAppID".into(), s("")),
        ("sortas".into(), s("")),
        ("tags".into(), Node::Map(vec![])),
    ])
}

/// The launch options of every shortcut (weener's are "launch <AppName>").
fn launch_options(top: &[(String, Node)]) -> Vec<String> {
    let mut out = Vec::new();
    for (_, n) in top {
        let Node::Map(list) = n else { continue };
        for (_, e) in list {
            let Node::Map(f) = e else { continue };
            if let Some((_, Node::Str(v))) = f.iter().find(|(k, _)| k.eq_ignore_ascii_case("LaunchOptions")) {
                out.push(String::from_utf8_lossy(v).into_owned());
            }
        }
    }
    out
}

/// Adds the starter games to every Steam account's shortcuts.vdf (Steam must be closed). A game
/// already there, or whose shared id another shortcut uses, is left alone. Returns a summary.
pub fn seed(steam: &Path) -> String {
    let weener = steam.join("weener");
    let exe = format!("\"{}\"", weener.join("epicd.exe").display());
    let dir = format!("\"{}\"", weener.display());
    let data = weener.join("data");
    let _ = std::fs::create_dir_all(&data);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut report = Vec::new();
    let mut seeded: Vec<(&str, u32)> = Vec::new();
    // A game the person removed from Steam stays removed: weener's map marks it (a reinstall over
    // an existing weener put Unreal Editor for Fortnite back, second-PC tester, 2026-12-10).
    let known: Value = crate::sys::read_json_or_bak(&data.join("shortcuts.json")).unwrap_or(json!({}));
    for acct in std::fs::read_dir(steam.join("userdata")).into_iter().flatten().flatten() {
        let name = acct.file_name().to_string_lossy().to_string();
        let config = acct.path().join("config");
        if !name.chars().all(|c| c.is_ascii_digit()) || name == "0" || !config.is_dir() {
            continue;
        }
        let vdf = config.join("shortcuts.vdf");
        let original = std::fs::read(&vdf).ok();
        let mut top = match original.as_deref().map(shortcutsvdf::parse) {
            Some(Ok(t)) => t,
            Some(Err(e)) => {
                report.push(format!("{name}: shortcuts.vdf unreadable ({e}), left alone"));
                continue;
            }
            None => vec![("shortcuts".to_string(), Node::Map(vec![]))],
        };
        let ids: Vec<u32> = shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
        let launches = launch_options(&top);
        let Some((_, Node::Map(list))) = top.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("shortcuts")) else { continue };
        let mut added = Vec::new();
        for (app, title, ns, cat) in STARTERS {
            let preset = crate::presetid::preset_id(ns, cat);
            if known[*app]["removed"].as_bool() == Some(true) || launches.iter().any(|l| l.trim() == format!("launch {app}")) || (crate::presetid::ENABLED && ids.contains(&preset)) {
                continue;
            }
            let id = if crate::presetid::ENABLED { preset } else { crate::presetid::random_id(&ids) };
            let key = (0..).map(|n: u32| n.to_string()).find(|k| !list.iter().any(|(x, _)| x == k)).unwrap_or_default();
            list.push((key, entry(id, title, &exe, &dir, app)));
            added.push(*title);
            seeded.push((app, id));
        }
        if added.is_empty() {
            continue;
        }
        if let Some(b) = &original {
            let backup = data.join(format!("backup-seed-{stamp}"));
            let _ = std::fs::create_dir_all(&backup);
            let _ = crate::sys::write_atomic(backup.join(format!("{name}-shortcuts.vdf")), b);
        }
        match crate::sys::write_atomic(&vdf, shortcutsvdf::write(&top)) {
            Ok(()) => report.push(format!("{name}: added {}", added.join(", "))),
            Err(e) => report.push(format!("{name}: couldn't write shortcuts.vdf ({e})")),
        }
    }
    // weener's own map, so its library sync uses these shortcuts instead of adding new ones.
    if !seeded.is_empty() {
        let file = data.join("shortcuts.json");
        let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
        for (app, id) in &seeded {
            if !map[*app].is_object() {
                map[*app] = json!({ "appId": id, "removed": false });
            }
        }
        let _ = crate::sys::write_keep_bak(&file, map.to_string());
    }
    if report.is_empty() { "nothing to add".into() } else { report.join("; ") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_steams_entry_and_skips_existing() {
        let dir = std::env::temp_dir().join(format!("weener-seed-{}", std::process::id()));
        let cfg = dir.join("userdata").join("123").join("config");
        std::fs::create_dir_all(&cfg).unwrap();
        let first = super::seed(&dir);
        assert!(first.contains("Fortnite"), "{first}");
        let b = std::fs::read(cfg.join("shortcuts.vdf")).unwrap();
        let top = crate::shortcutsvdf::parse(&b).unwrap();
        let ids: Vec<u32> = crate::shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
        assert_eq!(ids.len(), 4);
        // Steam-like random ids now (presetid::ENABLED off), all different and in Steam's range
        assert!(ids.iter().all(|&i| i >= 0x8000_1388));
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 4);
        // Again: nothing new.
        assert_eq!(super::seed(&dir), "nothing to add");
        let _ = std::fs::remove_dir_all(dir);
    }
}
