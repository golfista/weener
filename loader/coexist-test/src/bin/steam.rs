//! Stand-in test for M7 (weener and Millennium sharing Steam's debugging pipe), run by
//! `tools/test-coexist.ps1`. This program is named steam.exe so the weener loader acts in it.
//!
//! 1. Loads the real weener loader (`secur32.dll` beside this exe). `millennium\lib\millennium.dll`
//!    exists in the folder, so the loader runs in coexist mode and hooks CreateProcessInternalW.
//! 2. Hooks CreateProcessInternalW again on top, doing what Millennium's hook does
//!    (reference/millennium steam_hooks.cc): two debugging pipes and two loopback pipes, the
//!    flags on the command line, a handle list with only its child ends, and closing the child
//!    ends after the call. Millennium's hook therefore runs first and weener's inside it.
//! 3. Starts the stand-in `steamwebhelper.exe` and, as Millennium's CDP client, sends
//!    Target.getTargets and Target.attachToTarget on its own pipe ends.
//! Pass: the fake Millennium gets both replies with its own ids, its session's event and not
//! epicd's, the loopback message arrives, and epicd (relaying) talks to the web helper too.
//! With `--millennium-first` the fake Millennium hooks first, so weener's hook runs before it:
//! weener must leave the launch alone and Millennium must still work on its own.

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::FromRawHandle;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use retour::RawDetour;
    use serde_json::{Value, json};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        OpenProcess, PROCESS_INFORMATION, PROCESS_TERMINATE, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute,
    };

    type Cpiw = unsafe extern "system" fn(HANDLE, *const u16, *mut u16, *const SECURITY_ATTRIBUTES, *const SECURITY_ATTRIBUTES, i32, u32, *const c_void, *const u16, *const STARTUPINFOW, *mut PROCESS_INFORMATION, *mut HANDLE) -> i32;
    static TRAMP: AtomicUsize = AtomicUsize::new(0);
    // Millennium's parent ends: CDP (read, write) and loopback read.
    static M_READ: AtomicUsize = AtomicUsize::new(0);
    static M_WRITE: AtomicUsize = AtomicUsize::new(0);
    static LB_READ: AtomicUsize = AtomicUsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn pipe(inherit_child_read: bool) -> (HANDLE, HANDLE) {
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        unsafe {
            assert!(CreatePipe(&mut r, &mut w, &sa, 0) != 0);
            // Only the child's end stays inheritable, as in Millennium.
            SetHandleInformation(if inherit_child_read { w } else { r }, HANDLE_FLAG_INHERIT, 0);
        }
        (r, w)
    }

    unsafe extern "system" fn fake_millennium(
        token: HANDLE, app: *const u16, cmd: *mut u16, pa: *const SECURITY_ATTRIBUTES, ta: *const SECURITY_ATTRIBUTES, inherit: i32, flags: u32,
        env: *const c_void, cwd: *const u16, si: *const STARTUPINFOW, pi: *mut PROCESS_INFORMATION, nt: *mut HANDLE,
    ) -> i32 {
        let orig: Cpiw = unsafe { std::mem::transmute(TRAMP.load(Ordering::SeqCst)) };
        let line = if cmd.is_null() { String::new() } else { unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(cmd, (0..).take_while(|&i| *cmd.add(i) != 0).count())) } };
        if !line.contains("steamwebhelper") || line.contains("--type=") {
            return unsafe { orig(token, app, cmd, pa, ta, inherit, flags, env, cwd, si, pi, nt) };
        }
        unsafe {
            let (child_read, parent_write) = pipe(true);
            let (parent_read, child_write) = pipe(false);
            let (lb_child_read, _lb_parent_write) = pipe(true);
            let (lb_parent_read, lb_child_write) = pipe(false);
            M_READ.store(parent_read as usize, Ordering::SeqCst);
            M_WRITE.store(parent_write as usize, Ordering::SeqCst);
            LB_READ.store(lb_parent_read as usize, Ordering::SeqCst);
            let new = format!(
                "{line} --disable-blink-features=AutomationControlled --remote-debugging-pipe --remote-debugging-io-pipes={},{} --millennium-loopback-ipc-handles={},{}",
                child_read as usize, child_write as usize, lb_child_read as usize, lb_child_write as usize
            );
            let mut new_w = wide(&new);
            let handles = [child_read, child_write, lb_child_read, lb_child_write];
            let mut size = 0usize;
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
            let mut buf = vec![0u8; size];
            let attrs = buf.as_mut_ptr().cast::<c_void>();
            InitializeProcThreadAttributeList(attrs, 1, 0, &mut size);
            UpdateProcThreadAttribute(attrs, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, handles.as_ptr().cast(), size_of_val(&handles), std::ptr::null_mut(), std::ptr::null());
            let mut siex: STARTUPINFOEXW = std::mem::zeroed();
            siex.StartupInfo = *si;
            siex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            siex.lpAttributeList = attrs;
            let r = orig(token, app, new_w.as_mut_ptr(), pa, ta, 1, flags | EXTENDED_STARTUPINFO_PRESENT, env, cwd, (&siex as *const STARTUPINFOEXW).cast(), pi, nt);
            DeleteProcThreadAttributeList(attrs);
            // Millennium closes its child ends right after the call.
            for h in handles {
                CloseHandle(h);
            }
            r
        }
    }

    fn frames(read: File, tx: mpsc::Sender<Value>) {
        let mut r = BufReader::new(read);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(0, &mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            buf.pop();
            if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                if tx.send(v).is_err() {
                    return;
                }
            } else if let Ok(s) = String::from_utf8(buf.clone()) {
                let _ = tx.send(json!({ "raw": s }));
            }
        }
    }

    pub fn main() -> i32 {
        let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let mut fails = 0;
        let mut check = |ok: bool, what: &str| {
            println!("{} {what}", if ok { "PASS" } else { "FAIL" });
            if !ok {
                fails += 1;
            }
        };
        let millennium_first = std::env::args().any(|a| a == "--millennium-first");
        // Millennium's files are there but its hook never runs (broken or another wsock32.dll).
        let files_only = std::env::args().any(|a| a == "--files-only");
        unsafe {
            let load_weener = |check: &mut dyn FnMut(bool, &str)| {
                let h = LoadLibraryW(wide(&dir.join("secur32.dll").to_string_lossy()).as_ptr());
                check(!h.is_null(), "weener loader loaded");
            };
            let hook_millennium = || {
                let kb = GetModuleHandleW(wide("kernelbase.dll").as_ptr());
                let target = GetProcAddress(kb, c"CreateProcessInternalW".as_ptr().cast()).unwrap() as *const ();
                let d = RawDetour::new(target, fake_millennium as *const ()).unwrap();
                d.enable().unwrap();
                TRAMP.store(d.trampoline() as *const () as usize, Ordering::SeqCst);
                Box::leak(Box::new(d));
            };
            // The hook installed last runs first.
            if files_only {
                load_weener(&mut check);
            } else if millennium_first {
                hook_millennium();
                load_weener(&mut check);
            } else {
                load_weener(&mut check);
                hook_millennium();
            }
            // 3. the web helper.
            let mut cmd = wide(&format!("\"{}\" -lang=en", dir.join("steamwebhelper.exe").display()));
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = CreateProcessW(std::ptr::null(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 0, 0, std::ptr::null(), std::ptr::null(), &si, &mut pi);
            check(ok != 0, "web helper started");
            if ok == 0 {
                return 1;
            }
            if files_only {
                std::thread::sleep(Duration::from_secs(4));
                let loader_log = std::fs::read_to_string(dir.join("weener").join("logs").join("loader.log")).unwrap_or_default();
                check(loader_log.contains("webhelper started with a debugging pipe"), "weener used its own pipe");
                let seen = std::fs::read_to_string(dir.join("webhelper-seen.txt")).unwrap_or_default();
                check(seen.contains("method=Target.getTargets"), "epicd talks to the web helper");
                TerminateProcess(pi.hProcess, 0);
                println!("{}", if fails == 0 { "ALL PASSED" } else { "FAILED" });
                return fails;
            }

            // The fake Millennium's CDP client and loopback reader.
            let (tx, rx) = mpsc::channel();
            let mread = File::from_raw_handle(M_READ.load(Ordering::SeqCst) as _);
            let mut mwrite = File::from_raw_handle(M_WRITE.load(Ordering::SeqCst) as _);
            std::thread::spawn(move || frames(mread, tx));
            let (ltx, lrx) = mpsc::channel();
            let lread = File::from_raw_handle(LB_READ.load(Ordering::SeqCst) as _);
            std::thread::spawn(move || frames(lread, ltx));

            let mut send = |m: Value| {
                let mut b = serde_json::to_vec(&m).unwrap();
                b.push(0);
                mwrite.write_all(&b).unwrap();
            };
            send(json!({ "id": 1, "method": "Target.getTargets" }));
            send(json!({ "id": 2, "method": "Target.attachToTarget", "params": { "targetId": "SJC", "flatten": true, "guest": true } }));
            let (mut got1, mut got2, mut guest_event, mut foreign_event) = (false, false, false, false);
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline && !(got1 && got2 && guest_event) {
                let Ok(m) = rx.recv_timeout(Duration::from_millis(500)) else { continue };
                if m["id"] == json!(1) && m["result"]["marker"] == json!("from-webhelper") {
                    got1 = true;
                }
                if m["id"] == json!(2) && m["result"]["sessionId"] == json!("GUEST-SESSION") {
                    got2 = true;
                }
                if m["params"]["tag"] == json!("for-guest") {
                    guest_event = true;
                }
                if m["params"]["tag"] == json!("for-epicd") {
                    foreign_event = true;
                }
            }
            // Give stray events a moment to (not) arrive.
            while let Ok(m) = rx.recv_timeout(Duration::from_millis(1500)) {
                if m["params"]["tag"] == json!("for-epicd") {
                    foreign_event = true;
                }
            }
            if millennium_first {
                check(got1 && got2 && guest_event, "Millennium works on its own pipe");
                let lb = lrx.recv_timeout(Duration::from_secs(2)).ok();
                check(lb.as_ref().and_then(|v| v["raw"].as_str()) == Some("loopback-ok"), "Millennium's loopback IPC works");
                let loader_log = std::fs::read_to_string(dir.join("weener").join("logs").join("loader.log")).unwrap_or_default();
                check(loader_log.contains("already hooked"), "loader noticed it runs before Millennium");
                check(loader_log.contains("leaving the webhelper to Millennium"), "loader left the launch to Millennium");
                TerminateProcess(pi.hProcess, 0);
                println!("{}", if fails == 0 { "ALL PASSED" } else { "FAILED" });
                return fails;
            }
            check(got1, "Millennium's Target.getTargets answered through epicd, with its own id");
            check(got2, "Millennium's Target.attachToTarget answered with its session");
            check(guest_event, "Millennium got its session's event");
            check(!foreign_event, "Millennium did not get epicd's session events");
            let lb = lrx.recv_timeout(Duration::from_secs(2)).ok();
            check(lb.as_ref().and_then(|v| v["raw"].as_str()) == Some("loopback-ok"), "Millennium's loopback IPC handles reached the web helper");

            let seen = std::fs::read_to_string(dir.join("webhelper-seen.txt")).unwrap_or_default();
            let wire_ids: Vec<u64> = seen.lines().filter_map(|l| l.split("id=").nth(1)?.split(' ').next()?.parse().ok()).collect();
            check(wire_ids.iter().any(|&i| i < (1 << 40)), "epicd's own requests reached the web helper");
            check(wire_ids.iter().any(|&i| i >= (1 << 40)), "Millennium's requests reached the web helper under remapped ids");
            check(seen.contains("--millennium-loopback-ipc-handles="), "loopback flag kept on the command line");
            let loader_log = std::fs::read_to_string(dir.join("weener").join("logs").join("loader.log")).unwrap_or_default();
            check(loader_log.contains("relaying Millennium"), "loader spliced into Millennium's pipe");
            let epicd_log = std::fs::read_to_string(dir.join("weener").join("logs").join("epicd.log")).unwrap_or_default();
            check(epicd_log.contains("relaying Millennium's CDP client"), "epicd relays the guest");

            // epicd dies: the loader still holds every end, restarts epicd, and Millennium's next
            // request is answered (requests in flight at the moment of the crash are lost).
            let pid: Option<u32> = loader_log.lines().rev().find_map(|l| l.split("epicd started (pid ").nth(1)?.split(')').next()?.parse().ok());
            let killed = pid.is_some_and(|pid| {
                let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
                !h.is_null() && TerminateProcess(h, 1) != 0 && CloseHandle(h) != 0
            });
            check(killed, "epicd killed");
            std::thread::sleep(Duration::from_secs(4));
            while rx.try_recv().is_ok() {}
            send(json!({ "id": 3, "method": "Target.getTargets" }));
            let mut got3 = false;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while std::time::Instant::now() < deadline && !got3 {
                if let Ok(m) = rx.recv_timeout(Duration::from_millis(500)) {
                    got3 = m["id"] == json!(3) && m["result"]["marker"] == json!("from-webhelper");
                }
            }
            check(got3, "after epicd restarted, Millennium's next request is answered");
            let loader_log = std::fs::read_to_string(dir.join("weener").join("logs").join("loader.log")).unwrap_or_default();
            check(loader_log.contains("epicd exited; restarted it"), "loader restarted epicd");

            TerminateProcess(pi.hProcess, 0);
        }
        println!("{}", if fails == 0 { "ALL PASSED" } else { "FAILED" });
        fails
    }
}

#[cfg(windows)]
fn main() {
    std::process::exit(win::main());
}

#[cfg(not(windows))]
fn main() {}
