//! weener updates itself (user, 2026-12-07): quietly, like Steam. epicd checks GitHub Releases in
//! the background, downloads and verifies an update, and applies it the next time epicd starts
//! (normally when Steam starts; also after an epicd crash or hot-swap). Nothing new runs inside
//! steam.exe: epicd replaces the loader (`secur32.dll`) and itself. A loaded DLL can be renamed
//! on Windows, so the new loader is used from the next Steam start.
//!
//! **On since the repository went public** (user, 2026-12-10). The release key was made 2026-12-10
//! ([`PUBLIC_KEY`]; the private half is the WEENER_UPDATE_KEY Actions secret and the user's own copy).
//! Never on developer installs.
//!
//! Trust: a release carries `update.json` (version + SHA-256 and size of each file) and
//! `update.json.sig` (Ed25519 over update.json's exact bytes, base64). The key is compiled in;
//! nothing on disk or on the command line can change it. Only two files can be updated
//! ([`TARGETS`]); legendary stays pinned by `tools/install.ps1`.
//!
//! Safety: the replaced files are kept as `weener\*.prev.*`. A new build that starts 3 times
//! without reaching Steam's UI is rolled back and that version is skipped. A loader is only
//! replaced when its bytes change. Developer installs (`weener\dev`) never update.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::log;

/// Switched on when the repository is public.
pub const ENABLED: bool = true;
/// Ed25519 public key that signs releases. None until the production key exists.
const PUBLIC_KEY: Option<[u8; 32]> = Some([107, 137, 1, 185, 224, 166, 92, 21, 162, 243, 104, 134, 163, 85, 125, 240, 165, 194, 85, 211, 252, 53, 58, 168, 220, 98, 130, 186, 66, 68, 187, 70]);
/// weener's release key (also vouches for the claimer add-on, addon.rs).
pub fn release_key() -> Option<[u8; 32]> {
    PUBLIC_KEY
}
const LATEST_RELEASE: &str = "https://api.github.com/repos/golfista/weener/releases/latest";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Starts without reaching Steam's UI before a new version is rolled back.
const MAX_UNHEALTHY_STARTS: u32 = 3;

