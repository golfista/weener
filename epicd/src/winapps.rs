//! Epic games in Windows the way Steam's games are (user, 2026-12-14: "do games show in the search
//! installed through weener, and do uninstall works there as well like a steam game?", "do they show
//! on the installed apps list like a steam game too", "build it and test it").
//!
//! What Steam does (read on the main PC, 2026-12-14):
//! - every installed game has `HKLM\…\Uninstall\Steam App <id>`: DisplayName, DisplayIcon (an .ico),
//!   InstallLocation, Publisher, HelpLink, URLInfoAbout, NoModify 1, NoRepair 1, and UninstallString
//!   `"steam.exe" steam://uninstall/<id>`, which opens Steam's own uninstall confirm;
//! - with the install dialog's Start menu tick (on by default) a `Start Menu\Programs\Steam\<name>.url`
//!   (`steam://rungameid/<gameid>`, IconFile the .ico), which is what Windows search finds; it goes
//!   when the game is uninstalled (258 such shortcuts here, 2 left over). Desktop shortcuts stay.
//!
//! weener does the same for each installed Epic game (the entry: winapps_entry.rs). Installed for
//! "just me" (the installer's choice): for this Windows user (HKCU, where the Epic Games Launcher
//! registers its games). Installed for "everyone on this PC" (`HKLM\SOFTWARE\weener` AllUsers 1;
//! user, 2026-12-14: "install weener as admin but make it optional and then have it install to all
//! users like steam"): for every user (HKLM), written by weener's small service (`service/`, like
//! Steam's Client Service: started on request, stops a few seconds later), since epicd runs without
//! administrator rights; epicd starts it when HKLM differs from what the library says, and uses HKCU
//! if it can't. The Start menu stays per user either way (Steam's is too). Steam ignores
//! steam://uninstall for a shortcut (checked 2026-12-14: no dialog), so the entry's Uninstall is an
//! Epic launcher link weener handles (uri.rs `?action=uninstall`): Steam's own confirm opens, then
//! weener's uninstall with Steam's Uninstalling bar.
//!
//! The Epic Games Launcher's own entry for a game weener has (`EpicGames-<AppName>`) is hidden
//! while weener's exists (SystemComponent 1, marked `WeenerHid`): its Uninstall goes through the
//! launcher and deletes the files behind weener's back. It shows again once weener's entry goes,
//! and weener's uninstaller shows it again too.
//!
//! Records in `data\winapps.json`: `startMenu` {AppName: file made}, `noStartMenu` [AppName] (the
//! install's tick was off), `wants` {AppName: {startMenu, desktop}} (the install dialog's ticks,
//! used when the game becomes installed), `desktop` {AppName: file made} (kept pointing at the game's id). A Start menu shortcut the person deleted isn't made again
//! until the game is installed again.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::state::State;

use crate::winapps_entry::{Entry, PREFIX, UNINSTALL_KEY};

/// weener's service for installs for everyone (service/, created by weener's installer).
pub const SERVICE: &str = "weenerapps";
/// The marker section weener puts in the Start menu shortcuts it makes.
const URL_MARK: &str = "[weener]";

fn records_file(state: &State) -> PathBuf {
    state.data_dir.join("winapps.json")
}

