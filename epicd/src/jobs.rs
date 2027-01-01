//! The Epic download queue: install / update / repair / verify / uninstall, one at a time.
//!
//! Each job runs the bundled legendary and reads its progress output (text, not JSON):
//!   `= Progress: 12.34% (123/1000), Running for 00:00:10, ETA: 00:01:20`
//!   ` - Downloaded: 123.45 MiB, Written: 120.00 MiB`
//!   ` + Download\t- 12.34 MiB/s (raw) / 12.00 MiB/s (decompressed)`
//!   ` + Disk\t- 11.00 MiB/s (write) / 0.00 MiB/s (read)`
//!   `Download size: 1234.56 MiB (Compression savings: …)`, `Verification progress: 12/34 (35.3%)`
//! Pause stops legendary; resume runs the same command again and legendary continues from its
//! resume file. The UI turns this state into Steam's own download data (DownloadItem /
//! DownloadOverview), so Steam's Downloads page, footer and graph show Epic downloads natively.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::State;
use crate::{legendary, log};

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Job {
    pub id: u64,
    pub app_name: String,
    pub title: String,
    pub app_id: u64,
    pub account: String,
    /// install | update | repair | verify | uninstall
    pub kind: String,
    /// queued | running | paused | done | error
    pub state: String,
    pub base_path: Option<String>,
    /// The current install folder. "move": its name is kept under the new base path;
    /// "uninstall": the folder epicd deletes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub move_from: Option<String>,
    /// "uninstall" of an add-on in its base game's folder (no folder deleted).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub addon: bool,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub written_bytes: u64,
    pub net_bps: u64,
    pub peak_net_bps: u64,
    pub disk_bps: u64,
    pub eta_secs: u64,
    pub percent: f64,
    pub error: Option<String>,
    /// The id of the failure's translated text and its values (msg.rs; locales errors.json), next to `error`
    /// (English). Not `error_code`, which is Steam's numeric EAppUpdateError.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_params: Option<Value>,
    pub added_at: u64,
    pub started_at: u64,
    pub finished_at: u64,
    /// The PC on the local network the build's files are being copied from (Steam's "Transferring
    /// game files on local network from device"), while they are (lan.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_peer: Option<String>,
    /// Bytes this job copied from another PC on the local network: counted in its total like Steam's
    /// own local transfers (the whole game, not only what legendary downloads after).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub lan_bytes: u64,
    /// An update: the installed build it started from (Steam's "Update Failed" applies only while
    /// that build is still installed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_version: Option<String>,
    /// "validating" while a repair (Steam's Verify) or weener's check after an install or update
    /// reads the files (Steam's Validating); empty while downloading.
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub phase: String,
    /// A change of the game's install components (sdl.rs): the full set of legendary install tags
    /// to have afterwards. Runs as an update of the installed game, like a Steam DLC download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_tags: Option<Vec<String>>,
    /// Steam's EAppUpdateError for the failure shown in Downloads (12 "Not enough free disk
    /// space", space.rs); 0 = none (the UI shows other failures as before).
    pub error_code: u32,
    /// Waiting for disk space: the bytes the drive needs free before the job starts again by itself.
    pub space_needed: u64,
    /// The folder that holds the game's folder (where its space is checked and held).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_dir: Option<String>,
    /// Network failures in a row (the next retry waits longer), and when the next one starts.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub net_retries: u32,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub retry_at: u64,
    /// Bytes downloaded when the last network failure happened (an attempt that got further resets
    /// the backoff).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub net_progress: u64,
    /// Steam's "Launch when Complete" (Downloads, `SetLaunchOnUpdateComplete`): the UI starts the game
    /// through Steam when this job is done, then clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub launch_when_complete: bool,
    /// Waiting for the same game's download by someone else on this PC (shared.rs).
    #[serde(skip)]
    pub waits_for_other: bool,
    /// Add-ons that still follow, and about how much each downloads: part of this download's total from
    /// the start (user, 2027-01-01: "it doesn't count to the final count. I think it should only be one
    /// download").
    #[serde(skip)]
    pub later: Vec<(String, u64)>,
    #[serde(skip)]
    pub addons_started: bool,
    /// Goes on from files an earlier job left: all of them are checked at the end.
    #[serde(skip)]
    pub check_all: bool,
    #[serde(skip)]
    pid: Option<u32>,
}

