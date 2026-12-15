//! Checking files while they download (user, 2026-12-11: "cant our program validate each file it
//! downloads to make it faster in installation?").
//!
//! After an install or update, Steam's Validating step (`lan::check_written`) hashes every file the
//! job wrote against the build's file list. On a big game that was a second pass over tens of GB
//! after the download had finished. legendary adds a line (`sha1:filename`) to its resume file
//! (`<account>\tmp\<AppName>.resume`) each time it finishes writing a file, so a background thread
//! follows those files and hashes each finished file right away, while the download goes on (the
//! data is usually still in the disk cache then). At the end only files not seen yet, or changed
//! since they were hashed, are read again.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// A file hashed during the download: its SHA-1 and what it looked like then.
struct Seen {
    sha: String,
    size: u64,
    modified: SystemTime,
}

#[derive(Default)]
pub struct PreHash {
    /// (app, file name as legendary lists it) → hash
    seen: Mutex<HashMap<(String, String), Seen>>,
    stop: AtomicBool,
}

impl PreHash {
    /// Follows every resume file in the account's tmp folder until `stop`. `base` is the library
    /// folder of a new install (its game folder is found from the first finished file).
    pub fn start(cfg: &Path, base: Option<String>) -> Arc<PreHash> {
        let me = Arc::new(PreHash::default());
        let (st, cfg) = (me.clone(), cfg.to_path_buf());
        std::thread::spawn(move || st.follow(&cfg, base.as_deref()));
        me
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// The SHA-1 this file had when it was hashed during the download, if it hasn't changed since.
    pub fn hash_of(&self, app: &str, file: &str, path: &Path) -> Option<String> {
        let m = std::fs::metadata(path).ok()?;
        let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let s = seen.get(&(app.to_string(), file.to_string()))?;
        (s.size == m.len() && m.modified().ok()? == s.modified).then(|| s.sha.clone())
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    fn follow(&self, cfg: &Path, base: Option<&str>) {
        let tmp = cfg.join("tmp");
        // per resume file: bytes read so far, and the game folder once known
        let mut read: HashMap<PathBuf, u64> = HashMap::new();
        let mut roots: HashMap<String, PathBuf> = HashMap::new();
        let mut buf = vec![0u8; 1 << 20];
        while !self.stop.load(Ordering::Relaxed) {
            let mut busy = false;
            for e in std::fs::read_dir(&tmp).into_iter().flatten().flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) != Some("resume") {
                    continue;
                }
                let app = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                let at = read.get(&path).copied().unwrap_or(0);
                let Some((lines, next)) = new_lines(&path, at) else { continue };
                read.insert(path.clone(), next);
                for line in lines {
                    if self.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some((_, file)) = line.split_once(':') else { continue };
                    let file = file.trim().to_string();
                    if file.is_empty() {
                        continue;
                    }
                    if !roots.contains_key(&app) {
                        if let Some(r) = find_root(cfg, &app, base, &file) {
                            roots.insert(app.clone(), r);
                        }
                    }
                    let Some(root) = roots.get(&app) else { continue };
                    let Some(p) = crate::lan::safe_join(root, &file) else { continue };
                    if let Some(seen) = hash_file(&p, &mut buf) {
                        self.seen.lock().unwrap_or_else(|e| e.into_inner()).insert((app.clone(), file), seen);
                        busy = true;
                    }
                }
            }
            if !busy {
                std::thread::sleep(Duration::from_millis(700));
            }
        }
    }
}

/// Complete lines added to a file since byte `at` (a line still being written is left for later).
fn new_lines(path: &Path, at: u64) -> Option<(Vec<String>, u64)> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    // A resume file started over (a new job for the same game): read it from the start.
    let at = if len < at { 0 } else { at };
    if len == at {
        return None;
    }
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = Vec::new();
    f.take(len - at).read_to_end(&mut bytes).ok()?;
    let end = bytes.iter().rposition(|b| *b == b'\n')? + 1;
    let text = String::from_utf8_lossy(&bytes[..end]);
    Some((text.lines().map(str::to_string).collect(), at + end as u64))
}

/// The game's folder: where legendary has it installed (an update), else the folder under the new
/// install's library folder that holds the first finished file.
fn find_root(cfg: &Path, app: &str, base: Option<&str>, file: &str) -> Option<PathBuf> {
    let installed: Option<serde_json::Value> = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    if let Some(p) = installed.as_ref().and_then(|i| i[app]["install_path"].as_str()) {
        return Some(PathBuf::from(p));
    }
    let base = base?;
    std::fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|d| d.is_dir() && crate::lan::safe_join(d, file).is_some_and(|p| p.is_file()))
        .max_by_key(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok())
}

fn hash_file(p: &Path, buf: &mut [u8]) -> Option<Seen> {
    use sha1::Digest;
    let mut f = std::fs::File::open(p).ok()?;
    let m = f.metadata().ok()?;
    let mut h = sha1::Sha1::new();
    loop {
        let n = f.read(buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(Seen { sha: format!("{:x}", h.finalize()), size: m.len(), modified: m.modified().ok()? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_finished_files_and_notices_changes() {
        let dir = std::env::temp_dir().join(format!("weener-prehash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (cfg, base) = (dir.join("acct"), dir.join("lib"));
        std::fs::create_dir_all(cfg.join("tmp")).unwrap();
        std::fs::create_dir_all(base.join("Game").join("Bin")).unwrap();
        std::fs::write(base.join("Game").join("Bin").join("a.dat"), b"hello").unwrap();
        // half a line: not read yet
        std::fs::write(cfg.join("tmp").join("Game.resume"), "aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d:Bin/a.dat\nffff:Bin/b").unwrap();
        let ph = PreHash::start(&cfg, Some(base.to_string_lossy().into_owned()));
        let p = base.join("Game").join("Bin").join("a.dat");
        let t = std::time::Instant::now();
        while ph.hash_of("Game", "Bin/a.dat", &p).is_none() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(ph.hash_of("Game", "Bin/a.dat", &p).as_deref(), Some("aaf4c61ddcc5e8a2dabede0f3b482cd9aea9434d"));
        assert_eq!(ph.count(), 1);
        // changed after it was hashed: no longer trusted
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p, b"hello!").unwrap();
        assert!(ph.hash_of("Game", "Bin/a.dat", &p).is_none());
        ph.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
