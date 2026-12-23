//! Games installed by the Epic Games Launcher. Two layouts exist:
//! - the classic launcher: install manifests in `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`
//!   and its install list `%ProgramData%\Epic\UnrealEngineLauncher\LauncherInstalled.dat`;
//! - the per-user launcher (0.131 and later, `%LOCALAPPDATA%\Epic Games\Launcher\EpicGamesLauncher.exe`):
//!   its data folder is `AppDataPath` in `HKCU\Software\Epic Games\EpicGamesLauncher` (normally
//!   `%LOCALAPPDATA%\com.epicgames.eglv2`), whose `installations.jsonl` lists installs: a header line,
//!   then one JSON record per change, append-only, the last record of an `installationId` wins
//!   (found by the second-PC tester, 2026-12-09). Game folders still hold `.egstore\*.manifest`,
//!   so `legendary import` works for both.
//! The person can also point weener at the launcher by hand (WEENER's guide, "Find manually"):
//! `settings.json` `eglPath`, a folder that is either layout's data folder or the launcher's own.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Value, json};

static SETTINGS_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Where weener's settings live (for the manually chosen launcher folder). Set once at start.
pub fn init(data_dir: &Path) {
    let _ = SETTINGS_FILE.set(data_dir.join("settings.json"));
}

/// The folder the person chose with "Find manually", if any.
fn manual() -> Option<PathBuf> {
    let file = SETTINGS_FILE.get()?;
    let s: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    s["eglPath"].as_str().filter(|p| !p.is_empty()).map(PathBuf::from)
}

fn env_dir(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(default))
}

/// The new launcher's data folder from the registry (`AppDataPath`). `reg query` is a process start, and
/// `scan` runs with every library refresh: the answer is kept while its folder still has the launcher's
/// `installations.jsonl` (performance review 2026-12-15 #10), and "no launcher" for 5 minutes.
fn registry_app_data() -> Option<PathBuf> {
    static KNOWN: std::sync::Mutex<Option<(std::time::Instant, Option<PathBuf>)>> = std::sync::Mutex::new(None);
    if let Some((at, found)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        match &found {
            Some(dir) if dir.join("installations.jsonl").is_file() => return found,
            None if at.elapsed() < std::time::Duration::from_secs(300) => return None,
            _ => {}
        }
    }
    let found = query_registry_app_data();
    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), found.clone()));
    found
}

fn query_registry_app_data() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let out = crate::sys::hide_window(crate::sys::windows_command("reg").args(["query", r"HKCU\Software\Epic Games\EpicGamesLauncher", "/v", "AppDataPath"])).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().find(|l| l.contains("AppDataPath"))?;
        let value = line.split("REG_").nth(1)?.split_once(char::is_whitespace)?.1.trim();
        (!value.is_empty()).then(|| PathBuf::from(value))
    }
    #[cfg(not(windows))]
    None
}

/// A folder the person chose, read as one of the layouts.
fn classify(dir: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let v2 = [dir.to_path_buf(), dir.join("com.epicgames.eglv2")].into_iter().find(|d| d.join("installations.jsonl").is_file());
    let v1 = [dir.to_path_buf(), dir.join(r"Data\Manifests"), dir.join(r"EpicGamesLauncher\Data\Manifests"), dir.join(r"Epic\EpicGamesLauncher\Data\Manifests")]
        .into_iter()
        .find(|d| std::fs::read_dir(d).ok().is_some_and(|mut r| r.any(|e| e.ok().is_some_and(|e| e.path().extension().is_some_and(|x| x == "item")))));
    (v2, v1)
}

/// The new launcher's data folder (with `installations.jsonl`), if any.
fn v2_data() -> Option<PathBuf> {
    if let Some((Some(d), _)) = manual().map(|m| classify(&m)) {
        return Some(d);
    }
    let local = env_dir("LOCALAPPDATA", r"C:\Users\Default\AppData\Local");
    [registry_app_data(), Some(local.join("com.epicgames.eglv2"))].into_iter().flatten().find(|d| d.join("installations.jsonl").is_file())
}

