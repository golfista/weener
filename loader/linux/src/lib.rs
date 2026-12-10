//! weener's Linux loader: an `LD_PRELOAD` library for Steam (the Windows loader is the
//! `secur32.dll` proxy in `loader/`).
//!
//! Its only job, as on Windows, is to give epicd a private Chrome DevTools Protocol pipe to
//! Steam's UI process. Chromium's `--remote-debugging-pipe` reads commands on fd 3 and writes
//! replies on fd 4. When a process is about to `execve` Steam's web helper *browser* process
//! (`steamwebhelper` without `--type=`), this library:
//! 1. creates two pipes and puts the web helper's ends on fds 3 and 4;
//! 2. adds `--remote-debugging-pipe` to its arguments;
//! 3. starts `<Steam>/weener/epicd` (detached) with the other ends.
//!
//! Everything else lives in epicd. If anything is missing or fails, the exec goes on unchanged,
//! so Steam always starts. `<Steam>/weener/disabled` or `WEENER_DISABLED=1` turns it off, and an
//! existing `--remote-debugging-pipe` (another mod) is left alone.
//!
//! Not yet verified inside Steam's Linux runtime (pressure-vessel / SteamRT3), which may filter
//! `LD_PRELOAD` and file descriptors; the mechanism itself is tested with stand-in programs.

#![cfg(target_os = "linux")]

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::{Path, PathBuf};

type ExecveFn = unsafe extern "C" fn(*const c_char, *const *const c_char, *const *const c_char) -> c_int;

fn real_execve() -> Option<ExecveFn> {
    let sym = unsafe { libc::dlsym(libc::RTLD_NEXT, c"execve".as_ptr()) };
    (!sym.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, ExecveFn>(sym) })
}

unsafe fn args_of(argv: *const *const c_char) -> Vec<CString> {
    let mut out = Vec::new();
    if argv.is_null() {
        return out;
    }
    let mut i = 0;
    loop {
        let p = unsafe { *argv.add(i) };
        if p.is_null() {
            break;
        }
        out.push(unsafe { CStr::from_ptr(p) }.to_owned());
        i += 1;
    }
    out
}

/// The browser process: the `steamwebhelper` binary started without `--type=`.
fn is_webhelper_browser(path: &Path, args: &[CString]) -> bool {
    path.file_name().is_some_and(|n| n == "steamwebhelper")
        && !args.iter().any(|a| a.to_bytes().starts_with(b"--type=") || a.to_bytes() == b"--remote-debugging-pipe")
}

/// `<Steam>/ubuntu12_64/steamwebhelper` → `<Steam>`.
fn steam_dir(path: &Path) -> Option<PathBuf> {
    path.parent()?.parent().map(Path::to_path_buf)
}

/// Moves `fd` to exactly `target` (clearing close-on-exec), never clobbering the other pipe end.
unsafe fn place(fd: c_int, target: c_int) -> bool {
    if fd == target {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        return unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } == 0;
    }
    unsafe { libc::dup2(fd, target) == target && libc::close(fd) == 0 }
}

/// Starts epicd detached (double fork), giving it its pipe ends. Returns true if started.
unsafe fn spawn_epicd(epicd: &Path, steam: &Path, read_fd: c_int, write_fd: c_int, webhelper_pid: libc::pid_t) -> bool {
    let prog = CString::new(epicd.as_os_str().as_encoded_bytes()).unwrap_or_default();
    let args: Vec<CString> = [
        prog.clone(),
        CString::new("--cdp-read").unwrap(),
        CString::new(read_fd.to_string()).unwrap(),
        CString::new("--cdp-write").unwrap(),
        CString::new(write_fd.to_string()).unwrap(),
        CString::new("--steam-dir").unwrap(),
        CString::new(steam.as_os_str().as_encoded_bytes()).unwrap_or_default(),
        CString::new("--webhelper-pid").unwrap(),
        CString::new(webhelper_pid.to_string()).unwrap(),
    ]
    .into();
    let mut ptrs: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    let child = unsafe { libc::fork() };
    if child < 0 {
        return false;
    }
    if child == 0 {
        // First child: start epicd in a grandchild so it's not our child, then leave.
        unsafe { libc::setsid() };
        if unsafe { libc::fork() } == 0 {
            // epicd must not inherit LD_PRELOAD (it isn't Steam).
            unsafe { libc::unsetenv(c"LD_PRELOAD".as_ptr()) };
            unsafe { libc::execv(prog.as_ptr(), ptrs.as_ptr()) };
        }
        unsafe { libc::_exit(0) };
    }
    let mut status = 0;
    unsafe { libc::waitpid(child, &mut status, 0) };
    true
}

