//! weener's small Windows service, `weenerapps` (user, 2026-12-14: "install weener as admin but make
//! it optional and then have it install to all users like steam", "will the service be lightweight
//! and be running only when steam runs" → started only on request, stopped a few seconds later).
//!
//! Like Steam's Client Service, which writes Steam's games' Installed apps entries for every user:
//! weener runs without administrator rights, so when weener is installed for everyone on the PC,
//! epicd starts this service (any signed-in user may start it; nothing else) whenever the entries
//! for everyone (`HKLM\…\Uninstall\weener Epic <AppName>`) differ from weener's library. It reads the
//! library from the Steam folder named in `HKLM\SOFTWARE\weener` (written by weener's installer),
//! builds every entry with epicd's own checked rules (winapps_entry.rs: only valid names and values;
//! the uninstall command and links are built from fixed parts), writes them, removes weener entries
//! whose game is gone, waits a few seconds for another change, and stops. It touches no other key,
//! file or program, and takes no input but those files. It lives in `C:\Program Files\weener\`,
//! which other users can't change (the Steam folder is writable by every user). Its log:
//! `weener-apps.log` beside it.
//!
//! `weener-apps.exe --sync` does one pass by hand (as an administrator), for testing.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[path = "../../epicd/src/winapps_entry.rs"]
#[allow(dead_code)]
mod entry;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    win::main();
}

#[cfg(windows)]
mod win {
    use super::entry;
    use serde_json::Value;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::System::Services::*;
    use windows_sys::core::PWSTR;

