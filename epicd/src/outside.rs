//! weener's Epic accounts for a PC's own program (a game streaming PC; user, 2027-01-01, about its Accounts page):
//! the list, and "add", "use" and "remove" asked for there. Files in `data/`, readable by this user only:
//!
//! - `account-list.json`: `{ accounts: [{ key, name, active, saved, face }] }`, written at start and at every change; it
//!   stays while weener isn't running. The key is made here and stays the account's until it is signed out; no
//!   Epic account id is in the file, and a nickname stands for the name. `saved`: its sign-in is on this PC.
//!   `face` (user, 2027-01-01: "can you make it show the pfps of the epic accounts?"): the file name of its picture
//!   in `account-faces/`, as weener's page drew it, named by its content; deleted once no account has it.
//! - `account-request.json` (or `account-request-<anything>.json`, for several), put there by a rename:
//!   `{ id, at, do: "add" | "use" | "remove", key }`. Done once. "add" and "use" count for five minutes; "remove"
//!   stays until it is done, also while a game runs.
//! - `account-result.json`: `{ id, ok, why }` of the last one. For "add", ok is Epic's sign-in page being open.
//!
//! Only on a PC with `WEENER_SHARED_FILE` (shared.rs); everywhere else nothing is written or read.

use crate::ask::write_private;
use crate::state::State;
use base64::Engine;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LIST: &str = "account-list.json";
const RESULT: &str = "account-result.json";
/// Which key is which account (weener's own; nobody else needs it).
const KEYS: &str = "account-keys.json";
/// The pictures, and which account has which: `{ account: { outfit, file } }`.
const FACES_DIR: &str = "account-faces";
const FACES: &str = "account-faces.json";
const FACE_MAX: usize = 512 * 1024;
/// How long "add" and "use" count, and how far a clock may be ahead.
const COUNTS: u64 = 300;
const AHEAD: u64 = 60;
/// A request is a few words; anything larger is none.
const REQUEST_MAX: u64 = 4096;

static FILES: Mutex<()> = Mutex::new(());