/// Prepares the web helper's debugging pipe and epicd. Returns the new argument list, or None to
/// leave the exec untouched.
unsafe fn prepare(path: &Path, args: &[CString]) -> Option<Vec<CString>> {
    if std::env::var_os("WEENER_DISABLED").is_some() {
        return None;
    }
    let steam = steam_dir(path)?;
    let weener = steam.join("weener");
    let epicd = weener.join("epicd");
    if weener.join("disabled").exists() || !epicd.exists() {
        return None;
    }
    // to_helper: epicd writes commands, the web helper reads them on fd 3.
    // from_helper: the web helper writes replies on fd 4, epicd reads them.
    let (mut to_helper, mut from_helper) = ([0; 2], [0; 2]);
    if unsafe { libc::pipe2(to_helper.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return None;
    }
    if unsafe { libc::pipe2(from_helper.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        unsafe { (libc::close(to_helper[0]), libc::close(to_helper[1])) };
        return None;
    }
    // Keep all four away from 3 and 4 before placing the helper's ends there.
    for fd in to_helper.iter_mut().chain(from_helper.iter_mut()) {
        let moved = unsafe { libc::fcntl(*fd, libc::F_DUPFD_CLOEXEC, 10) };
        if moved >= 0 {
            unsafe { libc::close(*fd) };
            *fd = moved;
        }
    }
    // epicd's ends must survive its exec; the helper's ends must not leak into epicd.
    for fd in [from_helper[0], to_helper[1]] {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
    }
    let me = unsafe { libc::getpid() };
    if !unsafe { spawn_epicd(&epicd, &steam, from_helper[0], to_helper[1], me) } {
        for fd in [to_helper[0], to_helper[1], from_helper[0], from_helper[1]] {
            unsafe { libc::close(fd) };
        }
        return None;
    }
    unsafe { (libc::close(from_helper[0]), libc::close(to_helper[1])) };
    if !(unsafe { place(to_helper[0], 3) } && unsafe { place(from_helper[1], 4) }) {
        return None;
    }
    let mut out = args.to_vec();
    out.push(CString::new("--remote-debugging-pipe").unwrap());
    Some(out)
}

/// The exec hook (bash's `exec`, Steam's own exec of the web helper).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int {
    let Some(real) = real_execve() else {
        unsafe { *libc::__errno_location() = libc::ENOSYS };
        return -1;
    };
    if !path.is_null() {
        let p = PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes()));
        let args = unsafe { args_of(argv) };
        if is_webhelper_browser(&p, &args) {
            if let Some(new_args) = unsafe { prepare(&p, &args) } {
                let mut ptrs: Vec<*const c_char> = new_args.iter().map(|a| a.as_ptr()).collect();
                ptrs.push(std::ptr::null());
                return unsafe { real(path, ptrs.as_ptr(), envp) };
            }
        }
    }
    unsafe { real(path, argv, envp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_only_the_browser_process() {
        let a = |v: &[&str]| v.iter().map(|s| CString::new(*s).unwrap()).collect::<Vec<_>>();
        let p = Path::new("/home/u/.steam/steam/ubuntu12_64/steamwebhelper");
        assert!(is_webhelper_browser(p, &a(&["steamwebhelper", "-lang=en"])));
        assert!(!is_webhelper_browser(p, &a(&["steamwebhelper", "--type=renderer"])));
        assert!(!is_webhelper_browser(p, &a(&["steamwebhelper", "--remote-debugging-pipe"])));
        assert!(!is_webhelper_browser(Path::new("/usr/bin/bash"), &a(&["bash"])));
        assert_eq!(steam_dir(p), Some(PathBuf::from("/home/u/.steam/steam")));
    }
}
