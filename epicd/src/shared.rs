//! A PC where several people have a Steam of their own (a game streaming PC; user, 2027-01-01: "if someone
//! downloads a game, like it will synchronize it and show like the progress if someone else is on").
//!
//! That PC's own program copies a finished game into the library of everybody else who owns it, the
//! files and last their `weenermanifest_<AppName>.json`; weener takes them over in place (libscan.rs) and
//! checks them. Here: what the others are told while it still downloads.
//!
//! - This weener writes its installs' and updates' progress to `data/progress.json`.
//! - The program merges everybody's, without names, into one file, named by `SHARED`; a game in it that is owned here and
//!   not installed shows in Steam's Downloads the way Steam shows a copy from another device
//!   ("Transferring game files on local network from device"), and Install waits for it. Stop Transfer
//!   downloads it here instead. So does the other download pausing, failing or going quiet.
//!
//! - After an update the program keeps a copy of the new build's files and names it in the same file:
//!   `"_stages": { "<AppName>": { "version", "folder" } }`. An update (or install) of that build takes the files
//!   from there instead of from Epic (lan.rs `take_from_stage`), and waits for a download that will bring one.
//!
//! Only on a Linux PC where `SHARED` names a file that exists; everywhere else nothing is read or written. A job that only
//! waits is not in `progress.json`: two people can't wait for each other.

use crate::jobs::{self, Job};
use crate::state::State;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The environment variable with the shared file's path (set where weener is started on such a PC).
#[cfg_attr(test, allow(dead_code))]
const SHARED: &str = "WEENER_SHARED_FILE";
/// An entry older than this is of a weener that stopped.
const FRESH: u64 = 30;
/// How often an unchanged entry is written again, so it stays fresh.
const BEAT: Duration = Duration::from_secs(5);
/// How long a wait goes on without news of the download before this PC fetches the game itself.
const QUIET: Duration = Duration::from_secs(20);
/// How long a finished game's copy may take to arrive.
const ARRIVES: Duration = Duration::from_secs(120);
/// How often the library folders are looked at for a new copy.
const LOOK: Duration = Duration::from_secs(5);

fn file() -> Option<PathBuf> {
    #[cfg(test)]
    let f = tests::FILE.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    #[cfg(not(test))]
    let f = PathBuf::from(std::env::var_os(SHARED)?);
    (cfg!(target_os = "linux") && f.is_file()).then_some(f)
}

/// This PC has a program of its own beside weener, for several people.
pub fn on() -> bool {
    file().is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    state: String,
    done: u64,
    total: u64,
    version: String,
}

impl Entry {
    /// Being fetched, or finished with its copy on the way.
    fn coming(&self) -> bool {
        matches!(self.state.as_str(), "downloading" | "done" | "ready")
    }
}

/// The games others here are downloading: (the PC's name, per AppName its entry), without stale ones.
fn parse(text: &str, now: u64) -> (String, Vec<(String, Entry)>) {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let device = v["_device"].as_str().filter(|d| !d.is_empty() && d.len() <= 40).unwrap_or("this PC").to_string();
    let list = v
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(app, e)| !app.starts_with('_') && e.is_object() && now.saturating_sub(e["at"].as_u64().unwrap_or(0)) <= FRESH)
        .map(|(app, e)| {
            let total = e["total"].as_u64().unwrap_or(0);
            (app.clone(), Entry { state: e["state"].as_str().unwrap_or("").to_string(), done: e["done"].as_u64().unwrap_or(0).min(total), total, version: e["version"].as_str().unwrap_or("").to_string() })
        })
        .collect();
    (device, list)
}

fn read() -> (String, Vec<(String, Entry)>) {
    let Some(f) = file() else { return Default::default() };
    if std::fs::metadata(&f).map(|m| m.len() > 256 * 1024).unwrap_or(true) {
        return Default::default();
    }
    parse(&std::fs::read_to_string(f).unwrap_or_default(), crate::accounts::now())
}