/// The player's "Additional command line arguments" for each game in the new launcher
/// (`<data>\settings\game-settings.json`: `games` keyed "<namespace>:<catalogItemId>:<AppName>",
/// each `{ additionalCommandsEnabled, additionalCommands, … }`), by AppName; only switched-on,
/// non-empty ones. (The classic launcher's settings are moved into this file by the new launcher.)
pub fn launch_args() -> Vec<(String, String)> {
    let Some(file) = v2_data().map(|d| d.join("settings").join("game-settings.json")) else { return Vec::new() };
    let v: Value = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    args_from_game_settings(&v)
}

fn args_from_game_settings(v: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (key, g) in v["games"].as_object().into_iter().flatten() {
        let app = key.rsplit(':').next().unwrap_or("").to_string();
        let args = g["additionalCommands"].as_str().map(str::trim).unwrap_or("");
        if app.is_empty() || args.is_empty() || g["additionalCommandsEnabled"] == json!(false) || args.len() > 2000 || args.chars().any(char::is_control) {
            continue;
        }
        out.push((app, args.to_string()));
    }
    out
}

/// The classic launcher's manifests folder.
pub fn manifests_dir() -> PathBuf {
    if let Some((_, Some(d))) = manual().map(|m| classify(&m)) {
        return d;
    }
    env_dir("ProgramData", r"C:\ProgramData").join(r"Epic\EpicGamesLauncher\Data\Manifests")
}

/// The launcher program itself, wherever it is installed.
fn launcher_exe() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(m) = manual() {
        c.push(m.join("EpicGamesLauncher.exe"));
        c.push(m.join(r"Portal\Binaries\Win64\EpicGamesLauncher.exe"));
        c.push(m.join(r"Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe"));
    }
    c.push(env_dir("LOCALAPPDATA", r"C:\Users\Default\AppData\Local").join(r"Epic Games\Launcher\EpicGamesLauncher.exe"));
    for pf in [env_dir("ProgramFiles(x86)", r"C:\Program Files (x86)"), env_dir("ProgramFiles", r"C:\Program Files")] {
        c.push(pf.join(r"Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe"));
        c.push(pf.join(r"Epic Games\Launcher\Portal\Binaries\Win32\EpicGamesLauncher.exe"));
    }
    c.into_iter().find(|p| p.is_file())
}

/// What weener found of the launcher, for WEENER's guide: `{ found, path, layout, manual, data }`.
pub fn locate() -> Value {
    let exe = launcher_exe();
    let v2 = v2_data();
    let v1 = manifests_dir();
    let v1_found = v1.is_dir();
    let layout = if v2.is_some() { "new" } else if v1_found { "classic" } else { "" };
    let data = v2.clone().or(v1_found.then(|| v1.clone()));
    json!({
        "found": exe.is_some() || data.is_some(),
        "path": exe.as_ref().map(|p| p.to_string_lossy().to_string()).or(data.as_ref().map(|p| p.to_string_lossy().to_string())),
        "data": data.map(|p| p.to_string_lossy().to_string()),
        "layout": layout,
        "manual": manual().map(|p| p.to_string_lossy().to_string()),
    })
}

/// The new launcher's current records: the newest of each installation by `writtenAt` (the
/// launcher rewrites the file sorted by it, so line order isn't kept; on a tie the later line
/// wins). Second-PC tester, 2026-12-09.
fn v2_records(data: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(data.join("installations.jsonl")) else { return Vec::new() };
    let mut order: Vec<String> = Vec::new();
    let mut last: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line.trim().trim_start_matches('\u{feff}')) else { continue };
        let Some(id) = v["installationId"].as_str().map(str::to_string) else { continue }; // the header
        match last.get(&id) {
            None => {
                order.push(id.clone());
                last.insert(id, v);
            }
            Some(prev) => {
                let (a, b) = (prev["writtenAt"].as_str().unwrap_or(""), v["writtenAt"].as_str().unwrap_or(""));
                if b >= a {
                    last.insert(id, v);
                }
            }
        }
    }
    order.into_iter().filter_map(|id| last.remove(&id)).collect()
}

/// Now as the launcher writes its times: "YYYY-MM-DDTHH:MM:SSZ" (UTC).
fn now_iso() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    iso_utc(secs)
}

