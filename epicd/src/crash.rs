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

use serde_json::json;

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
    // (like the rest of weener, through settings.json.bak when the file is broken; unreadable = off)
    crate::stats::sharing_on(data)
}

fn first_time(kind: &str, message: &str) -> bool {
    let key = format!("{kind}|{}", message.chars().take(200).collect::<String>());
    let mut g = SENT.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashSet::new).insert(key)
}

/// What a report holds, for the question.
const WHAT: &str = "It has weener's version, the error and weener's last log lines, with Epic account ids, your Windows user name, this PC's name, network addresses and e-mail addresses masked and lines naming people or PCs on your network left out.";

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
    ["local network:", "signed in epic account", "invite from", "own presence", "stanza", "friend", "display", "account elsewhere", "playing as account", "chat", "message", "sac", "creator", "name"].iter().any(|w| l.contains(w))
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

/// Masks this PC's name (whole words, any case): it often holds a real name.
fn mask_host(s: &str, host: &str) -> String {
    if host.chars().count() < 3 {
        return s.to_string();
    }
    let (lower, h) = (s.to_lowercase(), host.to_lowercase());
    // (lengths can differ after lower-casing a few letters: only when both agree is it safe to cut by index)
    if lower.len() != s.len() {
        return s.to_string();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&h).map(|i| i + at) {
        let end = i + h.len();
        let before_ok = s[..i].chars().next_back().is_none_or(|c| !word(c));
        let after_ok = s[end..].chars().next().is_none_or(|c| !word(c));
        out.push_str(&s[at..i]);
        out.push_str(if before_ok && after_ok { "<pc>" } else { &s[i..end] });
        at = end;
    }
    out.push_str(&s[at..]);
    out
}

/// Masks IPv4 (four numbers) and IPv6 (with "::") addresses; LAN addresses name a person's network.
fn mask_ips(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_hexdigit() || c == ':' || c == '.' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_ascii_hexdigit() || chars[j] == ':' || chars[j] == '.') {
                j += 1;
            }
            // (the run without the dots and colons a sentence puts after it)
            let mut k = j;
            while k > i && (chars[k - 1] == '.' || chars[k - 1] == ':') {
                k -= 1;
            }
            let run: String = chars[i..k].iter().collect();
            // (an IPv4 address may be followed by ":port", which stays)
            let (addr, port) = if run.contains("::") { (run.as_str(), "") } else { run.split_at(run.find(':').unwrap_or(run.len())) };
            let v4 = {
                let parts: Vec<&str> = addr.split('.').collect();
                parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
            };
            let v6 = run.contains("::") && run.chars().any(|c| c.is_ascii_hexdigit());
            if v6 {
                out.push_str("<ip>");
            } else if v4 {
                out.push_str("<ip>");
                out.push_str(port);
            } else {
                out.push_str(&run);
            }
            out.extend(chars[k..j].iter());
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

pub fn clean(s: &str) -> String {
    let masked = mask_tokens(s);
    let masked = mask_host(&masked, &crate::sys::hostname());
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
    let result = mask_ips(&result);
    let result = mask_home(&mask_steam_ids(&result));
    result
        .split(' ')
        .map(|w| if w.contains('@') && w.contains('.') && !w.starts_with('@') { "<email>".to_string() } else { w.to_string() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Steam's 64-bit account ids (17 digits starting 7656119, in Steam's logs) → `<steamid>`.
fn mask_steam_ids(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        let run = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if run > 0 {
            let before_ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
            let after_ok = i + run >= b.len() || !b[i + run].is_ascii_alphanumeric();
            if run == 17 && before_ok && after_ok && s[i..].starts_with("7656119") {
                out.push_str("<steamid>");
            } else {
                out.push_str(&s[i..i + run]);
            }
            i += run;
            continue;
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Linux home folders: `/home/<name>/…` → `/home/<user>/…` (the Steam Deck's is /home/deck).
fn mask_home(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/home/") {
        let after = i + "/home/".len();
        out.push_str(&rest[..after]);
        let end = rest[after..].find(['/', '"', ' ', '\'', ':']).map(|e| after + e).unwrap_or(rest.len());
        if end > after {
            out.push_str("<user>");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A log's last `n` lines for feedback the person sends (feedback.rs): without lines that name people
/// (their friends' names), cleaned like crash reports.
pub fn cleaned_tail(path: &Path, n: usize) -> String {
    log_tail(path, n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans() {
        let s = r"C:\Users\Alice\AppData x 0123456789abcdef0123456789abcdef mail me@x.com C:/Users/Bob/a";
        let c = super::clean(s);
        assert_eq!(c, r"C:\Users\<user>\AppData x <id> mail <email> C:/Users/<user>/a");
        assert!(super::names_people("[1] signed in Epic account x (id)"));
        assert_eq!(super::clean("a Bearer eg1~abcdefghijklmnopqrstuvwxyz0123 b"), "a Bearer <token> b");
        assert_eq!(super::clean("x ?auth-token=eg1~secret&y z"), "x ?auth-token=<token> z");
        assert_eq!(super::clean("jwt eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4In0.sig ok"), "jwt <token> ok");
        assert_eq!(super::clean("No bearer token found in authorization header."), "No bearer token found in authorization header.");
        assert!(!super::names_people("[1] library refreshed: 205 games"));
        // host names and LAN addresses stay out of reports
        assert!(super::names_people("local network: ready on port 27046 as DESKTOP-ONE"));
        assert_eq!(super::mask_host("copy from Desktop-One done, DESKTOP-ONEX kept", "desktop-one"), "copy from <pc> done, DESKTOP-ONEX kept");
        assert_eq!(super::mask_ips("refused 192.168.1.20:27046 and fe80::1ff:fe23:4567:890a. ok 1.2.3 v0.12.3"), "refused <ip>:27046 and <ip>. ok 1.2.3 v0.12.3");
        assert_eq!(super::mask_ips("at 12:34:56 wrote deadbeef"), "at 12:34:56 wrote deadbeef");
        assert_eq!(super::clean("user 76561190123456789 in /home/deck/.local/share/Steam, 12345678901234567 stays"), "user <steamid> in /home/<user>/.local/share/Steam, 12345678901234567 stays");
    }
}
