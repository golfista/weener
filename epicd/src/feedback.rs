//! Feedback from weener's settings to the author's private page (user, 2026-12-16: "under updates can you
//! add a feedback button that sends feedback directly to me in the stats.cantv.us/admin page, people are able
//! to attach their steam logs, screenshots, etc"). Sent only when the person presses Send, with what they
//! ticked: weener's logs and Steam's logs (their last lines, cleaned like crash reports: no tokens, account
//! ids, e-mails, user folders, Steam ids, nor lines naming friends), their latest Steam screenshots, and files
//! they picked (images and text; text cleaned the same way). The server keeps it 90 days (stats/src/index.ts).

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

use crate::state::State;

const URL: &str = "https://stats.cantv.us/feedback";
/// The server's limits: 8 files, 8 MB each, 20 MB in all.
const MAX_FILE: u64 = 8_000_000;
const MAX_TOTAL: u64 = 20_000_000;
const MAX_FILES: usize = 8;
/// Lines kept from each log.
const LOG_LINES: usize = 4000;

struct File {
    name: String,
    kind: &'static str,
    bytes: Vec<u8>,
}

/// What a file is sent as, by its extension: an image (as is) or text (cleaned); anything else isn't sent.
fn kind_of(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "txt" | "log" | "json" | "vdf" | "ini" => Some("text/plain"),
        _ => None,
    }
}

fn log_file(name: &str, path: &Path) -> Option<File> {
    let text = crate::crash::cleaned_tail(path, LOG_LINES);
    (!text.trim().is_empty()).then(|| File { name: name.to_string(), kind: "text/plain", bytes: text.into_bytes() })
}

/// The newest `n` screenshots Steam keeps for this account (`userdata/<id>/760/remote/<app>/screenshots/*.jpg`).
fn latest_screenshots(steam: &Path, account: &str, n: usize) -> Vec<PathBuf> {
    let mut shots: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let remote = steam.join("userdata").join(account).join("760").join("remote");
    for app in std::fs::read_dir(&remote).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(app.path().join("screenshots")).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("jpg")) {
                if let Ok(t) = f.metadata().and_then(|m| m.modified()) {
                    shots.push((t, p));
                }
            }
        }
    }
    shots.sort_by(|a, b| b.0.cmp(&a.0));
    shots.into_iter().take(n).map(|s| s.1).collect()
}

/// "Windows", "Steam Deck" or "Linux".
fn platform() -> String {
    if cfg!(windows) {
        return "Windows".into();
    }
    let board = std::fs::read_to_string("/sys/class/dmi/id/board_name").unwrap_or_default();
    if ["Jupiter", "Galileo"].iter().any(|b| board.contains(b)) { "Steam Deck".into() } else { "Linux".into() }
}

/// `{ message, contact, weenerLogs, steamLogs, screenshots (how many latest), steamAccount, files: [paths] }`
/// → sent; `{ sent, files }` or an error the settings page shows.
pub fn send(state: &State, p: &Value) -> Result<Value, String> {
    let message = p["message"].as_str().unwrap_or("").trim().to_string();
    if message.is_empty() {
        return Err(crate::msg::err("feedbackEmpty", json!({}), "Write what you'd like to say first"));
    }
    let mut files: Vec<File> = Vec::new();
    let logs = state.weener_dir.join("logs");
    if p["weenerLogs"].as_bool() == Some(true) {
        files.extend(log_file("weener-epicd.log", &logs.join("epicd.log")));
        files.extend(log_file("weener-launch.log", &logs.join("launch.log")));
    }
    if p["steamLogs"].as_bool() == Some(true) {
        let steam_logs = state.steam_dir.join("logs");
        for name in ["console_log.txt", "content_log.txt", "webhelper_js.txt"] {
            files.extend(log_file(&format!("steam-{name}"), &steam_logs.join(name)));
        }
    }
    let mut picked: Vec<PathBuf> = Vec::new();
    let shots = p["screenshots"].as_u64().unwrap_or(0).min(4) as usize;
    if shots > 0 {
        if let Some(acct) = p["steamAccount"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())) {
            picked.extend(latest_screenshots(&state.steam_dir, acct, shots));
        }
    }
    picked.extend(p["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(PathBuf::from));
    for path in picked {
        let Some(kind) = kind_of(&path) else { return Err(crate::msg::err("feedbackFileKind", json!({ "name": path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }), "Only pictures (PNG, JPG, WebP) and text files (logs) can be attached")) };
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
        if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > MAX_FILE {
            return Err(crate::msg::err("feedbackFileTooLarge", json!({ "name": name }), format!("{name} is too large (8 MB at most)")));
        }
        let bytes = if kind == "text/plain" { crate::crash::cleaned_tail(&path, LOG_LINES).into_bytes() } else { std::fs::read(&path).map_err(|e| format!("{name}: {e}"))? };
        files.push(File { name, kind, bytes });
    }
    // the newest end of a log that's still too large
    for f in files.iter_mut().filter(|f| f.kind == "text/plain" && f.bytes.len() as u64 > MAX_FILE) {
        let cut = f.bytes.len() - MAX_FILE as usize;
        f.bytes.drain(..cut);
    }
    files.truncate(MAX_FILES);
    let total: u64 = files.iter().map(|f| f.bytes.len() as u64).sum();
    if total > MAX_TOTAL {
        return Err(crate::msg::err("feedbackTooLarge", json!({}), "The attachments are too large together (20 MB at most); leave some out"));
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let body = json!({
        "v": crate::VERSION,
        "platform": platform(),
        "message": message,
        "contact": p["contact"].as_str().unwrap_or("").trim(),
        "files": files.iter().map(|f| json!({ "name": f.name, "type": f.kind, "data": b64.encode(&f.bytes) })).collect::<Vec<_>>(),
    });
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).http_status_as_error(false).build().into();
    let status = agent.post(URL).header("Content-Type", "application/json").send(body.to_string()).map(|r| r.status().as_u16()).map_err(|e| crate::msg::err("feedbackOffline", json!({}), format!("Couldn't send it ({e}). Check your internet connection and try again.")))?;
    crate::log(&format!("feedback: sent with {} file(s), {} KB (HTTP {status})", files.len(), total / 1024));
    match status {
        200..=299 => Ok(json!({ "sent": true, "files": files.len() })),
        429 => Err(crate::msg::err("feedbackLimit", json!({}), "That's enough feedback for today from this network. Thanks! Try again tomorrow.")),
        413 => Err(crate::msg::err("feedbackTooLarge", json!({}), "The attachments are too large together (20 MB at most); leave some out")),
        s => Err(crate::msg::err("feedbackFailed", json!({ "status": s }), format!("The server didn't take it (HTTP {s}). Try again later."))),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn kinds() {
        use std::path::Path;
        assert_eq!(super::kind_of(Path::new("a/shot.JPG")), Some("image/jpeg"));
        assert_eq!(super::kind_of(Path::new("console_log.txt")), Some("text/plain"));
        assert_eq!(super::kind_of(Path::new("evil.exe")), None);
        assert_eq!(super::kind_of(Path::new("noext")), None);
    }
}