    const NAME: &str = "weenerapps";
    static STOP: AtomicBool = AtomicBool::new(false);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn log(msg: &str) {
        let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else { return };
        let file = dir.join("weener-apps.log");
        if std::fs::metadata(&file).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = std::fs::remove_file(&file);
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            let _ = writeln!(f, "[{now}] {msg}");
        }
    }

    pub fn main() {
        if std::env::args().nth(1).as_deref() == Some("--sync") {
            log(&sync().unwrap_or_else(|e| e));
            return;
        }
        let name = wide(NAME);
        let table = [
            SERVICE_TABLE_ENTRYW { lpServiceName: name.as_ptr() as PWSTR, lpServiceProc: Some(service_main) },
            SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
        ];
        unsafe {
            StartServiceCtrlDispatcherW(table.as_ptr());
        }
    }

    unsafe extern "system" fn handler(control: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
        if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
            STOP.store(true, SeqCst);
        }
        0
    }

    fn set_status(h: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: 0,
        };
        unsafe {
            SetServiceStatus(h, &status);
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
        let name = wide(NAME);
        let h = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null_mut()) };
        if h.is_null() {
            return;
        }
        set_status(h, SERVICE_RUNNING);
        // At most one pass every 10 s, however often the service is started or the files change: a
        // loop of `sc start` and touching library.json can't keep a SYSTEM process busy (review
        // 2026-12-15, I8).
        wait_for_gap();
        let mut seen = stamp();
        log(&sync_and_note());
        // A few seconds more: a second game finishing meanwhile is done in this same run (a minute at most).
        let started = Instant::now();
        let mut quiet = Instant::now();
        while !STOP.load(SeqCst) && quiet.elapsed() < Duration::from_secs(5) && started.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(250));
            let now = stamp();
            if now != seen {
                seen = now;
                quiet = Instant::now();
                std::thread::sleep(Duration::from_millis(500));
                wait_for_gap();
                log(&sync_and_note());
            }
        }
        set_status(h, SERVICE_STOPPED);
    }

    /// Passes are at least this far apart.
    const MIN_GAP: Duration = Duration::from_secs(10);

    /// Where the end of the last pass is noted (a file beside the program: only administrators write there).
    fn note_file() -> Option<PathBuf> {
        std::env::current_exe().ok()?.parent().map(|d| d.join("weener-apps.last"))
    }

    /// Waits until the last pass was MIN_GAP ago (or the service is told to stop).
    fn wait_for_gap() {
        let Some(file) = note_file() else { return };
        while !STOP.load(SeqCst) {
            let ago = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            match ago {
                Some(a) if a < MIN_GAP => std::thread::sleep((MIN_GAP - a).min(Duration::from_millis(500))),
                _ => return,
            }
        }
    }

    fn sync_and_note() -> String {
        let out = sync().unwrap_or_else(|e| e);
        if let Some(file) = note_file() {
            let _ = std::fs::write(file, b"");
        }
        out
    }

    fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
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

    fn subkeys(root: HKEY, key: &str) -> Vec<String> {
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
                if RegEnumKeyExW(h, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                    break;
                }
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
                i += 1;
            }
            RegCloseKey(h);
        }
        out
    }

    fn set_string(key: &str, name: &str, value: &str) -> bool {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32) == 0 }
    }

    fn set_dword(key: &str, name: &str, value: u32) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegSetKeyValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as *const _, 4);
        }
    }

    fn delete_key(key: &str) {
        let k = wide(key);
        unsafe {
            RegDeleteTreeW(HKEY_LOCAL_MACHINE, k.as_ptr());
            RegDeleteKeyW(HKEY_LOCAL_MACHINE, k.as_ptr());
        }
    }

    /// The Steam folder weener's installer recorded (only administrators can change that key).
    fn steam_dir() -> Option<PathBuf> {
        let p = PathBuf::from(reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\weener", "SteamPath")?);
        if !(p.is_absolute() && p.join("steam.exe").is_file() && p.join("weener").is_dir()) {
            return None;
        }
        // the folder's own capitals (Steam records its path in lower case)
        let real = std::fs::canonicalize(&p).ok().map(|c| PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string()));
        Some(real.filter(|r| r.is_absolute()).unwrap_or(p))
    }

    /// A JSON file of weener's, at most 16 MB (anything else counts as missing; a library of
    /// hundreds of games is 0.2 MB).
    fn read_json(p: &Path) -> Value {
        if std::fs::metadata(p).map(|m| !m.is_file() || m.len() > 16 * 1024 * 1024).unwrap_or(true) {
            return Value::Null;
        }
        std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
    }

    fn stamp() -> Option<std::time::SystemTime> {
        let data = steam_dir()?.join("weener").join("data");
        let m = |f: &str| std::fs::metadata(data.join(f)).and_then(|m| m.modified()).ok();
        m("library.json").max(m("shortcuts.json"))
    }

    /// One pass: the entries for everyone in line with weener's library.
    fn sync() -> Result<String, String> {
        let steam = steam_dir().ok_or("no Steam folder with weener recorded in HKLM\\SOFTWARE\\weener")?;
        let weener = steam.join("weener");
        let data = weener.join("data");
        let lib = read_json(&data.join("library.json"));
        if !lib["games"].is_array() {
            return Err("weener's library couldn't be read; nothing changed".into());
        }
        let shortcuts = read_json(&data.join("shortcuts.json"));
        let steam_names = subkeys(HKEY_LOCAL_MACHINE, entry::UNINSTALL_KEY)
            .into_iter()
            .filter(|s| s.starts_with("Steam App "))
            .filter_map(|s| reg_string(HKEY_LOCAL_MACHINE, &format!("{}\\{s}", entry::UNINSTALL_KEY), "DisplayName"))
            .collect();
        let links = |app: &str| read_json(&data.join("links").join(format!("{app}.json")));
        let entries = entry::entries(&weener, &lib, &shortcuts, &steam_names, &links, &|p| Path::new(p).is_dir());
        let (mut written, mut removed) = (0, Vec::new());
        for e in &entries {
            let key = e.key();
            let changed = e.strings.iter().any(|(n, v)| !reg_string(HKEY_LOCAL_MACHINE, &key, n).is_some_and(|x| x.eq_ignore_ascii_case(v)));
            if !changed {
                continue;
            }
            // values no longer given (an icon that went) go too
            delete_key(&key);
            for (n, v) in &e.strings {
                if !set_string(&key, n, v) {
                    return Err(format!("couldn't write {key}"));
                }
            }
            set_dword(&key, "NoModify", 1);
            set_dword(&key, "NoRepair", 1);
            written += 1;
        }
        let names: std::collections::HashSet<&str> = entries.iter().map(|e| e.app.as_str()).collect();
        for sub in subkeys(HKEY_LOCAL_MACHINE, entry::UNINSTALL_KEY) {
            let Some(app) = sub.strip_prefix(entry::PREFIX) else { continue };
            let key = format!("{}\\{sub}", entry::UNINSTALL_KEY);
            if !names.contains(app) && reg_string(HKEY_LOCAL_MACHINE, &key, "WeenerAppName").is_some() {
                delete_key(&key);
                removed.push(app.to_string());
            }
        }
        Ok(format!("{} games for everyone: {written} written, {} removed{}", entries.len(), removed.len(), if removed.is_empty() { String::new() } else { format!(" ({})", removed.join(", ")) }))
    }
}