impl Job {
    /// Sets the failure shown in Downloads from a message that may carry a code (msg.rs): the English text in
    /// `error`, its id and values next to it.
    fn set_error(&mut self, s: &str) {
        let (english, coded) = crate::msg::split(s);
        self.error = Some(english);
        (self.error_id, self.error_params) = match coded {
            Some((code, params)) => (Some(code), Some(params)),
            None => (None, None),
        };
    }
    fn clear_error(&mut self) {
        self.error = None;
        self.error_id = None;
        self.error_params = None;
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// Steam's own "content servers unreachable" (EAppUpdateError 21): a download stopped by the network,
/// waiting to try again by itself.
pub const ERR_NO_CONNECTION: u32 = 21;
/// Network failures in a row without any progress before a download counts as failed (~2.5 hours).
const MAX_NET_RETRIES: u32 = 20;

/// How long a download waits before trying again after `n` network failures in a row: 15 s doubling,
/// at most 10 minutes (Steam retries for as long as it takes).
pub fn net_retry_after(n: u32) -> u64 {
    (15u64 << n.saturating_sub(1).min(6)).min(600)
}

#[derive(Default)]
pub struct Queue {
    pub jobs: Vec<Job>,
    next_id: u64,
    /// Steam's "Allow downloads during gameplay" (global setting and the running games' own choice) says
    /// no while a game runs: nothing that downloads starts, and what was running went back to `queued`
    /// (not `paused`: the person's own pauses are never touched, so letting go can't undo them).
    hold: bool,
    /// The person pressed Resume / Download now while held: downloads run anyway until the set of
    /// running games changes.
    released: bool,
    /// The running games the hold was worked out for.
    hold_key: String,
}

/// A job that downloads (what Steam's "allow downloads during gameplay" is about); moves, uninstalls
/// and the like are disk work.
fn is_download(j: &Job) -> bool {
    matches!(j.kind.as_str(), "install" | "update" | "repair")
}

impl Queue {
    /// True while downloads are held back for a running game.
    pub fn gate(&self) -> bool {
        self.hold && !self.released
    }

    /// A game started or stopped (or a setting changed): `blocked` = a running game doesn't allow
    /// downloads, `key` names the running set. Returns the processes of the downloads that were
    /// running, which go back to `queued` and have to be stopped by the caller.
    pub fn set_gameplay(&mut self, blocked: bool, key: &str) -> Vec<u32> {
        if key != self.hold_key {
            self.hold_key = key.to_string();
            self.released = false;
        }
        self.hold = blocked;
        let mut pids = Vec::new();
        if self.gate() {
            for j in self.jobs.iter_mut().filter(|j| is_download(j) && j.state == "running") {
                j.state = "queued".into();
                j.net_bps = 0;
                j.disk_bps = 0;
                pids.extend(j.pid.take());
            }
        }
        pids
    }

    /// The person asked for the downloads anyway. True when that lifted a hold.
    pub fn release_hold(&mut self) -> bool {
        let was = self.gate();
        if self.hold {
            self.released = true;
        }
        was
    }

    /// The next job the worker may start: the first queued one, skipping downloads while held.
    pub fn next_to_start(&self) -> Option<u64> {
        if self.jobs.iter().any(|j| j.state == "running") {
            return None;
        }
        let gate = self.gate();
        self.jobs.iter().find(|j| j.state == "queued" && !(gate && is_download(j))).map(|j| j.id)
    }

    pub fn add(&mut self, mut job: Job) -> u64 {
        self.next_id += 1;
        job.id = self.next_id;
        // Replace a finished/failed job for the same game.
        self.jobs.retain(|j| !(j.app_name == job.app_name && (j.state == "done" || j.state == "error")));
        // Another change of install components: a waiting one takes the new set; while one runs, the
        // new set waits as a second job after it (a removal made right after another was dropped;
        // second-PC tester, 2026-12-11).
        if job.install_tags.is_some() {
            let same: Vec<usize> = (0..self.jobs.len()).filter(|&i| self.jobs[i].app_name == job.app_name && self.jobs[i].kind == job.kind).collect();
            if let Some(&i) = same.iter().find(|&&i| self.jobs[i].state != "running") {
                let e = &mut self.jobs[i];
                e.install_tags = job.install_tags.clone();
                // still waiting for the update window unless the new change starts it
                e.state = if e.state == "scheduled" && job.state == "scheduled" { "scheduled".into() } else { "queued".into() };
                return e.id;
            }
            if let Some(&i) = same.first() {
                if self.jobs[i].install_tags == job.install_tags {
                    return self.jobs[i].id;
                }
                let id = job.id;
                self.jobs.push(job);
                return id;
            }
        }
        if let Some(existing) = self.jobs.iter_mut().find(|j| j.app_name == job.app_name && j.kind == job.kind) {
            if existing.state == "paused" {
                existing.state = "queued".into();
            }
            return existing.id;
        }
        let id = job.id;
        self.jobs.push(job);
        id
    }
}

pub fn new_job(app_name: &str, title: &str, app_id: u64, account: &str, kind: &str, base_path: Option<String>) -> Job {
    Job {
        id: 0,
        app_name: app_name.into(),
        title: title.into(),
        app_id,
        account: account.into(),
        kind: kind.into(),
        state: "queued".into(),
        base_path,
        move_from: None,
        addon: false,
        total_bytes: 0,
        downloaded_bytes: 0,
        written_bytes: 0,
        net_bps: 0,
        peak_net_bps: 0,
        disk_bps: 0,
        eta_secs: 0,
        percent: 0.0,
        error: None,
        error_id: None,
        error_params: None,
        added_at: crate::accounts::now(),
        started_at: 0,
        finished_at: 0,
        lan_peer: None,
        lan_bytes: 0,
        from_version: None,
        phase: String::new(),
        waits_for_other: false,
        later: Vec::new(),
        addons_started: false,
        check_all: false,
        pid: None,
        install_tags: None,
        error_code: 0,
        space_needed: 0,
        space_dir: None,
        net_retries: 0,
        retry_at: 0,
        net_progress: 0,
        launch_when_complete: false,
    }
}

/// True while a download, update or repair is running (background lookups wait for it).
pub fn busy(state: &State) -> bool {
    state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().any(|j| j.state == "running")
}

pub fn snapshot(state: &State) -> Value {
    let q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
    // `hold`: queued downloads are waiting for a running game to close (Steam's Downloads shows them paused)
    match crate::shared::theirs(q.jobs.iter().any(|j| j.state == "running")) {
        // someone else's download on this PC, which this library gets a copy of
        Some(other) => json!({ "jobs": q.jobs.iter().chain([&other]).collect::<Vec<_>>(), "hold": q.gate() }),
        None => json!({ "jobs": q.jobs, "hold": q.gate() }),
    }
}

/// Tells Steam's Downloads page and saves the finished list (Completed).
pub(crate) fn publish(state: &State) {
    state.emit("downloads.state", snapshot(state));
    save_history(state);
}

/// A progress tick (about twice a second during a download): tells the page, and leaves the finished
/// list alone, which only a job finishing, failing or changing state can change: `publish` does that
/// (performance review 2026-12-15 #3: each tick cloned and serialised the finished jobs for nothing).
pub(crate) fn publish_progress(state: &State) {
    state.emit("downloads.state", snapshot(state));
}

/// Finished and failed downloads stay in Steam's Downloads page (Completed) until the person
/// clears them, across epicd restarts, like Steam's own: kept in datadownloads.json.
const HISTORY_MAX: usize = 50;
fn history_file(state: &State) -> std::path::PathBuf {
    state.data_dir.join("downloads.json")
}
fn save_history(state: &State) {
    let done: Vec<Job> = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().filter(|j| j.state == "done" || j.state == "error").cloned().collect();
    let keep = &done[done.len().saturating_sub(HISTORY_MAX)..];
    if let Ok(t) = serde_json::to_string(keep) {
        // Written only when the finished list changed: this runs at every progress tick (about twice a
        // second for a whole download), each time with a sync to disk (review 2026-12-15 nit).
        static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if *last != t && crate::sys::write_atomic(history_file(state), &t).is_ok() {
            *last = t;
        }
    }
}
fn load_history(state: &State) {
    let Some(list) = std::fs::read_to_string(history_file(state)).ok().and_then(|t| serde_json::from_str::<Vec<Job>>(&t).ok()) else { return };
    let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
    for mut j in list {
        if q.jobs.iter().any(|x| x.app_name == j.app_name) {
            continue;
        }
        q.next_id += 1;
        j.id = q.next_id;
        q.jobs.push(j);
    }
}

/// Starts the queue worker (once).
pub fn start_worker(state: Arc<State>) {
    load_history(&state);
    crate::space::clean_up(&state);
    let mut last_space_check = std::time::Instant::now();
    std::thread::spawn(move || loop {
        if last_space_check.elapsed() >= Duration::from_secs(10) {
            last_space_check = std::time::Instant::now();
            retry_when_room(&state);
            retry_when_due(&state);
        }
        let next = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).next_to_start();
        match next {
            Some(id) => run_job(&state, id),
            None => std::thread::sleep(Duration::from_millis(500)),
        }
    });
}

pub(crate) fn with_job<R>(state: &State, id: u64, f: impl FnOnce(&mut Job) -> R) -> Option<R> {
    state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter_mut().find(|j| j.id == id).map(f)
}

fn run_job(state: &Arc<State>, id: u64) {
    let first_run = with_job(state, id, |j| j.started_at == 0).unwrap_or(false);
    let Some(job) = with_job(state, id, |j| {
        j.state = "running".into();
        j.clear_error();
        j.error_code = 0;
        j.space_needed = 0;
        if j.started_at == 0 {
            j.started_at = crate::accounts::now();
        }
        j.clone()
    }) else {
        return;
    };
    publish(state);
    log(&format!("job {} {} {} started", job.id, job.kind, job.app_name));
    if job.kind != "verify" {
        crate::libscan::drop_file_list(state, &job.app_name);
    }

    let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&job.account);
    // Programs of their own that are only registered with the game never come down with it (addons.rs).
    let not_now = if matches!(job.kind.as_str(), "update" | "repair") { crate::addons::settle(state, &cfg, &job.app_name) } else { Vec::new() };
    let installed = crate::rpc::read_library(state)["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(job.app_name.as_str()))).map(|g| g["installed"].clone()).unwrap_or(Value::Null);
    if job.kind == "update" {
        let from = installed["version"].as_str().map(str::to_string);
        with_job(state, id, |j| j.from_version = from);
    }
    // Where its space is checked and held (space.rs): the folder that holds the game's folder.
    let space_dir = match job.kind.as_str() {
        "install" => job.base_path.clone(),
        "update" | "repair" => installed["path"].as_str().and_then(|p| std::path::Path::new(p).parent()).map(|p| p.to_string_lossy().into_owned()),
        _ => None,
    };
    with_job(state, id, |j| j.space_dir = space_dir);
    // Files an earlier job finished (one that failed or was stopped for good) were never checked: this
    // one's check reads all of them, not only what it writes itself (2027-01-01, an install that went on
    // after legendary had crashed in the middle). Kept for this job's own retries.
    if first_run && job.kind == "install" && crate::lan::resume_file(&cfg, &job.app_name).exists() {
        with_job(state, id, |j| j.check_all = true);
        log(&format!("job {id}: goes on from an earlier install; all its files are checked at the end"));
    }
    // Someone else on this PC downloads the same game: its copy is waited for (shared.rs). Not once this
    // PC has begun the download itself.
    let changes = (job.kind == "install" || job.kind == "update") && job.install_tags.is_none();
    if changes && !crate::lan::resume_file(&cfg, &job.app_name).exists() {
        let epic = job.base_path.as_deref().filter(|_| job.kind == "install").map(std::path::Path::new);
        if epic.is_some() || job.kind == "update" {
            crate::shared::wait(state, id, &job.app_name, epic);
            if with_job(state, id, |j| j.state != "running").unwrap_or(true) {
                publish(state);
                return; // paused or removed while waiting
            }
        }
    }
    // The build is on this PC already. (Not for an install whose game was put in the library meanwhile, or
    // was there: that is taken over below.)
    let there = job.kind == "install" && !crate::lan::resume_file(&cfg, &job.app_name).exists() && job.base_path.as_deref().is_some_and(|b| crate::libscan::existing_install(std::path::Path::new(b), &job.app_name, &cfg).is_some());
    let staged = changes && !there && crate::lan::take_from_stage(state, id, &job.app_name, &cfg, job.kind == "update", job.base_path.as_deref());
    // Steam's local network game transfer: the files other PCs here have of the build are copied
    // first and legendary downloads only the rest (lan.rs), for installs and updates alike.
    if changes {
        if !staged {
            crate::lan::transfer(state, id, &job.app_name, &cfg, job.kind == "update", job.base_path.as_deref());
        }
        if with_job(state, id, |j| j.state != "running").unwrap_or(true) {
            publish(state);
            return; // paused or removed while copying
        }
    }
    // Steam's Verify checks every file: a leftover resume list would make legendary skip them all
    // unchecked ("Skipping 101 files based on resume data", 2026-12-09, after a LAN install).
    if job.kind == "repair" || job.kind == "verify" {
        let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &job.app_name));
    }
    // Files copied from the local network (or a paused download) are in legendary's resume file:
    // legendary continues from it instead of taking the folder over.
    let resuming = crate::lan::resume_file(&cfg, &job.app_name).exists();
    let mut args: Vec<String> = vec!["-y".into()];
    if matches!(job.kind.as_str(), "repair" | "verify") || (job.kind == "update" && job.install_tags.is_none() && needs_verification(&cfg, &job.app_name)) {
        crate::sdl::note_parts(state, &cfg, &job.app_name);
    }
    // For a move between drives: the old folder, deleted once legendary has the new one.
    let mut remove_after: Option<std::path::PathBuf> = None;
    // An install that took over files already in the library (imported, then repaired).
    let took_over = std::cell::Cell::new(false);
    // An install: its add-ons follow the game.
    let mut addons_follow = false;
    match job.kind.as_str() {
        // Install components chosen in Steam's DLC list (sdl.rs): legendary installs exactly these
        // tags; files of new tags download (it adds missing files on its own), files of tags left
        // out are deleted.
        "update" if job.install_tags.is_some() => {
            let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &job.app_name));
            args.extend(["install".into(), job.app_name.clone(), "--skip-dlcs".into()]);
            for t in job.install_tags.clone().unwrap_or_default() {
                args.push(format!("--install-tag={t}"));
            }
        }
        // The game's files are already in that library (Steam's "discovering existing files"): take
        // them over and repair, so only missing or changed files download.
        "install" if !resuming && job.base_path.as_deref().and_then(|b| crate::libscan::existing_install(std::path::Path::new(b), &job.app_name, &cfg)).is_some_and(|dir| {
            let ok = crate::addons::import(state, &cfg, &job.app_name, &dir).map(|o| o.ok).unwrap_or(false);
            log(&format!("job {}: existing files in {} {}", job.id, dir.display(), if ok { "taken over; repairing" } else { "couldn't be taken over; installing" }));
            took_over.set(ok);
            if ok {
                crate::sdl::note_parts(state, &cfg, &job.app_name);
            }
            ok
        }) => {
            args.extend(["install".into(), job.app_name.clone(), "--repair".into(), "--skip-sdl".into()]);
        }
        "install" | "update" => {
            args.extend(["install".into(), job.app_name.clone(), "--skip-sdl".into()]);
            // An install brings its add-ons along (below). An update neither: legendary's --with-dlcs with
            // --update-only stops at the first add-on that isn't installed ("Update requested for …,
            // but app not installed!", Fortnite 2026-12-09); the installed ones get their own update
            // jobs once the game's is done (below).
            // An install's add-ons are always handled here, after the game (addons.rs): legendary downloads
            // the ones whose files the game already brought once more, and programs of their own.
            args.push("--skip-dlcs".into());
            if job.kind == "install" {
                addons_follow = true;
                plan_addons(state, id, &cfg, &job.app_name);
            }
            if job.kind == "update" {
                args.push("--update-only".into());
                // A game legendary marks "needs verification" (every import does) is repaired
                // instead of updated: without this the old build was verified, nothing installed and
                // the job ended "done", so Fortnite kept asking for its update (2026-12-09). Only
                // then: with it legendary hashes the whole installed game before downloading and
                // keeps its progress in `.repair`, which the check while downloading (prehash.rs)
                // doesn't follow, so every update re-read the game twice (user, 2026-12-15: "it still
                // validates after updating").
                if needs_verification(&cfg, &job.app_name) {
                    args.push("--repair-and-update".into());
                }
            }
            if let Some(base) = &job.base_path {
                args.extend(["--base-path".into(), base.clone()]);
            }
        }
        // (--skip-sdl: legendary never asks for a game's parts on its console)
        "repair" => args.extend(["install".into(), job.app_name.clone(), "--repair".into(), "--skip-sdl".into()]),
        "verify" => args.extend(["verify".into(), job.app_name.clone()]),
        "uninstall" => {
            // Steam shows its own uninstalls with a progress bar ("Uninstalling", status 2 with a
            // percent). legendary prints no progress, so epicd deletes the files itself, counting
            // bytes, and then legendary only forgets the game (--keep-files).
            if let Some(dir) = job.move_from.clone().map(std::path::PathBuf::from).filter(|d| d.is_dir()) {
                if let Err(e) = delete_dir(state, id, &dir, job.total_bytes.max(1)) {
                    log(&format!("job {id}: couldn't delete {}: {e}", dir.display()));
                    with_job(state, id, |j| (j.state = "error".into(), j.set_error(&crate::msg::err("deleteFailed", json!({ "reason": e.to_string() }), format!("couldn't delete the game's files: {e}")))));
                    publish(state);
                    crate::rpc::refresh_library_async(state.clone());
                    return;
                }
            }
            // A kept install of a removed account (orphans.rs): no legendary knows it, the files were all.
            if job.account.is_empty() {
                crate::orphans::forget(&state.data_dir, &job.app_name);
                with_job(state, id, |j| {
                    j.pid = None;
                    j.finished_at = crate::accounts::now();
                    j.state = "done".into();
                    j.percent = 100.0;
                });
                log(&format!("job {id} finished: done (kept install removed)"));
                publish(state);
                crate::rpc::refresh_library_async(state.clone());
                return;
            }
            // a download stopped by this uninstall (drop_for_uninstall) left legendary's list of
            // finished files: they're gone now, a later install must not skip them
            let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &job.app_name));
            let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &job.app_name).with_extension("repair"));
            args.extend(["uninstall".into(), job.app_name.clone(), "--skip-uninstaller".into()]);
            // an add-on in its base game's folder: legendary deletes only its own files
            if !job.addon {
                args.push("--keep-files".into());
            }
        }
        "move" => {
            let (Some(base), Some(from)) = (job.base_path.clone(), job.move_from.clone()) else {
                with_job(state, id, |j| (j.state = "error".into(), j.error = Some("no source or destination for move".into())));
                publish(state);
                return;
            };
            let src = std::path::PathBuf::from(&from);
            let dest = std::path::Path::new(&base).join(src.file_name().unwrap_or_default());
            let drive = |p: &std::path::Path| p.to_string_lossy().get(..2).map(|d| d.to_ascii_lowercase());
            args.extend(["move".into(), job.app_name.clone(), base.clone()]);
            if drive(&src) != drive(&dest) {
                // legendary moves only within a drive: copy here (with progress), then tell it.
                // copy_dir removes a half copy itself, and never a folder that was there before the
                // job (review 2026-12-15 B1: a failed move deleted the folder it collided with).
                if let Err(e) = copy_dir(state, id, &src, &dest, job.total_bytes.max(1)) {
                    with_job(state, id, |j| (j.state = "error".into(), j.set_error(&crate::msg::err("copyFailed", json!({ "reason": e.to_string() }), format!("couldn't copy the game: {e}")))));
                    publish(state);
                    return;
                }
                args.push("--skip-move".into());
                remove_after = Some(src);
            } else {
                let _ = std::fs::create_dir_all(&base);
            }
        }
        other => {
            with_job(state, id, |j| (j.state = "error".into(), j.error = Some(format!("unknown job kind {other}"))));
            publish(state);
            return;
        }
    }

    // An add-on still marked "needs verification" (imported by an earlier weener) is checked before
    // the game's update, against its own installed build: checked after, as a repair-and-update, it
    // read the files it shares with the game against its old build, found the game's new copies
    // "damaged" and downloaded them again (Fortnite's LEGO add-on, 8.4 GB). Checked first, it is then
    // patched like any add-on and skips what the game's update already wrote (lan::skip_shared_with_game).
    if job.kind == "update" && job.install_tags.is_none() {
        let (dlcs, _) = installed_addons(state, &job.app_name, &cfg);
        for addon in dlcs.into_iter().filter(|a| needs_verification(&cfg, a) && !not_now.contains(a)) {
            log(&format!("job {id}: add-on {addon} of {} imported unchecked; checking it first", job.app_name));
            let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &addon));
            let a: Vec<String> = ["-y", "install", addon.as_str(), "--repair"].iter().map(|x| x.to_string()).collect();
            let ok = run_legendary(state, id, &a, &cfg, (0, 0)).map(|r| r.exit_ok).unwrap_or(false);
            if !with_job(state, id, |j| j.state == "running").unwrap_or(false) {
                publish(state);
                return; // paused or removed while checking
            }
            if ok {
                mark_checked(&cfg, &addon);
            } else {
                // its update below repairs it then (repair-and-update), as before
                log(&format!("job {id}: add-on {addon}: check failed; repaired with its update"));
            }
        }
        with_job(state, id, |j| (j.downloaded_bytes = j.lan_bytes, j.total_bytes = j.lan_bytes, j.percent = 0.0, j.phase.clear()));
    }
    // Each file legendary finishes is hashed right away, while the download goes on, so Validating
    // at the end only reads what's left (prehash.rs).
    let pre = (job.kind == "install" || job.kind == "update").then(|| crate::prehash::PreHash::start(&cfg, job.base_path.clone()));
    struct StopPre(Option<std::sync::Arc<crate::prehash::PreHash>>);
    impl Drop for StopPre {
        fn drop(&mut self) {
            if let Some(p) = &self.0 {
                p.stop();
            }
        }
    }
    let _stop_pre = StopPre(pre.clone());
    let mut run = match run_legendary(state, id, &args, &cfg, with_job(state, id, |j| (j.lan_bytes, j.lan_bytes)).unwrap_or((0, 0))) {
        Ok(r) => r,
        Err(e) => {
            with_job(state, id, |j| (j.state = "error".into(), j.set_error(&e)));
            publish(state);
            return;
        }
    };
    // A game's update is one download with its installed add-ons (DLC, Unreal Editor for Fortnite),
    // like a Steam game's update with its DLC (user, 2026-12-09: "show in one download like a steam
    // game"): each add-on runs after the game in the same job; bytes keep counting up.
    let mut written_apps = vec![job.app_name.clone()];
    let (content, programs) = if addons_follow && run.exit_ok { crate::addons::owned(&cfg, &job.app_name) } else { Default::default() };
    if !programs.is_empty() {
        log(&format!("job {id}: not installed along with {}: {}", job.app_name, programs.join(", ")));
    }
    with_job(state, id, |j| j.addons_started = true);
    for addon in content {
        if !run.exit_ok || !with_job(state, id, |j| j.state == "running").unwrap_or(false) {
            break;
        }
        with_job(state, id, |j| j.later.retain(|(a, _)| *a != addon));
        // Everything it brings came with the game: only registered (the game's files are checked below).
        if crate::lan::all_in_game(state, &cfg, &job.app_name, &addon) {
            let dir = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v[&job.app_name]["install_path"].as_str().map(std::path::PathBuf::from)).unwrap_or_default();
            match crate::addons::register(state, &cfg, &addon, &dir) {
                Ok(()) => {
                    mark_checked(&cfg, &addon);
                    log(&format!("job {id}: add-on {addon} came with the game; nothing to download"));
                }
                Err(e) => log(&format!("job {id}: add-on {addon} not registered: {e}")),
            }
            continue;
        }
        let base = with_job(state, id, |j| (j.downloaded_bytes.max(j.total_bytes), j.total_bytes.max(j.downloaded_bytes))).unwrap_or((0, 0));
        log(&format!("job {id}: installing add-on {addon} of {}", job.app_name));
        crate::lan::skip_shared_with_game(state, &cfg, &job.app_name, &addon);
        let a: Vec<String> = ["-y", "install", addon.as_str(), "--skip-sdl", "--skip-dlcs"].iter().map(|x| x.to_string()).collect();
        match run_legendary(state, id, &a, &cfg, base) {
            Ok(r) => run = Run { tail: r.tail, last_err: r.last_err, exit_ok: r.exit_ok, code: r.code },
            Err(e) => run = Run { tail: Default::default(), last_err: e, exit_ok: false, code: None },
        }
        written_apps.push(addon);
    }
    if job.kind == "update" && job.install_tags.is_none() && run.exit_ok && with_job(state, id, |j| j.state == "running").unwrap_or(false) {
        let (mut dlcs, mut standalone) = installed_addons(state, &job.app_name, &cfg);
        dlcs.retain(|a| !not_now.contains(a));
        standalone.retain(|(a, _, _)| !not_now.contains(a));
        written_apps.extend(dlcs.iter().cloned());
        // An add-on with its own library entry (Unreal Editor for Fortnite) is its own app: its own
        // update, on its own row (user, 2026-12-09: "uefn should be separate").
        for (app, app_id, title) in standalone {
            state.jobs.lock().unwrap_or_else(|e| e.into_inner()).add(new_job(&app, &title, app_id, &job.account, "update", None));
            log(&format!("job {id}: {app} queued for its own update"));
        }
        for addon in dlcs {
            let base = with_job(state, id, |j| (j.downloaded_bytes.max(j.total_bytes), j.total_bytes.max(j.downloaded_bytes))).unwrap_or((0, 0));
            log(&format!("job {id}: updating add-on {addon} of {}", job.app_name));
            let mut a: Vec<String> = ["-y", "install", addon.as_str(), "--skip-sdl", "--skip-dlcs", "--update-only"].iter().map(|x| x.to_string()).collect();
            if needs_verification(&cfg, &addon) {
                a.push("--repair-and-update".into());
            } else {
                crate::lan::skip_shared_with_game(state, &cfg, &job.app_name, &addon);
            }
            match run_legendary(state, id, &a, &cfg, base) {
                Ok(r) => run = Run { tail: r.tail, last_err: r.last_err, exit_ok: r.exit_ok, code: r.code },
                Err(e) => run = Run { tail: Default::default(), last_err: e, exit_ok: false, code: None },
            }
            if !run.exit_ok || !with_job(state, id, |j| j.state == "running").unwrap_or(false) {
                break;
            }
        }
    }
    // A check of the game's files (Steam's Verify, the check after an import, an install that took
    // over files already there) also checks its add-ons that were imported with it unchecked, in the
    // same entry, like a Steam game's DLC.
    if (job.kind == "repair" || took_over.get()) && run.exit_ok && with_job(state, id, |j| j.state == "running").unwrap_or(false) {
        for addon in unverified_addons(state, &job.app_name, &cfg).into_iter().filter(|a| !not_now.contains(a)) {
            let base = with_job(state, id, |j| (j.downloaded_bytes.max(j.total_bytes), j.total_bytes.max(j.downloaded_bytes))).unwrap_or((0, 0));
            log(&format!("job {id}: checking add-on {addon} of {}", job.app_name));
            let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, &addon));
            let a: Vec<String> = ["-y", "install", addon.as_str(), "--repair"].iter().map(|x| x.to_string()).collect();
            match run_legendary(state, id, &a, &cfg, base) {
                Ok(r) => run = Run { tail: r.tail, last_err: r.last_err, exit_ok: r.exit_ok, code: r.code },
                Err(e) => run = Run { tail: Default::default(), last_err: e, exit_ok: false, code: None },
            }
            written_apps.push(addon);
            if !run.exit_ok || !with_job(state, id, |j| j.state == "running").unwrap_or(false) {
                break;
            }
        }
    }
    // Like Steam, what was written is checked before the game counts as installed or updated
    // (Validating); damaged files are downloaded again (a repair) in the same entry.
    if (job.kind == "install" || job.kind == "update") && run.exit_ok && with_job(state, id, |j| j.state == "running").unwrap_or(false) {
        let since = with_job(state, id, |j| if j.check_all { 0 } else { j.started_at }).unwrap_or(0);
        for app in &written_apps {
            match crate::lan::check_written(state, id, &cfg, app, since, pre.as_deref()) {
                Ok(bad) if bad.is_empty() => log(&format!("job {id}: {app}: written files checked")),
                Ok(bad) => {
                    log(&format!("job {id}: {app}: {} damaged file(s) ({}…); repairing", bad.len(), bad.iter().take(3).cloned().collect::<Vec<_>>().join(", ")));
                    let a: Vec<String> = ["-y", "install", app.as_str(), "--repair", "--skip-sdl"].iter().map(|x| x.to_string()).collect();
                    let base = with_job(state, id, |j| (j.downloaded_bytes, j.total_bytes)).unwrap_or((0, 0));
                    match run_legendary(state, id, &a, &cfg, base) {
                        Ok(r) => run = Run { tail: r.tail, last_err: r.last_err, exit_ok: r.exit_ok, code: r.code },
                        Err(e) => run = Run { tail: Default::default(), last_err: e, exit_ok: false, code: None },
                    }
                    if !run.exit_ok {
                        break;
                    }
                }
                Err(e) if e == "stopped" => break,
                Err(e) => log(&format!("job {id}: {app}: files not checked: {e}")),
            }
        }
    }
    let Run { tail, mut last_err, exit_ok, code } = run;

    // removed from Steam's Downloads (or stopped by an uninstall) while it ran: nothing to record
    if with_job(state, id, |_| ()).is_none() {
        log(&format!("job {id} stopped and removed"));
        publish(state);
        return;
    }
    // paused by the person, or put back in the queue because a running game holds downloads back
    let paused = with_job(state, id, |j| j.state == "paused" || j.state == "queued").unwrap_or(false);
    if paused {
        log(&format!("job {id} paused"));
    } else {
        // legendary exits with 0 even when a move fails ("ERROR: …"): trust its error line.
        let ok = exit_ok && !(job.kind == "move" && !last_err.is_empty());
        if !ok {
            log(&format!("job {id} failed (exit {code:?}); legendary's last lines: {}", tail.iter().cloned().collect::<Vec<_>>().join(" | ")));
            if last_err.is_empty() {
                last_err = tail.back().cloned().unwrap_or_default();
            }
        }
        if ok {
            // A finished install or update leaves no resume list behind (legendary keeps it when it
            // exits early with nothing to download), so nothing later trusts it unchecked.
            if job.kind == "install" || job.kind == "update" || job.kind == "repair" {
                for app in &written_apps {
                    let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, app));
                    // checked (a repair, a repair-and-update, a taken-over install): legendary may
                    // have left its mark (mark_checked)
                    if job.install_tags.is_none() && needs_verification(&cfg, app) && mark_checked(&cfg, app) {
                        log(&format!("job {id}: {app}: files checked; no longer marked for verification"));
                    }
                }
            }
            if let Some(old) = &remove_after {
                if let Err(e) = std::fs::remove_dir_all(old) {
                    log(&format!("move: couldn't remove the old folder {}: {e}", old.display()));
                }
            }
            // The Epic Games Launcher (kept as a fallback) follows the game to its new folder.
            if job.kind == "move" {
                if let (Some(base), Some(from)) = (&job.base_path, &job.move_from) {
                    let src = std::path::PathBuf::from(from);
                    let dest = std::path::Path::new(base).join(src.file_name().unwrap_or_default());
                    crate::egl::repoint(&job.app_name, &src, &dest);
                    crate::thirdparty::repoint(&job.app_name, &src, &dest);
                }
            }
            // (before the job says "done": that is when it's looked for)
            if job.kind != "uninstall" {
                crate::libscan::write_file_list(state, &cfg, &job.app_name);
            }
        }
        with_job(state, id, |j| {
            j.pid = None;
            j.finished_at = crate::accounts::now();
            j.net_bps = 0;
            j.disk_bps = 0;
            if ok {
                j.state = "done".into();
                j.percent = 100.0;
                j.downloaded_bytes = j.downloaded_bytes.max(j.total_bytes);
            } else {
                j.state = "error".into();
                j.error = Some(if last_err.is_empty() { "legendary failed".into() } else { legendary::last_error(&last_err) });
            }
        });
        log(&format!("job {id} finished: {}", if ok { "done" } else { "error" }));
        // A download stopped by the network (no connection, a timeout, a dropped connection) waits and
        // tries again by itself, like Steam ("content servers unreachable"), instead of failing.
        // (Decided from how it ended: its last error, or its very last line. Network words earlier
        // in its output are chunk retries legendary recovered from; a run that then failed for
        // another reason is a real failure.)
        let ending = if last_err.is_empty() { tail.back().cloned().unwrap_or_default() } else { last_err.clone() };
        let net = !ok && matches!(job.kind.as_str(), "install" | "update" | "repair") && legendary::network_error(&ending);
        if net {
            with_job(state, id, |j| {
                // An attempt that got further starts the backoff over (a flaky line that keeps
                // dropping but keeps progressing never waits the full 10 minutes).
                if j.downloaded_bytes > j.net_progress {
                    j.net_retries = 0;
                }
                j.net_progress = j.net_progress.max(j.downloaded_bytes);
                j.net_retries += 1;
                if j.net_retries > MAX_NET_RETRIES {
                    // 20 tries in a row without getting further: a real failure, shown as one.
                    j.set_error(&crate::msg::err("contentServers", json!({}), "Content servers unreachable"));
                    j.error_code = ERR_NO_CONNECTION;
                    log(&format!("job {id}: still no connection after {MAX_NET_RETRIES} tries; stopped"));
                    return;
                }
                let wait = net_retry_after(j.net_retries);
                j.state = "paused".into();
                j.error_code = ERR_NO_CONNECTION;
                j.set_error(&crate::msg::err("contentServersRetry", json!({ "seconds": wait }), format!("Content servers unreachable; trying again in {wait} s")));
                j.retry_at = crate::accounts::now() + wait;
                log(&format!("job {id}: network failure; trying again in {wait} s"));
            });
        } else if ok {
            with_job(state, id, |j| (j.net_retries = 0, j.net_progress = 0));
        }
        // Like Steam: playable the moment the download ends. legendary's local install list is
        // read now (under a second); the full library refresh (Epic calls) follows.
        // Like Steam: playable the moment the job ends; a failed update may still have changed the
        // installed build (Steam kept showing UPDATE until the next library refresh).
        crate::rpc::mark_installs_now(state);
        crate::rpc::refresh_library_async(state.clone());
    }
    publish(state);
}