/// The build Epic has now of a game in the library, when somebody signed in here owns it.
fn latest(lib: &Value, app: &str) -> Option<String> {
    let g = lib["games"].as_array()?.iter().find(|g| g["appName"].as_str() == Some(app))?;
    g["owners"].as_array().filter(|o| !o.is_empty())?;
    Some(g["latestVersion"].as_str().unwrap_or("").to_string())
}

fn same_build(a: &str, b: &str) -> bool {
    a.is_empty() || b.is_empty() || a == b
}

/// Somebody else here is downloading the game this library owns and wants.
pub fn coming(state: &State, app: &str) -> bool {
    if file().is_none() {
        return false;
    }
    let want = latest(&crate::rpc::read_library(state), app);
    want.is_some_and(|w| read().1.iter().any(|(a, e)| a == app && e.coming() && same_build(&e.version, &w)))
}

/// The folder with the files of that very build, if this PC's program keeps one.
fn stage_in(text: &str, app: &str, version: &str) -> Option<PathBuf> {
    let v: Value = serde_json::from_str(text).ok()?;
    let s = &v["_stages"][app];
    let dir = PathBuf::from(s["folder"].as_str()?);
    (!version.is_empty() && s["version"].as_str() == Some(version) && dir.is_absolute() && dir.is_dir()).then_some(dir)
}

/// The files of the build Epic has now of a game owned here, on this PC; and the PC's name.
pub fn stage_of(state: &State, app: &str) -> Option<(PathBuf, String)> {
    let text = std::fs::read_to_string(file()?).ok().filter(|t| t.len() <= 256 * 1024)?;
    let dir = stage_in(&text, app, &latest(&crate::rpc::read_library(state), app)?)?;
    Some((dir, parse(&text, 0).0))
}

/// A copy of the game is in one of Steam's library folders.
pub fn copy_there(steam: &Path, app: &str) -> bool {
    crate::libscan::library_folders(steam).iter().any(|l| arrived(&l.join("steamapps").join("epic"), app))
}

/// The library owns the game and doesn't have it installed, and nobody asked for it here (or just removed it).
fn wants(lib: &Value, list: &[Job], now: u64, app: &str) -> bool {
    let g = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app));
    g.is_some_and(|g| !g["installed"].is_object() && g["owners"].as_array().is_some_and(|o| !o.is_empty()))
        && !list.iter().any(|j| j.app_name == app && (matches!(j.state.as_str(), "queued" | "running" | "paused" | "scheduled") || (j.state == "done" && now.saturating_sub(j.finished_at) <= 120)))
}

/// The copies put into Steam's library folders, so that a new one is taken over at once, not at the next
/// refresh of the library (10 minutes): a player signed in, got the game a few seconds later and was told
/// three times that it isn't installed (2027-01-01).
#[derive(Default)]
struct Copies {
    /// Manifests dealt with (installed, or taken over once), as they were then.
    settled: Vec<(PathBuf, Option<std::time::SystemTime>)>,
}

impl Copies {
    /// The games whose copy is new and wanted here. `lib` is read only when there's a manifest to look at.
    fn new_ones(&mut self, steam: &Path, lib: &dyn Fn() -> Value, list: &[Job], now: u64) -> Vec<String> {
        let there: Vec<_> = crate::libscan::manifests(steam).into_iter().map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).ok(), p)).map(|(t, p)| (p, t)).collect();
        self.settled.retain(|s| there.contains(s));
        let open: Vec<_> = there.into_iter().filter(|m| !self.settled.contains(m)).collect();
        if open.is_empty() {
            return Vec::new();
        }
        let lib = lib();
        let mut new = Vec::new();
        for m in open {
            let Some(app) = std::fs::read_to_string(&m.0).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["appName"].as_str().map(str::to_string)) else { continue };
            let installed = lib["games"].as_array().into_iter().flatten().any(|g| g["appName"].as_str() == Some(app.as_str()) && g["installed"].is_object());
            let take = !installed && wants(&lib, list, now, &app) && m.0.parent().is_some_and(|epic| arrived(epic, &app));
            if installed || take {
                self.settled.push(m);
            }
            if take {
                new.push(app);
            }
        }
        new
    }
}

