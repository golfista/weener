//! The account question of a launch ("Choose the Epic account when launching"), also for a PC's own program
//! that lies over Steam (a game streaming PC; user, 2027-01-01: "do like a overlay, like we have for everything
//! else pretty much", "like a selector i mean"). weener's own window stays; the first answer wins.
//!
//! - While the question is open, `data/ask.json` (readable by this user only): `{ id, kind: "account", app,
//!   shortcut, at, title, text, accounts: [{ key, name, active, face }], askOnLaunch: { label, on } }` (`face`: outside.rs). The keys are
//!   made for this question; no Epic account id is in the file, and a nickname stands for the name.
//! - The answer, `data/answer.json`, put there by a rename: `{ id, key }` (a key, or "cancel"), with
//!   `askOnLaunch: false` to turn the question off; or `{ id, seen: true }`: the question is on a screen, so
//!   weener waits although its own window may not be visible.
//!
//! Only on a PC with `WEENER_SHARED_FILE` (shared.rs); everywhere else nothing is written or read.

use crate::state::State;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const QUESTION: &str = "ask.json";
const ANSWER: &str = "answer.json";
/// An answer is a few words; anything larger is none.
const ANSWER_MAX: u64 = 4096;

/// The open question: its id, and the account each key stands for.
struct Open {
    id: String,
    keys: Vec<(String, String)>,
}
static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open_now() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new file only this user can read, whole from its first moment on.
pub(crate) fn write_private(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&tmp)?.write_all(text.as_ref())?;
    std::fs::rename(&tmp, path)
}

fn remove_files(data: &Path) {
    for f in [QUESTION, ANSWER] {
        let _ = std::fs::remove_file(data.join(f));
    }
}

/// The file's text, and the account of each key. `accounts`: as weener's own lists have them; `face`: an account's picture.
fn question(p: &Value, accounts: &Value, face: &dyn Fn(&str) -> Option<String>, now: u64) -> Option<(Value, Open)> {
    let id = p["id"].as_str().filter(|i| !i.is_empty() && i.len() <= 64)?;
    let only: Vec<&str> = p["accounts"].as_array()?.iter().filter_map(|a| a.as_str()).collect();
    let (mut list, mut keys) = (Vec::new(), Vec::new());
    for a in accounts.as_array()?.iter().filter(|a| a["id"].as_str().is_some_and(|i| only.contains(&i))) {
        let key = (keys.len() + 1).to_string();
        let mut entry = json!({ "key": key, "name": a["displayName"], "active": a["active"] == json!(true) });
        if let Some(f) = a["id"].as_str().and_then(face) {
            entry["face"] = json!(f);
        }
        list.push(entry);
        keys.push((key, a["id"].as_str().unwrap_or_default().to_string()));
    }
    if keys.len() < 2 {
        return None;
    }
    let file = json!({
        "id": id, "kind": "account", "app": p["appName"], "shortcut": p["appId"], "at": now, "title": p["title"], "text": p["text"],
        "accounts": list, "askOnLaunch": { "label": p["askLabel"], "on": p["ask"] },
    });
    Some((file, Open { id: id.to_string(), keys }))
}

#[derive(Debug, PartialEq)]
enum Answer {
    Seen,
    /// An account's id, or None for cancel; and whether to ask at the next launch too.
    Picked(Option<String>, bool),
}

/// What an answer file says to the open question; None: it isn't one.
fn answer(text: &str, open: &Open) -> Option<Answer> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["id"].as_str() != Some(open.id.as_str()) {
        return None;
    }
    let keep = v["askOnLaunch"] != json!(false);
    match v["key"].as_str() {
        Some("cancel") => Some(Answer::Picked(None, keep)),
        Some(k) => open.keys.iter().find(|(key, _)| key == k).map(|(_, account)| Answer::Picked(Some(account.clone()), keep)),
        None => (v["seen"] == json!(true)).then_some(Answer::Seen),
    }
}

/// The answer file, taken away once read.
fn take_answer(data: &Path) -> Option<String> {
    let f = data.join(ANSWER);
    let small = std::fs::symlink_metadata(&f).ok().map(|m| m.is_file() && m.len() <= ANSWER_MAX)?;
    let text = if small { std::fs::read_to_string(&f).ok() } else { None };
    let _ = std::fs::remove_file(&f);
    text
}

/// A question is open: written down, and answers looked for until it's over. False where no other program
/// shows it.
pub fn open(state: &Arc<State>, p: &Value, accounts: &Value) -> Result<Value, String> {
    if !crate::shared::on() {
        return Ok(json!(false));
    }
    let to = state.clone();
    ask(&state.data_dir, p, accounts, move |event| to.emit("ask.answer", event))
}