/// A game's installed add-ons, from its library entry and legendary's install list: its DLC, and
/// those with their own library entry and Steam shortcut (Unreal Editor for Fortnite) as
/// (AppName, Steam app id, title).
fn installed_addons(state: &State, app: &str, cfg: &std::path::Path) -> (Vec<String>, Vec<(String, u64, String)>) {
    let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let shortcuts: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(Value::Null);
    let lib = crate::rpc::read_library(state);
    let Some(game) = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).cloned() else { return (Vec::new(), Vec::new()) };
    let (mut dlcs, mut standalone) = (Vec::new(), Vec::new());
    for d in game["dlcs"].as_array().into_iter().flatten() {
        let Some(a) = d["appName"].as_str() else { continue };
        if !installed[a].is_object() {
            continue;
        }
        let own = lib["games"].as_array().is_some_and(|g| g.iter().any(|x| x["appName"].as_str() == Some(a)));
        match shortcuts[a]["appId"].as_u64().filter(|id| own && *id != 0) {
            Some(id) => standalone.push((a.to_string(), id, d["title"].as_str().unwrap_or(a).to_string())),
            None => dlcs.push(a.to_string()),
        }
    }
    (dlcs, standalone)
}

/// One legendary run's outcome.
struct Run {
    tail: std::collections::VecDeque<String>,
    last_err: String,
    exit_ok: bool,
    code: Option<i32>,
}