/// A finished copy: its manifest (written last) and its folder are in the library.
fn arrived(epic: &Path, app: &str) -> bool {
    let m: Value = std::fs::read_to_string(epic.join(format!("weenermanifest_{}.json", crate::launch::file_name(app)))).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    m["installDir"].as_str().and_then(crate::libscan::safe_dir_name).is_some_and(|d| epic.join(d).is_dir())
}

/// Downloads' Stop Transfer, pressed while an install waits for another download.
static STOP: AtomicBool = AtomicBool::new(false);
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// What a waiting install does next.
#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    /// Stop waiting: the copy is there, or this PC fetches the game itself.
    Go,
}

/// `seen`: when the other download was last heard of; `ended`: when it finished.
fn next(entry: Option<&Entry>, here: bool, stop: bool, seen: Option<Instant>, ended: Option<Instant>, now: Instant) -> Next {
    if here || stop {
        return Next::Go;
    }
    match entry {
        Some(e) if e.state == "downloading" => Next::Wait,
        // paused or failed there: fetched here, at once
        Some(e) if !e.coming() => Next::Go,
        _ => {
            if let Some(t) = ended {
                return if now.duration_since(t) < ARRIVES { Next::Wait } else { Next::Go };
            }
            match seen {
                Some(t) if now.duration_since(t) < QUIET => Next::Wait,
                _ => Next::Go,
            }
        }
    }
}

