//! Driver for the bundled legendary CLI (pinned version, `weener\legendary\legendary.exe`).
//! Each Epic account has its own config folder, passed as `LEGENDARY_CONFIG_PATH`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;


/// When a command last failed for lack of network (Unix seconds, 0 = it last worked). A launch while
/// offline took over a minute of retries: the agreement check, the cloud sync and `launch` each waited
/// 3 + 8 + 20 s (review 2026-12-15 R12). Once Epic didn't answer, the commands after it try once.
static NET_DOWN_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether Epic was found unreachable in the last two minutes.
pub fn network_down() -> bool {
    let at = NET_DOWN_AT.load(std::sync::atomic::Ordering::Relaxed);
    at != 0 && crate::accounts::now().saturating_sub(at) < 120
}

#[derive(Clone)]
pub struct Legendary {
    pub exe: PathBuf,
}

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Legendary {
    pub fn available(&self) -> bool {
        self.exe.exists()
    }

    /// Runs `legendary -y <args>` with the account's config folder. Never interactive.
    /// legendary crashes (PyInstaller's "Failed to execute script 'cli'") instead of retrying when a
    /// request to Epic fails; on a slow or dropping connection a quick command is tried twice more
    /// (user, 2026-12-12: a friend's library refresh and Fortnite's launch failed that way). Never
    /// `auth` (extra sign-ins, CLAUDE.md 1.5) and never long jobs (install, repair, move).
    pub fn run(&self, config: &Path, args: &[&str]) -> Result<Output, String> {
        let retry = matches!(args.first().copied(), Some("list" | "launch" | "info" | "status" | "list-installed" | "achievements" | "list-files" | "sync-saves" | "import"));
        self.run_with(config, args, retry)
    }

    /// Like `run`, with no tries again: for a check that mustn't hold anything up (the agreement
    /// check before a launch).
    pub fn run_no_retry(&self, config: &Path, args: &[&str]) -> Result<Output, String> {
        self.run_with(config, args, false)
    }

    fn run_with(&self, config: &Path, args: &[&str], retry: bool) -> Result<Output, String> {
        let mut out = self.run_once(config, args)?;
        for wait in [3u64, 8, 20] {
            if out.ok || !retry || !network_crash(&out.stderr) {
                break;
            }
            crate::log(&format!("legendary {}: {} — trying again in {wait} s", args.first().copied().unwrap_or(""), last_error(&out.stderr)));
            std::thread::sleep(std::time::Duration::from_secs(wait));
            out = self.run_once(config, args)?;
        }
        // Remembered for two minutes: the next commands of this launch or refresh try once (R12)
        if out.ok {
            NET_DOWN_AT.store(0, std::sync::atomic::Ordering::Relaxed);
        } else if network_crash(&out.stderr) {
            NET_DOWN_AT.store(crate::accounts::now(), std::sync::atomic::Ordering::Relaxed);
        }
        Ok(out)
    }

    fn run_once(&self, config: &Path, args: &[&str]) -> Result<Output, String> {
        if !self.available() {
            return Err(format!("legendary not found at {}", self.exe.display()));
        }
        let _ = std::fs::create_dir_all(config);
        // quick commands only (see AccountLock): held until this run ends
        let _lock = matches!(args.first().copied(), Some("list" | "launch" | "info" | "status" | "list-installed" | "achievements" | "list-files" | "sync-saves" | "import")).then(|| AccountLock::take(config));
        no_self_update_check(config);
        let out = crate::sys::hide_window(&mut Command::new(&self.exe))
            // Epic's API on a very slow, lossy line takes longer than legendary's 10 s default
            // (second PC, 2026-12-12: library refreshes failed on "read timeout=10")
            .args(["--api-timeout", "60"])
            .arg("-y")
            .args(args)
            .env("LEGENDARY_CONFIG_PATH", config)
            .envs(test_proxy(config))
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run legendary: {e}"))?;
        Ok(Output {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// `legendary list-installed --json`, read from the account's `installed.json` without starting legendary
    /// (1.2 to 1.5 s of PyInstaller start-up per call, 11 per library refresh; performance review 2026-12-15
    /// #4a). Read-only, under the same account lock a legendary run takes; legendary itself still runs for
    /// anything that writes, and for this one whenever the file isn't what legendary's reader accepts.
    pub fn list_installed(&self, config: &Path) -> Result<Value, String> {
        if let Some(v) = {
            let _lock = AccountLock::take(config);
            installed_from_file(config)
        } {
            return Ok(v);
        }
        self.json(config, &["list-installed", "--json"])
    }

    /// Runs a command that prints JSON on stdout.
    pub fn json(&self, config: &Path, args: &[&str]) -> Result<Value, String> {
        let out = self.run(config, args)?;
        if !out.ok {
            return Err(last_error(&out.stderr));
        }
        serde_json::from_str(out.stdout.trim()).map_err(|e| format!("legendary {} returned invalid JSON: {e}", args.join(" ")))
    }
}

/// What `legendary list-installed --json` prints, from `installed.json` ({ AppName: record }): every record
/// as legendary's `InstalledGame.from_json` completes it (the fields it defaults), sorted by title like its
/// listing. None when the file isn't a map of records legendary would load (unreadable, half-written, a
/// record without its required fields): the caller asks legendary then. A missing file is no installs, as
/// for legendary.
pub fn installed_from_file(config: &Path) -> Option<Value> {
    let text = match std::fs::read_to_string(config.join("installed.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Value::Array(Vec::new())),
        Err(_) => return None,
    };
    let map = serde_json::from_str::<Value>(&text).ok()?;
    let mut list: Vec<Value> = Vec::new();
    for rec in map.as_object()?.values() {
        let mut rec = rec.as_object()?.clone();
        // fields legendary reads with no default (a KeyError there)
        for key in ["app_name", "version", "title", "install_path", "executable"] {
            rec.get(key)?.as_str()?;
        }
        rec.get("launch_parameters")?;
        let defaults: [(&str, Value); 9] = [
            ("base_urls", Value::Array(Vec::new())),
            ("prereq_info", Value::Null),
            ("can_run_offline", Value::Bool(false)),
            ("requires_ot", Value::Bool(false)),
            ("is_dlc", Value::Bool(false)),
            ("save_path", Value::Null),
            ("manifest_path", Value::String(String::new())),
            ("needs_verification", Value::Bool(false)),
            ("egl_guid", Value::String(String::new())),
        ];
        for (k, v) in defaults {
            rec.entry(k.to_string()).or_insert(v);
        }
        rec.entry("install_tags".to_string()).or_insert(Value::Array(Vec::new()));
        rec.entry("install_size".to_string()).or_insert(Value::from(0));
        list.push(Value::Object(rec));
    }
    list.sort_by_key(|r| r["title"].as_str().unwrap_or_default().to_lowercase());
    Some(Value::Array(list))
}

/// The most useful line of legendary's stderr (its log lines look like `[cli] ERROR: ...`).
/// legendary's own check for newer legendary versions (api.legendary.gl, a fixed 10 s timeout that
/// failed on very slow lines; second PC, 2026-12-12) is off: weener pins legendary's version.
fn no_self_update_check(config: &Path) {
    let file = config.join("config.ini");
    match std::fs::read_to_string(&file) {
        Ok(text) => {
            if text.contains("disable_update_check = false") || text.contains("disable_update_notice = false") {
                let fixed = text.replace("disable_update_check = false", "disable_update_check = true").replace("disable_update_notice = false", "disable_update_notice = true");
                let _ = crate::sys::write_atomic(&file, fixed);
            } else if !text.contains("disable_update_check") {
                let fixed = if let Some(i) = text.find("[Legendary]") {
                    let at = i + "[Legendary]".len();
                    format!("{}\ndisable_update_check = true\ndisable_update_notice = true{}", &text[..at], &text[at..])
                } else {
                    format!("[Legendary]\ndisable_update_check = true\ndisable_update_notice = true\n\n{text}")
                };
                let _ = crate::sys::write_atomic(&file, fixed);
            }
        }
        Err(_) => {
            let _ = crate::sys::write_atomic(&file, "[Legendary]\ndisable_update_check = true\ndisable_update_notice = true\n");
        }
    }
}

/// legendary crashed on a failed request (no connection, a dropped one, a timeout, DNS).
pub fn network_crash(stderr: &str) -> bool {
    stderr.contains("Failed to execute script")
        && ["ConnectionError", "ConnectTimeout", "ReadTimeout", "Timeout", "MaxRetryError", "NewConnectionError", "NameResolutionError", "RemoteDisconnected", "ConnectionResetError", "ConnectionAbortedError", "SSLError", "socket.gaierror", "getaddrinfo", "ProtocolError", "ChunkedEncodingError"]
            .iter()
            .any(|w| stderr.contains(w))
}

/// Dev installs only: `<weener>\data\net-test.json` `{ "proxy": "http://127.0.0.1:<port>" }` sends
/// legendary's traffic through that local proxy (a deliberately slow or dropping one, to test weener on
/// a bad connection; tools/badnet.py). Never on release installs; only a 127.0.0.1 address.
pub fn test_proxy(config: &Path) -> Vec<(&'static str, String)> {
    // config = <weener>\data\accounts\<id>
    let Some(weener) = config.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) else { return Vec::new() };
    if !weener.join("dev").exists() {
        return Vec::new();
    }
    let proxy = std::fs::read_to_string(weener.join("data").join("net-test.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["proxy"].as_str().map(str::to_string));
    match proxy {
        Some(p) if p.starts_with("http://127.0.0.1:") => vec![("HTTPS_PROXY", p.clone()), ("HTTP_PROXY", p)],
        _ => Vec::new(),
    }
}

/// Whether legendary's output says the network failed (no connection, a timeout, a dropped or refused
/// connection, DNS), with or without a crash: such a download is tried again by itself (jobs.rs).
pub fn network_error(text: &str) -> bool {
    [
        "ConnectionError", "ConnectTimeout", "ReadTimeout", "MaxRetryError", "Max retries exceeded", "NewConnectionError", "NameResolutionError", "RemoteDisconnected",
        "ConnectionResetError", "ConnectionAbortedError", "Connection reset", "Connection aborted", "Connection refused", "timed out", "SSLError", "socket.gaierror",
        "getaddrinfo", "Network is unreachable", "No route to host", "ProtocolError", "ChunkedEncodingError", "IncompleteRead", "[Errno 11001]", "[WinError 10054]",
        "[WinError 10060]", "[WinError 10065]", "[WinError 10053]",
    ]
    .iter()
    .any(|w| text.contains(w))
}

/// The exception behind PyInstaller's "Failed to execute script 'cli'" (its last traceback line,
/// e.g. "requests.exceptions.ConnectionError: …"), shortened.
fn crash_reason(lines: &[&str]) -> Option<String> {
    let l = lines.iter().rev().find(|l| {
        let head = l.split(':').next().unwrap_or("");
        !head.contains(' ') && (head.ends_with("Error") || head.ends_with("Exception") || head.ends_with("Timeout") || head.ends_with("gaierror"))
    })?;
    Some(l.chars().take(220).collect())
}

pub fn last_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if stderr.contains("Failed to execute script") {
        if let Some(r) = crash_reason(&lines) {
            return format!("legendary crashed: {r}");
        }
    }
    lines
        .iter()
        .rev()
        .find(|l| l.contains("ERROR") || l.contains("CRITICAL"))
        .or(lines.last())
        .map(|l| l.to_string())
        .unwrap_or_else(|| "legendary failed".into())
}

/// Reads `user.json` from an account's config folder: (account_id, display name).
pub fn read_user(config: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(config.join("user.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let id = v["account_id"].as_str()?.to_string();
    let name = v["displayName"].as_str().unwrap_or(&id).to_string();
    Some((id, name))
}

#[cfg(test)]
mod installed_tests {
    use super::*;
    use serde_json::json;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("weener-installed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn installed_json_reads_like_list_installed() {
        let d = dir("ok");
        // no file: nothing installed
        assert_eq!(installed_from_file(&d), Some(json!([])));
        let full = |app: &str, title: &str| json!({ "app_name": app, "version": "1.0", "title": title, "install_path": "D:\\G", "executable": "g.exe", "launch_parameters": "" });
        let mut other = full("b", "alpha");
        other["is_dlc"] = json!(true);
        other["install_size"] = json!(55);
        other["install_tags"] = json!(["x"]);
        other["can_run_offline"] = json!(true);
        std::fs::write(d.join("installed.json"), json!({ "a": full("a", "Zed"), "b": other }).to_string()).unwrap();
        let v = installed_from_file(&d).unwrap();
        // sorted by title, the fields legendary defaults filled in
        assert_eq!(v[0]["app_name"], "b");
        assert_eq!((v[0]["is_dlc"].clone(), v[0]["install_size"].clone(), v[0]["can_run_offline"].clone()), (json!(true), json!(55), json!(true)));
        assert_eq!(v[1]["app_name"], "a");
        assert_eq!((v[1]["is_dlc"].clone(), v[1]["install_size"].clone(), v[1]["install_tags"].clone(), v[1]["can_run_offline"].clone()), (json!(false), json!(0), json!([]), json!(false)));
        assert_eq!(v[1]["manifest_path"], "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_legendary_would_not_load_is_left_to_legendary() {
        let d = dir("bad");
        for text in ["", "{ \"a\": ", "[]", "{ \"a\": 5 }", "{ \"a\": { \"app_name\": \"a\" } }", "{ \"a\": { \"app_name\": \"a\", \"version\": \"1\", \"title\": \"t\", \"install_path\": \"p\", \"executable\": 7, \"launch_parameters\": \"\" } }"] {
            std::fs::write(d.join("installed.json"), text).unwrap();
            assert_eq!(installed_from_file(&d), None, "{text}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod crash_tests {
    #[test]
    fn network_errors_are_recognised() {
        assert!(super::network_error("[DLManager] ERROR: Downloading chunk failed: HTTPSConnectionPool(host='epicgames-download1.akamaized.net', port=443): Read timed out."));
        assert!(super::network_error("requests.exceptions.ConnectionError: ('Connection aborted.', ConnectionResetError(10054))"));
        assert!(!super::network_error("ERROR: Game is not installed"));
        assert!(!super::network_error(" ! Failure: Not enough available disk space! 1.0 GiB < 2.0 GiB"));
        assert_eq!(crate::jobs::net_retry_after(1), 15);
        assert_eq!(crate::jobs::net_retry_after(3), 60);
        assert_eq!(crate::jobs::net_retry_after(20), 600);
    }

    #[test]
    fn network_crash_is_found_and_named() {
        let err = "Traceback (most recent call last):\n  File \"cli.py\", line 1\nrequests.exceptions.ConnectionError: HTTPSConnectionPool(host='launcher-public-service-prod06.ol.epicgames.com', port=443): Max retries exceeded\n[PYI-14628:ERROR] Failed to execute script 'cli' due to unhandled exception!";
        assert!(super::network_crash(err));
        assert!(super::last_error(err).starts_with("legendary crashed: requests.exceptions.ConnectionError: HTTPSConnectionPool"));
        let other = "Traceback\nKeyError: 'x'\n[PYI-1:ERROR] Failed to execute script 'cli' due to unhandled exception!";
        assert!(!super::network_crash(other));
        assert_eq!(super::last_error(other), "legendary crashed: KeyError: 'x'");
        assert_eq!(super::last_error("[cli] ERROR: Login failed"), "[cli] ERROR: Login failed");
    }
}

/// One quick legendary command at a time per account folder, across processes (the daemon's refresh,
/// cloud checks and `epicd launch` all run legendary on the same `user.json` / `installed.json`; two
/// token refreshes at once are the suspect in the "Epic revoked the session" incident, CLAUDE.md 1.5;
/// review 2026-12-15 R4). The lock is a file held open exclusively (`<account>\weener.lock`), so it
/// goes with the process if that dies. Only quick commands take it (the ones `run` retries): installs,
/// repairs and moves run for hours and are not locked, so they can never block the quick ones or each
/// other. Waits 2 minutes at most, then runs anyway (a stuck holder must not stop Play).
pub struct AccountLock(#[allow(dead_code)] Option<std::fs::File>);

impl AccountLock {
    pub fn take(config: &Path) -> AccountLock {
        let _ = std::fs::create_dir_all(config);
        let file = config.join("weener.lock");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            if let Some(f) = Self::try_open(&file) {
                return AccountLock(Some(f));
            }
            if std::time::Instant::now() >= end {
                crate::log(&format!("legendary: {} stayed locked for 2 minutes; going on without it", file.display()));
                return AccountLock(None);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    #[cfg(windows)]
    fn try_open(file: &Path) -> Option<std::fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        // share mode 0: nobody else can open it while this handle lives
        match std::fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(file) {
            Ok(f) => Some(f),
            // sharing violation: held by another; any other error (no folder rights): don't wait for it
            Err(e) if e.raw_os_error() == Some(32) => None,
            Err(_) => Some(std::fs::File::open("NUL").ok()?),
        }
    }

    #[cfg(unix)]
    fn try_open(file: &Path) -> Option<std::fs::File> {
        use std::os::unix::io::AsRawFd;
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(file).ok()?;
        (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[test]
    fn the_account_lock_is_exclusive_until_dropped() {
        let dir = std::env::temp_dir().join(format!("weener-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("weener.lock");
        let first = AccountLock::try_open(&file).expect("free");
        assert!(AccountLock::try_open(&file).is_none(), "held");
        drop(first);
        assert!(AccountLock::try_open(&file).is_some(), "free again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
