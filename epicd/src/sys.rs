//! The few operating-system calls epicd needs, per platform. Windows is what weener ships on
//! today; the Unix side (Linux first, macOS later) mirrors it so the rest of epicd is shared.

use std::path::Path;
use std::process::Command;

/// Writes a file so a crash or power cut mid-save can't leave it empty or half-written (user,
/// 2026-12-14: "data safety … fix these too", after settings.json was wiped on 2026-12-13): a
/// temporary file beside it, flushed to disk, then renamed over the old one, which stays whole until
/// that moment.
pub fn write_atomic(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let path = path.as_ref();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // (unique per save: two threads saving the same file at once must not share a temporary file)
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.{}-{n}.tmp", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes.as_ref())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The same, keeping the previous good copy as `<file>.bak` (for files people would miss: the
/// library's shortcuts, per-game settings). Readers use `read_json_or_bak`.
pub fn write_keep_bak(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();
    let current = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    if let Some(cur) = current {
        // The current file becomes the backup, unless the new one lost most of its entries (a save
        // that started from an empty or damaged read): then the older, fuller backup is kept.
        let entries = |v: &serde_json::Value| v.as_object().map(|o| o.len()).unwrap_or(0);
        let new_entries = serde_json::from_slice::<serde_json::Value>(bytes.as_ref()).ok().map(|v| entries(&v)).unwrap_or(0);
        if new_entries * 2 >= entries(&cur) {
            let _ = std::fs::copy(path, bak_of(path));
        }
    }
    write_atomic(path, bytes)
}

fn bak_of(path: &Path) -> std::path::PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}.bak"))
}

/// A JSON file, or its `.bak` when the file is missing, unreadable or broken.
pub fn read_json_or_bak(path: &Path) -> Option<serde_json::Value> {
    let read = |p: &Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    read(path).or_else(|| read(&bak_of(path)))
}

/// Child processes (legendary, helpers) run without a console window.
pub fn hide_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Stops a process and everything it started (pausing a download stops legendary).
pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = hide_window(Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"])).output();
    }
    #[cfg(unix)]
    {
        // Children first, then the process itself.
        let _ = Command::new("pkill").args(["-TERM", "-P", &pid.to_string()]).output();
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    }
}

/// Free bytes on the volume holding `path` (or its nearest existing parent).
pub fn disk_free(path: &Path) -> u64 {
    let mut p = path.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            return 0;
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = p.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        free
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return 0;
        }
        s.f_bavail as u64 * s.f_frsize as u64
    }
}

/// An error the user must see (the game couldn't start, …). (Launch errors now use ask_box, with
/// the question whether to send a crash report.)
#[allow(dead_code)]
pub fn error_box(title: &str, text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let m: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR) };
    }
    #[cfg(unix)]
    {
        let shown = Command::new("zenity").args(["--error", "--title", title, "--text", text]).status().is_ok_and(|s| s.success())
            || Command::new("notify-send").args(["-u", "critical", title, text]).status().is_ok_and(|s| s.success());
        if !shown {
            eprintln!("{title}: {text}");
        }
    }
}

/// Keeps this process's message box (`#32770` with that title) above other topmost windows until done.
#[cfg(windows)]
fn keep_on_top(title: &[u16], done: &std::sync::atomic::AtomicBool) {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, FindWindowW, GetWindowThreadProcessId, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos};
    let class: Vec<u16> = "#32770".encode_utf16().chain(std::iter::once(0)).collect();
    let me = unsafe { GetCurrentProcessId() };
    let mut raised = 0u32;
    for _ in 0..600 {
        if done.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let hwnd = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
        if !hwnd.is_null() {
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
            if pid == me {
                unsafe {
                    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                    BringWindowToTop(hwnd);
                    if raised < 3 {
                        SetForegroundWindow(hwnd);
                    }
                }
                raised += 1;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(if raised < 10 { 200 } else { 1000 }));
    }
}