fn read_records(state: &State) -> Value {
    std::fs::read_to_string(records_file(state)).ok().and_then(|t| serde_json::from_str(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn write_records(state: &State, v: &Value) {
    let file = records_file(state);
    let tmp = file.with_extension("json.tmp");
    if crate::sys::write_atomic(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

/// The install dialog's ticks for a game about to install (downloads.install).
pub fn want(state: &State, app: &str, start_menu: bool, desktop: bool) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = read_records(state);
    r["wants"][app] = json!({ "startMenu": start_menu, "desktop": desktop });
    write_records(state, &r);
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The installed games weener registers: installed through or taken over by weener (not a launcher
/// install still waiting for its import), with a Steam shortcut, and not an add-on with its own
/// entry (Steam registers no DLC).
fn registered_games(state: &State, lib: &Value) -> Vec<(Value, u64)> {
    let shortcuts: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(Value::Null);
    let map = if shortcuts["map"].is_object() { &shortcuts["map"] } else { &shortcuts };
    lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["installed"]["path"].is_string() && g["installed"]["source"].as_str() != Some("launcher") && g["standaloneOf"].is_null())
        .filter_map(|g| {
            let id = map[g["appName"].as_str()?]["appId"].as_u64().filter(|id| *id != 0)?;
            Some((g.clone(), id))
        })
        .collect()
}

/// A file name Windows accepts, from a game's title (Steam keeps the title as it is otherwise).
pub fn file_title(title: &str) -> String {
    let t: String = title.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)).collect();
    let t = t.trim().trim_end_matches([' ', '.']).to_string();
    if t.is_empty() { "Epic game".into() } else { t }
}

/// The text of a Steam-style shortcut to a game (Steam's own .url, plus weener's marker section).
pub fn url_text(game_id: u64, icon: &str, app: &str) -> String {
    format!(
        "[{{000214A0-0000-0000-C000-000000000046}}]\r\nProp3=19,0\r\n[InternetShortcut]\r\nIDList=\r\nIconIndex=0\r\nURL=steam://rungameid/{game_id}\r\nIconFile={icon}\r\n{URL_MARK}\r\nAppName={app}\r\n"
    )
}

fn is_weeners(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.lines().any(|l| l.trim() == URL_MARK))
}

/// Where a new shortcut for `title` goes in `dir`: never over a file that isn't weener's (a Steam
/// game with the same name keeps its own).
fn free_name(dir: &Path, title: &str) -> PathBuf {
    let plain = dir.join(format!("{}.url", file_title(title)));
    if !plain.exists() || is_weeners(&plain) {
        return plain;
    }
    dir.join(format!("{} (Epic Games).url", file_title(title)))
}

/// The game's icon: weener's list icon as an .ico (art.rs), else its program.
fn icon_of(state: &State, g: &Value) -> String {
    let app = g["appName"].as_str().unwrap_or("");
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let ico = state.data_dir.join("icons").join(format!("{name}.ico"));
    if ico.is_file() {
        return ico.to_string_lossy().into_owned();
    }
    let (Some(acct), Some(dir)) = (g["installed"]["accountId"].as_str(), g["installed"]["path"].as_str()) else { return String::new() };
    let cfg = state.accounts.lock().unwrap().config_dir(acct);
    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    installed[app]["executable"].as_str().map(|e| format!("{},0", Path::new(dir).join(e).display())).unwrap_or_default()
}

fn start_menu_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| Path::new(&a).join(r"Microsoft\Windows\Start Menu\Programs\Steam"))
}

/// Brings Windows' view of weener's games in line with the library (after each library refresh).
pub fn sync(state: &State, lib: &Value) {
    #[cfg(windows)]
    {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        sync_windows(state, lib);
    }
    #[cfg(not(windows))]
    let _ = (state, lib);
}

