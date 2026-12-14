//! Crash reports to weener's server (user, 2026-12-13: "make this build able to upload crash logs to a
//! server we can access"): when weener's UI fails to start or throws, epicd panics or a game launch
//! fails, a report goes to stats.cantv.us/crash, readable only with the admin key. It carries weener's
//! version, the error and the last lines of the log, cleaned first: Epic account ids, the Windows user
//! name in paths and e-mail addresses are masked, lines with people's names (sign-ins, friends,
//! invites, presence) are left out. Only while "Share usage stats" is on (the default); the same kind
//! of error is sent once per run.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

const URL: &str = "https://stats.cantv.us/crash";

/// weener's data folder (settings.json) and logs folder, set at start.
static DIRS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
static SENT: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Called once at start: weener's folder (`<Steam>\weener`).
pub fn init(weener_dir: &Path) {
    let _ = DIRS.set((weener_dir.join("data"), weener_dir.join("logs")));
}

/// Panics are reported too (synchronously: the process may be about to end).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        report_now("panic", &format!("{msg}{at}"));
        previous(info);
    }));
}

fn allowed() -> bool {
    let Some((data, _)) = DIRS.get() else { return false };
    std::fs::read_to_string(data.join("settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_none_or(|v| v["shareStats"] != json!(false))
}

fn first_time(kind: &str, message: &str) -> bool {
    let key = format!("{kind}|{}", message.chars().take(200).collect::<String>());
    let mut g = SENT.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashSet::new).insert(key)
}

/// What a report holds, for the question.
const WHAT: &str = "It has weener's version, the error and weener's last log lines, with Epic account ids, your Windows user name and e-mail addresses masked and lines naming people left out.";

/// weener didn't start or broke while starting (user, 2026-12-13: "if it errors at start or does not
/// load, it will prompt to upload crash data or not"): a Yes / No question, once per run; Yes sends it.
pub fn ask_and_report(kind: &str, message: &str) {
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let (kind, message) = (kind.to_string(), message.to_string());
    std::thread::spawn(move || {
        let q = format!("weener's part of Steam didn't start properly.\n\nSend a crash report so it can be fixed? {WHAT}");
        if crate::sys::ask_box("weener", &q, true) && first_time(&kind, &message) {
            send(&kind, &message);
        }
    });
}

/// A failed game launch: its error, and whether to send a report (Yes sends it, waiting for it).
pub fn ask_after_error(title: &str, error: &str, kind: &str, message: &str) {
    let q = format!("{error}\n\nSend a crash report so this can be fixed? {WHAT}");
    if crate::sys::ask_box(title, &q, true) && first_time(kind, message) {
        send(kind, message);
    }
}

/// Sends a report in the background.
pub fn report(kind: &str, message: &str) {
    if !allowed() || !first_time(kind, message) {
        return;
    }
    let (kind, message) = (kind.to_string(), message.to_string());
    std::thread::spawn(move || send(&kind, &message));
}

/// Sends a report and waits for it (a process about to end: a failed launch, a panic).
pub fn report_now(kind: &str, message: &str) {
    if !allowed() || !first_time(kind, message) {
        return;
    }
    send(kind, message);
}

fn send(kind: &str, message: &str) {
    let log_name = if kind == "launch" || kind == "panic-launch" { "launch.log" } else { "epicd.log" };
    let tail = DIRS.get().map(|(_, logs)| log_tail(&logs.join(log_name), 150)).unwrap_or_default();
    let report = format!("{}\n\n--- {log_name} (last lines, cleaned) ---\n{tail}", clean(message));
    let body = json!({ "v": crate::VERSION, "kind": kind, "report": report });
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).http_status_as_error(false).build().into();
    let _ = agent.post(URL).header("Content-Type", "application/json").send(body.to_string());
}

/// The log's last `n` lines, without the ones that name people, cleaned.
fn log_tail(path: &Path, n: usize) -> String {
    let text = std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !names_people(l)).collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].iter().map(|l| clean(l)).collect::<Vec<_>>().join("\n")
}

fn names_people(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    ["signed in epic account", "invite from", "own presence", "stanza", "friend", "display", "account elsewhere", "playing as account", "chat", "message", "sac", "creator", "name"].iter().any(|w| l.contains(w))
}

/// Masks Epic account ids (32 hex digits), the Windows user name in paths and e-mail addresses.
/// Anything that looks like a sign-in token goes, whatever line it's on (defense in depth: weener
/// never logs one): "Bearer …", "auth-token=…", Epic's "eg1~…" and JWT-like "eyJ…".
fn mask_tokens(s: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut mask_next = false;
    for w in s.split(' ') {
        let lower = w.to_ascii_lowercase();
        let secretish = |x: &str| x.len() >= 20 && x.chars().all(|c| c.is_ascii_alphanumeric() || "._~-+/=%".contains(c));
        let masked = if mask_next && secretish(w.trim_matches(|c: char| "\"',}".contains(c))) {
            "<token>".to_string()
        } else if let Some(i) = lower.find("auth-token=") {
            format!("{}<token>", &w[..i + "auth-token=".len()])
        } else if lower.contains("eg1~") || (w.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).starts_with("eyJ") && secretish(w.trim_matches(|c: char| "\"',}".contains(c)))) {
            "<token>".to_string()
        } else {
            w.to_string()
        };
        mask_next = lower.ends_with("bearer");
        out.push(masked);
    }
    out.join(" ")
}

pub fn clean(s: &str) -> String {
    let masked = mask_tokens(s);
    let s: &str = &masked;
    let mut out = String::with_capacity(s.len());
    // 1. user folders: ...\Users\<name>\... -> ...\Users\<user>\...
    let mut rest = s;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(i) = lower.find("\\users\\").or_else(|| lower.find("/users/")) else {
            out.push_str(rest);
            break;
        };
        let after = i + "\\users\\".len();
        out.push_str(&rest[..after]);
        let end = rest[after..].find(['\\', '/', '"', ' ', '\'']).map(|e| after + e).unwrap_or(rest.len());
        if end > after {
            out.push_str("<user>");
        }
        rest = &rest[end..];
    }
    // 2. 32-hex ids and e-mail-like words
    let mut result = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let run = chars[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        let boundary_before = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
        let boundary_after = i + run >= chars.len() || !chars[i + run].is_ascii_alphanumeric();
        if run == 32 && boundary_before && boundary_after {
            result.push_str("<id>");
            i += run;
            continue;
        }
        result.push(chars[i]);
        i += 1;
    }
    result
        .split(' ')
        .map(|w| if w.contains('@') && w.contains('.') && !w.starts_with('@') { "<email>".to_string() } else { w.to_string() })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans() {
        let s = r"C:\Users\Gabriel\AppData x 5e7c0c95451940698cdf9f745615c3d8 mail me@x.com C:/Users/Bob/a";
        let c = super::clean(s);
        assert_eq!(c, r"C:\Users\<user>\AppData x <id> mail <email> C:/Users/<user>/a");
        assert!(super::names_people("[1] signed in Epic account x (id)"));
        assert_eq!(super::clean("a Bearer eg1~abcdefghijklmnopqrstuvwxyz0123 b"), "a Bearer <token> b");
        assert_eq!(super::clean("x ?auth-token=eg1~secret&y z"), "x ?auth-token=<token> z");
        assert_eq!(super::clean("jwt eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4In0.sig ok"), "jwt <token> ok");
        assert_eq!(super::clean("No bearer token found in authorization header."), "No bearer token found in authorization header.");
        assert!(!super::names_people("[1] library refreshed: 205 games"));
    }
}
