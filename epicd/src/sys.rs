//! The few operating-system calls epicd needs, per platform. Windows is what weener ships on
//! today; the Unix side (Linux first, macOS later) mirrors it so the rest of epicd is shared.

use std::path::Path;
use std::process::Command;

/// Writes a file so a crash or power cut mid-save can't leave it empty or half-written (user,
/// 2026-12-14: "data safety … fix these too", after settings.json was wiped on 2026-12-13): a
/// temporary file beside it, flushed to disk, then renamed over the old one, which stays whole until
/// that moment.
/// A program's file name here: `name.exe` on Windows, `name` elsewhere (epicd, legendary).
pub fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

pub fn write_atomic(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let path = path.as_ref();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // (unique per save: two threads saving the same file at once must not share a temporary file)
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{name}.{}-{n}.tmp", std::process::id()));
    // (a failed write leaves no temporary file behind; review 2026-12-15 nit)
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes.as_ref())?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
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

/// A Windows tool epicd starts (reg, powershell, tasklist, taskkill, icacls, cmd, explorer, rundll32...) by its
/// full path in Windows' own folders, never by a bare name. A bare name is looked up in epicd's own folder
/// first (inside Steam's, which a game or a mod can write to) and then along PATH, so a planted `reg.exe`
/// would run as this user (security review 2026-12-15 I1). `GetSystemDirectoryW` gives System32,
/// `GetWindowsDirectoryW` the Windows folder (explorer.exe lives there). Elsewhere the name is used as is.
pub fn windows_command(name: &str) -> Command {
    Command::new(windows_tool(name))
}

/// The path `windows_command` starts.
pub fn windows_tool(name: &str) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
        fn dir(get: unsafe extern "system" fn(*mut u16, u32) -> u32, fallback: &str) -> std::path::PathBuf {
            let mut buf = [0u16; 260];
            let n = unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if n == 0 || n >= buf.len() { std::path::PathBuf::from(fallback) } else { std::path::PathBuf::from(String::from_utf16_lossy(&buf[..n])) }
        }
        static SYSTEM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        static WINDOWS: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        let file = if name.to_ascii_lowercase().ends_with(".exe") { name.to_string() } else { format!("{name}.exe") };
        match file.to_ascii_lowercase().as_str() {
            "explorer.exe" => WINDOWS.get_or_init(|| dir(GetWindowsDirectoryW, r"C:\Windows")).join(file),
            "powershell.exe" => SYSTEM.get_or_init(|| dir(GetSystemDirectoryW, r"C:\Windows\System32")).join(r"WindowsPowerShell\v1.0").join(file),
            _ => SYSTEM.get_or_init(|| dir(GetSystemDirectoryW, r"C:\Windows\System32")).join(file),
        }
    }
    #[cfg(not(windows))]
    {
        std::path::PathBuf::from(name)
    }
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
        let _ = hide_window(windows_command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"])).output();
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

/// Ends a game session on Steam's STOP: the game's processes are ended at once, as Steam does for its
/// own games.
pub struct SessionCloser {
    #[cfg(windows)]
    job: usize,
}

impl SessionCloser {
    /// Ends the session's game processes (never the launcher itself): Steam's STOP. Returns how many
    /// were ended.
    pub fn end_game(&self) -> usize {
        #[cfg(windows)]
        {
            end_job_processes(self.job as _, std::process::id(), 256)
        }
        // Linux: every process descended from this launcher, the game's Proton and Wine ones inside
        // Steam's runtime container too (they're ordinary processes in /proc), ended at once like
        // Steam's own STOP (it was 0 here: Steam's STOP left Delores running on the Steam Deck, 2026-12-16).
        #[cfg(target_os = "linux")]
        {
            let pids = descendants(std::process::id(), &proc_parents());
            for p in &pids {
                unsafe { libc::kill(*p as i32, libc::SIGKILL) };
            }
            pids.len()
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        0
    }
}

/// The parent of a process from its `/proc/<pid>/stat` line (`pid (name) state ppid …`; the name may
/// hold spaces and brackets, so it's read after the last `)`).
pub fn stat_parent(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Every running process with its parent, from /proc.
#[cfg(target_os = "linux")]
fn proc_parents() -> Vec<(u32, u32)> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            Some((pid, stat_parent(&stat)?))
        })
        .collect()
}

