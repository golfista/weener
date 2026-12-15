//! weener loader — loaded into steam.exe as `secur32.dll` from the Steam folder.
//!
//! Why secur32: steam.exe's own static imports (psapi, version, …) are already pulled in
//! from System32 by Windows' DLLs before Steam asks for them, so a copy in the Steam folder
//! is never used. secur32 is imported only by Steam's own `steamclient64.dll`, which is
//! loaded from the Steam folder, so the Steam folder is searched first. 91 of its 98 exports
//! forward to SSPICLI (`secur32.def`); the other 7 jump into the real System32 copy
//! (`passthrough.rs`). Millennium uses wsock32.dll, so both can be installed.
//!
//! The only job of this DLL is to give `epicd` a private Chrome DevTools Protocol pipe to
//! Steam's UI process:
//! 1. hook `CreateProcessInternalW` in steam.exe;
//! 2. when steam.exe launches the steamwebhelper *browser* process (no `--type=`), create
//!    two anonymous pipes, add `--remote-debugging-pipe --remote-debugging-io-pipes=r,w`
//!    (plus `--disable-blink-features=AutomationControlled`, so pages don't see the browser
//!    as automated) and let only those two handles be inherited;
//! 3. start `weener\epicd.exe` with the other ends of the pipes, and with two local-network
//!    sockets opened here so they fall under Steam's own firewall rule (`lan.rs`).
//!
//! Everything else lives in epicd. If epicd is missing or dies, Steam keeps working: steam.exe
//! keeps its own copies of the parent pipe ends, so the webhelper never sees the pipe break.
//!
//! **With Millennium installed (M7).** Millennium hooks the same function and gives the
//! webhelper its own debugging pipe (`--remote-debugging-io-pipes=r,w` plus a handle list).
//! Chromium takes one pipe, so when weener's hook runs inside Millennium's (it sees the line
//! Millennium rewrote), weener splices in: Chromium gets weener's pipe, and Millennium's two
//! child ends (duplicated before Millennium closes them) go to epicd, which relays Millennium's
//! messages over the one connection (`epicd/src/cdp.rs`, `Router`). Millennium's loopback IPC
//! handles stay in the handle list. When weener's hook runs first, Millennium's rewrite would
//! replace weener's pipe, so weener leaves that launch to Millennium and logs it.

mod lan;
mod passthrough;

use std::ffi::c_void;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use retour::RawDetour;
use windows_sys::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, HMODULE, SetHandleInformation};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW, GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetCurrentProcessId, INFINITE,
    InitializeProcThreadAttributeList, OpenProcess, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE,
    STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute, WaitForSingleObject,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

type CreateProcessInternalWFn = unsafe extern "system" fn(
    HANDLE,
    *const u16,
    *mut u16,
    *const SECURITY_ATTRIBUTES,
    *const SECURITY_ATTRIBUTES,
    i32,
    u32,
    *const c_void,
    *const u16,
    *const STARTUPINFOW,
    *mut PROCESS_INFORMATION,
    *mut HANDLE,
) -> i32;

static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static STEAM_DIR: OnceLock<PathBuf> = OnceLock::new();
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
/// Parent-side pipe ends of the current webhelper generation, kept open by steam.exe.
static HELD_PIPES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
/// Bumped for every new webhelper; an epicd watchdog only serves its own generation.
static GENERATION: AtomicUsize = AtomicUsize::new(0);
/// Millennium is installed: splice into its debugging pipe instead of adding one (M7).
static COEXIST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// CreateProcessInternalW was already hooked when weener hooked it, so weener's hook runs first
/// and another mod's (Millennium's) runs after it.
static HOOKED_BEFORE_US: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The pipe ends epicd gets: Chromium's side, and Millennium's side when relaying it.
#[derive(Clone, Copy)]
struct Ends {
    read: usize,
    write: usize,
    guest: Option<(usize, usize)>,
}

/// Lets install/uninstall scripts (and Millennium-style probes) recognise this DLL.
#[unsafe(no_mangle)]
pub extern "C" fn weener_loader_version() -> *const u8 {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr()
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllMain(hinst: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        unsafe { DisableThreadLibraryCalls(hinst) };
        let hinst_addr = hinst as usize;
        let _ = std::panic::catch_unwind(move || init(hinst_addr as HMODULE));
    }
    1
}

