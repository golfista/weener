//! Steam friends see you "in game" while an Epic game runs (user, 2026-12-12: "when launching a egs
//! game, can you launch something that prompts the steam notification in other steam users that im
//! playing that game, like another projects like plutonium" → "just run one app id for every egs game
//! like spacewar which plutonium does").
//!
//! While the game runs, a helper process (`epicd steam-as <pid>`) connects to Steam as app 480
//! (Spacewar, Valve's test app every Steam account may run), the way Plutonium does: Steam then shows
//! the person playing it, with Steam's "now playing" notification for friends. It talks to the
//! `steamclient64.dll` already in the Steam folder (what steam_api does underneath), so no Valve file
//! is shipped. It stays only a few seconds (`HOLD_SECS`), long enough for Steam to send its "now
//! playing" notification (user, 2026-12-14: "it should only start it for like a second and then close
//! it … so it doesn't report that much playtime into Space War"); the game's own Steam shortcut keeps
//! showing friends "In non-Steam game" while it runs. It ends sooner if the game closes first.
//! Settings → weener → "Show Steam friends that I'm playing (as Spacewar)", on by default.

#[cfg(windows)]
use std::path::Path;

/// Valve's Spacewar.
pub const APP_ID: u32 = 480;
/// How long the helper stays connected as Spacewar: Steam has registered the start (and told
/// friends) by then; only these seconds count as Spacewar play time.
pub const HOLD_SECS: u32 = 8;

/// The setting (on unless turned off).
pub fn enabled(data: &std::path::Path) -> bool {
    let s: serde_json::Value = std::fs::read_to_string(data.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
    s["steamAsSpacewar"] != serde_json::json!(false)
}

/// Starts the helper for the launcher process `watch` (this process): out of Steam's job when
/// Windows allows it, so Steam counts it as its own game and not as part of the shortcut.
pub fn spawn(watch: u32) {
    let Ok(exe) = std::env::current_exe() else { return };
    for flags in [0x0800_0000u32 | 0x0100_0000, 0x0800_0000] {
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(["steam-as", &watch.to_string()]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(flags); // CREATE_NO_WINDOW (+ CREATE_BREAKAWAY_FROM_JOB)
        }
        #[cfg(not(windows))]
        let _ = flags;
        if cmd.spawn().is_ok() {
            return;
        }
    }
}

/// `epicd steam-as <pid>`: connected to Steam as Spacewar until process `pid` ends.
#[cfg(windows)]
pub fn run(watch: u32) -> i32 {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

    let Some(steam) = std::env::current_exe().ok().and_then(|e| e.parent().and_then(Path::parent).map(Path::to_path_buf)) else { return 1 };
    let dll = steam.join("steamclient64.dll");
    // steamclient reads the game's app id from these, as steam_api sets them from steam_appid.txt
    // SAFETY: single-threaded here, before anything else runs.
    unsafe {
        std::env::set_var("SteamAppId", APP_ID.to_string());
        std::env::set_var("SteamGameId", APP_ID.to_string());
    }
    let wide: Vec<u16> = dll.as_os_str().encode_wide_nul();
    // LOAD_WITH_ALTERED_SEARCH_PATH: its own folder's DLLs (tier0, vstdlib) are found beside it
    let lib = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x0000_0008) };
    if lib.is_null() {
        return 2;
    }
    type CreateInterface = unsafe extern "C" fn(*const u8, *mut i32) -> *mut c_void;
    let Some(ci) = (unsafe { GetProcAddress(lib, c"CreateInterface".as_ptr().cast()) }) else { return 3 };
    let ci: CreateInterface = unsafe { std::mem::transmute(ci) };
    // ISteamClient: 0 CreateSteamPipe, 1 BReleaseSteamPipe, 2 ConnectToGlobalUser, 4 ReleaseUser
    // (the same first entries in every version since 012).
    let mut client: *mut c_void = std::ptr::null_mut();
    for v in [c"SteamClient020", c"SteamClient017"] {
        client = unsafe { ci(v.as_ptr().cast(), std::ptr::null_mut()) };
        if !client.is_null() {
            break;
        }
    }
    if client.is_null() {
        return 4;
    }
    let vt = unsafe { *(client as *const *const usize) };
    let create_pipe: unsafe extern "C" fn(*mut c_void) -> i32 = unsafe { std::mem::transmute(*vt.add(0)) };
    let release_pipe: unsafe extern "C" fn(*mut c_void, i32) -> bool = unsafe { std::mem::transmute(*vt.add(1)) };
    let connect: unsafe extern "C" fn(*mut c_void, i32) -> i32 = unsafe { std::mem::transmute(*vt.add(2)) };
    let release_user: unsafe extern "C" fn(*mut c_void, i32, i32) = unsafe { std::mem::transmute(*vt.add(4)) };
    let pipe = unsafe { create_pipe(client) };
    if pipe == 0 {
        return 5;
    }
    let user = unsafe { connect(client, pipe) };
    if user == 0 {
        unsafe { release_pipe(client, pipe) };
        return 6;
    }
    // a few seconds, or until the launcher (the game) ends if that's sooner
    let h = unsafe { OpenProcess(0x0010_0000 /* SYNCHRONIZE */, 0, watch) };
    if h.is_null() {
        std::thread::sleep(std::time::Duration::from_secs(HOLD_SECS as u64));
    } else {
        unsafe {
            WaitForSingleObject(h, HOLD_SECS * 1000);
            CloseHandle(h);
        }
    }
    unsafe {
        release_user(client, pipe, user);
        release_pipe(client, pipe);
    }
    0
}

#[cfg(not(windows))]
pub fn run(_watch: u32) -> i32 {
    0
}

#[cfg(windows)]
trait WideNul {
    fn encode_wide_nul(&self) -> Vec<u16>;
}
#[cfg(windows)]
impl WideNul for std::ffi::OsStr {
    fn encode_wide_nul(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().chain(std::iter::once(0)).collect()
    }
}