fn read(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

fn new_key() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Writes a file whose content changed.
fn keep(path: &Path, v: &Value) {
    if read(path) != *v {
        if let Err(e) = write_private(path, v.to_string()) {
            crate::log(&format!("accounts for this PC's own program: {e}"));
        }
    }
}

/// The list's file, from weener's own (`accounts.list`).
fn write_list(data: &Path, accounts: &Value) {
    let Some(list) = accounts["accounts"].as_array() else { return };
    let _one = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let before = read(&data.join(KEYS));
    let (mut keys, mut out) = (serde_json::Map::new(), Vec::new());
    for a in list {
        let Some(id) = a["id"].as_str() else { continue };
        let key = before[id].as_str().map(str::to_string).unwrap_or_else(new_key);
        let mut entry = json!({ "key": key, "name": a["displayName"], "active": a["active"] == json!(true), "saved": a["needsSignIn"] != json!(true) });
        if let Some(f) = face_of(data, id) {
            entry["face"] = json!(f);
        }
        out.push(entry);
        keys.insert(id.to_string(), json!(key));
    }
    let mut faces = read(&data.join(FACES));
    if let Some(m) = faces.as_object_mut() {
        m.retain(|id, _| keys.contains_key(id));
        keep(&data.join(FACES), &faces);
    }
    keep(&data.join(KEYS), &Value::Object(keys));
    keep(&data.join(LIST), &json!({ "accounts": out }));
    // pictures no account has any more
    let used: Vec<&str> = faces.as_object().into_iter().flatten().filter_map(|(_, f)| f["file"].as_str()).collect();
    for e in std::fs::read_dir(data.join(FACES_DIR)).into_iter().flatten().flatten() {
        if !used.contains(&e.file_name().to_string_lossy().as_ref()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The file name of an account's picture.
pub fn face_of(data: &Path, id: &str) -> Option<String> {
    let f = read(&data.join(FACES))[id]["file"].as_str()?.to_string();
    data.join(FACES_DIR).join(&f).is_file().then_some(f)
}

/// The accounts whose picture weener's page has to draw: `[{ id, outfit }]`.
fn faces_missing(data: &Path, accounts: &Value) -> Vec<Value> {
    let (have, outfits) = (read(&data.join(FACES)), read(&data.join("avatars.json")));
    let ids = accounts["accounts"].as_array().into_iter().flatten().filter_map(|a| a["id"].as_str());
    ids.filter_map(|id| Some((id, outfits[id]["outfit"].as_str()?)))
        .filter(|(id, outfit)| have[*id]["outfit"].as_str() != Some(outfit) || face_of(data, id).is_none())
        .map(|(id, outfit)| json!({ "id": id, "outfit": outfit }))
        .collect()
}

pub fn faces_wanted(state: &State, accounts: &Value) -> Value {
    json!(if crate::shared::on() { faces_missing(&state.data_dir, accounts) } else { Vec::new() })
}

/// A picture drawn by weener's page: a square PNG as a data URL.
fn keep_face(data: &Path, accounts: &Value, id: &str, outfit: &str, url: &str) -> Result<(), String> {
    if !faces_missing(data, accounts).iter().any(|m| m["id"] == json!(id) && m["outfit"] == json!(outfit)) {
        return Err("not a picture asked for".into());
    }
    let png = url.strip_prefix("data:image/png;base64,").filter(|b| b.len() <= FACE_MAX).and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()).ok_or("not a PNG")?;
    let side = |at: usize| png.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || side(16) != side(20) || !(16..=512).contains(&side(16)) {
        return Err("not a square PNG".into());
    }
    {
        use sha2::Digest;
        let _one = FILES.lock().unwrap_or_else(|e| e.into_inner());
        let name = format!("{}.png", sha2::Sha256::digest(&png).iter().take(16).map(|b| format!("{b:02x}")).collect::<String>());
        let dir = data.join(FACES_DIR);
        std::fs::create_dir_all(&dir).and_then(|_| write_private(&dir.join(&name), &png)).map_err(|e| e.to_string())?;
        let mut faces = read(&data.join(FACES));
        if !faces.is_object() {
            faces = json!({});
        }
        faces[id] = json!({ "outfit": outfit, "file": name });
        keep(&data.join(FACES), &faces);
    }
    write_list(data, accounts);
    Ok(())
}

pub fn take_face(state: &State, accounts: &Value, p: &Value) -> Result<Value, String> {
    if !crate::shared::on() {
        return Ok(json!(false));
    }
    let text = |k: &str| p[k].as_str().unwrap_or("");
    keep_face(&state.data_dir, accounts, text("id"), text("outfit"), text("dataUrl")).map(|_| json!(true))
}

/// weener's accounts changed (State::emit).
pub fn changed(state: &State, accounts: &Value) {
    if crate::shared::on() {
        write_list(&state.data_dir, accounts);
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Do {
    Add,
    Use,
    Remove,
}

#[derive(Debug)]
struct Request {
    file: PathBuf,
    id: String,
    at: u64,
    what: Option<Do>,
    key: String,
}

/// The requests waiting, oldest first. A file that is none is taken away.
fn requests(data: &Path) -> Vec<Request> {
    let mut list = Vec::new();
    for e in std::fs::read_dir(data).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name == "account-request.json" || name.starts_with("account-request-") && name.ends_with(".json")) {
            continue;
        }
        let file = e.path();
        let small = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= REQUEST_MAX);
        let v = if small { read(&file) } else { Value::Null };
        let id = v["id"].as_str().filter(|i| !i.is_empty() && i.len() <= 64 && i.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)));
        let (Some(id), Some(at)) = (id, v["at"].as_u64()) else {
            let _ = std::fs::remove_file(&file);
            continue;
        };
        let what = match v["do"].as_str() {
            Some("add") => Some(Do::Add),
            Some("use") => Some(Do::Use),
            Some("remove") => Some(Do::Remove),
            _ => None,
        };
        list.push(Request { id: id.to_string(), at, what, key: v["key"].as_str().unwrap_or("").to_string(), file });
    }
    list.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    list
}