fn iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Installed, complete games with an existing install folder (both layouts).
pub fn scan() -> Vec<Value> {
    let mut games = Vec::new();
    // Classic launcher.
    if let Ok(entries) = std::fs::read_dir(manifests_dir()) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("item") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(m) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { continue };
            let location = m["InstallLocation"].as_str().unwrap_or_default();
            if m["bIsIncompleteInstall"] == json!(true) || location.is_empty() || !Path::new(location).exists() {
                continue;
            }
            // DLC manifests name their base game in MainGameAppName (empty for base games);
            // they are imported together with the game.
            let main = m["MainGameAppName"].as_str().unwrap_or_default();
            if !main.is_empty() && main != m["AppName"].as_str().unwrap_or_default() {
                continue;
            }
            games.push(json!({
                "appName": m["AppName"],
                "title": m["DisplayName"],
                "installLocation": location,
                "installSize": m["InstallSize"],
                "version": m["AppVersionString"],
                "namespace": m["CatalogNamespace"],
                "catalogItemId": m["CatalogItemId"],
                "source": "Epic Games Launcher",
            }));
        }
    }
    // Per-user launcher: finished installs only (a record written while a game downloads has
    // pendingVersion and no version).
    if let Some(data) = v2_data() {
        for r in v2_records(&data) {
            let (Some(app), Some(dir)) = (r["artifactId"].as_str(), r["dir"].as_str()) else { continue };
            if r["complete"] != json!(true) || r["version"].as_str().is_none_or(str::is_empty) || !Path::new(dir).exists() {
                continue;
            }
            if games.iter().any(|g| g["appName"].as_str() == Some(app)) {
                continue;
            }
            games.push(json!({
                "appName": app,
                // The record has no display name: the library's title is filled in by the caller.
                "title": Value::Null,
                "installLocation": dir,
                "installSize": Value::Null,
                "version": r["version"],
                "namespace": r["namespace"],
                "catalogItemId": r["itemId"],
                "source": "Epic Games Launcher",
            }));
        }
    }
    // Heroic, legendary, the launcher in Wine/Proton… (thirdparty.rs); this PC's launcher first
    for g in crate::thirdparty::scan() {
        if !games.iter().any(|x| x["appName"] == g["appName"]) {
            games.push(g);
        }
    }
    games.sort_by(|a, b| a["title"].as_str().unwrap_or(a["appName"].as_str().unwrap_or("")).to_lowercase().cmp(&b["title"].as_str().unwrap_or(b["appName"].as_str().unwrap_or("")).to_lowercase()));
    games
}

/// Whether the launcher installed this game at this folder and ran its prerequisites there (so
/// weener doesn't run them again). Classic: a manifest at that folder. Per-user: a complete
/// record at that folder whose prerequisites succeeded (or that has none).
pub fn installed_with_prereqs(app: &str, install: &Path) -> bool {
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let want = norm(&install.to_string_lossy());
    let classic = std::fs::read_dir(manifests_dir()).ok().is_some_and(|entries| {
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "item"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
            .any(|m| m["AppName"].as_str() == Some(app) && m["InstallLocation"].as_str().is_some_and(|l| norm(l) == want))
    });
    classic
        || v2_data().is_some_and(|d| {
            v2_records(&d).iter().any(|r| {
                let has_prereq = r["prereqName"].as_str().is_some_and(|s| !s.is_empty()) || r["prereqPath"].as_str().is_some_and(|s| !s.is_empty());
                let ran = r["lastPrereqSucceededSha1Hash"].as_str().is_some_and(|s| !s.is_empty());
                r["artifactId"].as_str() == Some(app) && r["dir"].as_str().is_some_and(|l| norm(l) == want) && r["complete"] == json!(true) && (ran || !has_prereq)
            })
        })
}

/// The Epic Games Launcher's list of installs (`%ProgramData%\Epic\UnrealEngineLauncher\LauncherInstalled.dat`).
fn installed_list() -> PathBuf {
    env_dir("ProgramData", r"C:\ProgramData").join("Epic").join("UnrealEngineLauncher").join("LauncherInstalled.dat")
}

/// Replaces the folder prefix `from` with `to` in one of the launcher's path strings.
fn moved(value: &str, from: &str, to: &str) -> Option<String> {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    let (v, f) = (norm(value), norm(from.trim_end_matches(['\\', '/'])));
    if v == f || v.starts_with(&format!("{f}\\")) {
        Some(format!("{}{}", to.trim_end_matches(['\\', '/']), &value.replace('/', "\\")[f.len()..]))
    } else {
        None
    }
}