/// The processes descended from `root` (not `root` itself), given (pid, parent) pairs.
pub fn descendants(root: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        let children: Vec<u32> = parents.iter().filter(|(c, pp)| *pp == p && *c != root).map(|(c, _)| *c).collect();
        for c in children {
            if !out.contains(&c) {
                out.push(c);
                frontier.push(c);
            }
        }
    }
    out
}

/// The process ids in a job object (a game session's). `cap` is the first guess of how many fit; the
/// buffer grows while Windows answers ERROR_MORE_DATA (review 2026-12-15 B4: a job with more than 256
/// processes made STOP do nothing). windows-sys 0.101 lays the struct out as two u32 and then the
/// ids as `usize` (`ProcessIdList: [usize; 1]`), so the first id is the second `usize` of the buffer
/// on x64 (the old code read from the third).
#[cfg(windows)]
fn job_pids(job: windows_sys::Win32::Foundation::HANDLE, mut cap: usize) -> Vec<u32> {
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, GetLastError};
    use windows_sys::Win32::System::JobObjects::{JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList, QueryInformationJobObject};
    let first = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();
    loop {
        let mut buf = vec![0usize; first + cap];
        let ok = unsafe { QueryInformationJobObject(job, JobObjectBasicProcessIdList, buf.as_mut_ptr().cast(), (buf.len() * size_of::<usize>()) as u32, std::ptr::null_mut()) };
        let list = unsafe { &*(buf.as_ptr() as *const JOBOBJECT_BASIC_PROCESS_ID_LIST) };
        if ok != 0 {
            let n = (list.NumberOfProcessIdsInList as usize).min(cap);
            return buf[first..first + n].iter().map(|p| *p as u32).collect();
        }
        if unsafe { GetLastError() } != ERROR_MORE_DATA || cap >= (1 << 20) {
            return Vec::new();
        }
        cap = (list.NumberOfAssignedProcesses as usize + 16).max(cap * 2);
    }
}

/// Ends every process of the job except `me`; returns how many were ended.
#[cfg(windows)]
fn end_job_processes(job: windows_sys::Win32::Foundation::HANDLE, me: u32, cap: usize) -> usize {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    let mut ended = 0;
    for pid in job_pids(job, cap).into_iter().filter(|p| *p != me && *p != 0) {
        let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if !h.is_null() {
            if unsafe { TerminateProcess(h, 1) } != 0 {
                ended += 1;
            }
            unsafe { CloseHandle(h) };
        }
    }
    ended
}

/// A running process's program (full path), if it can be read.
pub fn process_image(pid: u32) -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
    #[cfg(unix)]
    {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().into_owned())
    }
}

/// Whether a folder can be a game's own folder: at least two path components under the root, so
/// never a drive root or a folder right under one (`D:\Games`). The rule `delete_dir` has always used;
/// `end_processes_in` uses it too (review 2026-12-15 B2).
pub fn is_game_folder(dir: &Path) -> bool {
    dir.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count() >= 2
}

/// Ends every process whose program is inside `dir` (a game's own install folder): Steam's STOP when
/// weener's launcher can't (it's gone, or the game left its process group). Returns how many.
pub fn end_processes_in(dir: &Path) -> usize {
    let root = dir.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
    // never a drive root or a folder right under one: only a game's own folder (review 2026-12-15 B2)
    if !is_game_folder(dir) || root.len() < 6 || !root.contains('\\') {
        return 0;
    }
    let prefix = format!("{root}\\");
    end_processes_matching(&|img| img.starts_with(&prefix))
}