#[derive(Debug, PartialEq)]
enum Step {
    Go,
    No(&'static str),
    /// Later (a sign-out, once the game has ended).
    Wait(&'static str),
}

/// `saved`: whether the key's account has its sign-in here; None: no such account.
fn step(r: &Request, saved: Option<bool>, playing: bool, now: u64) -> Step {
    let Some(what) = r.what else { return Step::No("unknown") };
    if r.at > now + AHEAD || what != Do::Remove && now.saturating_sub(r.at) > COUNTS {
        return Step::No("old");
    }
    match (what, saved) {
        (Do::Add, _) if playing => Step::No("playing"),
        (Do::Add, _) => Step::Go,
        (_, None) => Step::No("unknown"),
        (Do::Use, Some(false)) => Step::No("signin"),
        (Do::Use, _) => Step::Go,
        (Do::Remove, _) if playing => Step::Wait("playing"),
        (Do::Remove, _) => Step::Go,
    }
}

fn result(data: &Path, id: &str, why: Option<&str>) {
    let _one = FILES.lock().unwrap_or_else(|e| e.into_inner());
    keep(&data.join(RESULT), &json!({ "id": id, "ok": why.is_none(), "why": why }));
}

/// Epic's sign-in page is about to open for an "add" (weener's page in Steam, once it can show it). False: that
/// request is over.
pub fn opened(data: &Path, id: &str) -> bool {
    let Some(r) = requests(data).into_iter().find(|r| r.id == id && r.what == Some(Do::Add)) else { return false };
    if std::fs::remove_file(&r.file).is_err() {
        return false;
    }
    result(data, id, None);
    true
}

fn account_of(data: &Path, key: &str) -> Option<String> {
    read(&data.join(KEYS)).as_object()?.iter().find(|(_, k)| k.as_str() == Some(key)).map(|(id, _)| id.clone())
}

fn run(state: &Arc<State>, waits: &mut Option<String>) {
    let data = &state.data_dir;
    for r in requests(data) {
        let accounts = crate::rpc::call_local(state, "accounts.list", &json!({})).unwrap_or(Value::Null);
        let account = account_of(data, &r.key);
        let saved = accounts["accounts"].as_array().into_iter().flatten().find(|a| account.is_some() && a["id"].as_str() == account.as_deref()).map(|a| a["needsSignIn"] != json!(true));
        match step(&r, saved, crate::eos::game_running(state), crate::accounts::now()) {
            Step::Wait(why) => {
                if waits.as_ref() != Some(&r.id) {
                    *waits = Some(r.id.clone());
                    result(data, &r.id, Some(why));
                }
            }
            Step::No(why) => {
                let _ = std::fs::remove_file(&r.file);
                crate::log(&format!("account request from outside Steam: {:?}: {why}", r.what));
                result(data, &r.id, Some(why));
            }
            // Steam's page opens it and says so (`opened`); asked again until it can
            Step::Go if r.what == Some(Do::Add) => state.emit("accounts.addHere", json!({ "id": r.id })),
            Step::Go => {
                let method = if r.what == Some(Do::Use) { "accounts.setActive" } else { "accounts.remove" };
                let done = crate::rpc::call_local(state, method, &json!({ "id": account }));
                let _ = std::fs::remove_file(&r.file);
                crate::log(&format!("account request from outside Steam: {:?}: {}", r.what, if done.is_ok() { "done" } else { "failed" }));
                // what is really still here, also after one that failed half way
                write_list(data, &crate::rpc::call_local(state, "accounts.list", &json!({})).unwrap_or(Value::Null));
                result(data, &r.id, done.is_err().then_some("failed"));
            }
        }
    }
}

pub fn start(state: Arc<State>) {
    std::thread::spawn(move || {
        let (mut listed, mut waits) = (false, None);
        loop {
            if crate::shared::on() {
                if !listed {
                    listed = true;
                    write_list(&state.data_dir, &crate::rpc::call_local(&state, "accounts.list", &json!({})).unwrap_or(Value::Null));
                }
                run(&state, &mut waits);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("weener-outside-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_list_has_keys_that_stay_and_no_ids() {
        let d = folder("list");
        let two = json!({ "accounts": [{ "id": "epic-a", "displayName": "Nick", "realName": "Real", "active": true, "needsSignIn": false }, { "id": "epic-b", "displayName": "B", "active": false, "needsSignIn": true }] });
        write_list(&d, &two);
        let first = read(&d.join(LIST));
        let text = first.to_string();
        assert!(!text.contains("epic-") && !text.contains("Real"), "{text}");
        let a = &first["accounts"][0];
        assert_eq!((&a["name"], &a["active"], &a["saved"]), (&json!("Nick"), &json!(true), &json!(true)));
        assert_eq!(first["accounts"][1]["saved"], json!(false));
        assert_ne!(a["key"], first["accounts"][1]["key"]);
        assert_eq!(account_of(&d, a["key"].as_str().unwrap()).as_deref(), Some("epic-a"));
        assert_eq!(account_of(&d, ""), None);
        write_list(&d, &two);
        assert_eq!(read(&d.join(LIST)), first);
        // signed out: gone; signed in again: another key
        write_list(&d, &json!({ "accounts": [two["accounts"][1]] }));
        assert_eq!(read(&d.join(LIST))["accounts"], json!([first["accounts"][1]]));
        assert!(!std::fs::read_to_string(d.join(KEYS)).unwrap().contains("epic-a"));
        write_list(&d, &two);
        assert_ne!(read(&d.join(LIST))["accounts"][0]["key"], a["key"]);
        // no answer from weener's own list: the file stays
        write_list(&d, &Value::Null);
        assert_eq!(read(&d.join(LIST))["accounts"].as_array().unwrap().len(), 2);
        #[cfg(unix)]
        for f in [LIST, KEYS] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(d.join(f)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pictures_go_with_their_account() {
        let d = folder("faces");
        let list = |ids: &[&str]| json!({ "accounts": ids.iter().map(|i| json!({ "id": i, "displayName": i.to_uppercase(), "active": false })).collect::<Vec<_>>() });
        let (all, files) = (list(&["a1", "b2", "c3"]), || std::fs::read_dir(d.join(FACES_DIR)).map(|r| r.count()).unwrap_or(0));
        std::fs::write(d.join("avatars.json"), r#"{"a1":{"outfit":"X"},"b2":{"outfit":"X"},"zz":{"outfit":"Y"}}"#).unwrap();
        let png = |w: u32, h: u32, n: u8| {
            let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            (b.extend(w.to_be_bytes()), b.extend(h.to_be_bytes()), b.push(n));
            format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(b))
        };
        write_list(&d, &all);
        assert!(!read(&d.join(LIST)).to_string().contains("face"));
        assert_eq!(faces_missing(&d, &all), [json!({ "id": "a1", "outfit": "X" }), json!({ "id": "b2", "outfit": "X" })]);
        for (id, outfit, url) in [("c3", "X", png(184, 184, 1)), ("zz", "Y", png(184, 184, 1)), ("a1", "Y", png(184, 184, 1)), ("a1", "X", png(184, 100, 1)), ("a1", "X", png(9000, 9000, 1)), ("a1", "X", "data:text/html;base64,AAAA".into())] {
            assert!(keep_face(&d, &all, id, outfit, &url).is_err(), "{id} {outfit}");
        }
        assert_eq!(files(), 0);
        keep_face(&d, &all, "a1", "X", &png(184, 184, 1)).unwrap();
        keep_face(&d, &all, "b2", "X", &png(184, 184, 1)).unwrap();
        assert!(faces_missing(&d, &all).is_empty());
        let of = |n: usize| read(&d.join(LIST))["accounts"][n]["face"].as_str().map(str::to_string);
        assert!(of(0).is_some() && of(0) == of(1) && of(2).is_none() && files() == 1);
        assert!(of(0).unwrap().len() == 36 && of(0) == face_of(&d, "a1"));
        // another outfit: a new file; the old one while somebody still has it
        std::fs::write(d.join("avatars.json"), r#"{"a1":{"outfit":"Z"},"b2":{"outfit":"X"}}"#).unwrap();
        keep_face(&d, &all, "a1", "Z", &png(184, 184, 2)).unwrap();
        assert!(files() == 2 && of(0) != of(1));
        // signed out: gone
        write_list(&d, &list(&["a1", "c3"]));
        assert!(files() == 1 && !read(&d.join(FACES)).to_string().contains("b2"));
        write_list(&d, &list(&["c3"]));
        assert_eq!(files(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn requests_are_read_in_order_and_opened_once() {
        let d = folder("requests");
        let put = |f: &str, t: &str| std::fs::write(d.join(f), t).unwrap();
        put("account-request.json", r#"{"id":"r2","at":20,"do":"add"}"#);
        put("account-request-x.json", r#"{"id":"r1","at":10,"do":"remove","key":"k"}"#);
        put("account-request-bad.json", "no json");
        put("account-request-id.json", r#"{"id":"../x","at":10,"do":"add"}"#);
        put("account-request-big.json", &format!(r#"{{"id":"r3","at":1,"do":"add","key":"{}"}}"#, "x".repeat(5000)));
        put("account-request-x.json.new", r#"{"id":"r4","at":1,"do":"add"}"#);
        let r = requests(&d);
        assert_eq!(r.iter().map(|r| (r.id.as_str(), r.what)).collect::<Vec<_>>(), [("r1", Some(Do::Remove)), ("r2", Some(Do::Add))]);
        assert!(!d.join("account-request-bad.json").exists() && !d.join("account-request-id.json").exists() && !d.join("account-request-big.json").exists());
        assert!(d.join("account-request-x.json.new").exists());
        assert!(!opened(&d, "r1") && !opened(&d, "r9"));
        assert!(opened(&d, "r2"));
        assert_eq!(read(&d.join(RESULT)), json!({ "id": "r2", "ok": true, "why": null }));
        assert!(!opened(&d, "r2"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_a_request_does() {
        let r = |what, at| Request { file: PathBuf::new(), id: "r".into(), at, what, key: "k".into() };
        let now = 10_000;
        let (add, switch, remove) = (Some(Do::Add), Some(Do::Use), Some(Do::Remove));
        assert_eq!(step(&r(add, now), None, false, now), Step::Go);
        assert_eq!(step(&r(add, now), None, true, now), Step::No("playing"));
        assert_eq!(step(&r(add, now - 301), None, false, now), Step::No("old"));
        assert_eq!(step(&r(switch, now - 300), Some(true), true, now), Step::Go);
        assert_eq!(step(&r(switch, now - 301), Some(true), false, now), Step::No("old"));
        assert_eq!(step(&r(switch, now), Some(false), false, now), Step::No("signin"));
        assert_eq!(step(&r(switch, now), None, false, now), Step::No("unknown"));
        // a sign-out stays until it is done
        assert_eq!(step(&r(remove, 5), Some(true), false, now), Step::Go);
        assert_eq!(step(&r(remove, 5), Some(false), false, now), Step::Go);
        assert_eq!(step(&r(remove, 5), Some(true), true, now), Step::Wait("playing"));
        assert_eq!(step(&r(remove, 5), None, true, now), Step::No("unknown"));
        assert_eq!(step(&r(remove, now + 61), Some(true), false, now), Step::No("old"));
        assert_eq!(step(&r(None, now), Some(true), false, now), Step::No("unknown"));
    }

    /// Through weener's own calls, with accounts on disk (no Steam, no legendary).
    #[test]
    fn use_and_remove_are_done_with_weeners_own_calls() {
        let root = folder("run");
        let data = root.join("weener").join("data");
        for id in ["aa11", "bb22"] {
            std::fs::create_dir_all(data.join("accounts").join(id)).unwrap();
            std::fs::write(data.join("accounts").join(id).join("user.json"), "{}").unwrap();
        }
        let account = |id: &str, name: &str, active: bool| json!({ "id": id, "displayName": name, "active": active, "addedAt": 1, "lastUsed": 1 });
        std::fs::write(data.join("accounts.json"), json!([account("aa11", "A", true), account("bb22", "B", false)]).to_string()).unwrap();
        let (cdp, _) = crate::cdp::Cdp::start(std::io::empty(), std::io::sink());
        let state = Arc::new(State::new(cdp, root.join("weener"), root.join("steam"), 0));
        write_list(&data, &crate::rpc::call_local(&state, "accounts.list", &json!({})).unwrap());
        let list = || read(&data.join(LIST))["accounts"].as_array().unwrap().iter().map(|a| (a["name"].as_str().unwrap().to_string(), a["active"] == json!(true))).collect::<Vec<_>>();
        let key = |name: &str| read(&data.join(LIST))["accounts"].as_array().unwrap().iter().find(|a| a["name"] == json!(name)).unwrap()["key"].clone();
        let mut waits = None;
        let mut ask = |id: &str, what: &str, key: &Value| {
            if !what.is_empty() {
                std::fs::write(data.join("account-request.json"), json!({ "id": id, "at": crate::accounts::now(), "do": what, "key": key }).to_string()).unwrap();
            }
            run(&state, &mut waits);
            let r = read(&data.join(RESULT));
            assert_eq!(r["id"], json!(id));
            (r["ok"] == json!(true), r["why"].as_str().unwrap_or("").to_string())
        };
        let (a, b) = (key("A"), key("B"));
        assert_eq!(ask("1", "use", &b), (true, "".into()));
        assert_eq!(list(), [("B".to_string(), true), ("A".to_string(), false)]);
        // a game runs: the sign-out waits for its end
        std::fs::create_dir_all(data.join("launch")).unwrap();
        std::fs::write(data.join("launch").join("Game.json"), "{}").unwrap();
        assert_eq!(ask("2", "remove", &b), (false, "playing".into()));
        assert!(data.join("account-request.json").exists() && data.join("accounts").join("bb22").join("user.json").exists());
        std::fs::remove_file(data.join("launch").join("Game.json")).unwrap();
        assert_eq!(ask("2", "", &b), (true, "".into()));
        assert!(!data.join("account-request.json").exists() && !data.join("accounts").join("bb22").exists());
        assert_eq!(list(), [("A".to_string(), true)]);
        assert_eq!(ask("3", "remove", &b), (false, "unknown".into()));
        // its sign-in can't be deleted (a folder in its place): still in the list
        let user = data.join("accounts").join("aa11").join("user.json");
        std::fs::remove_file(&user).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        assert_eq!(ask("4", "remove", &a), (false, "failed".into()));
        assert_eq!(list(), [("A".to_string(), true)]);
        assert_eq!(read(&data.join(LIST))["accounts"][0]["saved"], json!(true));
        let _ = std::fs::remove_dir_all(&root);
    }
}
