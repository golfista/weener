//! Disk space for Epic downloads, the way Steam handles its own (user, 2026-12-13: "is there
//! reserving space issues?" → "sure and test it WELL").
//!
//! - **Refused up front:** legendary checks free space before it downloads anything and prints
//!   ` ! Failure: Not enough available disk space! 1.00 GiB < 2.00 GiB` on stdout (only "Installation
//!   cannot proceed" reaches stderr). That line is read, and the job shows Steam's own
//!   EAppUpdateError 12, "Not enough free disk space", in Downloads.
//! - **Space held while it downloads:** Steam sets a download's space aside before writing
//!   ("Preallocating disk space"); legendary writes as it goes, so a Steam download started later
//!   could take the room it still needs and leave it failing halfway. While legendary downloads,
//!   epicd holds the bytes it still has to write in one hidden file beside the game's folder and
//!   gives them back as legendary writes, never holding the last [`HEADROOM`] of free space.
//! - **Full halfway anyway:** legendary only logs a failed write and carries on (its own todo,
//!   `manager.py`: "make this kill the installation process"), so epicd stops it at the first one.
//! - In both cases the job waits (paused, Steam's error shown) and starts again by itself once the
//!   drive has the room, or with Steam's Resume.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crate::state::State;

/// Steam's EAppUpdateError for "Not enough free disk space" (`#Steam_AppUpdateError_12`).
pub const ERR_DISK_FULL: u32 = 12;
/// Free space epicd's held reservation always leaves to legendary.
pub const HEADROOM: u64 = 1 << 30;
/// Extra room a waiting job wants before it starts again.
pub const RETRY_MARGIN: u64 = 256 << 20;
const GIB: f64 = (1u64 << 30) as f64;
const MIB: f64 = (1u64 << 20) as f64;

/// legendary's refusal (stdout): the bytes it said it needs, from
/// ` ! Failure: Not enough available disk space! 1.23 GiB < 4.56 GiB`.
pub fn refusal_need(line: &str) -> Option<u64> {
    let rest = line.split("Not enough available disk space!").nth(1)?;
    let (_, need) = rest.split_once('<')?;
    let n: f64 = need.trim().trim_end_matches("GiB").trim().parse().ok()?;
    Some((n * GIB) as u64)
}

/// A write that failed because the drive is full (legendary's file worker:
/// `Something in writing a file failed: OSError(28, 'No space left on device')`, or Windows'
/// `[WinError 112] There is not enough space on the disk`).
pub fn is_write_full(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("no space left on device") || l.contains("oserror(28,") || l.contains("errno 28") || l.contains("winerror 112") || l.contains("not enough space on the disk")
}

/// legendary's analysis before a download (stderr, info): `Install size: 1234.56 MiB` and
/// `Reusable size: 1.00 MiB (chunks) / 200.00 MiB (unchanged / skipped)`.
pub fn analysis(line: &str, install: &mut u64, unchanged: &mut u64) {
    if let Some(v) = line.split("Install size:").nth(1) {
        if let Ok(n) = v.trim().trim_end_matches("MiB").trim().parse::<f64>() {
            *install = (n * MIB) as u64;
        }
    } else if let Some(v) = line.split("Reusable size:").nth(1).and_then(|v| v.split('/').nth(1)) {
        if let Ok(n) = v.trim().split_whitespace().next().unwrap_or("").parse::<f64>() {
            *unchanged = (n * MIB) as u64;
        }
    }
}

/// How much a reservation holds: what legendary still has to write, never pushing free space
/// below [`HEADROOM`] (`held` = held now, `free` = free now).
pub fn hold(still_to_write: u64, held: u64, free: u64) -> u64 {
    still_to_write.min((held + free).saturating_sub(HEADROOM))
}

/// Free bytes on the drive holding `path`. Developer installs (`weener\dev`) can cap it per drive
/// for tests: `data\space-cap.json` `{ "d": 1073741824 }` (drive letter → bytes).
pub fn free(state: &State, path: &Path) -> u64 {
    let real = crate::sys::disk_free(path);
    if !state.weener_dir.join("dev").exists() {
        return real;
    }
    let caps: serde_json::Value = std::fs::read_to_string(state.data_dir.join("space-cap.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let drive = path.to_string_lossy().chars().next().map(|c| c.to_ascii_lowercase().to_string()).unwrap_or_default();
    caps[drive.as_str()].as_u64().map_or(real, |c| c.min(real))
}

fn reserve_list(state: &State) -> PathBuf {
    state.data_dir.join("space-reserves.txt")
}

/// Removes reservations left by an epicd that stopped while holding one (at start).
pub fn clean_up(state: &State) {
    let list = reserve_list(state);
    for p in std::fs::read_to_string(&list).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()) {
        let p = Path::new(p.trim());
        if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".weener-reserve-")) && std::fs::remove_file(p).is_ok() {
            crate::log(&format!("disk space: removed a reservation left from before ({})", p.display()));
        }
    }
    let _ = std::fs::remove_file(list);
}

