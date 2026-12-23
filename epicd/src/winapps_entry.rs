//! The Installed apps entry of each installed Epic game (winapps.rs), built and checked the same way
//! by epicd (per-user installs, HKCU) and by weener's small service (installs for everyone, HKLM;
//! `service/`, which includes this file). The service runs as SYSTEM and reads these files from the
//! Steam folder, which every user can write: so every value is checked here, and the ones that run
//! or open something (the uninstall command, the icon, the links) are built from fixed parts, never
//! taken from the files.

use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// weener's entries: `weener Epic <AppName>` (by AppName: the Steam id changes once, at the shared id).
pub const PREFIX: &str = "weener Epic ";
/// Never more entries than this (a library file someone filled with junk).
pub const MAX_ENTRIES: usize = 1000;

/// One game's entry: its AppName and the values, in order (strings, then the two DWORDs).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub app: String,
    pub strings: Vec<(&'static str, String)>,
}

impl Entry {
    pub fn key(&self) -> String {
        format!("{UNINSTALL_KEY}\\{PREFIX}{}", self.app)
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.strings.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }
}

/// An Epic AppName as a registry key name: letters, digits, `_` and `-` only.
pub fn valid_app(app: &str) -> bool {
    !app.is_empty() && app.len() <= 64 && app.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Text shown in Windows: no control characters, at most `max` characters.
pub fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

/// A full Windows folder path (`X:\…`), shown as the install location.
pub fn valid_folder(p: &str) -> bool {
    let b = p.as_bytes();
    p.len() <= 400 && b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && !p.chars().any(|c| c.is_control() || "<>\"|?*".contains(c))
}

/// The game's Epic store page from weener's links cache, if it is one (else Epic's store).
pub fn store_page(links: &Value) -> String {
    let ok = |u: &&str| {
        u.len() <= 300
            && u.strip_prefix("https://store.epicgames.com/").is_some_and(|rest| rest.chars().all(|c| c.is_ascii_alphanumeric() || "-_/.%".contains(c)))
    };
    links["store"].as_str().filter(ok).unwrap_or("https://store.epicgames.com/").to_string()
}

/// The icon file weener made for the game (`data\icons\<AppName>.ico`), if it exists.
pub fn icon_file(data: &Path, app: &str) -> Option<String> {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let ico = data.join("icons").join(format!("{name}.ico"));
    ico.is_file().then(|| ico.to_string_lossy().into_owned())
}

/// Every installed Epic game's entry. `weener_dir` is `<Steam>\weener` (its epicd.exe handles the
/// uninstall link); `steam_names` the names of Steam's installed games (an Epic copy of one reads
/// "<name> (Epic Games)"); `links(app)` the game's links cache; `folder_ok(path)` whether its folder
/// exists. Games weener registers: installed through or taken over by weener (not a launcher install
/// still waiting for its import), with a Steam shortcut, and not an add-on with its own library
/// entry (Steam registers no DLC).
pub fn entries(weener_dir: &Path, lib: &Value, shortcuts: &Value, steam_names: &HashSet<String>, links: &dyn Fn(&str) -> Value, folder_ok: &dyn Fn(&str) -> bool) -> Vec<Entry> {
    let map = if shortcuts["map"].is_object() { &shortcuts["map"] } else { shortcuts };
    let data = weener_dir.join("data");
    let epicd = weener_dir.join("epicd.exe");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for g in lib["games"].as_array().into_iter().flatten() {
        if out.len() >= MAX_ENTRIES {
            break;
        }
        let Some(app) = g["appName"].as_str().filter(|a| valid_app(a)) else { continue };
        let Some(path) = g["installed"]["path"].as_str().filter(|p| valid_folder(p)) else { continue };
        if g["installed"]["source"].as_str() == Some("launcher") || !g["standaloneOf"].is_null() {
            continue;
        }
        if map[app]["appId"].as_u64().filter(|id| *id != 0).is_none() || !seen.insert(app.to_string()) || !folder_ok(path) {
            continue;
        }
        let title = clean_text(g["title"].as_str().unwrap_or(app), 200);
        let title = if title.is_empty() { app.to_string() } else { title };
        let shown = if steam_names.contains(&title) { format!("{title} (Epic Games)") } else { title };
        let publisher = clean_text(g["publisher"].as_str().or(g["developer"].as_str()).unwrap_or(""), 200);
        let mut strings: Vec<(&'static str, String)> = vec![
            ("DisplayName", shown),
            ("DisplayIcon", icon_file(&data, app).unwrap_or_default()),
            ("InstallLocation", path.to_string()),
            ("Publisher", publisher),
            ("HelpLink", "https://www.epicgames.com/help".into()),
            ("URLInfoAbout", store_page(&links(app))),
            ("UninstallString", format!("\"{}\" uri \"com.epicgames.launcher://apps/{app}?action=uninstall\"", epicd.display())),
            ("WeenerAppName", app.to_string()),
        ];
        strings.retain(|(n, v)| !v.is_empty() || *n == "Publisher");
        out.push(Entry { app: app.to_string(), strings });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(windows)] // Windows paths and the Windows registry
    #[test]
    fn entries_take_only_checked_values() {
        let lib = json!({ "games": [
            { "appName": "Sugar", "title": "Rocket League®", "publisher": "Psyonix LLC", "installed": { "path": "R:\\SteamLibrary\\steamapps\\epic\\rocketleague" } },
            { "appName": "Bad\\Key", "title": "x", "installed": { "path": "C:\\x" } },
            { "appName": "Rel", "title": "x", "installed": { "path": "..\\..\\Windows" } },
            { "appName": "Old", "title": "x", "installed": { "path": "C:\\x", "source": "launcher" } },
            { "appName": "Fortnite_Studio", "title": "UEFN", "standaloneOf": "Fortnite", "installed": { "path": "C:\\x" } },
            { "appName": "NoId", "title": "x", "installed": { "path": "C:\\x" } },
            { "appName": "Among", "title": "Among Us\u{7}", "installed": { "path": "Q:\\a" } }
        ]});
        let shortcuts = json!({ "Sugar": { "appId": 1 }, "Bad\\Key": { "appId": 2 }, "Rel": { "appId": 3 }, "Old": { "appId": 4 }, "Fortnite_Studio": { "appId": 5 }, "Among": { "appId": 6 } });
        let steam: HashSet<String> = ["Among Us".to_string()].into();
        let links = |app: &str| if app == "Sugar" { json!({ "store": "https://store.epicgames.com/en-US/p/rocket-league" }) } else { json!({ "store": "https://evil.example/" }) };
        let e = entries(Path::new(r"C:\Steam\weener"), &lib, &shortcuts, &steam, &links, &|_| true);
        let apps: Vec<&str> = e.iter().map(|x| x.app.as_str()).collect();
        assert_eq!(apps, ["Sugar", "Among"]);
        assert_eq!(e[0].get("DisplayName"), Some("Rocket League®"));
        assert_eq!(e[0].get("URLInfoAbout"), Some("https://store.epicgames.com/en-US/p/rocket-league"));
        assert_eq!(e[0].get("UninstallString"), Some(r#""C:\Steam\weener\epicd.exe" uri "com.epicgames.launcher://apps/Sugar?action=uninstall""#));
        assert_eq!(e[1].get("DisplayName"), Some("Among Us (Epic Games)"));
        assert_eq!(e[1].get("URLInfoAbout"), Some("https://store.epicgames.com/"));
        assert_eq!(e[0].key(), r"Software\Microsoft\Windows\CurrentVersion\Uninstall\weener Epic Sugar");
    }
}