/// Runs legendary for a job, turning its progress into the job's. `base`: bytes (downloaded,
/// total) of earlier parts of the same job (a game's update, then its add-ons), added to this run's.
/// What legendary may take of `/dev/shm` (MiB) when its own 2 GB would be more than half of what is free
/// there; None = its default. It took all 2 GB of a container's: Steam's own pages, which need some too,
/// crashed, and its download stood still (2027-01-01).
fn shared_memory_mib(free: u64) -> Option<u64> {
    let free = free >> 20;
    let half = free / 2;
    if free == 0 {
        return None; // couldn't be read
    }
    // (a big game needs several hundred MB; legendary says so and stops when it gets less)
    (half < 2048).then(|| half.max((free * 4 / 5).min(512)).max(64))
}

/// A download with no new byte for this long isn't running any more, whatever legendary says.
const STALLED: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 120 });

/// Ends legendary when a download that has begun brings nothing for `STALLED`: it starts again like
/// after a lost connection. legendary goes on reporting progress when its workers have died.
struct Watch {
    /// (bytes downloaded and written, since when), None while nothing is being downloaded
    last: std::sync::Mutex<Option<(u64, std::time::Instant)>>,
    over: std::sync::atomic::AtomicBool,
    stalled: std::sync::atomic::AtomicBool,
}