/// The bytes held for one legendary run. Dropped = given back.
pub struct Reserve {
    stop: Arc<AtomicBool>,
    target: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
    #[cfg_attr(not(test), allow(dead_code))]
    held: Arc<AtomicU64>,
    file: PathBuf,
    list: PathBuf,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Reserve {
    /// A reservation beside the game's folder (`dir` = the folder that holds the game's folder).
    pub fn new(state: &State, dir: &Path, app: &str) -> Reserve {
        Self::with_list(reserve_list(state), dir, app)
    }
    fn with_list(list: PathBuf, dir: &Path, app: &str) -> Reserve {
        let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let file = dir.join(format!(".weener-reserve-{name}"));
        let (stop, target, written, held) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let thread = {
            let (stop, target, written, held, file, dir, list) = (stop.clone(), target.clone(), written.clone(), held.clone(), file.clone(), dir.to_path_buf(), list.clone());
            std::thread::spawn(move || run(&stop, &target, &written, &held, &file, &dir, &list))
        };
        Reserve { stop, target, written, held, file, list, thread: Some(thread) }
    }
    /// legendary has started writing: it has `bytes` to write in all.
    pub fn start(&self, bytes: u64) {
        self.target.store(bytes, Ordering::SeqCst);
    }
    pub fn written(&self, bytes: u64) {
        self.written.store(bytes, Ordering::SeqCst);
    }
    /// What legendary still had to write (for the retry once the drive has room).
    pub fn still_to_write(&self) -> u64 {
        self.target.load(Ordering::SeqCst).saturating_sub(self.written.load(Ordering::SeqCst))
    }
    #[cfg(test)]
    pub fn held(&self) -> u64 {
        self.held.load(Ordering::SeqCst)
    }
}

impl Drop for Reserve {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if std::fs::remove_file(&self.file).is_ok() || !self.file.exists() {
            if let Ok(l) = std::fs::read_to_string(&self.list) {
                let me = self.file.display().to_string();
                let rest: String = l.lines().filter(|x| x.trim() != me).map(|x| format!("{x}\n")).collect();
                let _ = if rest.is_empty() { std::fs::remove_file(&self.list) } else { crate::sys::write_atomic(&self.list, rest) };
            }
        }
    }
}