/// After weener moved a game the Epic Games Launcher knows: its files point at the new folder, so
/// the launcher (kept as a fallback) still finds the game (user, 2026-12-08). Classic: the manifest
/// and install list are rewritten. Per-user: a new record with the new folder is appended to
/// `installations.jsonl`, the way the launcher itself records changes (the last record wins).
pub fn repoint(app: &str, from: &Path, to: &Path) {
    let (from, to) = (from.to_string_lossy().to_string(), to.to_string_lossy().to_string());
    let mut changed = 0;
    if let Ok(entries) = std::fs::read_dir(manifests_dir()) {
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("item") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(mut m) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { continue };
            if m["AppName"].as_str() != Some(app) && m["MainGameAppName"].as_str() != Some(app) {
                continue;
            }
            let mut any = false;
            for key in ["InstallLocation", "ManifestLocation", "StagingLocation"] {
                if let Some(n) = m[key].as_str().and_then(|v| moved(v, &from, &to)) {
                    m[key] = json!(n);
                    any = true;
                }
            }
            if any {
                match serde_json::to_string_pretty(&m).map(|t| crate::sys::write_atomic(&path, t)) {
                    Ok(Ok(())) => changed += 1,
                    Ok(Err(e)) => crate::log(&format!("launcher: couldn't update {}: {e}", path.display())),
                    Err(_) => {}
                }
            }
        }
    }
    let list = installed_list();
    if let Some(mut v) = std::fs::read_to_string(&list).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) {
        let mut any = false;
        for item in v["InstallationList"].as_array_mut().into_iter().flatten() {
            if item["AppName"].as_str() != Some(app) {
                continue;
            }
            if let Some(n) = item["InstallLocation"].as_str().and_then(|p| moved(p, &from, &to)) {
                item["InstallLocation"] = json!(n);
                any = true;
            }
        }
        if any {
            match serde_json::to_string_pretty(&v).map(|t| crate::sys::write_atomic(&list, t)) {
                Ok(Ok(())) => changed += 1,
                Ok(Err(e)) => crate::log(&format!("launcher: couldn't update its install list: {e}")),
                Err(_) => {}
            }
        }
    }
    if let Some(data) = v2_data() {
        let file = data.join("installations.jsonl");
        for mut r in v2_records(&data) {
            if r["artifactId"].as_str() != Some(app) {
                continue;
            }
            let Some(n) = r["dir"].as_str().and_then(|d| moved(d, &from, &to)) else { continue };
            r["dir"] = json!(n);
            // Newer than the record it replaces: the launcher sorts by this when it rewrites the file.
            r["writtenAt"] = json!(now_iso());
            let ends_with_newline = std::fs::read(&file).ok().is_some_and(|b| b.last() == Some(&b'\n'));
            let line = format!("{}{}\n", if ends_with_newline { "" } else { "\n" }, r);
            match std::fs::OpenOptions::new().append(true).open(&file).and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes())) {
                Ok(()) => changed += 1,
                Err(e) => crate::log(&format!("launcher: couldn't update installations.jsonl: {e}")),
            }
        }
    }
    if changed > 0 {
        crate::log(&format!("launcher: {app} now points at its new folder ({changed} file(s))"));
    }
}