impl Watch {
    fn new() -> Arc<Watch> {
        Arc::new(Watch { last: std::sync::Mutex::new(None), over: false.into(), stalled: false.into() })
    }
    fn saw(&self, part: &Job, now: std::time::Instant) {
        let mut l = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = part.downloaded_bytes.saturating_add(part.written_bytes);
        if part.phase == "validating" || part.percent >= 100.0 || part.total_bytes == 0 {
            *l = None;
        } else if l.is_none_or(|(b, _)| b != bytes) {
            *l = Some((bytes, now));
        }
    }
    fn is_stalled(&self, now: std::time::Instant) -> bool {
        self.last.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(_, since)| now.duration_since(since) >= STALLED)
    }
}

fn run_legendary(state: &Arc<State>, id: u64, args: &[String], cfg: &std::path::Path, base: (u64, u64)) -> Result<Run, String> {
    let shm = (cfg!(target_os = "linux") && args.iter().any(|a| a == "install")).then(|| shared_memory_mib(crate::sys::disk_free(std::path::Path::new("/dev/shm")))).flatten();
    let child = crate::sys::hide_window(&mut Command::new(&state.legendary.exe))
        .args(args)
        .args(shm.map(|m| format!("--max-shared-memory={m}")))
        .env("LEGENDARY_CONFIG_PATH", cfg)
        .envs(download_env(state, id, cfg))
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = child.map_err(|e| format!("couldn't start legendary: {e}"))?;
    let pid = child.id();
    let (app, space_dir) = with_job(state, id, |j| {
        j.pid = Some(pid);
        (j.app_name.clone(), j.space_dir.clone())
    })
    .unwrap_or_default();
    // stdout is small for these commands; drained so legendary never blocks on it. Its install
    // check prints its refusals there (" ! Failure: Not enough available disk space! …").
    let failures = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let out_reader = child.stdout.take().map(|out| {
        let failures = failures.clone();
        std::thread::spawn(move || {
            for raw in BufReader::new(out).split(10u8).map_while(Result::ok) {
                let line = String::from_utf8_lossy(&raw).trim().to_string();
                if line.starts_with("! Failure:") {
                    failures.lock().unwrap_or_else(|e| e.into_inner()).push(line.trim_start_matches("! Failure:").trim().to_string());
                }
            }
        })
    });
    // The space legendary still has to write, held while it downloads (space.rs).
    let reserve = space_dir.as_deref().map(|d| crate::space::Reserve::new(state, std::path::Path::new(d), &app));
    let (mut install_size, mut unchanged, mut writing, mut full) = (0u64, 0u64, false, false);
    let mut last_publish = std::time::Instant::now();
    let mut last_err = String::new();
    // The last lines legendary printed, logged when a job fails without an ERROR line.
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut part = new_job("", "", 0, "", "", None);
    let watch = Watch::new();
    {
        let (watch, app) = (watch.clone(), app.clone());
        std::thread::spawn(move || {
            while !watch.over.load(std::sync::atomic::Ordering::SeqCst) {
                if watch.is_stalled(std::time::Instant::now()) {
                    log(&format!("job {id}: {app}: nothing downloaded for {} s ({} connections open); starting legendary again", STALLED.as_secs(), crate::dlproxy::limiter().open()));
                    watch.stalled.store(true, std::sync::atomic::Ordering::SeqCst);
                    kill_tree(pid);
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        // Read every line even if it isn't valid UTF-8 (titles like "LEGO®"): stopping early
        // would leave legendary's output unread.
        for raw in BufReader::new(err).split(10u8).map_while(Result::ok) {
            let line = String::from_utf8_lossy(&raw).trim_end().to_string();
            if tail.len() == 5 {
                tail.pop_front();
            }
            tail.push_back(line.clone());
            if line.contains("ERROR") || line.contains("CRITICAL") {
                last_err = line.clone();
            }
            parse_progress(&mut part, &line);
            watch.saw(&part, std::time::Instant::now());
            if let Some(r) = &reserve {
                crate::space::analysis(&line, &mut install_size, &mut unchanged);
                // only once legendary's own space check has passed (holding space before it would
                // make legendary refuse)
                if !writing && line.contains("= Progress:") {
                    writing = true;
                    r.start(install_size.saturating_sub(unchanged));
                }
                r.written(part.written_bytes);
            }
            // legendary carries on after a failed write; the drive is full: stop it now.
            if !full && crate::space::is_write_full(&line) {
                full = true;
                let left = reserve.as_ref().map(|r| r.still_to_write()).filter(|&n| n > 0).unwrap_or_else(|| part.total_bytes.saturating_sub(part.written_bytes));
                log(&format!("job {id}: the drive filled up during the download ({line}); stopping"));
                out_of_space(state, id, left, crate::msg::err("diskFilled", json!({}), "Not enough free disk space: the drive filled up during the download"));
                kill_tree(pid);
            }
            with_job(state, id, |j| {
                let later: u64 = j.later.iter().map(|(_, n)| n).sum();
                if base == (0, 0) && later == 0 {
                    parse_progress(j, &line);
                } else {
                    j.phase = part.phase.clone();
                    j.total_bytes = base.1 + part.total_bytes + later;
                    j.downloaded_bytes = base.0 + part.downloaded_bytes;
                    j.written_bytes = base.0 + part.written_bytes;
                    j.net_bps = part.net_bps;
                    j.peak_net_bps = j.peak_net_bps.max(part.net_bps);
                    j.disk_bps = part.disk_bps;
                    j.eta_secs = part.eta_secs;
                    j.percent = if j.total_bytes > 0 { (j.downloaded_bytes as f64 * 100.0 / j.total_bytes as f64).min(99.9) } else { part.percent };
                }
            });
            if last_publish.elapsed() >= Duration::from_millis(500) {
                publish_progress(state);
                last_publish = std::time::Instant::now();
            }
        }
    }
    watch.over.store(true, std::sync::atomic::Ordering::SeqCst);
    let status = child.wait();
    if watch.stalled.load(std::sync::atomic::Ordering::SeqCst) {
        last_err = "ERROR: the download stopped: connection timed out".into();
    }
    if let Some(t) = out_reader {
        let _ = t.join();
    }
    drop(reserve);
    let failures = std::mem::take(&mut *failures.lock().unwrap_or_else(|e| e.into_inner()));
    if !failures.is_empty() {
        log(&format!("job {id}: legendary refused: {}", failures.join(" | ")));
        last_err = failures.join("; ");
    }
    if let Some(need) = failures.iter().find_map(|f| crate::space::refusal_need(f)) {
        let detail = failures.iter().find(|f| f.contains("disk space")).map(|f| f.trim_start_matches("Not enough available disk space!").trim().to_string()).unwrap_or_default();
        out_of_space(state, id, need, crate::msg::err("diskSpace", json!({ "detail": detail }), format!("Not enough free disk space ({detail})")));
    }
    Ok(Run { tail, last_err, exit_ok: status.as_ref().map(|s| s.success()).unwrap_or(false), code: status.ok().and_then(|s| s.code()) })
}

/// The drive can't take the rest: Steam's "Not enough free disk space" (EAppUpdateError 12); the
/// job waits, paused, and starts again by itself once the drive has `need` bytes free (or with
/// Steam's Resume). legendary's resume file keeps what was already written.
fn out_of_space(state: &State, id: u64, need: u64, msg: String) {
    with_job(state, id, |j| {
        if j.state == "running" {
            j.state = "paused".into();
            j.set_error(&msg);
            j.error_code = crate::space::ERR_DISK_FULL;
            j.space_needed = need;
            j.net_bps = 0;
            j.disk_bps = 0;
        }
    });
    log(&format!("job {id}: waiting for {} MB of free disk space", need / 1_000_000));
    publish(state);
}

/// Downloads stopped by the network start again when their wait is over (legendary resumes them).
fn retry_when_due(state: &State) {
    let now = crate::accounts::now();
    let mut changed = false;
    for j in state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter_mut() {
        if j.state == "paused" && j.error_code == ERR_NO_CONNECTION && j.retry_at <= now {
            log(&format!("network: trying {} again (attempt {})", j.app_name, j.net_retries + 1));
            j.state = "queued".into();
            j.clear_error();
            j.error_code = 0;
            j.retry_at = 0;
            changed = true;
        }
    }
    if changed {
        publish(state);
    }
}

/// Jobs waiting for disk space start again once their drive has the room.
fn retry_when_room(state: &State) {
    let waiting: Vec<(u64, u64, String, String)> = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().filter(|j| j.state == "paused" && j.error_code == crate::space::ERR_DISK_FULL).filter_map(|j| Some((j.id, j.space_needed, j.space_dir.clone()?, j.app_name.clone()))).collect();
    let mut changed = false;
    for (id, need, dir, app) in waiting {
        let free = crate::space::free(state, std::path::Path::new(&dir));
        if free >= need.saturating_add(crate::space::RETRY_MARGIN) {
            log(&format!("disk space: {app} has room now ({} MB free); starting again", free / 1_000_000));
            with_job(state, id, |j| {
                j.state = "queued".into();
                j.clear_error();
                j.error_code = 0;
                j.space_needed = 0;
            });
            changed = true;
        }
    }
    if changed {
        publish(state);
    }
}

/// Copies a game folder to another drive, updating the job's progress (bytes written).
fn copy_dir(state: &Arc<State>, id: u64, src: &std::path::Path, dest: &std::path::Path, total: u64) -> std::io::Result<()> {
    let mut last = std::time::Instant::now();
    let done = copy_tree(src, dest, &mut |done| {
        if last.elapsed() >= Duration::from_millis(500) {
            with_job(state, id, |j| (j.written_bytes = done, j.downloaded_bytes = done, j.percent = (done as f64 * 100.0 / total as f64).min(99.0)));
            publish_progress(state);
            last = std::time::Instant::now();
        }
    })?;
    with_job(state, id, |j| (j.written_bytes = done, j.downloaded_bytes = done));
    Ok(())
}

/// The copy itself. A destination that already exists is refused and left alone; a copy that fails
/// halfway removes only what this call created (review 2026-12-15 B1: the caller used to delete the
/// folder that was already there). Returns the bytes copied.
fn copy_tree(src: &std::path::Path, dest: &std::path::Path, progress: &mut dyn FnMut(u64)) -> std::io::Result<u64> {
    if dest.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{} already exists", dest.display())));
    }
    let r = copy_tree_into(src, dest, progress);
    if r.is_err() {
        let _ = std::fs::remove_dir_all(dest);
    }
    r
}

fn copy_tree_into(src: &std::path::Path, dest: &std::path::Path, progress: &mut dyn FnMut(u64)) -> std::io::Result<u64> {
    let mut done: u64 = 0;
    let mut stack = vec![(src.to_path_buf(), dest.to_path_buf())];
    while let Some((from, to)) = stack.pop() {
        std::fs::create_dir_all(&to)?;
        for e in std::fs::read_dir(&from)? {
            let e = e?;
            let (f, t) = (e.path(), to.join(e.file_name()));
            if e.file_type()?.is_dir() {
                stack.push((f, t));
            } else {
                done += std::fs::copy(&f, &t)?;
                progress(done);
            }
        }
    }
    Ok(done)
}

/// Deletes a game's folder, updating the job's percent by bytes removed. Refuses a drive root or
/// a folder right under one (a game always sits deeper, e.g. R:gamesFortnite).
fn delete_dir(state: &Arc<State>, id: u64, dir: &std::path::Path, total: u64) -> std::io::Result<()> {
    if !crate::sys::is_game_folder(dir) {
        return Err(std::io::Error::other(format!("{} is not a game folder", dir.display())));
    }
    let mut done: u64 = 0;
    let mut last = std::time::Instant::now();
    let mut dirs = vec![dir.to_path_buf()];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let path = e.path();
            let ft = e.file_type()?;
            if ft.is_dir() && !ft.is_symlink() {
                dirs.push(path.clone());
                stack.push(path);
                continue;
            }
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            if let Err(err) = std::fs::remove_file(&path) {
                // Read-only files (some games ship them): clear the flag and try again.
                let mut perm = std::fs::metadata(&path)?.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perm.set_readonly(false);
                std::fs::set_permissions(&path, perm).map_err(|_| err)?;
                std::fs::remove_file(&path)?;
            }
            done += size;
            if last.elapsed() >= Duration::from_millis(300) {
                with_job(state, id, |j| j.percent = (done as f64 * 100.0 / total as f64).min(99.0));
                publish_progress(state);
                last = std::time::Instant::now();
            }
        }
    }
    // Folders last, deepest first.
    for d in dirs.iter().rev() {
        let _ = std::fs::remove_dir(d);
    }
    Ok(())
}

/// Updates a job from one line of legendary's output.
fn parse_progress(j: &mut Job, line: &str) {
    let num = |s: &str| s.trim().trim_end_matches(',').parse::<f64>().ok();
    if let Some(rest) = after(line, "Download size: ") {
        j.phase.clear(); // checked: now downloading what was missing or damaged
        if let Some(mib) = rest.split_whitespace().next().and_then(num) {
            j.total_bytes = (mib * MIB) as u64;
        }
    }
    if let Some(rest) = after(line, "Progress: ") {
        if let Some(p) = rest.split('%').next().and_then(num) {
            j.percent = p;
        }
        if let Some(eta) = after(rest, "ETA: ") {
            j.eta_secs = hms(eta.trim());
        }
    }
    if let Some(rest) = after(line, "Downloaded: ") {
        if let Some(mib) = rest.split_whitespace().next().and_then(num) {
            j.downloaded_bytes = (mib * MIB) as u64;
        }
        if let Some(w) = after(rest, "Written: ").and_then(|w| w.split_whitespace().next()).and_then(num) {
            j.written_bytes = (w * MIB) as u64;
        }
    }
    if let Some(rest) = after(line, "Download\t- ") {
        if let Some(mibs) = rest.split_whitespace().next().and_then(num) {
            j.net_bps = (mibs * MIB) as u64;
            j.peak_net_bps = j.peak_net_bps.max(j.net_bps);
        }
    }
    if let Some(rest) = after(line, "Disk\t- ") {
        if let Some(mibs) = rest.split_whitespace().next().and_then(num) {
            j.disk_bps = (mibs * MIB) as u64;
        }
    }
    if let Some(rest) = after(line, "Verification progress: ") {
        j.phase = "validating".into();
        if let Some(p) = rest.split('(').nth(1).and_then(|x| x.split('%').next()).and_then(num) {
            j.percent = p;
        }
    }
    // Keep bytes consistent with the percentage when legendary only reports one of them.
    if j.total_bytes > 0 && j.downloaded_bytes == 0 && j.percent > 0.0 {
        j.downloaded_bytes = (j.total_bytes as f64 * j.percent / 100.0) as u64;
    }
}

fn after<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.find(key).map(|i| &s[i + key.len()..])
}