#[cfg(windows)]
fn sync_windows(state: &State, lib: &Value) {
    let shortcuts: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(Value::Null);
    let links = |app: &str| -> Value { std::fs::read_to_string(state.data_dir.join("links").join(format!("{}.json", crate::launch::file_name(app)))).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) };
    // A Steam game with the same name installed too (Among Us on both stores): the Epic copy reads
    // "<name> (Epic Games)", as its Start menu shortcut does.
    let steam_names = reg::steam_app_names();
    let entries = crate::winapps_entry::entries(&state.weener_dir, lib, &shortcuts, &steam_names, &links, &|p| Path::new(p).is_dir());
    let names: std::collections::HashSet<String> = entries.iter().map(|e| e.app.clone()).collect();
    let games: Vec<(Value, u64)> = registered_games(state, lib).into_iter().filter(|(g, _)| g["appName"].as_str().is_some_and(|a| names.contains(a))).collect();
    let mut rec = read_records(state);
    let before = rec.clone();

    // ---- Installed apps: for everyone through weener's service, else for this user --------------
    let mut for_everyone = reg::machine_install();
    if for_everyone {
        // The service is asked once for each state of the library that differs, not at every refresh: a
        // service of another build (the installer's, not updated with epicd) may write other text for
        // the same game, and would be started again and again without ever agreeing (review
        // 2026-12-15, I7).
        if machine_differs(&entries, &names).is_some_and(|sig| ASKED.swap(sig, std::sync::atomic::Ordering::SeqCst) != sig) {
            match start_service() {
                Ok(()) => crate::log("windows: weener's service asked to update Installed apps for everyone"),
                Err(e) => {
                    crate::log(&format!("windows: weener's service {e}; Installed apps for this user instead"));
                    ASKED.store(0, std::sync::atomic::Ordering::SeqCst); // asked again at the next refresh
                    for_everyone = false;
                }
            }
        }
    }
    if for_everyone {
        // per-user entries from before (a "just me" install, or a time the service couldn't start)
        for sub in reg::subkeys(reg::HKCU, UNINSTALL_KEY) {
            let key = format!("{UNINSTALL_KEY}\\{sub}");
            if sub.starts_with(PREFIX) && reg::get_string(reg::HKCU, &key, "WeenerAppName").is_some() {
                reg::delete_key(&key);
            }
        }
    } else {
        write_user_entries(&entries, &names);
    }
    // The Epic Games Launcher's entry for the same game (its own, per user): hidden while weener's exists.
    for sub in reg::subkeys(reg::HKCU, UNINSTALL_KEY) {
        let Some(rest) = sub.strip_prefix("EpicGames-") else { continue };
        let key = format!("{UNINSTALL_KEY}\\{sub}");
        let app = reg::get_string(reg::HKCU, &key, "EpicAppId").and_then(|a| a.rsplit(':').next().map(str::to_string)).unwrap_or_else(|| rest.to_string());
        let hid = reg::get_dword(&key, "WeenerHid") == Some(1);
        if names.contains(&app) {
            if reg::get_dword(&key, "SystemComponent") != Some(1) {
                reg::set_dword(&key, "SystemComponent", 1);
                reg::set_dword(&key, "WeenerHid", 1);
                crate::log(&format!("windows: the Epic Games Launcher's Installed apps entry for {app} hidden (weener's replaces it)"));
            }
        } else if hid {
            reg::delete_value(&key, "SystemComponent");
            reg::delete_value(&key, "WeenerHid");
            crate::log(&format!("windows: the Epic Games Launcher's Installed apps entry for {app} shown again"));
        }
    }

    // ---- Start menu (Windows search) and the desktop ---------------------------------------
    if let Some(dir) = start_menu_dir() {
        for (g, id) in &games {
            let app = g["appName"].as_str().unwrap_or("");
            let title = g["title"].as_str().unwrap_or(app);
            let game_id = (id << 32) | 0x0200_0000;
            let icon = icon_of(state, g);
            let icon_file = icon.strip_suffix(",0").unwrap_or(&icon).to_string();
            let wants = rec.get("wants").and_then(|w| w.get(app)).cloned().unwrap_or(Value::Null);
            if let Some(w) = wants.as_object() {
                if let Some(m) = rec.get_mut("wants").and_then(Value::as_object_mut) {
                    m.remove(app);
                }
                let list = rec["noStartMenu"].as_array().cloned().unwrap_or_default();
                let mut list: Vec<Value> = list.into_iter().filter(|x| x.as_str() != Some(app)).collect();
                if w.get("startMenu").and_then(Value::as_bool) == Some(false) {
                    list.push(json!(app));
                }
                rec["noStartMenu"] = json!(list);
                if w.get("desktop").and_then(Value::as_bool) == Some(true) {
                    if let Some(desk) = desktop_dir() {
                        let file = free_name(&desk, title);
                        if crate::sys::write_atomic(&file, url_text(game_id, &icon_file, app)).is_ok() {
                            crate::log(&format!("windows: desktop shortcut for {title}"));
                            rec["desktop"][app] = json!(file.to_string_lossy());
                        }
                    }
                }
            }
            let off = rec["noStartMenu"].as_array().is_some_and(|l| l.iter().any(|x| x.as_str() == Some(app)));
            let text = url_text(game_id, &icon_file, app);
            // The desktop shortcut made at install follows the game's id too (Steam's own ids can change:
            // a clash between PCs, a shortcut made again; review 2026-12-16); left alone once deleted or
            // changed by the person, and kept after an uninstall, as Steam's are.
            if let Some(file) = rec.get("desktop").and_then(|m| m.get(app)).and_then(Value::as_str).map(PathBuf::from) {
                if file.is_file() && is_weeners(&file) && std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
                    let _ = crate::sys::write_atomic(&file, &text);
                }
            }
            match rec.get("startMenu").and_then(|m| m.get(app)).and_then(Value::as_str).map(PathBuf::from) {
                // Made before: kept current (the shared id, the icon); left alone once deleted.
                Some(file) => {
                    if file.is_file() && is_weeners(&file) && std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
                        let _ = crate::sys::write_atomic(&file, &text);
                    }
                }
                None if !off => {
                    let _ = std::fs::create_dir_all(&dir);
                    let file = free_name(&dir, title);
                    if crate::sys::write_atomic(&file, &text).is_ok() {
                        rec["startMenu"][app] = json!(file.to_string_lossy());
                        crate::log(&format!("windows: Start menu shortcut for {title}"));
                    }
                }
                None => {}
            }
        }
        // Uninstalled: its Start menu shortcut goes, as Steam's does, and the tick's answer with it.
        let made: Vec<(String, String)> = rec["startMenu"].as_object().map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
        for (app, file) in made {
            if names.contains(&app) {
                continue;
            }
            let p = Path::new(&file);
            if p.is_file() && is_weeners(p) {
                let _ = std::fs::remove_file(p);
            }
            if let Some(m) = rec.get_mut("startMenu").and_then(Value::as_object_mut) {
                m.remove(&app);
            }
        }
        if let Some(l) = rec["noStartMenu"].as_array().cloned() {
            rec["noStartMenu"] = json!(l.into_iter().filter(|x| x.as_str().is_some_and(|a| names.contains(a))).collect::<Vec<_>>());
        }
    }
    if rec != before {
        write_records(state, &rec);
    }
}