/// Before an install or update downloads: while somebody else here fetches the same build, it waits and shows
/// that progress. Returns when the copy has arrived, or it's time to download here. `epic`: where an
/// install's copy is put (an update's files come from the stage).
pub fn wait(state: &Arc<State>, id: u64, app: &str, epic: Option<&Path>) {
    let here = || epic.is_some_and(|e| arrived(e, app)) || stage_of(state, app).is_some();
    if !coming(state, app) || here() {
        return;
    }
    let want = latest(&crate::rpc::read_library(state), app).unwrap_or_default();
    STOP.store(false, Ordering::SeqCst);
    jobs::with_job(state, id, |j| j.waits_for_other = true);
    crate::log(&format!("job {id}: {app} is being downloaded by someone else on this PC; waiting for it"));
    let (mut seen, mut ended, mut last) = (None, None, (Instant::now(), 0u64));
    loop {
        if jobs::with_job(state, id, |j| j.state != "running").unwrap_or(true) {
            break; // paused or removed
        }
        let (device, list) = read();
        let entry = list.into_iter().find(|(a, e)| a == app && same_build(&e.version, &want)).map(|(_, e)| e);
        let now = Instant::now();
        if entry.as_ref().is_some_and(Entry::coming) {
            seen = Some(now);
        }
        if ended.is_none() && entry.as_ref().is_some_and(|e| matches!(e.state.as_str(), "done" | "ready")) {
            ended = Some(now);
        }
        let here = here();
        if next(entry.as_ref(), here, STOP.load(Ordering::SeqCst), seen, ended, now) == Next::Go {
            crate::log(&format!("job {id}: {app}: {}", if here { "the copy has arrived" } else { "no copy from the other download; downloading it here" }));
            break;
        }
        if let Some(e) = &entry {
            let bps = rate(&mut last, now, e.done);
            jobs::with_job(state, id, |j| show(j, e, &device, bps));
            jobs::publish_progress(state);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    jobs::with_job(state, id, |j| {
        j.lan_peer = None;
        j.waits_for_other = false;
        (j.downloaded_bytes, j.total_bytes, j.written_bytes, j.net_bps, j.eta_secs, j.percent) = (0, 0, 0, 0, 0, 0.0);
    });
    jobs::publish_progress(state);
}

fn rate(last: &mut (Instant, u64), now: Instant, done: u64) -> u64 {
    let secs = now.duration_since(last.0).as_secs_f64();
    let bps = if last.1 > 0 && secs > 0.0 { (done.saturating_sub(last.1) as f64 / secs) as u64 } else { 0 };
    *last = (now, done);
    bps
}

fn show(j: &mut Job, e: &Entry, device: &str, bps: u64) {
    j.lan_peer = Some(device.to_string());
    (j.downloaded_bytes, j.written_bytes, j.total_bytes) = (e.done, e.done, e.total);
    j.percent = if e.total > 0 { (e.done as f64 * 100.0 / e.total as f64).min(99.9) } else { 0.0 };
    j.net_bps = bps;
    j.eta_secs = if bps > 0 { (e.total - e.done) / bps } else { 0 };
}

/// Shown in Downloads but in nobody's queue here: a download of someone else this library gets a copy of.
static THEIRS: Mutex<Option<Job>> = Mutex::new(None);

/// It, unless a download of this library's own is running (Steam shows one at a time).
pub fn theirs(own_running: bool) -> Option<Job> {
    if own_running { None } else { THEIRS.lock().unwrap_or_else(|e| e.into_inner()).clone() }
}

/// This weener's own installs and updates, for the others: AppName → entry.
fn mine(list: &[Job], version: impl Fn(&str) -> String, now: u64) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    for j in list.iter().filter(|j| (j.kind == "install" || j.kind == "update") && j.install_tags.is_none() && !j.waits_for_other) {
        let state = match j.state.as_str() {
            "running" => "downloading",
            "paused" | "queued" if j.started_at > 0 => "paused",
            "error" if now.saturating_sub(j.finished_at.max(j.started_at)) <= FRESH => "failed",
            "done" if now.saturating_sub(j.finished_at) <= FRESH => "done",
            _ => continue,
        };
        let done = if state == "done" { j.total_bytes } else { j.downloaded_bytes.min(j.total_bytes) };
        out.insert(j.app_name.clone(), json!({ "state": state, "done": done, "total": j.total_bytes, "version": version(&j.app_name) }));
    }
    out
}

/// Reads and writes the two files while the PC has them (looked at every few seconds otherwise).
pub fn start(state: Arc<State>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    // (also while the file itself isn't there: the launcher then knows that it couldn't be read)
    #[cfg(not(test))]
    crate::gameenv::note_path(&state.data_dir, std::env::var_os(SHARED).filter(|p| !p.is_empty()).map(PathBuf::from).as_deref());
    std::thread::spawn(move || {
        let out = state.data_dir.join("progress.json");
        let _ = std::fs::remove_file(&out); // from a weener that stopped mid-download
        let (mut written, mut at) = (serde_json::Map::new(), Instant::now());
        let mut last = (String::new(), (Instant::now(), 0u64));
        let (mut copies, mut looked) = (Copies::default(), Instant::now());
        loop {
            if file().is_none() {
                if THEIRS.lock().unwrap_or_else(|e| e.into_inner()).take().is_some() {
                    jobs::publish_progress(&state);
                }
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            let list: Vec<Job> = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.clone();
            let now = crate::accounts::now();
            let theirs_now = read();
            let lib = if list.is_empty() && theirs_now.1.is_empty() { Value::Null } else { crate::rpc::read_library(&state) };
            let m = mine(&list, |app| latest(&lib, app).unwrap_or_default(), now);
            if m != written || (!m.is_empty() && at.elapsed() >= BEAT) {
                let mut v = m.clone();
                v.values_mut().for_each(|e| e["at"] = json!(now));
                let tmp = out.with_extension("tmp");
                // (no sync to disk: written every second and worth nothing after a crash)
                if std::fs::write(&tmp, Value::Object(v).to_string()).is_ok() {
                    let _ = std::fs::rename(&tmp, &out);
                }
                (written, at) = (m, Instant::now());
            }
            // Someone else's download of a game owned and not installed here, and not asked for here.
            let (device, entries) = theirs_now;
            let other = entries.into_iter().find(|(app, e)| e.coming() && wants(&lib, &list, now, app) && latest(&lib, app).is_some_and(|v| same_build(&v, &e.version)));
            let shown = other.map(|(app, e)| {
                if last.0 != app {
                    last = (app.clone(), (Instant::now(), 0));
                }
                let title = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app.as_str())).and_then(|g| g["title"].as_str()).unwrap_or(&app).to_string();
                let mut j = jobs::new_job(&app, &title, crate::rpc::app_id_of(&state, &app), "", "install", None);
                j.id = u32::MAX as u64;
                j.state = "running".into();
                let bps = rate(&mut last.1, Instant::now(), e.done);
                show(&mut j, &e, &device, bps);
                j
            });
            let changed = {
                let mut t = THEIRS.lock().unwrap_or_else(|e| e.into_inner());
                let changed = t.as_ref().map(|j| (j.app_name.clone(), j.downloaded_bytes)) != shown.as_ref().map(|j| (j.app_name.clone(), j.downloaded_bytes));
                *t = shown;
                changed
            };
            if changed {
                jobs::publish_progress(&state);
            }
            // A new copy in the library folders: the refresh takes it over (libscan.rs).
            if looked.elapsed() >= LOOK {
                let new = copies.new_ones(&state.steam_dir, &|| crate::rpc::read_library(&state), &list, now);
                if !new.is_empty() {
                    crate::log(&format!("{}: a copy has arrived in the library folder", new.join(", ")));
                    crate::rpc::refresh_library_async(state.clone());
                }
                looked = Instant::now();
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared file of a test (none: a PC without one).
    pub(super) static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

    fn e(state: &str) -> Entry {
        Entry { state: state.into(), done: 5, total: 10, version: "1".into() }
    }

    #[test]
    fn stale_and_odd_entries_are_left_out() {
        let t = json!({ "_device": "Den PC", "A": { "state": "downloading", "done": 30, "total": 20, "version": "1", "at": 1000 }, "Old": { "state": "downloading", "at": 900 }, "Bad": 5 }).to_string();
        let (d, l) = parse(&t, 1010);
        assert_eq!((d.as_str(), l.len()), ("Den PC", 1));
        assert_eq!(l[0], ("A".into(), Entry { state: "downloading".into(), done: 20, total: 20, version: "1".into() }));
        assert_eq!(parse("not json", 0), ("this PC".into(), vec![]));
    }

    #[test]
    fn a_wait_always_ends() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        // goes on while the other downloads, for hours too
        assert_eq!(next(Some(&e("downloading")), false, false, Some(at(9000)), None, at(9000)), Next::Wait);
        // the copy is there, Stop Transfer, paused or failed there: at once
        assert_eq!(next(Some(&e("downloading")), true, false, Some(t0), None, t0), Next::Go);
        assert_eq!(next(Some(&e("downloading")), false, true, Some(t0), None, t0), Next::Go);
        assert_eq!(next(Some(&e("paused")), false, false, Some(t0), None, t0), Next::Go);
        assert_eq!(next(Some(&e("failed")), false, false, Some(t0), None, t0), Next::Go);
        // gone quiet: a short while
        assert_eq!(next(None, false, false, Some(t0), None, at(19)), Next::Wait);
        assert_eq!(next(None, false, false, Some(t0), None, at(20)), Next::Go);
        // finished: until the copy arrives, two minutes at most, also if "done" stays in the file
        assert_eq!(next(None, false, false, Some(t0), Some(t0), at(119)), Next::Wait);
        assert_eq!(next(None, false, false, Some(t0), Some(t0), at(120)), Next::Go);
        assert_eq!(next(Some(&e("done")), false, false, Some(at(120)), Some(t0), at(120)), Next::Go);
    }

    #[test]
    fn a_waiting_job_is_not_a_download() {
        let job = |app: &str, state: &str, wait: bool| {
            let mut j = jobs::new_job(app, app, 1, "acct", "install", None);
            (j.state, j.started_at, j.finished_at, j.downloaded_bytes, j.total_bytes, j.waits_for_other) = (state.into(), 100, 100, 5, 10, wait);
            j
        };
        let list = [job("Mine", "running", false), job("Waiting", "running", true), job("Paused", "paused", false), job("Done", "done", false)];
        let m = mine(&list, |_| "1".into(), 110);
        assert_eq!(m.keys().cloned().collect::<Vec<_>>(), ["Done", "Mine", "Paused"]);
        assert_eq!((m["Mine"]["state"].clone(), m["Done"]["done"].clone(), m["Paused"]["state"].clone()), (json!("downloading"), json!(10), json!("paused")));
        assert!(!mine(&list, |_| "1".into(), 200).contains_key("Done"));
        // nothing that says whose it is
        assert!(!Value::Object(m).to_string().contains("acct"));
    }

    #[test]
    fn a_copy_counts_once_its_manifest_is_there() {
        let d = std::env::temp_dir().join(format!("weener-shared-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Game")).unwrap();
        assert!(!arrived(&d, "App"));
        std::fs::write(d.join("weenermanifest_App.json"), r#"{"appName":"App","installDir":"Game"}"#).unwrap();
        assert!(arrived(&d, "App"));
        std::fs::write(d.join("weenermanifest_App.json"), r#"{"appName":"App","installDir":"../Game"}"#).unwrap();
        assert!(!arrived(&d, "App"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_copy_is_taken_over_once() {
        let steam = std::env::temp_dir().join(format!("weener-copies-{}", std::process::id()));
        let epic = steam.join("steamapps/epic");
        std::fs::create_dir_all(&epic).unwrap();
        let lib = |owners: Value, installed: Value| json!({ "games": [{ "appName": "App", "owners": owners, "installed": installed }] });
        let (mine, not_mine, there) = (lib(json!(["a"]), Value::Null), json!({ "games": [] }), lib(json!(["a"]), json!({ "path": "x" })));
        let mut c = Copies::default();
        let mut look = |l: &Value, jobs: &[Job]| c.new_ones(&steam, &|| l.clone(), jobs, 1000);
        assert!(look(&mine, &[]).is_empty());
        let manifest = epic.join("weenermanifest_App.json");
        std::fs::write(&manifest, r#"{"appName":"App","installDir":"Game"}"#).unwrap();
        assert!(look(&mine, &[]).is_empty(), "its folder isn't there");
        std::fs::create_dir_all(epic.join("Game")).unwrap();
        assert!(look(&not_mine, &[]).is_empty(), "nobody signed in owns it yet");
        let mut j = jobs::new_job("App", "App", 7, "a", "uninstall", None);
        (j.state, j.finished_at) = ("done".into(), 950);
        assert!(look(&mine, &[j]).is_empty(), "just uninstalled");
        assert!(copy_there(&steam, "App") && !copy_there(&steam, "Other"));
        assert_eq!(look(&mine, &[]), ["App"]);
        assert!(look(&mine, &[]).is_empty(), "once, also if it couldn't be taken over");
        // gone and there again
        std::fs::remove_file(&manifest).unwrap();
        assert!(look(&mine, &[]).is_empty());
        std::fs::write(&manifest, r#"{"appName":"App","installDir":"Game"}"#).unwrap();
        assert!(look(&there, &[]).is_empty(), "installed");
        assert!(look(&mine, &[]).is_empty(), "uninstalled since: not brought back");
        let _ = std::fs::remove_dir_all(&steam);
    }

    /// Two people on one PC, each with a real State; the test plays the PC's own program: it copies one's
    /// progress into the shared file and, when it's done, the game into the other's library.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_install_waits_for_the_other_download() {
        let root = std::env::temp_dir().join(format!("weener-two-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let person = |name: &str| {
            let dir = root.join(name);
            let data = dir.join("weener").join("data");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::create_dir_all(dir.join("steam/steamapps/epic")).unwrap();
            std::fs::write(data.join("library.json"), json!({ "games": [{ "appName": "Game", "title": "Game", "owners": [name], "latestVersion": "2", "installed": null }] }).to_string()).unwrap();
            let (cdp, _) = crate::cdp::Cdp::start(std::io::empty(), std::io::sink());
            Arc::new(State::new(cdp, dir.join("weener"), dir.join("steam"), 0))
        };
        let (a, b) = (person("a"), person("b"));
        let epic = b.steam_dir.join("steamapps/epic");
        let add = |s: &Arc<State>| {
            let mut j = jobs::new_job("Game", "Game", 7, "acct", "install", Some("x".into()));
            (j.state, j.started_at) = ("running".into(), crate::accounts::now());
            s.jobs.lock().unwrap().add(j)
        };
        let shared = root.join("epic.json");
        let pass_on = || {
            let mut v: Value = std::fs::read_to_string(a.data_dir.join("progress.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
            v["_device"] = json!("Den PC");
            std::fs::write(&shared, v.to_string()).unwrap();
        };
        // a PC without the file: nobody waits, nothing is written
        start(a.clone());
        let ja = add(&a);
        assert!(!coming(&b, "Game"));
        std::fs::write(&shared, "{}").unwrap();
        *FILE.lock().unwrap() = Some(shared.clone());
        // a downloads; each round: (its job's state then, what b does)
        for round in ["done", "error", "stop", "stage"] {
            jobs::with_job(&a, ja, |j| (j.state, j.downloaded_bytes, j.total_bytes, j.finished_at) = ("running".into(), 26, 100, 0));
            let t = Instant::now();
            // (not the "done" the round before left)
            let downloading = || read().1.iter().any(|(_, e)| e.state == "downloading");
            while !downloading() || !coming(&b, "Game") {
                assert!(t.elapsed() < Duration::from_secs(12), "{round}: the download never showed");
                std::thread::sleep(Duration::from_millis(200));
                pass_on();
            }
            let jb = add(&b);
            let waiting = {
                let (b, epic) = (b.clone(), epic.clone());
                std::thread::spawn(move || wait(&b, jb, "Game", (round != "stage").then_some(epic.as_path())))
            };
            std::thread::sleep(Duration::from_millis(1500));
            let seen = jobs::with_job(&b, jb, |j| (j.lan_peer.clone(), j.percent, j.waits_for_other)).unwrap();
            assert_eq!(seen, (Some("Den PC".into()), 26.0, true), "{round}");
            assert!(mine(&b.jobs.lock().unwrap().jobs, |_| String::new(), crate::accounts::now()).is_empty(), "a waiting install is no download");
            assert!(!waiting.is_finished());
            match round {
                "stop" => stop(),
                end => {
                    let end = if end == "stage" { "done" } else { end };
                    jobs::with_job(&a, ja, |j| (j.state, j.finished_at) = (end.into(), crate::accounts::now()));
                    std::thread::sleep(Duration::from_millis(1300));
                    pass_on();
                }
            }
            if round == "done" {
                std::thread::sleep(Duration::from_millis(1500));
                assert!(!waiting.is_finished(), "waits for the copy");
                std::fs::create_dir_all(epic.join("Game")).unwrap();
                std::fs::write(epic.join("weenermanifest_Game.json"), json!({ "appName": "Game", "installDir": "Game" }).to_string()).unwrap();
            }
            if round == "stage" {
                // an update: the other's is done, and its files are kept for everybody; of the new build only
                assert!(!waiting.is_finished(), "waits for the files");
                let stage = |v: &str| json!({ "_device": "Den PC", "_stages": { "Game": { "version": v, "folder": root.to_string_lossy() } } }).to_string();
                std::fs::write(&shared, stage("1")).unwrap();
                std::thread::sleep(Duration::from_millis(1300));
                assert!(!waiting.is_finished() && stage_of(&b, "Game").is_none());
                std::fs::write(&shared, stage("2")).unwrap();
                assert_eq!(stage_of(&b, "Game"), Some((root.clone(), "Den PC".to_string())));
            }
            let t = Instant::now();
            while !waiting.is_finished() {
                assert!(t.elapsed() < Duration::from_secs(4), "{round}: still waiting");
                std::thread::sleep(Duration::from_millis(100));
            }
            assert_eq!(arrived(&epic, "Game"), round == "done");
            assert_eq!(jobs::with_job(&b, jb, |j| (j.lan_peer.clone(), j.waits_for_other, j.total_bytes)), Some((None, false, 0)));
            b.jobs.lock().unwrap().jobs.clear();
            let _ = std::fs::remove_file(epic.join("weenermanifest_Game.json"));
            let _ = std::fs::remove_dir_all(epic.join("Game"));
        }
        *FILE.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&root);
    }
}