fn init(hinst: HMODULE) {
    let Some(host) = module_path(std::ptr::null_mut()) else { return };
    let is_steam = host.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("steam.exe"));
    if !is_steam {
        return;
    }
    let Some(me) = module_path(hinst) else { return };
    let Some(steam_dir) = me.parent().map(Path::to_path_buf) else { return };
    let weener_dir = steam_dir.join("weener");
    let _ = std::fs::create_dir_all(weener_dir.join("logs"));
    let _ = LOG_PATH.set(weener_dir.join("logs").join("loader.log"));
    let _ = STEAM_DIR.set(steam_dir.clone());

    log(&format!("weener loader {VERSION} attached to steam.exe (pid {})", unsafe { GetCurrentProcessId() }));

    if weener_dir.join("disabled").exists() {
        log("weener\\disabled exists: standing down");
        return;
    }
    wait_for_exit_step(&weener_dir);
    if let Some(why) = millennium_present(&steam_dir) {
        log(&format!("Millennium detected ({why}): sharing Steam's debugging pipe with it"));
        COEXIST.store(true, Ordering::SeqCst);
    }
    match unsafe { install_hook() } {
        Ok(()) => log("CreateProcessInternalW hook installed"),
        Err(e) => log(&format!("hook install failed: {e}")),
    }
}

/// Steam started again right after closing (CLAUDE.md §10; user, 2026-12-14: "make sure weener adds
/// stuff properly for games so it needs less restarts"): the previous Steam's exit step may still be
/// writing the games' shared ids into shortcuts.vdf, which this Steam reads as it starts (a restart
/// within 2 s read the old ids, so a second restart was needed). Waits while that step's lock is held
/// by a running process, at most 15 s; a stale lock (its process gone, or older than 5 minutes) is
/// ignored. Nothing else is touched.
fn wait_for_exit_step(weener_dir: &Path) {
    let lock = weener_dir.join("data").join("presetids-exit.lock");
    let fresh = std::fs::metadata(&lock).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age < std::time::Duration::from_secs(300));
    if !fresh {
        return;
    }
    let text = std::fs::read_to_string(&lock).unwrap_or_default();
    let mut lines = text.lines();
    let pid: u32 = lines.next().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    // The Steam the step waits for: while it still runs (a web helper restart, a second steam.exe from
    // a steam:// link), this one isn't the restart, so no wait.
    let still_running = lines.next().unwrap_or("").split(',').filter_map(|p| p.trim().parse::<u32>().ok()).any(|p| {
        let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, p) };
        if h.is_null() {
            return false;
        }
        let alive = unsafe { WaitForSingleObject(h, 0) } != 0;
        unsafe { CloseHandle(h) };
        alive
    });
    if still_running {
        return;
    }
    // The step's process, to wait on it directly (SYNCHRONIZE only).
    let h = if pid != 0 { unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) } } else { std::ptr::null_mut() };
    if h.is_null() {
        return; // gone: a stale lock
    }
    let started = std::time::Instant::now();
    log("waiting for weener's exit step (shared game ids) before Steam starts");
    // done = the lock removed, or the process exited; at most 15 s either way
    while lock.exists() && started.elapsed() < std::time::Duration::from_secs(15) {
        if unsafe { WaitForSingleObject(h, 100) } == 0 {
            break;
        }
    }
    unsafe { CloseHandle(h) };
    log(&format!("exit step done after {} ms", started.elapsed().as_millis()));
}

fn millennium_present(steam_dir: &Path) -> Option<&'static str> {
    if steam_dir.join("millennium").join("lib").join("millennium.dll").exists() {
        return Some("millennium\\lib\\millennium.dll");
    }
    if steam_dir.join("wsock32.dll").exists() {
        return Some("wsock32.dll in the Steam folder");
    }
    None
}

/// The jumps inline hooks write at a function's entry: jmp rel32 / rel8, jmp [rip+x],
/// mov rax, imm64 + jmp rax.
fn starts_with_jump(code: &[u8]) -> bool {
    matches!(code, [0xE9, ..] | [0xEB, ..] | [0xFF, 0x25, ..]) || (code.len() >= 12 && code[0] == 0x48 && code[1] == 0xB8 && code[10] == 0xFF && code[11] == 0xE0)
}