/// Copies every launcher file the import may change into `<data>\backup-launcher-<time>\` before
/// anything is changed (user, 2026-12-09): the classic manifests and install list, or the per-user
/// launcher's installations.jsonl and app settings. `restore.json` there lists where each copy
/// came from. Never the launcher's sign-in files. Returns the backup folder (None: nothing to
/// back up); an error when a file that exists couldn't be copied (the import then stops).
pub fn backup(data_dir: &Path) -> Result<Option<PathBuf>, String> {
    let dir = data_dir.join(format!("backup-launcher-{}", crate::accounts::now()));
    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(manifests_dir()) {
        files.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "item")));
    }
    files.push(installed_list());
    if let Some(d) = v2_data() {
        files.push(d.join("installations.jsonl"));
        // The launcher keeps one previous generation when it rewrites the list (second-PC tester).
        files.push(d.join("installations.jsonl.prev"));
        files.push(d.join("settings").join("app-settings.json"));
    }
    let mut list = Vec::new();
    for (i, f) in files.into_iter().filter(|f| f.is_file()).enumerate() {
        let name = format!("{i:03}-{}", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&f, dir.join(&name))) {
            crate::log(&format!("launcher backup: couldn't copy {}: {e}", f.display()));
            // No half backup left behind (it would look like the newest one).
            let _ = std::fs::remove_dir_all(&dir);
            return Err(crate::msg::err("launcherBackupFailed", json!({ "reason": e.to_string() }), format!("Couldn't back up the Epic Games Launcher's files ({e})")));
        }
        list.push(json!({ "copy": name, "original": f.to_string_lossy() }));
    }
    if list.is_empty() {
        return Ok(None);
    }
    let _ = crate::sys::write_atomic(dir.join("restore.json"), serde_json::to_string_pretty(&json!({ "files": list })).unwrap_or_default());
    crate::log(&format!("launcher backup: {} file(s) in {}", list.len(), dir.display()));
    Ok(Some(dir))
}

/// Puts a backup's files back where they came from (the launcher must be closed).
pub fn restore(backup: &Path) -> Result<usize, String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(backup.join("restore.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if !close_launcher() {
        return Err(crate::msg::err("launcherRunning", json!({}), "The Epic Games Launcher is still running; close it and try again"));
    }
    let mut n = 0;
    for f in v["files"].as_array().into_iter().flatten() {
        let (Some(copy), Some(orig)) = (f["copy"].as_str(), f["original"].as_str()) else { continue };
        std::fs::copy(backup.join(copy), orig).map_err(|e| format!("{orig}: {e}"))?;
        n += 1;
    }
    crate::log(&format!("launcher backup restored: {n} file(s) from {}", backup.display()));
    Ok(n)
}

/// The newest complete launcher backup in weener's data folder (one with its restore.json).
pub fn latest_backup(data_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(data_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("restore.json").is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("backup-launcher-")))
        .max()
}

/// What the per-user launcher is downloading right now, if anything (its AppName; "" when only its
/// queue says so). It has no clean outside quit (a Tauri app: closing only hides it to the tray),
/// so the import refuses while it's busy instead of killing a download (second-PC tester,
/// 2026-12-09): its `download\queue.json` has operations, or a game's last record in
/// installations.jsonl is unfinished (`complete` not true, or a `pendingVersion`) and that file
/// changed in the last 10 minutes (an abandoned install doesn't block forever).
pub fn launcher_busy() -> Option<String> {
    #[cfg(windows)]
    if !launcher_running() {
        return None;
    }
    let data = v2_data()?;
    let queued = std::fs::read_to_string(data.join("download").join("queue.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .is_some_and(|q| q["operations"].as_array().is_some_and(|a| !a.is_empty()));
    let file = data.join("installations.jsonl");
    let recent = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d < std::time::Duration::from_secs(600));
    let pending = if recent {
        v2_records(&data).into_iter().find(|r| r["complete"] != json!(true) || r.get("pendingVersion").is_some_and(|v| !v.is_null())).and_then(|r| r["artifactId"].as_str().map(str::to_string))
    } else {
        None
    };
    pending.or(queued.then(String::new))
}

/// Whether the classic launcher's saved sign-in is there (`%LOCALAPPDATA%\EpicGamesLauncher\Saved\
/// Config\Windows\GameUserSettings.ini`, [RememberMe] Data), which legendary's `auth --import` takes.
/// The per-user launcher keeps its sign-in encrypted elsewhere and has no such file, so "Use the
/// Epic Games Launcher's account" is offered only when this is true (2026-12-09).
pub fn classic_login_available() -> bool {
    let file = env_dir("LOCALAPPDATA", r"C:\Users\Default\AppData\Local").join(r"EpicGamesLauncher\Saved\Config\Windows\GameUserSettings.ini");
    std::fs::read_to_string(file).is_ok_and(|t| t.contains("[RememberMe]") && t.lines().any(|l| l.trim_start().starts_with("Data=") && l.trim().len() > 5))
}

/// Whether the Epic Games Launcher is running.
#[cfg(windows)]
fn launcher_running() -> bool {
    crate::sys::hide_window(crate::sys::windows_command("tasklist").args(["/FI", "IMAGENAME eq EpicGamesLauncher.exe", "/NH"]))
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("epicgameslauncher.exe"))
}