/// The files an update may replace: name in the release → (folder, kept-as name).
pub const TARGETS: &[(&str, Folder, &str)] = &[("secur32.dll", Folder::Steam, "secur32.prev.dll"), ("epicd.exe", Folder::Weener, "epicd.prev.exe")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Folder {
    Steam,
    Weener,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct FileEntry {
    pub sha256: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub files: BTreeMap<String, FileEntry>,
}

/// Bookkeeping in `weener\update\applied.json`.
#[derive(Serialize, Deserialize, Debug, Default)]
struct Applied {
    version: String,
    previous: String,
    starts: u32,
    healthy: bool,
}

pub struct Paths {
    pub steam: PathBuf,
    pub weener: PathBuf,
}

impl Paths {
    fn dir(&self) -> PathBuf {
        self.weener.join("update")
    }
    fn target(&self, name: &str) -> Option<(PathBuf, PathBuf)> {
        let (_, folder, prev) = TARGETS.iter().find(|(n, _, _)| *n == name)?;
        let base = match folder {
            Folder::Steam => &self.steam,
            Folder::Weener => &self.weener,
        };
        Some((base.join(name), self.weener.join(prev)))
    }
}

/// "1.2.10" > "1.2.9"; missing parts count as 0; anything after '-' or '+' is ignored.
pub fn newer(candidate: &str, current: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (a, b) = (parts(candidate), parts(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks the signature over the manifest's exact bytes, then parses it. Only known file names.
pub fn verify_manifest(bytes: &[u8], sig_b64: &str, key: &[u8; 32]) -> Result<Manifest, String> {
    let vk = ed25519_dalek::VerifyingKey::from_bytes(key).map_err(|e| format!("bad key: {e}"))?;
    let sig_bytes = base64::engine::general_purpose::STANDARD.decode(sig_b64.trim()).map_err(|e| format!("bad signature encoding: {e}"))?;
    let sig = ed25519_dalek::Signature::try_from(&sig_bytes[..]).map_err(|e| format!("bad signature: {e}"))?;
    vk.verify_strict(bytes, &sig).map_err(|_| "signature does not match".to_string())?;
    let m: Manifest = serde_json::from_slice(bytes).map_err(|e| format!("bad manifest: {e}"))?;
    if m.files.is_empty() || m.files.keys().any(|n| !TARGETS.iter().any(|(t, _, _)| t == n)) {
        return Err("manifest names files weener doesn't update".into());
    }
    Ok(m)
}

/// Downloads every file of a verified manifest into `update\incoming\`, checks size and SHA-256,
/// and only when all of them are good replaces `update\staged\` and writes `staged.json` (so a
/// half-finished download is never applied). A newer release found while an older one waits
/// replaces it only once it is fully downloaded: a failed download keeps the waiting one (user,
/// 2026-12-10: "if weener downloads an update but … i release another patch what happens").
pub fn stage(paths: &Paths, m: &Manifest, fetch: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let incoming = paths.dir().join("incoming");
    let _ = std::fs::remove_dir_all(&incoming);
    std::fs::create_dir_all(&incoming).map_err(|e| e.to_string())?;
    for (name, f) in &m.files {
        let bytes = match fetch(name) {
            Ok(b) => b,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&incoming);
                return Err(e);
            }
        };
        if bytes.len() as u64 != f.size || sha256_hex(&bytes) != f.sha256.to_ascii_lowercase() {
            let _ = std::fs::remove_dir_all(&incoming);
            return Err(format!("{name}: size or SHA-256 doesn't match the signed manifest"));
        }
        crate::sys::write_atomic(incoming.join(name), bytes).map_err(|e| e.to_string())?;
    }
    // swap in: the old staged.json goes first, so a crash midway leaves nothing to apply (the next
    // check downloads again) rather than a manifest that doesn't match its files
    let staged = paths.dir().join("staged");
    let _ = std::fs::remove_file(paths.dir().join("staged.json"));
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::rename(&incoming, &staged).map_err(|e| e.to_string())?;
    crate::sys::write_atomic(paths.dir().join("staged.json"), serde_json::to_vec(m).unwrap()).map_err(|e| e.to_string())
}

/// One file of a release zip (at its top level), whole. Never trusted on its own: the signed
/// manifest decides (verify_manifest, stage).
pub fn read_from_zip(zip: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let mut a = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| format!("release zip: {e}"))?;
    let mut f = a.by_name(name).map_err(|e| format!("release zip has no {name}: {e}"))?;
    // weener's files are a few MB; anything far bigger isn't one of them.
    if f.size() > 256 * 1024 * 1024 {
        return Err(format!("{name} in the release zip is too big"));
    }
    let mut out = Vec::with_capacity(f.size() as usize);
    std::io::Read::read_to_end(&mut f, &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn skipped(paths: &Paths) -> Vec<String> {
    std::fs::read(paths.dir().join("skip.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// What happened when a staged update was applied.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Nothing,
    /// Applied; epicd itself was replaced, so this process should exit (the loader starts the new one).
    Applied { version: String, restart: bool },
}

/// At epicd start: puts a staged update in place. Files are re-checked against the staged
/// manifest first (the staged folder is only written by `stage`, after verification).
pub fn apply_staged(paths: &Paths, current: &str) -> Result<Outcome, String> {
    let manifest_path = paths.dir().join("staged.json");
    let Ok(bytes) = std::fs::read(&manifest_path) else { return Ok(Outcome::Nothing) };
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let staged = paths.dir().join("staged");
    let clear = || {
        let _ = std::fs::remove_file(&manifest_path);
        let _ = std::fs::remove_dir_all(&staged);
    };
    if !newer(&m.version, current) || skipped(paths).contains(&m.version) {
        clear();
        return Ok(Outcome::Nothing);
    }
    for (name, f) in &m.files {
        let b = std::fs::read(staged.join(name)).map_err(|e| e.to_string())?;
        if sha256_hex(&b) != f.sha256.to_ascii_lowercase() || paths.target(name).is_none() {
            clear();
            return Err(format!("staged {name} doesn't match its manifest; discarded"));
        }
    }
    let mut restart = false;
    // Files already put in place: if a later one fails (an antivirus lock), they go back, so the install
    // is never half old and half new with no rollback guard (review 2026-12-15 R8).
    let mut replaced: Vec<(std::path::PathBuf, std::path::PathBuf, bool)> = Vec::new();
    let undo = |replaced: &[(std::path::PathBuf, std::path::PathBuf, bool)]| {
        for (target, prev, had_old) in replaced.iter().rev() {
            if *had_old {
                let _ = std::fs::remove_file(target);
                let _ = std::fs::rename(prev, target);
            } else {
                let _ = std::fs::remove_file(target);
            }
        }
    };
    for name in m.files.keys() {
        let (target, prev) = paths.target(name).unwrap();
        let new = staged.join(name);
        // Unchanged file (often the loader): leave it alone.
        if std::fs::read(&target).map(|b| sha256_hex(&b)).ok() == std::fs::read(&new).map(|b| sha256_hex(&b)).ok() {
            continue;
        }
        let _ = std::fs::remove_file(&prev);
        let had_old = target.exists();
        if had_old {
            // A running exe and a loaded DLL can be renamed (same volume).
            if let Err(e) = std::fs::rename(&target, &prev) {
                undo(&replaced);
                return Err(format!("couldn't move {} aside: {e}", target.display()));
            }
        }
        if let Err(e) = std::fs::rename(&new, &target).or_else(|_| std::fs::copy(&new, &target).map(|_| ())) {
            if had_old {
                let _ = std::fs::rename(&prev, &target);
            }
            undo(&replaced);
            return Err(format!("couldn't put the new {name} in place: {e}"));
        }
        replaced.push((target, prev, had_old));
        restart |= name == "epicd.exe";
    }
    let applied = Applied { version: m.version.clone(), previous: current.to_string(), starts: 0, healthy: false };
    let _ = crate::sys::write_atomic(paths.dir().join("applied.json"), serde_json::to_vec(&applied).unwrap());
    clear();
    Ok(Outcome::Applied { version: m.version, restart })
}

/// At the very top of epicd's start. Counts starts of a freshly applied version; after
/// [`MAX_UNHEALTHY_STARTS`] that never reached Steam's UI, puts the previous files back, skips
/// that version, and returns true (exit: the loader starts the previous epicd).
pub fn guard_start(paths: &Paths, current: &str) -> bool {
    let file = paths.dir().join("applied.json");
    let Some(mut a) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Applied>(&b).ok()) else { return false };
    if a.healthy || a.version != current {
        return false;
    }
    a.starts += 1;
    if a.starts <= MAX_UNHEALTHY_STARTS {
        let _ = crate::sys::write_atomic(&file, serde_json::to_vec(&a).unwrap());
        return false;
    }
    log(&format!("weener {current} never reached Steam's UI in {MAX_UNHEALTHY_STARTS} starts: rolling back to {}", a.previous));
    for (name, _, _) in TARGETS {
        let (target, prev) = paths.target(name).unwrap();
        if prev.exists() {
            let bad = paths.dir().join(format!("{name}.bad"));
            let _ = std::fs::remove_file(&bad);
            let _ = std::fs::rename(&target, &bad);
            // If the old file can't come back (antivirus lock), the failed one does: never no epicd.exe
            // at all (review 2026-12-15 R8).
            if std::fs::rename(&prev, &target).is_err() {
                let _ = std::fs::rename(&bad, &target);
            }
        }
    }
    let mut skip = skipped(paths);
    skip.push(current.to_string());
    let _ = crate::sys::write_atomic(paths.dir().join("skip.json"), serde_json::to_vec(&skip).unwrap());
    let _ = std::fs::remove_file(&file);
    true
}

/// After attaching to Steam's UI: the running version works.
pub fn mark_healthy(paths: &Paths, current: &str) {
    let file = paths.dir().join("applied.json");
    if let Some(mut a) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Applied>(&b).ok()) {
        if a.version == current && !a.healthy {
            a.healthy = true;
            let _ = crate::sys::write_atomic(&file, serde_json::to_vec(&a).unwrap());
            log(&format!("weener updated to {current}"));
        }
    }
}

/// True once per Steam session (user, 2026-12-10: "make it so it updates with steam", "not restart
/// steam automatically"): a downloaded update is put in place only at the first epicd start after
/// Steam starts (Steam's web helper pid is new), never when epicd restarts during a session.
pub fn new_steam_session(paths: &Paths, webhelper_pid: u32) -> bool {
    let file = paths.dir().join("session.json");
    let last = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["webhelper"].as_u64());
    let _ = std::fs::create_dir_all(paths.dir());
    let _ = crate::sys::write_atomic(&file, serde_json::json!({ "webhelper": webhelper_pid }).to_string());
    last != Some(webhelper_pid as u64)
}

/// The version downloaded and waiting for the next Steam start, if any.
pub fn staged_version(paths: &Paths) -> Option<String> {
    let m: serde_json::Value = serde_json::from_slice(&std::fs::read(paths.dir().join("staged.json")).ok()?).ok()?;
    m["version"].as_str().map(str::to_string)
}

static CHECKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The last check: when (Unix seconds) and its error, if any (weener's settings show it).
static LAST_CHECK: std::sync::Mutex<Option<(u64, Option<String>)>> = std::sync::Mutex::new(None);

fn note_check(r: &Result<(), String>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    *LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, r.as_ref().err().cloned()));
}

/// Whether a check is running, and the last one's time and error (for weener's settings).
pub fn check_state() -> (bool, Option<(u64, Option<String>)>) {
    (CHECKING.load(std::sync::atomic::Ordering::SeqCst), LAST_CHECK.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// The newest release a developer install's check found, when newer than what runs (it never
/// downloads or applies anything: developer installs are updated by reinstalling).
static AVAILABLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn available() -> Option<String> {
    AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Checks now, in the background (when Steam checks for its own updates, or Check for updates).
/// On a developer install it only looks at the newest release (user, 2026-12-10: "make it show
/// check for updates in there" in Big Picture). True when it started.
pub fn check_now(paths: Paths, current: &'static str, dev: bool) -> bool {
    if !ENABLED || !cfg!(windows) || CHECKING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    if dev {
        std::thread::spawn(move || {
            let r = getter(current)(LATEST_RELEASE).and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).map_err(|e| e.to_string())).map(|v| v["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_string());
            if let Ok(tag) = &r {
                *AVAILABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(tag.clone()).filter(|t| newer(t, current));
            }
            note_check(&r.map(|_| ()));
            CHECKING.store(false, std::sync::atomic::Ordering::SeqCst);
        });
        let _ = paths;
        return true;
    }
    let Some(key) = PUBLIC_KEY else {
        CHECKING.store(false, std::sync::atomic::Ordering::SeqCst);
        return false;
    };
    std::thread::spawn(move || {
        let r = check_once(&paths, current, &key, &getter(current));
        if let Err(e) = &r {
            log(&format!("update check (on request): {e}"));
        }
        note_check(&r);
        CHECKING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    true
}

/// Background check: latest release → signed manifest → staged files. Quiet; logs only.
pub fn start_checker(paths: Paths, current: &'static str, dev: bool) {
    // Windows release files only, for now (the Linux loader is libweener.so).
    if !ENABLED || dev || !cfg!(windows) {
        return;
    }
    let Some(key) = PUBLIC_KEY else { return };
    std::thread::spawn(move || {
        let get = getter(current);
        loop {
            if !CHECKING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let r = check_once(&paths, current, &key, &get);
                if let Err(e) = &r {
                    log(&format!("update check: {e}"));
                }
                note_check(&r);
                CHECKING.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            std::thread::sleep(CHECK_EVERY);
        }
    });
}

fn getter(current: &str) -> impl Fn(&str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(format!("weener/{current}"))
        .build()
        .new_agent();
    move |url: &str| -> Result<Vec<u8>, String> {
        let mut res = agent.get(url).call().map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(res.body_mut().as_reader(), 512 * 1024 * 1024), &mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    }
}

/// `epicd install-latest <Steam dir>`, run by the installer while Steam is closed (user,
/// 2026-12-10: "make it so it always downloads the latest"): the same signed check as the
/// background updater, applied at once, so a setup downloaded long ago still installs the newest
/// weener. Anything that fails (no release key yet, offline, a private repository) leaves the
/// version the setup carried. Never in dev installs (the installer turns a dev install into a
/// normal one first).
pub fn install_latest(paths: &Paths, current: &str) -> String {
    let Some(key) = PUBLIC_KEY else { return format!("kept {current}: no release key yet") };
    if let Err(e) = check_once(paths, current, &key, &getter(current)) {
        return format!("kept {current}: {e}");
    }
    match apply_staged(paths, current) {
        Ok(Outcome::Applied { version, .. }) => format!("installed {version}"),
        Ok(Outcome::Nothing) => format!("{current} is the latest"),
        Err(e) => format!("kept {current}: {e}"),
    }
}

fn check_once(paths: &Paths, current: &str, key: &[u8; 32], get: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let release: serde_json::Value = serde_json::from_slice(&get(LATEST_RELEASE)?).map_err(|e| e.to_string())?;
    let tag = release["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_string();
    if !newer(&tag, current) || skipped(paths).contains(&tag) {
        return Ok(());
    }
    if let Some(staged) = std::fs::read(paths.dir().join("staged.json")).ok().and_then(|b| serde_json::from_slice::<Manifest>(&b).ok()) {
        if staged.version == tag {
            return Ok(());
        }
    }
    let assets: BTreeMap<String, String> = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
        .collect();
    let url = |n: &str| assets.get(n).cloned().ok_or(format!("release {tag} has no {n}"));
    // A release has three files (user, 2026-12-10): the two setups and weener-<version>-windows.zip,
    // which carries weener's files with the signed update.json and its signature. Older releases
    // had them loose.
    let zip_name = assets.keys().find(|n| n.ends_with("-windows.zip")).cloned();
    let archive: Option<Vec<u8>> = match zip_name {
        Some(n) => Some(get(&url(&n)?)?),
        None => None,
    };
    let from_zip = |name: &str| -> Result<Vec<u8>, String> {
        let bytes = archive.as_ref().ok_or("no zip")?;
        read_from_zip(bytes, name)
    };
    let (manifest_bytes, sig) = if archive.is_some() {
        (from_zip("update.json")?, String::from_utf8(from_zip("update.json.sig")?).map_err(|e| e.to_string())?)
    } else {
        (get(&url("update.json")?)?, String::from_utf8(get(&url("update.json.sig")?)?).map_err(|e| e.to_string())?)
    };
    // The signature first, then every file's size and SHA-256 against it (stage).
    let m = verify_manifest(&manifest_bytes, &sig, key)?;
    if m.version.trim_start_matches('v') != tag {
        return Err(format!("release {tag} carries a manifest for {}", m.version));
    }
    std::fs::create_dir_all(paths.dir()).map_err(|e| e.to_string())?;
    if archive.is_some() {
        stage(paths, &m, &|name| from_zip(name))?;
    } else {
        stage(paths, &m, &|name| get(&url(name)?))?;
    }
    log(&format!("weener {tag} downloaded and verified; it's applied the next time Steam starts"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn signed(m: &Manifest, k: &SigningKey) -> (Vec<u8>, String) {
        let bytes = serde_json::to_vec(m).unwrap();
        let sig = base64::engine::general_purpose::STANDARD.encode(k.sign(&bytes).to_bytes());
        (bytes, sig)
    }

    fn manifest(version: &str, files: &[(&str, &[u8])]) -> Manifest {
        Manifest { version: version.into(), files: files.iter().map(|(n, b)| (n.to_string(), FileEntry { sha256: sha256_hex(b), size: b.len() as u64 })).collect() }
    }

    fn tmp(name: &str) -> Paths {
        let base = std::env::temp_dir().join(format!("weener-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("weener").join("update")).unwrap();
        Paths { steam: base.clone(), weener: base.join("weener") }
    }

    #[test]
    fn versions() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("v1.0.10", "1.0.9"));
        assert!(newer("1.1", "1.0.5"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0-beta", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn signature_is_required() {
        let k = key();
        let pk = k.verifying_key().to_bytes();
        let m = manifest("0.2.0", &[("epicd.exe", b"new")]);
        let (bytes, sig) = signed(&m, &k);
        assert_eq!(verify_manifest(&bytes, &sig, &pk).unwrap(), m);
        // Any change to the bytes, or another key, fails.
        let mut tampered = bytes.clone();
        tampered[5] ^= 1;
        assert!(verify_manifest(&tampered, &sig, &pk).is_err());
        let other = SigningKey::from_bytes(&[9u8; 32]);
        let (_, sig2) = signed(&m, &other);
        assert!(verify_manifest(&bytes, &sig2, &pk).is_err());
        assert!(verify_manifest(&bytes, "not base64!", &pk).is_err());
        // Only weener's two files.
        let evil = manifest("0.2.0", &[("..\\steam.exe", b"x")]);
        let (eb, es) = signed(&evil, &k);
        assert!(verify_manifest(&eb, &es, &pk).is_err());
    }

    /// A manifest signed by tools/sign-update.mjs (Node's Ed25519, throwaway test key) verifies.
    #[test]
    fn release_script_signatures_verify() {
        let pk = [164, 0, 235, 89, 235, 99, 100, 34, 65, 138, 223, 101, 22, 245, 235, 109, 19, 37, 212, 62, 52, 158, 49, 230, 63, 136, 124, 55, 11, 214, 165, 190];
        let bytes = br#"{"version":"0.2.0","files":{"epicd.exe":{"sha256":"f729ad1e8568b3b2c2d1d545c66478742f0bb598c6f7856d269a36eb3035615a","size":8}}}"#;
        let sig = "c7urYVAjy0wsLwqvYh36GYR8InBej2NqLJZ4/K/4YdA0XU+3rWHdD/1G/GQb6q3HFYJ7esHO17gGuB6GMHI6Bg==";
        let m = verify_manifest(bytes, sig, &pk).unwrap();
        assert_eq!(m.files["epicd.exe"].sha256, sha256_hex(b"epicd v2"));
    }

    #[test]
    fn stage_checks_hashes_then_apply_and_rollback() {
        let p = tmp("flow");
        std::fs::write(p.steam.join("secur32.dll"), b"loader v1").unwrap();
        std::fs::write(p.weener.join("epicd.exe"), b"epicd v1").unwrap();
        std::fs::write(p.weener.join("epicd.prev.exe"), b"stale prev").unwrap();
        let m = manifest("0.2.0", &[("secur32.dll", b"loader v1"), ("epicd.exe", b"epicd v2")]);

        // A download that doesn't match is refused and nothing is staged.
        let bad = stage(&p, &m, &|_| Ok(b"tampered".to_vec()));
        assert!(bad.is_err());
        assert!(!p.dir().join("staged.json").exists());

        let files: BTreeMap<&str, &[u8]> = [("secur32.dll", &b"loader v1"[..]), ("epicd.exe", &b"epicd v2"[..])].into();
        stage(&p, &m, &|n| Ok(files[n].to_vec())).unwrap();
        // Not newer than what runs: discarded.
        assert_eq!(apply_staged(&p, "0.2.0").unwrap(), Outcome::Nothing);
        stage(&p, &m, &|n| Ok(files[n].to_vec())).unwrap();
        assert_eq!(apply_staged(&p, "0.1.0").unwrap(), Outcome::Applied { version: "0.2.0".into(), restart: true });
        assert_eq!(std::fs::read(p.weener.join("epicd.exe")).unwrap(), b"epicd v2");
        assert_eq!(std::fs::read(p.weener.join("epicd.prev.exe")).unwrap(), b"epicd v1", "stale .prev replaced");
        // The loader didn't change, so it wasn't touched.
        assert!(!p.weener.join("secur32.prev.dll").exists());

        // 0.2.0 never reaches Steam's UI: rolled back on the 4th start and skipped afterwards.
        for _ in 0..MAX_UNHEALTHY_STARTS {
            assert!(!guard_start(&p, "0.2.0"));
        }
        assert!(guard_start(&p, "0.2.0"));
        assert_eq!(std::fs::read(p.weener.join("epicd.exe")).unwrap(), b"epicd v1");
        stage(&p, &m, &|n| Ok(files[n].to_vec())).unwrap();
        assert_eq!(apply_staged(&p, "0.1.0").unwrap(), Outcome::Nothing, "skipped version isn't applied again");
        let _ = std::fs::remove_dir_all(&p.steam);
    }

    /// An update waits; a newer patch is released and its download fails or doesn't check out: the
    /// waiting one stays and still applies. A newer one that downloads fine replaces it.
    #[test]
    fn newer_patch_replaces_the_waiting_update_only_when_complete() {
        let p = tmp("newer");
        std::fs::write(p.steam.join("secur32.dll"), b"loader v1").unwrap();
        std::fs::write(p.weener.join("epicd.exe"), b"epicd v1").unwrap();
        let v2 = manifest("0.2.0", &[("secur32.dll", b"loader v1"), ("epicd.exe", b"epicd v2")]);
        let f2: BTreeMap<&str, &[u8]> = [("secur32.dll", &b"loader v1"[..]), ("epicd.exe", &b"epicd v2"[..])].into();
        stage(&p, &v2, &|n| Ok(f2[n].to_vec())).unwrap();
        let v3 = manifest("0.3.0", &[("secur32.dll", b"loader v1"), ("epicd.exe", b"epicd v3")]);
        // the network drops halfway, then a file that doesn't match: 0.2.0 still waits
        assert!(stage(&p, &v3, &|n| if n == "epicd.exe" { Err("offline".into()) } else { Ok(b"loader v1".to_vec()) }).is_err());
        assert!(stage(&p, &v3, &|_| Ok(b"tampered".to_vec())).is_err());
        assert!(!p.dir().join("incoming").exists());
        assert_eq!(staged_version(&p).as_deref(), Some("0.2.0"));
        // 0.3.0 downloads fine: it replaces 0.2.0, and the next Steam start installs 0.3.0 directly
        let f3: BTreeMap<&str, &[u8]> = [("secur32.dll", &b"loader v1"[..]), ("epicd.exe", &b"epicd v3"[..])].into();
        stage(&p, &v3, &|n| Ok(f3[n].to_vec())).unwrap();
        assert_eq!(staged_version(&p).as_deref(), Some("0.3.0"));
        assert_eq!(apply_staged(&p, "0.1.0").unwrap(), Outcome::Applied { version: "0.3.0".into(), restart: true });
        assert_eq!(std::fs::read(p.weener.join("epicd.exe")).unwrap(), b"epicd v3");
        let _ = std::fs::remove_dir_all(&p.steam);
    }

    #[test]
    fn healthy_version_is_kept() {
        let p = tmp("healthy");
        std::fs::write(p.weener.join("epicd.exe"), b"epicd v1").unwrap();
        let m = manifest("0.3.0", &[("epicd.exe", b"epicd v3")]);
        stage(&p, &m, &|_| Ok(b"epicd v3".to_vec())).unwrap();
        apply_staged(&p, "0.1.0").unwrap();
        assert!(!guard_start(&p, "0.3.0"));
        mark_healthy(&p, "0.3.0");
        for _ in 0..10 {
            assert!(!guard_start(&p, "0.3.0"));
        }
        assert_eq!(std::fs::read(p.weener.join("epicd.exe")).unwrap(), b"epicd v3");
        let _ = std::fs::remove_dir_all(&p.steam);
    }

    /// The loader is a DLL loaded by steam.exe while epicd replaces it: Windows allows renaming a
    /// loaded DLL, which this checks with a DLL loaded into the test process.
    #[cfg(windows)]
    #[test]
    fn a_loaded_dll_can_be_replaced() {
        use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
        let p = tmp("loaded");
        let dll = p.steam.join("secur32.dll");
        std::fs::copy(r"C:\Windows\System32\version.dll", &dll).unwrap();
        let wide: Vec<u16> = dll.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        assert!(!unsafe { LoadLibraryW(wide.as_ptr()) }.is_null());
        let m = manifest("0.2.0", &[("secur32.dll", b"new loader")]);
        stage(&p, &m, &|_| Ok(b"new loader".to_vec())).unwrap();
        assert_eq!(apply_staged(&p, "0.1.0").unwrap(), Outcome::Applied { version: "0.2.0".into(), restart: false });
        assert_eq!(std::fs::read(&dll).unwrap(), b"new loader");
        assert!(p.weener.join("secur32.prev.dll").exists());
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, b) in files {
            w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn release_zip() {
        let k = key();
        let good: &[u8] = b"new epicd";
        let m = manifest("0.2.0", &[("epicd.exe", good)]);
        let (bytes, sig) = signed(&m, &k);
        let z = zip_of(&[("epicd.exe", good), ("update.json", &bytes), ("update.json.sig", sig.as_bytes()), ("README.md", b"x")]);
        // The signed manifest from the zip, then its files.
        let got = verify_manifest(&read_from_zip(&z, "update.json").unwrap(), std::str::from_utf8(&read_from_zip(&z, "update.json.sig").unwrap()).unwrap(), &k.verifying_key().to_bytes()).unwrap();
        let p = tmp("zip");
        assert!(stage(&p, &got, &|n| read_from_zip(&z, n)).is_ok());
        // A file swapped inside the zip is refused.
        let bad = zip_of(&[("epicd.exe", b"evil"), ("update.json", &bytes), ("update.json.sig", sig.as_bytes())]);
        assert!(stage(&tmp("zipbad"), &got, &|n| read_from_zip(&bad, n)).is_err());
        // A manifest signed by another key is refused.
        let (_, other_sig) = signed(&m, &SigningKey::from_bytes(&[9u8; 32]));
        assert!(verify_manifest(&bytes, &other_sig, &k.verifying_key().to_bytes()).is_err());
        assert!(read_from_zip(&z, "missing.txt").is_err());
    }
}