fn hms(s: &str) -> u64 {
    let parts: Vec<u64> = s.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).take(3).filter_map(|x| x.parse().ok()).collect();
    match parts.as_slice() {
        [h, m, sec] => h * 3600 + m * 60 + sec,
        [m, sec] => m * 60 + sec,
        _ => 0,
    }
}

/// Stops a running job (pause) without removing it.
pub fn pause(state: &State, app_id: u64) {
    // app id 0 is "no Steam shortcut yet" on several jobs: never acts on the first of them (review 2026-12-15 R10)
    if app_id == 0 {
        return;
    }
    let pid = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let Some(j) = q.jobs.iter_mut().find(|j| j.app_id == app_id && (j.state == "running" || j.state == "queued")) else { return };
        let pid = if j.state == "running" { j.pid.take() } else { None };
        j.state = "paused".into();
        j.net_bps = 0;
        j.disk_bps = 0;
        pid
    };
    if let Some(pid) = pid {
        kill_tree(pid);
    }
    publish(state);
}

pub fn resume(state: &State, app_id: u64) {
    if app_id == 0 {
        return;
    }
    // (also a DLC change waiting for Steam's update hours: Steam's UPDATE starts it)
    if let Some(j) = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter_mut().find(|j| j.app_id == app_id && (j.state == "paused" || j.state == "error" || j.state == "scheduled")) {
        j.state = "queued".into();
        j.clear_error();
        j.error_code = 0;
        j.space_needed = 0;
    }
    publish(state);
}

/// The environment of a legendary process of a job: downloads go through weener's pacing proxy (Steam's
/// speed limit, dlproxy.rs) unless the dev test proxy (legendary::test_proxy) is set.
fn download_env(state: &State, id: u64, cfg: &std::path::Path) -> Vec<(&'static str, String)> {
    let test = crate::legendary::test_proxy(cfg);
    if !test.is_empty() {
        return test;
    }
    if with_job(state, id, |j| is_download(j)).unwrap_or(false) { crate::dlproxy::env() } else { Vec::new() }
}

/// What Steam's Settings → Downloads say, from the UI (every few seconds, and at once when something
/// changes): `rateKbps` = "Limit download speed" in kbit/s (0 = off) and `suspended` = Downloads'
/// "Suspend Download Limit" (dlproxy.rs paces the downloads to it, live); `blocked` = a running game
/// doesn't allow downloads (its own Background Downloads choice, else "Allow downloads during
/// gameplay") and `key` = which games run: the running download goes back to the queue and nothing
/// starts until the game closes (or the person presses Resume).
pub fn policy(state: &State, p: &Value) {
    let kbps = p["rateKbps"].as_u64().unwrap_or(0).min(100_000_000);
    let bps = if p["suspended"].as_bool() == Some(true) { 0 } else { kbps * 125 };
    if crate::dlproxy::limiter().set_rate(bps) {
        log(&if bps == 0 { "download limit: off".to_string() } else { format!("download limit: {} KB/s", bps / 1000) });
    }
    let blocked = p["blocked"].as_bool() == Some(true);
    let key = p["key"].as_str().unwrap_or("");
    let (before, after, pids) = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let before = q.gate();
        let pids = q.set_gameplay(blocked, key);
        (before, q.gate(), pids)
    };
    for pid in pids {
        kill_tree(pid);
    }
    if before != after {
        log(&if after { "downloads held back while a game runs".to_string() } else { "downloads may run again".to_string() });
        publish(state);
    }
}

/// Steam's Resume / "Download now" while downloads are held for a running game: they run anyway.
pub fn release_hold(state: &State) {
    let lifted = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).release_hold();
    if lifted {
        log("downloads held back for a running game were released by the person");
        publish(state);
    }
}

/// Steam's "Launch when Complete" (`Downloads.SetLaunchOnUpdateComplete(appid | 0)`): one game at a
/// time, 0 clears. True when a job of this game took it.
pub fn launch_when_complete(state: &State, app_id: u64) -> bool {
    let taken = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let target = (app_id != 0).then(|| q.jobs.iter().position(|j| j.app_id == app_id && matches!(j.kind.as_str(), "install" | "update") && j.state != "done" && j.state != "error")).flatten();
        if app_id != 0 && target.is_none() {
            return false;
        }
        for j in q.jobs.iter_mut() {
            j.launch_when_complete = false;
        }
        if let Some(i) = target {
            q.jobs[i].launch_when_complete = true;
        }
        target.is_some()
    };
    publish(state);
    app_id == 0 || taken
}