fn ask(data: &Path, p: &Value, accounts: &Value, tell: impl Fn(Value) + Send + 'static) -> Result<Value, String> {
    let Some((file, open)) = question(p, accounts, &|id| crate::outside::face_of(data, id), crate::accounts::now()) else { return Ok(json!(false)) };
    let id = open.id.clone();
    {
        // (a question still open is replaced: the newest Play counts)
        let mut now = open_now();
        remove_files(data);
        write_private(&data.join(QUESTION), file.to_string()).map_err(|e| format!("ask.json: {e}"))?;
        *now = Some(open);
    }
    let data: PathBuf = data.to_path_buf();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let said = {
                let mut now = open_now();
                let Some(open) = now.as_ref().filter(|o| o.id == id) else { return };
                let said = take_answer(&data).and_then(|t| answer(&t, open));
                if matches!(said, Some(Answer::Picked(..))) {
                    *now = None;
                    remove_files(&data);
                }
                said
            };
            match said {
                None => {}
                Some(Answer::Seen) => tell(json!({ "id": id, "seen": true })),
                Some(Answer::Picked(account, ask)) => {
                    crate::log(&format!("account question: {} outside Steam", if account.is_some() { "answered" } else { "cancelled" }));
                    return tell(json!({ "id": id, "account": account, "ask": ask }));
                }
            }
        }
    });
    Ok(json!(true))
}

/// The question is over (answered in weener's window, closed, or its launch ended). Without an id: any.
pub fn close(data: &Path, id: Option<&str>) {
    let mut now = open_now();
    if id.is_none() || now.as_ref().is_some_and(|o| Some(o.id.as_str()) == id) {
        *now = None;
        remove_files(data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(id: &str) -> Value {
        json!({ "id": id, "appName": "Game", "appId": 7, "title": "Play Game", "text": "Which?", "accounts": ["epic-a", "epic-b"], "askLabel": "Ask", "ask": true })
    }
    fn accounts() -> Value {
        json!([{ "id": "epic-a", "displayName": "Nick", "realName": "Real", "active": true }, { "id": "epic-c", "displayName": "No owner" }, { "id": "epic-b", "displayName": "B" }])
    }

    #[test]
    fn the_file_names_owners_by_key_only() {
        let (f, o) = question(&asked("q1"), &accounts(), &|id| (id == "epic-b").then(|| "f.png".to_string()), 5).unwrap();
        assert_eq!(f["accounts"], json!([{ "key": "1", "name": "Nick", "active": true }, { "key": "2", "name": "B", "active": false, "face": "f.png" }]));
        assert_eq!((&f["app"], &f["shortcut"], &f["at"]), (&json!("Game"), &json!(7), &json!(5)));
        let text = f.to_string();
        assert!(!text.contains("epic-") && !text.contains("Real") && !text.contains("No owner"));
        assert_eq!(answer(r#"{"id":"q1","key":"2"}"#, &o), Some(Answer::Picked(Some("epic-b".into()), true)));
        assert_eq!(answer(r#"{"id":"q1","key":"1","askOnLaunch":false}"#, &o), Some(Answer::Picked(Some("epic-a".into()), false)));
        assert_eq!(answer(r#"{"id":"q1","key":"cancel"}"#, &o), Some(Answer::Picked(None, true)));
        assert_eq!(answer(r#"{"id":"q1","seen":true}"#, &o), Some(Answer::Seen));
        for none in [r#"{"id":"q0","key":"1"}"#, r#"{"id":"q1","key":"3"}"#, r#"{"id":"q1","key":"epic-b"}"#, r#"{"id":"q1"}"#, r#"{"key":"1"}"#, "no json"] {
            assert_eq!(answer(none, &o), None, "{none}");
        }
        // one owner: no question
        assert!(question(&asked("q1"), &json!([{ "id": "epic-a", "displayName": "A" }]), &|_| None, 5).is_none());
    }

    #[test]
    fn a_question_is_answered_once_and_leaves_nothing() {
        let data = std::env::temp_dir().join(format!("weener-ask-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let put = |v: Value| {
            std::fs::write(data.join("answer.new"), v.to_string()).unwrap();
            std::fs::rename(data.join("answer.new"), data.join(ANSWER)).unwrap();
        };
        let start = |id: &str| {
            let tx = tx.clone();
            assert_eq!(ask(&data, &asked(id), &accounts(), move |v| drop(tx.send(v))), Ok(json!(true)));
        };
        let gone = || !data.join(QUESTION).exists() && !data.join(ANSWER).exists();
        let soon = Duration::from_secs(5);
        // an answer left from before is none
        put(json!({ "id": "q1", "key": "1" }));
        start("q1");
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(data.join(QUESTION)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // seen, and another question's answer: still open
        put(json!({ "id": "q1", "seen": true }));
        assert_eq!(rx.recv_timeout(soon).unwrap(), json!({ "id": "q1", "seen": true }));
        put(json!({ "id": "other", "key": "1" }));
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        assert!(data.join(QUESTION).exists());
        put(json!({ "id": "q1", "key": "2" }));
        assert_eq!(rx.recv_timeout(soon).unwrap(), json!({ "id": "q1", "account": "epic-b", "ask": true }));
        assert!(gone());
        // answered in weener's window: gone, and a late answer does nothing
        start("q2");
        close(&data, Some("q1"));
        assert!(data.join(QUESTION).exists());
        close(&data, Some("q2"));
        assert!(gone());
        put(json!({ "id": "q2", "key": "1" }));
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        // a second Play replaces the first question
        start("q3");
        start("q4");
        put(json!({ "id": "q4", "key": "cancel" }));
        assert_eq!(rx.recv_timeout(soon).unwrap(), json!({ "id": "q4", "account": null, "ask": true }));
        let _ = std::fs::remove_dir_all(&data);
    }
}
