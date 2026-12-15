//! A game's prerequisites (VC++ redistributables, Easy Anti-Cheat's service, …), run once before
//! its first launch, like Steam's install scripts ("Running install script" while launching,
//! Steam's "Install script failed" dialog when one fails). legendary records them in the account's
//! `installed.json` (`prereq_info`: path in the game folder, arguments, `installed` once done) but
//! never runs them itself when driven without a console. Games the Epic Games Launcher installed
//! already had theirs run by it.

use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct Prereq {
    pub name: String,
    pub exe: PathBuf,
    pub args: String,
    pub dir: PathBuf,
}

fn read(cfg: &Path) -> Option<Value> {
    std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// The prerequisite still to run for `app` with this legendary config, if any.
pub fn pending(cfg: &Path, app: &str) -> Option<Prereq> {
    let installed = read(cfg)?;
    let game = installed.get(app)?;
    let info = game.get("prereq_info").filter(|i| i.is_object())?;
    if info["installed"].as_bool() == Some(true) {
        return None;
    }
    let install = PathBuf::from(game["install_path"].as_str()?);
    // inside the game's folder only: no `..`, no absolute path or drive (the file runs elevated)
    let rel = info["path"].as_str().filter(|p| !p.is_empty() && !p.contains(':') && !p.starts_with(['/', '\\']) && !p.split(['/', '\\']).any(|c| c == ".."))?;
    // The Epic Games Launcher installed this copy: it ran the prerequisites already.
    if launcher_installed(app, &install) {
        mark_installed(cfg, app);
        return None;
    }
    let exe = install.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_else(|| install.clone());
    let ids: Vec<&str> = info["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    let name = info["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string).or_else(|| (!ids.is_empty()).then(|| ids.join(", "))).unwrap_or_else(|| exe.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
    Some(Prereq { name, exe, args: info["args"].as_str().unwrap_or_default().to_string(), dir })
}

/// Whether the Epic Games Launcher installed this game at this folder and ran its prerequisites
/// (classic manifests or the per-user launcher's installations.jsonl; egl.rs).
fn launcher_installed(app: &str, install: &Path) -> bool {
    crate::egl::installed_with_prereqs(app, install)
}

/// Records that the prerequisites ran (legendary's own flag, so it agrees).
pub fn mark_installed(cfg: &Path, app: &str) {
    let Some(mut installed) = read(cfg) else { return };
    let Some(info) = installed.get_mut(app).and_then(|g| g.get_mut("prereq_info")).and_then(|i| i.as_object_mut()) else { return };
    info.insert("installed".into(), Value::Bool(true));
    if let Ok(text) = serde_json::to_string_pretty(&installed) {
        let _ = crate::sys::write_atomic(cfg.join("installed.json"), text);
    }
}

/// Easy Anti-Cheat (EOS) for a game that ships it, when Windows' EAC service hasn't registered the
/// game yet. Fortnite's own launcher installs it on its first start, behind a UAC prompt, while the
/// one-time sign-in code weener got for it ages: a 6-minute wait made it expire and Fortnite couldn't
/// sign in (second-PC tester, 2026-12-09). Run here first, like the other prerequisites, before the
/// code is made: the game's own `EasyAntiCheat_EOS_Setup.exe install <productid>`.
pub fn eac_pending(install: &Path) -> Option<Prereq> {
    let settings = find_eac_settings(install, 0)?;
    let v: Value = std::fs::read_to_string(&settings).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())?;
    let product = v["productid"].as_str().filter(|p| !p.is_empty())?.to_string();
    let dir = settings.parent()?.to_path_buf();
    let exe = dir.join("EasyAntiCheat_EOS_Setup.exe");
    if !exe.is_file() || eac_registered(&product) {
        return None;
    }
    Some(Prereq { name: "Easy Anti-Cheat".into(), exe, args: format!("install {product}"), dir })
}

/// `<folder>/EasyAntiCheat/Settings.json` within a few levels of the game folder.
fn find_eac_settings(dir: &Path, depth: u32) -> Option<PathBuf> {
    let here = dir.join("EasyAntiCheat").join("Settings.json");
    if here.is_file() {
        return Some(here);
    }
    if depth >= 4 {
        return None;
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subs.sort();
    subs.iter().find_map(|d| find_eac_settings(d, depth + 1))
}

/// Whether Windows' EAC (EOS) service lists the product (HKLM …\EasyAntiCheat_EOS ProductsInstalled).
#[cfg(windows)]
fn eac_registered(product: &str) -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (key, name) = (w("SOFTWARE\\WOW6432Node\\EasyAntiCheat_EOS"), w("ProductsInstalled"));
    let mut buf = vec![0u16; 4096];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as _, &mut len) } == 0;
    if !ok {
        return false;
    }
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2)]);
    text.trim_end_matches('\0').split(';').any(|p| p.trim().eq_ignore_ascii_case(product))
}
#[cfg(not(windows))]
fn eac_registered(_: &str) -> bool {
    true
}

/// Runs it and waits. Windows asks for administrator rights when the installer needs them.
pub fn run(p: &Prereq) -> Result<(), String> {
    if !p.exe.is_file() {
        return Err(format!("{} is missing from the game's folder", p.exe.display()));
    }
    match crate::sys::run_installer(&p.exe, &p.args, &p.dir)? {
        // 3010/1641: done, a restart is wanted; 1638: a newer version is already installed.
        0 | 3010 | 1641 | 1638 => Ok(()),
        code => Err(format!("it ended with code {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_and_mark() {
        let dir = std::env::temp_dir().join(format!("weener-prereq-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let inst = serde_json::json!({
            "Sugar": { "install_path": "Z:/nowhere/rl", "prereq_info": { "args": "install x", "ids": ["EAC_Service"], "name": "", "path": "Binaries/Win64/EasyAntiCheat/EasyAntiCheat_EOS_Setup.exe" } },
            "Plain": { "install_path": "Z:/nowhere/p", "prereq_info": null }
        });
        std::fs::write(dir.join("installed.json"), inst.to_string()).unwrap();
        let p = pending(&dir, "Sugar").expect("pending");
        assert_eq!(p.name, "EAC_Service");
        assert_eq!(p.args, "install x");
        assert!(p.exe.ends_with("EasyAntiCheat_EOS_Setup.exe"));
        assert!(pending(&dir, "Plain").is_none());
        mark_installed(&dir, "Sugar");
        assert!(pending(&dir, "Sugar").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod eac_tests {
    #[test]
    fn eac_install_only_when_unregistered() {
        let dir = std::env::temp_dir().join(format!("weener-eac-{}", std::process::id()));
        let eac = dir.join("Game").join("Binaries").join("Win64").join("EasyAntiCheat");
        std::fs::create_dir_all(&eac).unwrap();
        crate::sys::write_atomic(eac.join("EasyAntiCheat_EOS_Setup.exe"), b"").unwrap();
        // A product no PC has registered: the setup is due.
        crate::sys::write_atomic(eac.join("Settings.json"), "\u{feff}{\"productid\": \"weener-test-not-registered\"}").unwrap();
        let p = super::eac_pending(&dir).expect("unregistered product: setup due");
        assert_eq!(p.args, "install weener-test-not-registered");
        assert!(!super::eac_registered("weener-test-not-registered"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On a PC where Fortnite has run (opt-in: cargo test -- --ignored).
    #[test]
    #[ignore]
    fn fortnite_registered_here() {
        assert!(super::eac_registered("prod-fn"));
    }
}