/// This user's entries (HKCU): written, and the ones whose game went removed.
#[cfg(windows)]
fn write_user_entries(entries: &[Entry], names: &std::collections::HashSet<String>) {
    let (mut added, mut removed) = (Vec::<String>::new(), Vec::<String>::new());
    for e in entries {
        let key = e.key();
        if reg::get_string(reg::HKCU, &key, "WeenerAppName").is_none() {
            added.push(e.get("DisplayName").unwrap_or(&e.app).to_string());
        }
        for (n, v) in &e.strings {
            reg::set_string(&key, n, v);
        }
        reg::set_dword(&key, "NoModify", 1);
        reg::set_dword(&key, "NoRepair", 1);
    }
    for sub in reg::subkeys(reg::HKCU, UNINSTALL_KEY) {
        let key = format!("{UNINSTALL_KEY}\\{sub}");
        if let Some(app) = sub.strip_prefix(PREFIX) {
            if reg::get_string(reg::HKCU, &key, "WeenerAppName").is_some() && !names.contains(app) {
                reg::delete_key(&key);
                removed.push(app.to_string());
            }
        }
    }
    if !added.is_empty() {
        crate::log(&format!("windows: in Installed apps now: {}", added.join(", ")));
    }
    if !removed.is_empty() {
        crate::log(&format!("windows: out of Installed apps: {}", removed.join(", ")));
    }
}

/// The state the service was last asked to write (a hash of what differed), 0 = none yet.
#[cfg(windows)]
static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the entries for everyone (HKLM, the service's) differ from what the library says: a hash
/// of the wanted state when they do.
#[cfg(windows)]
fn machine_differs(entries: &[Entry], names: &std::collections::HashSet<String>) -> Option<u64> {
    // (Windows paths ignore case: the service may have the Steam folder in other capitals)
    let wrong = entries.iter().any(|e| e.strings.iter().any(|(n, v)| !reg::get_string(reg::HKLM, &e.key(), n).is_some_and(|x| x.eq_ignore_ascii_case(v))));
    let extra = reg::subkeys(reg::HKLM, UNINSTALL_KEY).into_iter().any(|sub| {
        sub.strip_prefix(PREFIX).is_some_and(|app| !names.contains(app) && reg::get_string(reg::HKLM, &format!("{UNINSTALL_KEY}\\{sub}"), "WeenerAppName").is_some())
    });
    if !(wrong || extra) {
        ASKED.store(0, std::sync::atomic::Ordering::SeqCst); // in line again: a later difference asks again
        return None;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for e in entries {
        e.app.hash(&mut h);
        for (n, v) in &e.strings {
            n.hash(&mut h);
            v.hash(&mut h);
        }
    }
    let mut left: Vec<&String> = names.iter().collect();
    left.sort();
    left.hash(&mut h);
    Some(h.finish().max(1))
}

/// weener is installed for everyone on this PC: the installer's record and its service exist.
pub fn installed_for_everyone() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Services::*;
        if !reg::machine_install() {
            return false;
        }
        let name: Vec<u16> = SERVICE.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
            if scm.is_null() {
                return false;
            }
            let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
            let ok = !svc.is_null();
            if ok {
                CloseServiceHandle(svc);
            }
            CloseServiceHandle(scm);
            ok
        }
    }
    #[cfg(not(windows))]
    false
}

/// Starts weener's service (it brings the entries for everyone in line, then stops by itself). An
/// already running one checks the library again before it stops.
#[cfg(windows)]
pub fn start_service() -> Result<(), String> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Services::*;
    let name: Vec<u16> = SERVICE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err(format!("couldn't be reached (error {})", GetLastError()));
        }
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_START | SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let e = GetLastError();
            CloseServiceHandle(scm);
            return Err(format!("isn't available (error {e})"));
        }
        let ok = StartServiceW(svc, 0, std::ptr::null());
        let e = GetLastError();
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        // 1056: already running
        if ok == 0 && e != 1056 {
            return Err(format!("didn't start (error {e})"));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn desktop_dir() -> Option<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return std::env::var_os("USERPROFILE").map(|u| Path::new(&u).join("Desktop"));
        }
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        windows_sys::Win32::System::Com::CoTaskMemFree(p as *const _);
        Some(PathBuf::from(s))
    }
}

