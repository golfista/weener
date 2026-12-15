//! Driver for the bundled legendary CLI (pinned version, `weener\legendary\legendary.exe`).
//! Each Epic account has its own config folder, passed as `LEGENDARY_CONFIG_PATH`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;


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
        let mut out = self.run_once(config, args)?;
        for wait in [3u64, 8, 20] {
            if out.ok || !retry || !network_crash(&out.stderr) {
                break;
            }
            crate::log(&format!("legendary {}: {} — trying again in {wait} s", args.first().copied().unwrap_or(""), last_error(&out.stderr)));
            std::thread::sleep(std::time::Duration::from_secs(wait));
            out = self.run_once(config, args)?;
        }
        Ok(out)
    }

    fn run_once(&self, config: &Path, args: &[&str]) -> Result<Output, String> {
        if !self.available() {
            return Err(format!("legendary not found at {}", self.exe.display()));
        }
        let _ = std::fs::create_dir_all(config);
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

    /// Runs a command that prints JSON on stdout.
    pub fn json(&self, config: &Path, args: &[&str]) -> Result<Value, String> {
        let out = self.run(config, args)?;
        if !out.ok {
            return Err(last_error(&out.stderr));
        }
        serde_json::from_str(out.stdout.trim()).map_err(|e| format!("legendary {} returned invalid JSON: {e}", args.join(" ")))
    }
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