/// Closes the Epic Games Launcher and waits until it has exited, so its files aren't half-written
/// when weener reads or changes them (second-PC tester, 2026-12-09): asked to close first, forced
/// after 3 s (asked, it only hides to the tray, so a long wait gained nothing). The per-user launcher's web UI (WebView2) closes with
/// it. True when it isn't running any more.
pub fn close_launcher() -> bool {
    #[cfg(windows)]
    {
        let wait = |secs: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
            while launcher_running() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        };
        let was_running = launcher_running();
        if was_running {
            let _ = crate::sys::hide_window(crate::sys::windows_command("taskkill").args(["/IM", "EpicGamesLauncher.exe"])).output();
            wait(3);
            if launcher_running() {
                crate::log("launcher: didn't close when asked; ending it");
                let _ = crate::sys::hide_window(crate::sys::windows_command("taskkill").args(["/IM", "EpicGamesLauncher.exe", "/F"])).output();
                wait(5);
            }
        }
        // Only the launcher's own web helpers, and only if it was running: another Epic product or a game
        // can ship the same EpicWebHelper.exe for its in-game browser (review 2026-12-15 R6).
        if was_running {
            crate::sys::end_processes_matching(&|img| img.ends_with("\\epicwebhelper.exe") && (img.contains("\\epic games\\launcher\\") || img.contains("\\epicgameslauncher\\")));
        }
        !launcher_running()
    }
    #[cfg(not(windows))]
    true
}