/// A question the person answers (Yes / No), in front of other windows. True for Yes.
pub fn ask_box(title: &str, text: &str, error: bool) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW};
        let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let m: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let icon = if error { MB_ICONERROR } else { MB_ICONQUESTION };
        // Big Picture is a topmost full-screen window too and stayed above the question (second PC,
        // 2026-12-13): while the question is open it is put back on top of the topmost windows.
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watch = done.clone();
        let title_w = t.clone();
        std::thread::spawn(move || keep_on_top(&title_w, &watch));
        let yes = unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_YESNO | icon | MB_TOPMOST | MB_SETFOREGROUND) == IDYES };
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        yes
    }
    #[cfg(unix)]
    {
        let _ = error;
        Command::new("zenity").args(["--question", "--title", title, "--text", text]).status().is_ok_and(|s| s.success())
    }
}

/// Asks a game session to close the way a person would (Steam's STOP): every visible
/// top-level window of the session's processes gets WM_CLOSE. Nothing is killed here.
pub struct SessionCloser {
    #[cfg(windows)]
    job: usize,
}

impl SessionCloser {
    /// Returns how many windows were asked to close.
    pub fn close_windows(&self) -> usize {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows_sys::Win32::System::JobObjects::{JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList, QueryInformationJobObject};
            use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
            // The list struct holds one id; ask with room for 256.
            let mut buf = vec![0usize; 2 + 256];
            let ok = unsafe { QueryInformationJobObject(self.job as _, JobObjectBasicProcessIdList, buf.as_mut_ptr().cast(), (buf.len() * size_of::<usize>()) as u32, std::ptr::null_mut()) };
            if ok == 0 {
                return 0;
            }
            let list = unsafe { &*(buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
            let n = (list.NumberOfProcessIdsInList as usize).min(256);
            let me = std::process::id() as usize;
            let pids: Vec<u32> = buf[2..2 + n].iter().filter(|p| **p != me).map(|p| *p as u32).collect();
            struct Ctx {
                pids: Vec<u32>,
                closed: usize,
            }
            unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> i32 {
                let ctx = unsafe { &mut *(lp as *mut Ctx) };
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
                if ctx.pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) } != 0 {
                    unsafe { PostMessageW(hwnd, WM_CLOSE, 0 as WPARAM, 0 as LPARAM) };
                    ctx.closed += 1;
                }
                1
            }
            let mut ctx = Ctx { pids, closed: 0 };
            unsafe { EnumWindows(Some(each), &mut ctx as *mut Ctx as LPARAM) };
            ctx.closed
        }
        #[cfg(unix)]
        0
    }
}

impl SessionCloser {
    /// Ends the session's game processes (never the launcher itself): Steam's STOP when the game
    /// didn't close on its own. Returns how many were ended.
    pub fn end_game(&self) -> usize {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::JobObjects::{JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList, QueryInformationJobObject};
            use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
            let mut buf = vec![0usize; 2 + 256];
            let ok = unsafe { QueryInformationJobObject(self.job as _, JobObjectBasicProcessIdList, buf.as_mut_ptr().cast(), (buf.len() * size_of::<usize>()) as u32, std::ptr::null_mut()) };
            if ok == 0 {
                return 0;
            }
            let list = unsafe { &*(buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
            let n = (list.NumberOfProcessIdsInList as usize).min(256);
            let me = std::process::id() as usize;
            let mut ended = 0;
            for pid in buf[2..2 + n].iter().filter(|p| **p != me) {
                let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, *pid as u32) };
                if !h.is_null() {
                    if unsafe { TerminateProcess(h, 1) } != 0 {
                        ended += 1;
                    }
                    unsafe { CloseHandle(h) };
                }
            }
            ended
        }
        #[cfg(unix)]
        0
    }
}

/// Whether a process is still running.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(h, &mut code) };
        unsafe { CloseHandle(h) };
        ok != 0 && code == STILL_ACTIVE as u32
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, 0) == 0
    }
}