pub fn remove(state: &State, app_id: u64) {
    if app_id == 0 {
        return;
    }
    let pid = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let pid = q.jobs.iter_mut().find(|j| j.app_id == app_id && j.state == "running").and_then(|j| {
            j.state = "paused".into(); // so the runner doesn't record it as failed
            j.pid.take()
        });
        q.jobs.retain(|j| j.app_id != app_id);
        pid
    };
    if let Some(pid) = pid {
        kill_tree(pid);
    }
    publish(state);
}

/// Uninstalling a game stops what its other jobs were doing first, as Steam's uninstall does
/// with a running update: the download (or one waiting for disk space) is dropped at once instead
/// of finishing before the uninstall, and nothing starts it again afterwards.
pub fn drop_for_uninstall(state: &State, app_name: &str) {
    let pids: Vec<u32> = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut pids = Vec::new();
        for j in q.jobs.iter_mut().filter(|j| j.app_name == app_name && j.kind != "uninstall" && j.state != "done" && j.state != "error") {
            if j.state == "running" {
                pids.extend(j.pid.take());
            }
            j.state = "paused".into(); // so its runner doesn't record it as failed
        }
        q.jobs.retain(|j| !(j.app_name == app_name && j.kind != "uninstall" && j.state == "paused"));
        pids
    };
    for pid in pids {
        kill_tree(pid);
    }
}

/// An account being removed: its jobs that haven't finished stop and go (their folder is deleted).
pub fn drop_for_account(state: &State, account: &str) {
    if account.is_empty() {
        return;
    }
    let pids: Vec<u32> = {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut pids = Vec::new();
        for j in q.jobs.iter_mut().filter(|j| j.account == account && j.state != "done" && j.state != "error") {
            if j.state == "running" {
                pids.extend(j.pid.take());
            }
            j.state = "paused".into(); // so its runner doesn't record it as failed
        }
        q.jobs.retain(|j| !(j.account == account && j.state == "paused"));
        pids
    };
    for pid in pids {
        kill_tree(pid);
    }
    publish(state);
}

/// Moves a queued job by `delta` places (negative = towards the front).
pub fn move_by(state: &State, app_id: u64, delta: i64) {
    if app_id == 0 {
        return;
    }
    {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = q.jobs.iter().position(|j| j.app_id == app_id) {
            let to = (i as i64 + delta).clamp(0, q.jobs.len() as i64 - 1) as usize;
            let j = q.jobs.remove(i);
            q.jobs.insert(to, j);
        }
    }
    publish(state);
}

fn kill_tree(pid: u32) {
    // legendary is a PyInstaller program (a bootstrap process plus Python): stop both.
    crate::sys::kill_tree(pid);
}

/// A game legendary has just imported (the Epic Games Launcher's install, a game found in a library
/// folder, a kept install registered again): legendary records Epic's current build whatever is on
/// disk, after checking only that most files exist, and marks it "needs verification". Like Steam
/// with the games it finds in a library folder, its files are checked now, in the background
/// (Validating in Downloads), and damaged or outdated files download again; its add-ons are checked
/// in the same job (user, 2026-12-20: "i think when you import the game and it does an update it kind
/// of breaks, also, when importing does it verify the files?"; a friend's Fortnite showed
/// "UE::IoStore::SignatureError … Pak is invalid"). Afterwards its updates are plain patches.
pub fn check_import(state: &Arc<State>, account: &str, app: &str) {
    let lib = crate::rpc::read_library(state);
    let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).cloned().unwrap_or(Value::Null);
    let title = game["title"].as_str().unwrap_or(app).to_string();
    let app_id = crate::rpc::app_id_of(state, app);
    {
        let mut q = state.jobs.lock().unwrap_or_else(|e| e.into_inner());
        // An install or update waiting or running for it checks the files itself (repair-and-update).
        if q.jobs.iter().any(|j| j.app_name == app && matches!(j.kind.as_str(), "install" | "update" | "repair") && matches!(j.state.as_str(), "queued" | "running" | "paused" | "scheduled")) {
            return;
        }
        q.add(new_job(app, &title, app_id, account, "repair", None));
    }
    log(&format!("{app}: imported; its files are checked (Validating)"));
    publish(state);
}

/// Installs an earlier weener imported without checking them (legendary's "needs verification"
/// mark, its own or an add-on's), checked once a minute after start, when Steam's game list is up
/// and a running game holds downloads back. An install another account has checked (the same
/// folder and build) is trusted.
pub fn check_unverified(state: Arc<State>) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let accounts: Vec<(String, std::path::PathBuf)> = {
            let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
            a.list.iter().map(|x| (x.id.clone(), a.config_dir(&x.id))).collect()
        };
        let read = |cfg: &std::path::Path| std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        // Programs only registered with their game are settled first (addons.rs), while no job runs.
        let mut not_now: Vec<(usize, String)> = Vec::new();
        for (i, (_, cfg)) in accounts.iter().enumerate() {
            let before = read(cfg);
            let games: std::collections::BTreeSet<String> = before.as_object().into_iter().flat_map(|m| m.iter().filter(|(_, r)| r["is_dlc"] == json!(true) && r["needs_verification"] == json!(true)).map(|(a, _)| unverified_base(m, a))).collect();
            for g in games {
                while busy(&state) {
                    std::thread::sleep(Duration::from_secs(5));
                }
                not_now.extend(crate::addons::settle(&state, cfg, &g).into_iter().map(|a| (i, a)));
            }
            if read(cfg) != before {
                crate::rpc::refresh_library_async(state.clone());
            }
        }
        let lists: Vec<Value> = accounts.iter().map(|(_, cfg)| read(cfg)).collect();
        // The same install in two accounts: both know which parts of it are there.
        for (i, list) in lists.iter().enumerate() {
            for (app, rec) in list.as_object().into_iter().flatten().filter(|(_, r)| r["is_dlc"] != json!(true)) {
                for (k, _) in lists.iter().enumerate().filter(|(k, other)| *k != i && same_checked_install(rec, &other[app.as_str()])) {
                    crate::sdl::copy_parts(&accounts[k].1, &accounts[i].1, app);
                }
            }
        }
        let mut queued: Vec<String> = Vec::new();
        for (i, (account, cfg)) in accounts.iter().enumerate() {
            let Some(map) = lists[i].as_object() else { continue };
            for (app, rec) in map {
                if rec["needs_verification"].as_bool() != Some(true) || not_now.contains(&(i, app.clone())) {
                    continue;
                }
                let checked_elsewhere = lists.iter().enumerate().find(|(k, other)| *k != i && same_checked_install(rec, &other[app.as_str()]));
                if let Some((_, other)) = checked_elsewhere {
                    if !busy(&state) && adopt_checked(cfg, app, &other[app.as_str()]) {
                        log(&format!("{app}: checked under another account; trusted"));
                    }
                    continue;
                }
                let base = unverified_base(map, app);
                if !queued.contains(&base) {
                    queued.push(base.clone());
                    check_import(&state, account, &base);
                }
            }
        }
    });
}

/// `rec` (needs verification) is the same install as `other`, which doesn't: same folder and build.
fn same_checked_install(rec: &Value, other: &Value) -> bool {
    other.is_object() && other["needs_verification"].as_bool() != Some(true) && other["install_path"] == rec["install_path"] && other["version"] == rec["version"]
}

/// The game a "needs verification" mark is checked with: an add-on's base game (the game in the
/// same folder), else the app itself.
fn unverified_base(installed: &serde_json::Map<String, Value>, app: &str) -> String {
    let rec = &installed[app];
    if rec["is_dlc"].as_bool() == Some(true) {
        if let Some((base, _)) = installed.iter().find(|(a, r)| a.as_str() != app && r["is_dlc"].as_bool() != Some(true) && r["install_path"] == rec["install_path"]) {
            return base.clone();
        }
    }
    app.to_string()
}

/// Clears legendary's "needs verification" mark of `app` in this account's install list when `other`, another
/// account's record, is the same install and was checked; its parts and size are then the other's too. True when
/// it was set and is now cleared. Only while no job runs (a running legendary writes the whole list when it ends),
/// under the account's lock.
pub fn adopt_checked(cfg: &std::path::Path, app: &str, other: &Value) -> bool {
    let _lock = legendary::AccountLock::take(cfg);
    let file = cfg.join("installed.json");
    let Some(mut v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return false };
    if v[app]["needs_verification"].as_bool() != Some(true) || !same_checked_install(&v[app], other) {
        return false;
    }
    v[app]["needs_verification"] = Value::Bool(false);
    for k in ["install_tags", "install_size"] {
        if !other[k].is_null() {
            v[app][k] = other[k].clone();
        }
    }
    serde_json::to_string_pretty(&v).ok().is_some_and(|t| crate::sys::write_atomic(&file, t).is_ok())
}

/// Clears legendary's "needs verification" mark of `app`: its files were just checked (a repair,
/// or an update that repaired). legendary clears it itself only when its repair had nothing to
/// download: one that downloaded left the mark (checked on the Deck 2026-12-20, Delores with a
/// damaged file), so the next update hashed the whole game again and the check after start would
/// run every time. Called with no legendary of this job running, under the account's lock.
fn mark_checked(cfg: &std::path::Path, app: &str) -> bool {
    let _lock = legendary::AccountLock::take(cfg);
    let file = cfg.join("installed.json");
    let Some(mut v) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return false };
    if v[app]["needs_verification"].as_bool() != Some(true) {
        return false;
    }
    v[app]["needs_verification"] = Value::Bool(false);
    serde_json::to_string_pretty(&v).ok().is_some_and(|t| crate::sys::write_atomic(&file, t).is_ok())
}

/// Works out, while the game already downloads, what its add-ons bring that the game doesn't
/// (`Job::later`). Nothing to add: the job stays as it is.
fn plan_addons(state: &Arc<State>, id: u64, cfg: &std::path::Path, app: &str) {
    let (state, cfg, app) = (state.clone(), cfg.to_path_buf(), app.to_string());
    std::thread::spawn(move || {
        let (content, _) = crate::addons::owned(&cfg, &app);
        if content.is_empty() {
            return;
        }
        for (addon, bytes) in crate::lan::beyond_game(&state, &cfg, &app, &content) {
            log(&format!("job {id}: add-on {addon} of {app}: {} MB more", bytes / 1_000_000));
            with_job(&state, id, |j| {
                // (not one whose turn came meanwhile)
                if j.state == "running" && !j.later.iter().any(|(a, _)| *a == addon) && !j.addons_started {
                    j.later.push((addon, bytes));
                }
            });
        }
    });
}