/// Takes the Epic Games Launcher out of Windows startup (its value in the user's Run key). Where
/// the per-user launcher registers its startup isn't known yet.
/// Returns the classic launcher's Run value as it was (for Undo import); None when it had none.
pub fn remove_from_startup() -> Option<String> {
    #[cfg(not(windows))]
    let old: Option<String> = None;
    #[cfg(windows)]
    let old: Option<String> = {
        let old = crate::sys::hide_window(crate::sys::windows_command("reg").args(["query", RUN_KEY, "/v", "EpicGamesLauncher"]))
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().find(|l| l.contains("EpicGamesLauncher")).and_then(|l| l.split("REG_").nth(1)).and_then(|v| v.split_once(char::is_whitespace)).map(|(_, v)| v.trim().to_string()))
            .filter(|v| !v.is_empty());
        if old.is_some() {
            let _ = crate::sys::hide_window(crate::sys::windows_command("reg").args(["delete", RUN_KEY, "/v", "EpicGamesLauncher", "/f"])).output();
            crate::log("launcher: removed from Windows startup (classic launcher's Run value)");
        }
        old
    };
    // The per-user launcher keeps it in its own settings (<data>\settings\app-settings.json,
    // "startOnBoot"; second-PC tester, 2026-12-09). Called while the launcher is closed, so it
    // doesn't write the file back over this. Only that value changes.
    if let Some(data) = v2_data() {
        let file = data.join("settings").join("app-settings.json");
        if let Some(mut v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) {
            if v.get("startOnBoot").is_some_and(|b| b != &json!(false)) {
                v["startOnBoot"] = json!(false);
                match serde_json::to_string_pretty(&v).map(|t| crate::sys::write_atomic(&file, t)) {
                    Ok(Ok(())) => crate::log("launcher: start with Windows turned off in its settings"),
                    _ => crate::log("launcher: couldn't change its start-with-Windows setting"),
                }
            }
        }
    }
    old
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// Puts the per-user launcher's startOnBoot back to the value in an import backup (Undo
/// import), changing nothing else in its settings.
pub fn restore_start_on_boot(backup: &Path) {
    let Some(data) = v2_data() else { return };
    let Some(list) = std::fs::read_to_string(backup.join("restore.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    let Some(copy) = list["files"].as_array().into_iter().flatten().find(|f| f["original"].as_str().is_some_and(|o| o.to_lowercase().ends_with("app-settings.json"))).and_then(|f| f["copy"].as_str()) else { return };
    let old = std::fs::read_to_string(backup.join(copy)).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok());
    let Some(value) = old.and_then(|v| v.get("startOnBoot").cloned()) else { return };
    let file = data.join("settings").join("app-settings.json");
    if let Some(mut v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) {
        v["startOnBoot"] = value;
        if serde_json::to_string_pretty(&v).map(|t| crate::sys::write_atomic(&file, t)).is_ok() {
            crate::log("launcher: start-with-Windows setting back as it was");
        }
    }
}

/// Puts the classic launcher's Run value back (Undo import). The per-user launcher's
/// startOnBoot comes back with its restored settings file.
pub fn restore_startup(value: &str) {
    #[cfg(windows)]
    {
        let _ = crate::sys::hide_window(crate::sys::windows_command("reg").args(["add", RUN_KEY, "/v", "EpicGamesLauncher", "/t", "REG_SZ", "/d", value, "/f"])).output();
        crate::log("launcher: back in Windows startup");
    }
    #[cfg(not(windows))]
    let _ = value;
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_launcher_game_arguments() {
        let v = serde_json::json!({ "games": {
            "fn:abc:Fortnite": { "additionalCommandsEnabled": true, "additionalCommands": " -dx12 " },
            "ns:def:Sugar": { "additionalCommandsEnabled": false, "additionalCommands": "-noeac" },
            "ns:ghi:Other": { "additionalCommands": "" }
        }});
        assert_eq!(super::args_from_game_settings(&v), vec![("Fortnite".to_string(), "-dx12".to_string())]);
    }

    #[test]
    fn moves_paths() {
        assert_eq!(super::moved(r"R:\games\Fortnite", r"R:\games\Fortnite", r"R:\SteamLibrary\steamapps\epic\Fortnite").as_deref(), Some(r"R:\SteamLibrary\steamapps\epic\Fortnite"));
        assert_eq!(super::moved(r"R:/games/Fortnite/.egstore", r"R:\games\Fortnite", r"Q:\Lib\steamapps\epic\Fortnite").as_deref(), Some(r"Q:\Lib\steamapps\epic\Fortnite\.egstore"));
        assert_eq!(super::moved(r"R:\games\FortniteX", r"R:\games\Fortnite", r"Q:\x"), None);
    }

    #[test]
    fn iso_times() {
        assert_eq!(super::iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::iso_utc(1_796_813_759), "2026-12-09T10:55:59Z");
        assert_eq!(super::iso_utc(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn new_launcher_newest_record_wins_whatever_the_line_order() {
        let dir = std::env::temp_dir().join(format!("weener-egl-test2-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let lines = [
            r#"{"version":1,"writtenAt":"2026-12-09T10:52:08Z","entries":2}"#,
            r#"{"installationId":"a","artifactId":"Sugar","dir":"C:/new","complete":true,"version":"60","writtenAt":"2026-12-09T11:00:00Z"}"#,
            r#"{"installationId":"a","artifactId":"Sugar","dir":"C:/old","complete":true,"version":"60","writtenAt":"2026-12-09T10:00:00Z"}"#,
        ];
        std::fs::write(dir.join("installations.jsonl"), lines.join("\n")).unwrap();
        let recs = super::v2_records(&dir);
        assert_eq!(recs[0]["dir"], "C:/new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_launcher_last_record_wins() {
        let dir = std::env::temp_dir().join(format!("weener-egl-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let lines = [
            r#"{"version":1,"writtenAt":1,"entries":0}"#,
            r#"{"installationId":"a","artifactId":"Sugar","dir":"C:/old","complete":false,"pendingVersion":"1"}"#,
            r#"{"installationId":"b","artifactId":"Fortnite","dir":"C:/fn","complete":true,"version":"44"}"#,
            r#"{"installationId":"a","artifactId":"Sugar","dir":"C:/new","complete":true,"version":"60"}"#,
        ];
        std::fs::write(dir.join("installations.jsonl"), lines.join("\n")).unwrap();
        let recs = super::v2_records(&dir);
        assert_eq!(recs.len(), 2);
        let sugar = recs.iter().find(|r| r["artifactId"] == "Sugar").unwrap();
        assert_eq!(sugar["dir"], "C:/new");
        assert_eq!(sugar["complete"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