/// A game session: everything the launcher starts from now on, so the launcher can wait for all
/// of it (launchers that hand off to the real game and exit don't end the session early).
pub struct GameSession {
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
    active: bool,
}

impl GameSession {
    pub fn begin() -> GameSession {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            let active = !job.is_null() && unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) } != 0;
            GameSession { job, active }
        }
        #[cfg(unix)]
        {
            // Orphaned game processes are re-parented to us, so we can wait for them too.
            #[cfg(target_os = "linux")]
            let active = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } == 0;
            #[cfg(not(target_os = "linux"))]
            let active = false;
            GameSession { active }
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// A handle another thread can use to close the session's windows (see `close_windows`).
    pub fn closer(&self) -> SessionCloser {
        #[cfg(windows)]
        return SessionCloser { job: self.job as usize };
        #[cfg(unix)]
        return SessionCloser {};
    }

    /// After the first process exited: waits until no other process of the session is left.
    pub fn wait_rest(&self) {
        if !self.active {
            return;
        }
        #[cfg(windows)]
        loop {
            use windows_sys::Win32::System::JobObjects::{JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation, QueryInformationJobObject};
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(self.job, JobObjectBasicAccountingInformation, (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(), size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32, std::ptr::null_mut())
            };
            // Only this launcher left in the job.
            if ok == 0 || info.ActiveProcesses <= 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        #[cfg(unix)]
        loop {
            // Reap every descendant; ECHILD means none is left.
            let mut status = 0;
            if unsafe { libc::waitpid(-1, &mut status, 0) } < 0 {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn saves_never_leave_a_broken_file() {
        let dir = std::env::temp_dir().join(format!("weener-atomic-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("shortcuts.json");
        super::write_keep_bak(&f, r#"{"a":1}"#).unwrap();
        super::write_keep_bak(&f, r#"{"a":2}"#).unwrap();
        assert_eq!(super::read_json_or_bak(&f).unwrap()["a"], 2);
        // a file cut off mid-save (the old way): the last good copy is used
        std::fs::write(&f, "").unwrap();
        assert_eq!(super::read_json_or_bak(&f).unwrap()["a"], 1);
        // a save that lost most entries keeps the fuller backup
        super::write_keep_bak(&f, r#"{"a":3,"b":1,"c":1,"d":1}"#).unwrap();
        super::write_keep_bak(&f, r#"{"a":4,"b":1,"c":1,"d":1}"#).unwrap();
        super::write_keep_bak(&f, r#"{"x":1}"#).unwrap();
        std::fs::write(&f, "").unwrap();
        assert_eq!(super::read_json_or_bak(&f).unwrap()["a"], 3);
        // no temporary files left behind
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_free_of_an_existing_folder() {
        assert!(super::disk_free(&std::env::temp_dir()) > 0);
        // A path that doesn't exist yet falls back to its nearest existing parent.
        assert!(super::disk_free(&std::env::temp_dir().join("weener-does-not-exist").join("x")) > 0);
    }

    #[cfg(windows)]
    #[test]
    fn session_waits_for_orphaned_game_processes() {
        let s = super::GameSession::begin();
        assert!(s.active());
        // A "launcher" that starts the "game" in the background and exits at once.
        let t0 = std::time::Instant::now();
        let mut launcher = std::process::Command::new("cmd").args(["/c", "start", "", "/b", "ping", "-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        launcher.wait().unwrap();
        s.wait_rest();
        assert!(t0.elapsed() >= std::time::Duration::from_millis(1500), "returned before the game process ended");
    }

    #[cfg(unix)]
    #[test]
    fn session_waits_for_orphaned_game_processes() {
        let s = super::GameSession::begin();
        assert!(s.active());
        // A "launcher" that starts the "game" in the background and exits at once.
        let t0 = std::time::Instant::now();
        let mut launcher = std::process::Command::new("sh").args(["-c", "(sleep 1) & exit 0"]).spawn().unwrap();
        launcher.wait().unwrap();
        s.wait_rest();
        assert!(t0.elapsed() >= std::time::Duration::from_millis(900), "returned before the game process ended");
    }
}

/// Runs an installer (a game's prerequisite) as administrator and waits for it; returns its exit
/// code. Windows shows its administrator (UAC) prompt every time, like Steam's first-launch setup
/// (user, 2026-12-08): system components (VC++ redistributables, anti-cheat services) need it.
pub fn run_installer(exe: &Path, args: &str, dir: &Path) -> Result<u32, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
        use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
        let (verb, file, params, cwd) = (w("runas"), w(&exe.to_string_lossy()), w(args), w(&dir.to_string_lossy()));
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.lpDirectory = cwd.as_ptr();
        info.nShow = SW_SHOWNORMAL as i32;
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            let e = unsafe { GetLastError() };
            return Err(if e == 1223 { "the administrator prompt was declined".into() } else { format!("couldn't start it (error {e})") });
        }
        if info.hProcess.is_null() {
            return Ok(0);
        }
        let mut code: u32 = 0;
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
        }
        Ok(code)
    }
    #[cfg(unix)]
    {
        let _ = (exe, args, dir);
        Err("game prerequisites run only on Windows".into())
    }
}

/// The broadcast address of each IPv4 network this PC is on (local network discovery, lan.rs).
pub fn ipv4_broadcasts() -> Vec<std::net::Ipv4Addr> {
    #[allow(unused_mut)]
    let mut out: Vec<std::net::Ipv4Addr> = Vec::new();
    #[cfg(windows)]
    {
        use windows_sys::Win32::NetworkManagement::IpHelper::{GetIpAddrTable, MIB_IPADDRTABLE};
        let mut size: u32 = 0;
        unsafe { GetIpAddrTable(std::ptr::null_mut(), &mut size, 0) };
        if size == 0 {
            return out;
        }
        let mut buf = vec![0u8; size as usize + 64];
        let table = buf.as_mut_ptr().cast::<MIB_IPADDRTABLE>();
        if unsafe { GetIpAddrTable(table, &mut size, 0) } != 0 {
            return out;
        }
        let n = unsafe { (*table).dwNumEntries } as usize;
        let rows = unsafe { std::slice::from_raw_parts((*table).table.as_ptr(), n) };
        for r in rows {
            // dwAddr / dwMask are in network order as stored in memory.
            let (addr, mask) = (std::net::Ipv4Addr::from(r.dwAddr.to_ne_bytes()), std::net::Ipv4Addr::from(r.dwMask.to_ne_bytes()));
            if addr.is_loopback() || addr.is_link_local() || addr.is_unspecified() || mask == std::net::Ipv4Addr::BROADCAST {
                continue;
            }
            let b = std::net::Ipv4Addr::from(u32::from(addr) | !u32::from(mask));
            if !out.contains(&b) {
                out.push(b);
            }
        }
    }
    out
}

/// This PC's name as Windows shows it (its DNS host name, e.g. "GAMING-PC"; Steam lists the
/// user's PCs by it), not the upper-case 15-letter NetBIOS name.
pub fn hostname() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) } != 0 && len > 0 {
            return String::from_utf16_lossy(&buf[..len as usize]);
        }
    }
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "PC".into())
}

/// This process's Windows user, as a SID string ("S-1-5-21-…").
#[cfg(windows)]
pub fn current_user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as _, buf.len() as u32, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut s) == 0 {
            return None;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        LocalFree(s as _);
        Some(out)
    }
}

/// Makes a handle epicd received from the loader non-inheritable: the loader marks its pipes and
/// local-network sockets inheritable only to hand them to epicd, and every program epicd starts
/// (legendary, the Steam-exit helper, which starts steam.exe again) would otherwise get copies
/// (2026-12-09: after Restart Steam the new steam.exe held port 27046, so local transfers were off).
#[cfg(windows)]
pub fn no_inherit(h: usize) {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    if h != 0 {
        unsafe { SetHandleInformation(h as _, HANDLE_FLAG_INHERIT, 0) };
    }
}