fn run(stop: &AtomicBool, target: &AtomicU64, written: &AtomicU64, held: &AtomicU64, file: &Path, dir: &Path, list: &Path) {
    let mut f: Option<std::fs::File> = None;
    let mut cur = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let t = target.load(Ordering::SeqCst);
        if t > 0 {
            let want = hold(t.saturating_sub(written.load(Ordering::SeqCst)), cur, crate::sys::disk_free(dir));
            // small growths wait (each resize is a call into the file system); giving back never waits
            if want < cur || want >= cur + (64 << 20) {
                if f.is_none() && want > 0 {
                    // listed first, so an epicd that stops now still removes it at its next start
                    let mut l = std::fs::read_to_string(list).unwrap_or_default();
                    l.push_str(&format!("{}\n", file.display()));
                    let _ = crate::sys::write_atomic(list, l);
                    match std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(file) {
                        Ok(h) => {
                            hide(file);
                            f = Some(h);
                        }
                        Err(e) => {
                            crate::log(&format!("disk space: can't hold space in {} ({e}); downloading without it", dir.display()));
                            return;
                        }
                    }
                }
                if let Some(h) = &f {
                    // NTFS and exFAT set the space aside without writing it
                    match h.set_len(want) {
                        Ok(()) => {
                            if cur == 0 && want > 0 {
                                crate::log(&format!("disk space: holding {} MB for the download in {}", want / 1_000_000, dir.display()));
                            }
                            cur = want;
                            held.store(cur, Ordering::SeqCst);
                        }
                        Err(e) => {
                            crate::log(&format!("disk space: can't hold {} MB in {} ({e}); downloading without it", want / 1_000_000, dir.display()));
                            let _ = h.set_len(0);
                            held.store(0, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(windows)]
fn hide(file: &Path) {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
    let wide: Vec<u16> = file.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
}
#[cfg(not(windows))]
fn hide(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    // legendary 0.21.1's own lines (cli.py install, core.py check_installation_conditions,
    // downloader/mp/workers.py FileWorker)
    #[test]
    fn reads_legendarys_refusal() {
        let need = refusal_need(" ! Failure: Not enough available disk space! 0.50 GiB < 1.25 GiB").unwrap();
        assert_eq!(need, (1.25 * GIB) as u64);
        assert_eq!(refusal_need(" ! Failure: This game requires installation via Uplay and does not ship executable game files."), None);
        assert_eq!(refusal_need("[cli] CRITICAL: Installation cannot proceed, exiting."), None);
        // the warning (--ignore-free-space) isn't a refusal
        assert_eq!(refusal_need(" - Warning: Potentially not enough available disk space! 0.50 GiB < 1.25 GiB"), None);
    }

    #[test]
    fn finds_full_drive_writes() {
        assert!(is_write_full("[FileWorker] WARNING: Something in writing a file failed: OSError(28, 'No space left on device')"));
        assert!(is_write_full("[FileWorker] WARNING: Job Game/Content/x.pak failed with: OSError(22, 'Invalid argument', None, 112, None), fetching next one... [WinError 112]"));
        assert!(is_write_full("OSError: [WinError 112] There is not enough space on the disk"));
        assert!(is_write_full("OSError: [Errno 28] No space left on device"));
        assert!(!is_write_full("[DLM] CRITICAL: Writing for Game/x.pak failed!"));
        assert!(!is_write_full("[FileWorker] WARNING: Something in writing a file failed: PermissionError(13, 'Permission denied')"));
    }

    #[test]
    fn reads_legendarys_analysis() {
        let (mut i, mut u) = (0, 0);
        analysis("[cli] INFO: Install size: 1024.00 MiB", &mut i, &mut u);
        analysis("[cli] INFO: Download size: 300.00 MiB (Compression savings: 70.7%)", &mut i, &mut u);
        analysis("[cli] INFO: Reusable size: 0.00 MiB (chunks) / 256.00 MiB (unchanged / skipped)", &mut i, &mut u);
        assert_eq!((i, u), (1024 << 20, 256 << 20));
    }

    /// A real reservation in the temp folder: held, given back as legendary writes, gone when dropped.
    #[test]
    fn holds_and_gives_back_real_space() {
        let dir = std::env::temp_dir().join(format!("weener-space-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        if crate::sys::disk_free(&dir) < 2 * HEADROOM {
            return; // not on a nearly full drive
        }
        let list = dir.join("list.txt");
        let file = dir.join(".weener-reserve-Test_Game");
        let wait_for = |n: u64, r: &Reserve| {
            for _ in 0..40 {
                if r.held() == n && std::fs::metadata(&file).map(|m| m.len()).ok() == Some(n) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        };
        {
            let r = Reserve::with_list(list.clone(), &dir, "Test Game");
            std::thread::sleep(Duration::from_millis(400));
            assert!(!file.exists(), "nothing held before legendary writes");
            r.start(300 << 20);
            assert!(wait_for(300 << 20, &r), "holds what's still to write");
            assert!(std::fs::read_to_string(&list).unwrap().contains(".weener-reserve-Test_Game"));
            r.written(100 << 20);
            assert!(wait_for(200 << 20, &r), "gives back what was written");
            r.written(290 << 20);
            assert!(wait_for(10 << 20, &r), "gives back even small amounts");
        }
        assert!(!file.exists(), "removed when the download ends");
        assert!(!list.exists(), "and crossed off the list of reservations to clean up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn holds_only_what_free_space_allows() {
        let g = 1u64 << 30;
        // plenty of room: everything still to write
        assert_eq!(hold(10 * g, 0, 100 * g), 10 * g);
        // a small drive: never below the headroom
        assert_eq!(hold(10 * g, 0, 5 * g), 4 * g);
        // something else took the free space: give back until the headroom is there again
        assert_eq!(hold(10 * g, 4 * g, g / 2), 4 * g + g / 2 - HEADROOM);
        // legendary wrote: hold less
        assert_eq!(hold(2 * g, 4 * g, 3 * g), 2 * g);
        // nothing free at all
        assert_eq!(hold(10 * g, 0, 0), 0);
    }
}
