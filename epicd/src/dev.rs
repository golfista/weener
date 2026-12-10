//! Development control channel (only when `weener\dev` exists).
//!
//! A local named pipe `\\.\pipe\weener-dev`. Each request is one line of JSON: a raw CDP
//! message (`method`, `params`, optional `sessionId`). The reply is the raw CDP reply on one
//! line. Lets tools/dev scripts evaluate JS in Steam's UI and take screenshots, because Steam
//! ignores synthetic mouse/keyboard input.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
#[cfg(windows)]
use std::os::windows::io::FromRawHandle;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
#[cfg(windows)]
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use crate::cdp::Cdp;
use crate::log;

/// Linux/macOS: an owner-only Unix socket, $XDG_RUNTIME_DIR/weener-dev.sock.
#[cfg(unix)]
pub fn serve(cdp: Arc<Cdp>) {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join("weener-dev.sock");
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => return log(&format!("dev socket: {e}")),
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if cdp.is_closed() {
                return;
            }
            let file = File::from(std::os::fd::OwnedFd::from(stream));
            let cdp = cdp.clone();
            std::thread::spawn(move || handle_client(cdp, file));
        }
    });
}

#[cfg(windows)]
pub fn serve(cdp: Arc<Cdp>) {
    std::thread::spawn(move || {
        let name: Vec<u16> = r"\\.\pipe\weener-dev".encode_utf16().chain(std::iter::once(0)).collect();
        loop {
            if cdp.is_closed() {
                return;
            }
            // Who may connect: SYSTEM and this Windows user only (no other logged-in user; security
            // review, 2026-12-09), at normal (medium) integrity, so dev tools reach an epicd that runs as
            // administrator (Steam started elevated). Local clients only (PIPE_REJECT_REMOTE_CLIENTS);
            // dev installs only. No user SID: no pipe.
            let Some(me) = crate::sys::current_user_sid() else { return };
            let sddl: Vec<u16> = format!("D:P(A;;GA;;;SY)(A;;GA;;;{me})S:(ML;;NW;;;ME)").encode_utf16().chain(std::iter::once(0)).collect();
            let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
            let have_sd = unsafe { windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sd as *mut _ as _, std::ptr::null_mut()) } != 0;
            let sa = windows_sys::Win32::Security::SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd as _, bInheritHandle: 0 };
            let h = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    1 << 16,
                    1 << 16,
                    0,
                    if have_sd { &sa } else { std::ptr::null() },
                )
            };
            if have_sd {
                unsafe { windows_sys::Win32::Foundation::LocalFree(sd as _) };
            }
            if h == INVALID_HANDLE_VALUE {
                log("dev pipe: CreateNamedPipeW failed");
                return;
            }
            let connected = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) } != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if !connected {
                unsafe { CloseHandle(h) };
                continue;
            }
            let file = unsafe { File::from_raw_handle(h as _) };
            let cdp = cdp.clone();
            std::thread::spawn(move || handle_client(cdp, file));
        }
    });
}

fn handle_client(cdp: Arc<Cdp>, file: File) {
    let Ok(mut writer) = file.try_clone() else { return };
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => cdp.call_raw(msg, Duration::from_secs(30)).unwrap_or_else(|e| json!({ "error": { "message": e } })),
            Err(e) => json!({ "error": { "message": format!("bad json: {e}") } }),
        };
        let mut out = reply.to_string();
        out.push('\n');
        if writer.write_all(out.as_bytes()).and_then(|_| writer.flush()).is_err() {
            break;
        }
    }
}