unsafe fn install_hook() -> Result<(), String> {
    let mut target = None;
    for module in ["kernelbase.dll", "kernel32.dll"] {
        let wide = to_wide(module);
        let h = unsafe { GetModuleHandleW(wide.as_ptr()) };
        if h.is_null() {
            continue;
        }
        if let Some(p) = unsafe { GetProcAddress(h, c"CreateProcessInternalW".as_ptr().cast()) } {
            target = Some(p as *const ());
            break;
        }
    }
    let target = target.ok_or("CreateProcessInternalW not found")?;
    let detour = unsafe { RawDetour::new(target, hooked_create_process_internal_w as *const ()) }.map_err(|e| e.to_string())?;
    // A jump at the entry means another mod hooked it first; weener's hook then runs first.
    if starts_with_jump(unsafe { std::slice::from_raw_parts(target as *const u8, 12) }) {
        HOOKED_BEFORE_US.store(true, Ordering::SeqCst);
        log("CreateProcessInternalW was already hooked (Millennium?): weener's hook will run before it");
    }
    // The trampoline exists from `RawDetour::new`: it is stored before the hook goes live, so a thread
    // of steam.exe that reaches the hook the moment it is enabled never finds it empty (review
    // 2026-12-15, L1).
    TRAMPOLINE.store(detour.trampoline() as *const () as usize, Ordering::SeqCst);
    if let Err(e) = unsafe { detour.enable() } {
        TRAMPOLINE.store(0, Ordering::SeqCst);
        return Err(e.to_string());
    }
    // The hook lives for the life of the process.
    Box::leak(Box::new(detour));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn hooked_create_process_internal_w(
    token: HANDLE,
    app: *const u16,
    cmd: *mut u16,
    pattrs: *const SECURITY_ATTRIBUTES,
    tattrs: *const SECURITY_ATTRIBUTES,
    inherit: i32,
    flags: u32,
    env: *const c_void,
    cwd: *const u16,
    si: *const STARTUPINFOW,
    pi: *mut PROCESS_INFORMATION,
    new_token: *mut HANDLE,
) -> i32 {
    let trampoline = TRAMPOLINE.load(Ordering::SeqCst);
    if trampoline == 0 {
        // Never: the trampoline is stored before the hook is enabled. If it ever is, fail the call
        // instead of calling address 0 inside steam.exe.
        unsafe { windows_sys::Win32::Foundation::SetLastError(windows_sys::Win32::Foundation::ERROR_CALL_NOT_IMPLEMENTED) };
        return 0;
    }
    let orig: CreateProcessInternalWFn = unsafe { std::mem::transmute(trampoline) };

    if !cmd.is_null() && !si.is_null() {
        let line = unsafe { from_wide_ptr(cmd) };
        if is_webhelper_browser(&line) {
            let handled = std::panic::catch_unwind(|| unsafe {
                let has_pipe = line.contains("--remote-debugging-io-pipes");
                if COEXIST.load(Ordering::SeqCst) && (has_pipe || HOOKED_BEFORE_US.load(Ordering::SeqCst)) {
                    splice_into_millennium(orig, token, app, &line, pattrs, tattrs, flags, env, cwd, si, pi, new_token)
                } else {
                    // No other hook will add a pipe (Millennium's files are there but its hook
                    // isn't): weener's own pipe, as usual.
                    launch_webhelper_with_pipe(orig, token, app, &line, pattrs, tattrs, flags, env, cwd, si, pi, new_token)
                }
            });
            match handled {
                Ok(Some(result)) => return result,
                Ok(None) => {}
                Err(_) => log("panic while handling webhelper launch; falling back to the original call"),
            }
        }
    }
    unsafe { orig(token, app, cmd, pattrs, tattrs, inherit, flags, env, cwd, si, pi, new_token) }
}

fn is_webhelper_browser(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    lower.contains("steamwebhelper.exe") && !lower.contains("--type=")
}

/// Returns `None` to let the original call run unchanged.
#[allow(clippy::too_many_arguments)]
unsafe fn launch_webhelper_with_pipe(
    orig: CreateProcessInternalWFn,
    token: HANDLE,
    app: *const u16,
    line: &str,
    pattrs: *const SECURITY_ATTRIBUTES,
    tattrs: *const SECURITY_ATTRIBUTES,
    flags: u32,
    env: *const c_void,
    cwd: *const u16,
    si: *const STARTUPINFOW,
    pi: *mut PROCESS_INFORMATION,
    new_token: *mut HANDLE,
) -> Option<i32> {
    if flags & EXTENDED_STARTUPINFO_PRESENT != 0 {
        log("webhelper launched with STARTUPINFOEX already; leaving it untouched");
        return None;
    }
    if line.contains("--remote-debugging-pipe") {
        log("webhelper already has a debugging pipe (another mod?); leaving it untouched");
        return None;
    }
    // Chromium marks every page as automated (`navigator.webdriver = true`) when the debugging
    // pipe is on. Websites then treat the person using Steam's browser as a bot: Epic's
    // Cloudflare check never lets them sign in. A person is at the keyboard, so the pipe must
    // not change what pages see.
    fn not_automation(line: &str) -> String {
        const KEY: &str = "--disable-blink-features=";
        match line.find(KEY) {
            // Steam already disables some features: add ours to its list.
            Some(i) => format!("{}AutomationControlled,{}", &line[..i + KEY.len()], &line[i + KEY.len()..]),
            None => format!("{line} --disable-blink-features=AutomationControlled"),
        }
    }

    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
    let (mut child_read, mut parent_write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut parent_read, mut child_write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    unsafe {
        if CreatePipe(&mut child_read, &mut parent_write, &sa, 0) == 0 {
            log("CreatePipe (to webhelper) failed");
            return None;
        }
        if CreatePipe(&mut parent_read, &mut child_write, &sa, 0) == 0 {
            log("CreatePipe (from webhelper) failed");
            CloseHandle(child_read);
            CloseHandle(parent_write);
            return None;
        }
        SetHandleInformation(parent_write, HANDLE_FLAG_INHERIT, 0);
        SetHandleInformation(parent_read, HANDLE_FLAG_INHERIT, 0);
    }

    let new_line = format!("{} --remote-debugging-pipe --remote-debugging-io-pipes={},{}", not_automation(line), child_read as usize, child_write as usize);
    let mut new_line_w = to_wide(&new_line);

    let result = unsafe {
        with_handle_list(&[child_read, child_write], |attrs| {
            let mut siex: STARTUPINFOEXW = std::mem::zeroed();
            siex.StartupInfo = *si;
            siex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            siex.lpAttributeList = attrs;
            orig(
                token,
                app,
                new_line_w.as_mut_ptr(),
                pattrs,
                tattrs,
                1,
                flags | EXTENDED_STARTUPINFO_PRESENT,
                env,
                cwd,
                (&siex as *const STARTUPINFOEXW).cast(),
                pi,
                new_token,
            )
        })
    };

    unsafe {
        CloseHandle(child_read);
        CloseHandle(child_write);
    }

    match result {
        Some(ok) if ok != 0 => {
            let pid = unsafe { (*pi).dwProcessId };
            log(&format!("webhelper started with a debugging pipe (pid {pid})"));
            let ends = Ends { read: parent_read as usize, write: parent_write as usize, guest: None };
            let generation = hold_pipes(ends);
            if let Some(process) = unsafe { spawn_epicd(ends, pid) } {
                watch_epicd(process, ends, pid, generation);
            }
            Some(ok)
        }
        Some(_failed) => {
            // The failure may exist only because of weener's changes (the added pipe arguments, the
            // handle list, inherited handles): no process was made, so Steam's own, unchanged call
            // runs next, and Steam sees that call's result and error code (review 2026-12-15, L2).
            log("webhelper launch with pipe failed; launching it unchanged instead");
            unsafe {
                CloseHandle(parent_read);
                CloseHandle(parent_write);
            }
            None
        }
        None => {
            log("could not build the handle list; launching webhelper unchanged");
            unsafe {
                CloseHandle(parent_read);
                CloseHandle(parent_write);
            }
            None
        }
    }
}

/// Value of `key` in a command line (`--key=value` or `--key value`, quotes stripped).
fn param_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let i = line.find(key)? + key.len();
    let rest = line[i..].strip_prefix('=').or_else(|| line[i..].strip_prefix(' '))?;
    let rest = rest.trim_start_matches('"');
    let end = rest.find(|c: char| c == ' ' || c == '"').unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Two handle values "a,b".
fn handle_pair(v: &str) -> Option<(usize, usize)> {
    let (a, b) = v.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// `line` with the value of `key` replaced.
fn replace_param_value(line: &str, key: &str, new: &str) -> Option<String> {
    let old = param_value(line, key)?;
    let start = line.find(key)?;
    let at = start + line[start..].find(old)?;
    Some(format!("{}{}{}", &line[..at], new, &line[at + old.len()..]))
}

/// Millennium already rewrote this webhelper launch (weener's hook runs inside Millennium's):
/// give Chromium weener's pipe and hand Millennium's ends to epicd, which relays them.
/// `None` = leave the launch unchanged.
#[allow(clippy::too_many_arguments)]
unsafe fn splice_into_millennium(
    orig: CreateProcessInternalWFn,
    token: HANDLE,
    app: *const u16,
    line: &str,
    pattrs: *const SECURITY_ATTRIBUTES,
    tattrs: *const SECURITY_ATTRIBUTES,
    flags: u32,
    env: *const c_void,
    cwd: *const u16,
    si: *const STARTUPINFOW,
    pi: *mut PROCESS_INFORMATION,
    new_token: *mut HANDLE,
) -> Option<i32> {
    const IO: &str = "--remote-debugging-io-pipes";
    const LOOPBACK: &str = "--millennium-loopback-ipc-handles";
    let Some((m_read, m_write)) = param_value(line, IO).and_then(handle_pair) else {
        log("Millennium is installed but its hook hasn't run yet (weener's hook runs first): leaving the webhelper to Millennium; weener is off this session");
        return None;
    };
    if flags & EXTENDED_STARTUPINFO_PRESENT == 0 {
        log("webhelper has a debugging pipe but no handle list; leaving it untouched");
        return None;
    }
    // Millennium's traffic will go through epicd, so only splice when epicd can run.
    let epicd_exe = STEAM_DIR.get()?.join("weener").join("epicd.exe");
    if !epicd_exe.exists() {
        log("weener\\epicd.exe not found; leaving Millennium's pipe alone");
        return None;
    }
    let loopback = param_value(line, LOOPBACK).and_then(handle_pair);

    let me = unsafe { GetCurrentProcess() };
    let dup = |h: usize| -> Option<usize> {
        let mut out: HANDLE = std::ptr::null_mut();
        (unsafe { DuplicateHandle(me, h as HANDLE, me, &mut out, 0, 0, DUPLICATE_SAME_ACCESS) } != 0).then_some(out as usize)
    };
    // Millennium writes into the read end Chromium was to get, and reads from the write end.
    let (Some(guest_read), Some(guest_write)) = (dup(m_read), dup(m_write)) else {
        log("couldn't duplicate Millennium's pipe ends; leaving them alone");
        return None;
    };

    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
    let (mut child_read, mut parent_write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut parent_read, mut child_write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    let close = |hs: &[usize]| hs.iter().for_each(|h| unsafe { CloseHandle(*h as HANDLE); });
    unsafe {
        if CreatePipe(&mut child_read, &mut parent_write, &sa, 0) == 0 || CreatePipe(&mut parent_read, &mut child_write, &sa, 0) == 0 {
            log("CreatePipe failed; leaving Millennium's pipe alone");
            close(&[guest_read, guest_write]);
            for h in [child_read, parent_write, parent_read, child_write] {
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
            return None;
        }
        SetHandleInformation(parent_write, HANDLE_FLAG_INHERIT, 0);
        SetHandleInformation(parent_read, HANDLE_FLAG_INHERIT, 0);
    }
    let Some(new_line) = replace_param_value(line, IO, &format!("{},{}", child_read as usize, child_write as usize)) else {
        close(&[guest_read, guest_write, child_read as usize, parent_write as usize, parent_read as usize, child_write as usize]);
        return None;
    };
    let mut new_line_w = to_wide(&new_line);
    let mut inherit = vec![child_read, child_write];
    if let Some((a, b)) = loopback {
        inherit.push(a as HANDLE);
        inherit.push(b as HANDLE);
    }

    let result = unsafe {
        with_handle_list(&inherit, |attrs| {
            let mut siex: STARTUPINFOEXW = std::mem::zeroed();
            siex.StartupInfo = *si;
            siex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            siex.lpAttributeList = attrs;
            orig(token, app, new_line_w.as_mut_ptr(), pattrs, tattrs, 1, flags, env, cwd, (&siex as *const STARTUPINFOEXW).cast(), pi, new_token)
        })
    };
    unsafe {
        CloseHandle(child_read);
        CloseHandle(child_write);
    }
    match result {
        Some(ok) if ok != 0 => {
            let pid = unsafe { (*pi).dwProcessId };
            log(&format!("webhelper started with weener's pipe, relaying Millennium's (pid {pid})"));
            let ends = Ends { read: parent_read as usize, write: parent_write as usize, guest: Some((guest_read, guest_write)) };
            let generation = hold_pipes(ends);
            if let Some(process) = unsafe { spawn_epicd(ends, pid) } {
                watch_epicd(process, ends, pid, generation);
            }
            Some(ok)
        }
        other => {
            // Failed launch (or no handle list): `None` launches the webhelper exactly as Millennium
            // set it up, so a failure that came from weener's changes isn't Steam's (review 2026-12-15, L2).
            log(if other.is_some() { "webhelper launch with the spliced pipe failed" } else { "could not build the handle list; launching the webhelper as Millennium set it up" });
            close(&[guest_read, guest_write, parent_read as usize, parent_write as usize]);
            None
        }
    }
}

/// steam.exe keeps the parent ends open for as long as this webhelper generation lives, so the
/// webhelper never sees the pipe break even if epicd stops (and Millennium sees a pause, not a
/// broken pipe). The previous generation's ends are closed when a new webhelper starts.
fn hold_pipes(ends: Ends) -> usize {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut held) = HELD_PIPES.lock() {
        for h in held.drain(..) {
            unsafe { CloseHandle(h as HANDLE) };
        }
        held.push(ends.read);
        held.push(ends.write);
        if let Some((r, w)) = ends.guest {
            held.push(r);
            held.push(w);
        }
    }
    generation
}

/// Restarts epicd if it exits while its webhelper is still running (crash recovery, and lets a
/// new epicd.exe be swapped in without restarting Steam). steam.exe still holds the pipe ends,
/// so the new epicd attaches to the same Steam UI. Gives up after 5 restarts in a minute.
fn watch_epicd(process: HANDLE, ends: Ends, webhelper_pid: u32, generation: usize) {
    let process = process as usize;
    std::thread::spawn(move || {
        let mut process = process as HANDLE;
        let mut restarts: Vec<std::time::Instant> = Vec::new();
        loop {
            unsafe {
                WaitForSingleObject(process, INFINITE);
                CloseHandle(process);
            }
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if GENERATION.load(Ordering::SeqCst) != generation || !process_alive(webhelper_pid) {
                return;
            }
            restarts.retain(|t| t.elapsed() < std::time::Duration::from_secs(60));
            // When relaying Millennium, it depends on epicd too: keep restarting (slower).
            if restarts.len() >= 5 && ends.guest.is_some() {
                std::thread::sleep(std::time::Duration::from_secs(30));
            } else if restarts.len() >= 5 {
                log("epicd keeps exiting; not restarting it again until Steam restarts");
                return;
            }
            restarts.push(std::time::Instant::now());
            match unsafe { spawn_epicd(ends, webhelper_pid) } {
                Some(p) => {
                    log("epicd exited; restarted it");
                    process = p;
                }
                None => return,
            }
        }
    });
}

fn process_alive(pid: u32) -> bool {
    let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if h.is_null() {
        return false;
    }
    let alive = unsafe { WaitForSingleObject(h, 0) } != 0; // WAIT_OBJECT_0 == signalled == exited
    unsafe { CloseHandle(h) };
    alive
}

unsafe fn spawn_epicd(ends: Ends, webhelper_pid: u32) -> Option<HANDLE> {
    let (parent_read, parent_write) = (ends.read as HANDLE, ends.write as HANDLE);
    let Some(steam_dir) = STEAM_DIR.get() else { return None };
    let weener_dir = steam_dir.join("weener");
    let exe = weener_dir.join("epicd.exe");
    if !exe.exists() {
        log("weener\\epicd.exe not found; Steam continues without weener");
        return None;
    }
    let mut cmd = format!(
        "\"{}\" --cdp-read {} --cdp-write {} --steam-dir \"{}\" --webhelper-pid {}",
        exe.display(),
        parent_read as usize,
        parent_write as usize,
        steam_dir.display(),
        webhelper_pid
    );
    let mut handles = vec![parent_read, parent_write];
    if let Some((r, w)) = ends.guest {
        cmd.push_str(&format!(" --guest-read {r} --guest-write {w}"));
        handles.push(r as HANDLE);
        handles.push(w as HANDLE);
    }
    // The local network sockets (lan.rs), opened by steam.exe so they fall under Steam's firewall rule.
    if let Some((tcp, udp)) = lan::sockets() {
        cmd.push_str(&format!(" --lan-tcp {tcp} --lan-udp {udp}"));
        handles.push(tcp as HANDLE);
        handles.push(udp as HANDLE);
    }
    let mut cmd_w = to_wide(&cmd);
    let cwd_w = to_wide(&weener_dir.to_string_lossy());

    for h in &handles {
        unsafe { SetHandleInformation(*h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }
    let started = unsafe {
        with_handle_list(&handles, |attrs| {
            let mut siex: STARTUPINFOEXW = std::mem::zeroed();
            siex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            siex.lpAttributeList = attrs;
            let mut pinfo: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(
                std::ptr::null(),
                cmd_w.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                cwd_w.as_ptr(),
                (&siex as *const STARTUPINFOEXW).cast(),
                &mut pinfo,
            );
            if ok != 0 {
                CloseHandle(pinfo.hThread);
                Some((pinfo.dwProcessId, pinfo.hProcess as usize))
            } else {
                None
            }
        })
    };
    for h in &handles {
        unsafe { SetHandleInformation(*h, HANDLE_FLAG_INHERIT, 0) };
    }
    match started.flatten() {
        Some((pid, process)) => {
            log(&format!("epicd started (pid {pid})"));
            Some(process as HANDLE)
        }
        None => {
            log("failed to start epicd; Steam continues without weener");
            None
        }
    }
}

/// Builds a PROC_THREAD_ATTRIBUTE_HANDLE_LIST for `handles` and runs `f` with it.
unsafe fn with_handle_list<R>(handles: &[HANDLE], f: impl FnOnce(*mut c_void) -> R) -> Option<R> {
    let mut size: usize = 0;
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let attrs = buf.as_mut_ptr().cast::<c_void>();
    if unsafe { InitializeProcThreadAttributeList(attrs, 1, 0, &mut size) } == 0 {
        return None;
    }
    let ok = unsafe {
        UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            std::mem::size_of_val(handles),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    let out = if ok != 0 { Some(f(attrs)) } else { None };
    unsafe { DeleteProcThreadAttributeList(attrs) };
    out
}

fn module_path(module: HMODULE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn from_wide_ptr(p: *const u16) -> String {
    let mut len = 0usize;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

fn log(msg: &str) {
    let Some(path) = LOG_PATH.get() else { return };
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_hook_jumps() {
        assert!(starts_with_jump(&[0xE9, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0]));
        assert!(starts_with_jump(&[0xFF, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(starts_with_jump(&[0x48, 0xB8, 1, 2, 3, 4, 5, 6, 7, 8, 0xFF, 0xE0]));
        // Ordinary prologues: mov r11, rsp / push rbx (REX) / push rbx (FF F3).
        assert!(!starts_with_jump(&[0x4C, 0x8B, 0xDC, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!starts_with_jump(&[0x40, 0x53, 0x48, 0x83, 0xEC, 0x20, 0, 0, 0, 0, 0, 0]));
        assert!(!starts_with_jump(&[0xFF, 0xF3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn reads_and_replaces_millennium_params() {
        let line = r#""C:\Steam\bin\cef\cef.win64\steamwebhelper.exe" -lang=en --disable-blink-features=AutomationControlled --remote-debugging-pipe --remote-debugging-io-pipes=1234,5678 --millennium-loopback-ipc-handles=90,91"#;
        assert_eq!(param_value(line, "--remote-debugging-io-pipes").and_then(handle_pair), Some((1234, 5678)));
        assert_eq!(param_value(line, "--millennium-loopback-ipc-handles").and_then(handle_pair), Some((90, 91)));
        let new = replace_param_value(line, "--remote-debugging-io-pipes", "11,22").unwrap();
        assert!(new.contains("--remote-debugging-io-pipes=11,22 --millennium-loopback-ipc-handles=90,91"));
        assert!(!new.contains("1234"));
        // Quoted and space-separated forms.
        assert_eq!(param_value(r#"x --remote-debugging-io-pipes="3,4" y"#, "--remote-debugging-io-pipes").and_then(handle_pair), Some((3, 4)));
        assert_eq!(param_value("x --remote-debugging-io-pipes 5,6", "--remote-debugging-io-pipes").and_then(handle_pair), Some((5, 6)));
        assert_eq!(param_value("steamwebhelper.exe -lang=en", "--remote-debugging-io-pipes"), None);
    }
}