/// The installed add-ons of `app` (DLC and those with their own entry) legendary marks "needs
/// verification".
fn unverified_addons(state: &State, app: &str, cfg: &std::path::Path) -> Vec<String> {
    let (dlcs, standalone) = installed_addons(state, app, cfg);
    dlcs.into_iter().chain(standalone.into_iter().map(|(a, _, _)| a)).filter(|a| needs_verification(cfg, a)).collect()
}

/// legendary's "needs verification" mark on an installed game (`installed.json`; every import has it
/// until its first verify).
fn needs_verification(cfg: &std::path::Path, app: &str) -> bool {
    std::fs::read_to_string(cfg.join("installed.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v[app]["needs_verification"].as_bool() == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(app: &str, kind: &str, state: &str) -> Job {
        let mut j = new_job(app, app, 1, "acct", kind, None);
        j.state = state.into();
        j
    }
    fn states(q: &Queue) -> Vec<(String, String)> {
        q.jobs.iter().map(|j| (j.app_name.clone(), j.state.clone())).collect()
    }

    /// The hold puts the running download back in the queue and starts nothing; the person's own
    /// pause is never touched, so letting the hold go can't undo it (user, 2026-12-15).
    #[test]
    fn a_hold_never_touches_a_pause_the_person_made() {
        let mut q = Queue::default();
        q.add(job("A", "update", "running"));
        q.add(job("B", "install", "paused")); // the person's own pause
        q.add(job("C", "update", "queued"));
        q.add(job("D", "uninstall", "queued")); // disk work, not a download
        let pids = q.set_gameplay(true, "100");
        assert!(pids.is_empty()); // no process in this test
        assert_eq!(states(&q), [("A", "queued"), ("B", "paused"), ("C", "queued"), ("D", "queued")].map(|(a, b)| (a.to_string(), b.to_string())));
        assert!(q.gate());
        // nothing that downloads starts; the uninstall may
        assert_eq!(q.next_to_start().map(|id| q.jobs.iter().find(|j| j.id == id).unwrap().app_name.clone()), Some("D".to_string()));
        // the game closed: the queue goes on, the pause stays
        q.set_gameplay(false, "");
        assert!(!q.gate());
        assert_eq!(q.jobs.iter().find(|j| j.app_name == "B").unwrap().state, "paused");
        assert_eq!(q.next_to_start().map(|id| q.jobs.iter().find(|j| j.id == id).unwrap().app_name.clone()), Some("A".to_string()));
    }

    #[test]
    fn a_running_download_is_stopped_by_a_hold_and_nothing_else_is() {
        let mut q = Queue::default();
        let id = q.add(job("A", "install", "running"));
        q.jobs.iter_mut().find(|j| j.id == id).unwrap().pid = Some(4242);
        let m = q.add(job("M", "move", "running"));
        let _ = m; // only one job runs at a time in real life; both are checked here
        let pids = q.set_gameplay(true, "7");
        assert_eq!(pids, vec![4242]);
        assert_eq!(q.jobs.iter().find(|j| j.app_name == "A").unwrap().state, "queued");
        assert_eq!(q.jobs.iter().find(|j| j.app_name == "M").unwrap().state, "running");
        // asking again for the same game changes nothing
        assert!(q.set_gameplay(true, "7").is_empty());
    }

    /// Resume while held lets downloads run until the running games change.
    #[test]
    fn resume_releases_a_hold_until_the_running_games_change() {
        let mut q = Queue::default();
        q.add(job("A", "update", "queued"));
        q.set_gameplay(true, "1");
        assert!(q.gate() && q.next_to_start().is_none());
        assert!(q.release_hold());
        assert!(!q.gate() && q.next_to_start().is_some());
        // the UI keeps saying "blocked" for the same game every few seconds: still released
        q.set_gameplay(true, "1");
        assert!(!q.gate());
        // another game starts: held again
        q.set_gameplay(true, "1,2");
        assert!(q.gate());
        // nothing is held when no game blocks: pressing Resume then does nothing
        q.set_gameplay(false, "");
        assert!(!q.release_hold());
    }

    #[test]
    fn jobs_from_before_the_flag_still_load() {
        let old = r#"[{"id":1,"appName":"A","kind":"update","state":"done","percent":100.0}]"#;
        let list: Vec<Job> = serde_json::from_str(old).unwrap();
        assert!(!list[0].launch_when_complete);
        // and a job without the flag doesn't write it
        assert!(!serde_json::to_string(&list[0]).unwrap().contains("launchWhenComplete"));
        let mut j = list[0].clone();
        j.launch_when_complete = true;
        assert!(serde_json::to_string(&j).unwrap().contains("\"launchWhenComplete\":true"));
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("weener-jobs-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Review 2026-12-15 B1: a move onto a folder that is already there leaves that folder alone.
    #[test]
    fn copy_never_deletes_a_destination_that_was_there() {
        let root = temp("b1");
        let (src, dest) = (root.join("src"), root.join("dest"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub").join("a.bin"), b"abc").unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("keep.txt"), b"mine").unwrap();
        let e = super::copy_tree(&src, &dest, &mut |_| {}).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(dest.join("keep.txt")).unwrap(), b"mine");
        // a fresh destination is copied
        let fresh = root.join("fresh");
        assert_eq!(super::copy_tree(&src, &fresh, &mut |_| {}).unwrap(), 3);
        assert!(fresh.join("sub").join("a.bin").exists());
        // a copy that fails halfway removes what it made (here: the source is missing)
        let gone = root.join("gone");
        assert!(super::copy_tree(&root.join("no-such-source"), &gone, &mut |_| {}).is_err());
        assert!(!gone.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unchecked_addon_is_checked_with_its_game() {
        let list = json!({
            "Fortnite": { "install_path": "D:/Fortnite", "is_dlc": false, "needs_verification": false },
            "lego": { "install_path": "D:/Fortnite", "is_dlc": true, "needs_verification": true },
            "studio": { "install_path": "D:/FortniteStudio", "is_dlc": true, "needs_verification": true },
            "Other": { "install_path": "D:/Other", "is_dlc": false, "needs_verification": true },
        });
        let map = list.as_object().unwrap();
        assert_eq!(super::unverified_base(map, "lego"), "Fortnite");
        // an add-on in its own folder (Unreal Editor for Fortnite) is checked on its own
        assert_eq!(super::unverified_base(map, "studio"), "studio");
        assert_eq!(super::unverified_base(map, "Other"), "Other");
    }

    #[test]
    fn an_install_checked_under_another_account_is_trusted() {
        let mine = json!({ "install_path": "D:/Fortnite", "version": "44.10", "needs_verification": true });
        assert!(super::same_checked_install(&mine, &json!({ "install_path": "D:/Fortnite", "version": "44.10", "needs_verification": false })));
        // not when the other copy is unchecked too, elsewhere, another build, or missing
        assert!(!super::same_checked_install(&mine, &json!({ "install_path": "D:/Fortnite", "version": "44.10", "needs_verification": true })));
        assert!(!super::same_checked_install(&mine, &json!({ "install_path": "E:/Fortnite", "version": "44.10", "needs_verification": false })));
        assert!(!super::same_checked_install(&mine, &json!({ "install_path": "D:/Fortnite", "version": "44.00", "needs_verification": false })));
        assert!(!super::same_checked_install(&mine, &Value::Null));
    }

    #[test]
    fn legendary_leaves_shared_memory_for_others() {
        use super::shared_memory_mib as m;
        let gb = |n: u64| n << 30;
        assert_eq!(m(gb(16)), None); // plenty: its own default (2 GB)
        assert_eq!(m(gb(4)), None);
        assert_eq!(m(gb(2)), Some(1024)); // a container's 2 GB
        assert_eq!(m(gb(1)), Some(512));
        assert_eq!(m(600 << 20), Some(480)); // little: most of it, or nothing could download
        assert_eq!(m(0), None);
    }

    /// legendary that goes on reporting the same progress (its workers died) is ended, and the download
    /// counts as one that lost its connection; one that gets on, or checks files, is left alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stalled_download_is_started_again() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("weener-stall-{}", std::process::id()));
        let dir = root.join("weener");
        std::fs::create_dir_all(dir.join("legendary")).unwrap();
        let (cdp, _) = crate::cdp::Cdp::start(std::io::empty(), std::io::sink());
        let state = Arc::new(crate::state::State::new(cdp, dir.clone(), root.join("steam"), 0));
        let run = |script: &str| {
            let exe = state.legendary.exe.clone();
            std::fs::write(&exe, format!("#!/bin/sh\necho 'Download size: 100.00 MiB' >&2\n{script}\n")).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            let id = state.jobs.lock().unwrap().add(super::new_job("Game", "Game", 1, "", "install", None));
            let t = std::time::Instant::now();
            let r = super::run_legendary(&state, id, &["install".to_string()], &root, (0, 0)).unwrap();
            (r.exit_ok, r.last_err, t.elapsed())
        };
        let line = |n: &str| format!("echo '= Progress: 41.00% (1/9), Running for 00:00:10, ETA: 00:01:20' >&2; echo ' - Downloaded: {n} MiB, Written: {n} MiB' >&2");
        let (ok, err, took) = run(&format!("while true; do {}; sleep 0.2; done", line("41.00")));
        assert!(!ok && crate::legendary::network_error(&err), "{err}");
        assert!(took >= super::STALLED && took < Duration::from_secs(8), "{took:?}");
        let (ok, err, _) = run(&format!("for i in 1 2 3 4 5 6 7 8; do {}; sleep 0.5; done", line("$i.00").replace("'", "\"")));
        assert!(ok && err.is_empty(), "{err}");
        let (ok, _, _) = run("echo 'Verification progress: 1/9 (10.0%)' >&2; sleep 4");
        assert!(ok);
        let _ = std::fs::remove_dir_all(&root);
    }
}