/// Ends every process whose program (full path, lower case, backslashes) `want` accepts, but never
/// this one. Returns how many.
pub fn end_processes_matching(want: &dyn Fn(&str) -> bool) -> usize {
    let mut n = 0;
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let me = std::process::id();
        let mut more = Process32FirstW(snap, &mut e) != 0;
        while more {
            let pid = e.th32ProcessID;
            if pid != me && pid != 0 {
                if let Some(img) = process_image(pid) {
                    if want(&img.replace('/', "\\").to_ascii_lowercase()) {
                        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
                        if !h.is_null() {
                            if TerminateProcess(h, 1) != 0 {
                                n += 1;
                            }
                            CloseHandle(h);
                        }
                    }
                }
            }
            more = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    #[cfg(not(windows))]
    let _ = want;
    n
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

#[cfg(all(test, windows))]
mod windows_tool_tests {
    #[test]
    fn windows_tools_come_from_windows_own_folders() {
        let sys32 = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32");
        for t in ["reg", "tasklist", "taskkill", "icacls", "cmd", "rundll32", "REG.EXE"] {
            let p = super::windows_tool(t);
            assert!(p.is_absolute() && p.parent().unwrap().to_string_lossy().eq_ignore_ascii_case(&sys32.to_string_lossy()), "{t}: {p:?}");
            assert!(p.is_file(), "{p:?}");
        }
        let ps = super::windows_tool("powershell.exe");
        assert!(ps.to_string_lossy().to_lowercase().starts_with(&sys32.to_string_lossy().to_lowercase()) && ps.ends_with("powershell.exe") && ps.is_file(), "{ps:?}");
        assert_eq!(super::windows_tool("powershell"), ps);
        let ex = super::windows_tool("explorer.exe");
        assert_eq!(ex.parent().unwrap().to_string_lossy().to_lowercase(), sys32.parent().unwrap().to_string_lossy().to_lowercase());
        assert!(ex.is_file());
        // it really runs
        assert!(super::windows_command("reg").arg("/?").output().is_ok());
    }
}

#[cfg(test)]
mod tests {
    /// Tests that put this process or its children into job objects don't run side by side.
    #[cfg(windows)]
    static JOBS: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
    fn game_folder_rule() {
        use std::path::Path;
        // (drive paths only parse as such on Windows)
        #[cfg(windows)]
        {
            assert!(!super::is_game_folder(Path::new("D:\\Games")));
            assert!(!super::is_game_folder(Path::new("D:\\")));
            assert!(super::is_game_folder(Path::new("D:\\Games\\Fortnite")));
        }
        assert!(super::is_game_folder(Path::new("/home/x/Fortnite")));
        assert!(!super::is_game_folder(Path::new("/games")));
    }

    /// STOP ends every process of the job but the launcher, however many there are and wherever the
    /// list puts them (review 2026-12-15 B4); a first guess of one slot makes Windows answer
    /// ERROR_MORE_DATA and the buffer grows.
    #[cfg(windows)]
    #[test]
    fn end_job_processes_ends_all_but_me() {
        let _g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!job.is_null());
        let spawn = || std::process::Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let (mut a, mut b, mut c) = (spawn(), spawn(), spawn());
        for ch in [&a, &b, &c] {
            let ok = unsafe { AssignProcessToJobObject(job, ch.as_raw_handle() as _) };
            assert!(ok != 0, "assign failed: {}", unsafe { windows_sys::Win32::Foundation::GetLastError() });
        }
        let mut pids = super::job_pids(job, 1);
        pids.sort();
        let mut want = vec![a.id(), b.id(), c.id()];
        want.sort();
        assert_eq!(pids, want);
        // `me` is spared: pretend the first process is the launcher
        assert_eq!(super::end_job_processes(job, a.id(), 1), 2);
        assert!(a.try_wait().unwrap().is_none());
        let _ = (b.wait(), c.wait());
        let _ = a.kill();
        let _ = a.wait();
        unsafe { windows_sys::Win32::Foundation::CloseHandle(job) };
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
        let _g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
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

/// Holds an exclusive lock on `path` for the rest of the process (Linux with the debug port: two
/// epicds on one Steam would both inject weener). False when another process holds it.
#[cfg(unix)]
pub fn single_instance(path: &Path) -> bool {
    use std::os::unix::io::AsRawFd;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path) else { return true };
    // SAFETY: flock on a file descriptor this process owns
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return false;
    }
    // the lock lasts as long as the descriptor: kept open until the process exits
    std::mem::forget(f);
    true
}

#[cfg(test)]
mod process_tree_tests {
    #[test]
    fn parents_and_descendants() {
        assert_eq!(super::stat_parent("1025302 (python3) S 1025276 1025302 0 0"), Some(1025276));
        assert_eq!(super::stat_parent("77 (Delores (x) .exe) R 5 77"), Some(5));
        assert_eq!(super::stat_parent("garbage"), None);
        // 10 → 11 → 12, 10 → 13; 20 is someone else's
        let tree = [(11, 10), (12, 11), (13, 10), (20, 1), (10, 1)];
        let mut d = super::descendants(10, &tree);
        d.sort();
        assert_eq!(d, vec![11, 12, 13]);
        assert!(super::descendants(12, &tree).is_empty());
    }
}