/// Registry access: HKEY_CURRENT_USER, and reading Steam's entries in HKEY_LOCAL_MACHINE.
#[cfg(windows)]
mod reg {
    use windows_sys::Win32::System::Registry::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub const HKCU: HKEY = HKEY_CURRENT_USER;
    pub const HKLM: HKEY = HKEY_LOCAL_MACHINE;

    pub fn get_string(root: HKEY, key: &str, value: &str) -> Option<String> {
        get_string_in(root, key, value)
    }

    /// weener installed for everyone on this PC (weener's installer, `HKLM\SOFTWARE\weener`).
    pub fn machine_install() -> bool {
        let (k, v) = (wide(r"SOFTWARE\weener"), wide("AllUsers"));
        let (mut out, mut len): (u32, u32) = (0, 4);
        let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut out as *mut u32 as *mut _, &mut len) };
        r == 0 && out == 1
    }

    /// The names of Steam's installed games (`HKLM\…\Uninstall\Steam App <id>`).
    pub fn steam_app_names() -> std::collections::HashSet<String> {
        subkeys_in(HKEY_LOCAL_MACHINE, super::UNINSTALL_KEY)
            .into_iter()
            .filter(|s| s.starts_with("Steam App "))
            .filter_map(|s| get_string_in(HKEY_LOCAL_MACHINE, &format!("{}\\{s}", super::UNINSTALL_KEY), "DisplayName"))
            .collect()
    }

    fn get_string_in(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (k, v) = (wide(key), wide(value));
        let mut len: u32 = 0;
        unsafe {
            if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) != 0 {
                return None;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
            if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len) != 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }
    }

    pub fn get_dword(key: &str, value: &str) -> Option<u32> {
        let (k, v) = (wide(key), wide(value));
        let (mut out, mut len): (u32, u32) = (0, 4);
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut out as *mut u32 as *mut _, &mut len) };
        (r == 0).then_some(out)
    }

    pub fn set_string(key: &str, name: &str, value: &str) {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32);
        }
    }

    pub fn set_dword(key: &str, name: &str, value: u32) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as *const _, 4);
        }
    }

    pub fn delete_value(key: &str, name: &str) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr());
        }
    }

    pub fn delete_key(key: &str) {
        let k = wide(key);
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr());
            RegDeleteKeyW(HKEY_CURRENT_USER, k.as_ptr());
        }
    }

    pub fn subkeys(root: HKEY, key: &str) -> Vec<String> {
        subkeys_in(root, key)
    }

    fn subkeys_in(root: HKEY, key: &str) -> Vec<String> {
        let k = wide(key);
        let mut h: HKEY = std::ptr::null_mut();
        let mut out = Vec::new();
        unsafe {
            if RegOpenKeyExW(root, k.as_ptr(), 0, KEY_READ, &mut h) != 0 {
                return out;
            }
            let mut i = 0;
            loop {
                let mut buf = [0u16; 256];
                let mut len = buf.len() as u32;
                let r = RegEnumKeyExW(h, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
                if r != 0 {
                    break;
                }
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
                i += 1;
            }
            RegCloseKey(h);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_become_file_names() {
        assert_eq!(file_title("Rocket League®"), "Rocket League®");
        assert_eq!(file_title("Shadow: Tactics / Blades?"), "Shadow Tactics  Blades");
        assert_eq!(file_title("..."), "Epic game");
        assert_eq!(file_title("Dots..."), "Dots");
    }

    #[test]
    fn shortcuts_are_steams_with_a_marker() {
        let t = url_text((2510613855u64 << 32) | 0x0200_0000, r"C:\x\Sugar.ico", "Sugar");
        assert!(t.contains("URL=steam://rungameid/10783004400143040512\r\n"));
        assert!(t.contains("IconFile=C:\\x\\Sugar.ico\r\n"));
        assert!(t.lines().any(|l| l == URL_MARK));
        let dir = std::env::temp_dir().join(format!("weener-winapps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a Steam game's shortcut with the same name is never replaced
        std::fs::write(dir.join("Rocket League.url"), "[InternetShortcut]\r\nURL=steam://rungameid/252950\r\n").unwrap();
        assert_eq!(free_name(&dir, "Rocket League"), dir.join("Rocket League (Epic Games).url"));
        std::fs::write(dir.join("Astro Duel 2.url"), &t).unwrap();
        assert_eq!(free_name(&dir, "Astro Duel 2"), dir.join("Astro Duel 2.url"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
