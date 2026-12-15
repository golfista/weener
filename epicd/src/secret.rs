//! Secrets at rest (security review, 2026-12-09: "as secure as Steam"). Files holding sign-ins
//! (Epic website cookies, the EOS token, the LAN key, the Epic chat log) are encrypted for the
//! Windows user with DPAPI, the protection Windows and Chromium use for saved passwords: another
//! Windows user, or a copy of the disk, can't read them. A file written before this (plain text)
//! is still read, and is encrypted the next time it is written. Linux: owner-only file (0600).

use std::path::Path;

const MAGIC: &[u8] = b"WEENER-DPAPI1\n";

pub fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut out = MAGIC.to_vec();
    out.extend(protect(data)?);
    let tmp = path.with_extension("tmp-secret");
    crate::sys::write_atomic(&tmp, &out)?;
    restrict(&tmp);
    std::fs::rename(&tmp, path)
}

pub fn read(path: &Path) -> Option<Vec<u8>> {
    let b = std::fs::read(path).ok()?;
    match b.strip_prefix(MAGIC) {
        Some(blob) => unprotect(blob),
        None => Some(b), // written before encryption; encrypted on its next write
    }
}

/// Saves a plain-text file from before encryption existed again, encrypted (nothing if missing
/// or already encrypted).
pub fn migrate(path: &Path) {
    if path.exists() && !is_encrypted(path) {
        if let Some(b) = read(path) {
            let _ = write(path, &b);
        }
    }
}

/// Whether the file is saved encrypted (false: plain text from before, or missing).
pub fn is_encrypted(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.starts_with(MAGIC))
}

pub fn read_string(path: &Path) -> Option<String> {
    String::from_utf8(read(path)?).ok()
}

#[cfg(windows)]
fn protect(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe { CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let v = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData as _) };
    Ok(v)
}

#[cfg(windows)]
fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe { CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output) };
    if ok == 0 {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(output.pbData as _) };
    Some(v)
}

#[cfg(not(windows))]
fn protect(data: &[u8]) -> std::io::Result<Vec<u8>> {
    Ok(data.to_vec())
}
#[cfg(not(windows))]
fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    Some(blob.to_vec())
}

#[cfg(unix)]
fn restrict(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn restrict(_: &Path) {}

/// Folders holding legendary's logins (its own plain-text user.json, which legendary must read):
/// only this Windows user, SYSTEM and administrators may open them (Steam's folder lets every
/// local user in). Applied once per folder; Linux: 0700.
/// Does the folder have its own access list, not inherited from its parent (what step 1 below
/// sets)? None when Windows can't say.
#[cfg(windows)]
fn dacl_protected(dir: &Path) -> Option<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{GetSecurityDescriptorControl, DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED};
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut sd: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let r = unsafe { GetNamedSecurityInfoW(wide.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd) };
    if r != 0 || sd.is_null() {
        return None;
    }
    let (mut control, mut rev) = (0u16, 0u32);
    let ok = unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut rev) } != 0;
    unsafe { LocalFree(sd as _) };
    ok.then_some(control & SE_DACL_PROTECTED != 0)
}

pub fn restrict_folder(dir: &Path) {
    #[cfg(windows)]
    {
        let marker = dir.join(".weener-acl");
        // The folder's own list is what counts, not the marker: a data folder copied back from a
        // backup or moved carries the marker but inherits its new parent's list again (PC2,
        // 2026-12-15: data\accounts restored with BUILTIN\Users full control).
        if dacl_protected(dir) == Some(true) {
            return;
        }
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(d), Ok(u)) if !u.is_empty() => format!("{d}\\{u}"),
            _ => return,
        };
        // 1. The folder alone: its own list (you, SYSTEM, administrators), inherited by what's in it.
        //    Never /T here: on files the inheritable entries don't apply, and /inheritance:r left
        //    legendary's user.json with an empty list nobody could open (2026-12-09).
        // 2. Everything inside drops its own entries and inherits the folder's.
        let run = |args: &[std::ffi::OsString]| -> bool {
            let mut cmd = crate::sys::windows_command("icacls");
            cmd.args(args);
            crate::sys::hide_window(&mut cmd);
            match cmd.output() {
                Ok(o) if o.status.success() => true,
                Ok(o) => (crate::log(&format!("secret: icacls failed for {}: exit {:?}", dir.display(), o.status.code())), false).1,
                Err(e) => (crate::log(&format!("secret: icacls for {}: {e}", dir.display())), false).1,
            }
        };
        let s = |x: &str| std::ffi::OsString::from(x);
        let folder = [dir.as_os_str().to_owned(), s("/inheritance:r"), s("/grant:r"), s(&format!("{user}:(OI)(CI)F")), s("/grant:r"), s("*S-1-5-18:(OI)(CI)F"), s("/grant:r"), s("*S-1-5-32-544:(OI)(CI)F"), s("/Q")];
        let mut inside = dir.as_os_str().to_owned();
        inside.push("\\*");
        let children = [inside, s("/reset"), s("/T"), s("/C"), s("/Q")];
        if run(&folder) && run(&children) {
            let _ = crate::sys::write_atomic(&marker, b"");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(test)]
mod tests {
    /// The lockdown must leave files inside readable and writable by this user (2026-12-09:
    /// legendary's user.json ended with an empty permission list).
    #[cfg(windows)]
    #[test]
    fn restricted_folder_stays_usable() {
        let dir = std::env::temp_dir().join(format!("weener-acl-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("acct")).unwrap();
        std::fs::write(dir.join("acct").join("user.json"), b"{}").unwrap();
        super::restrict_folder(&dir);
        assert!(dir.join(".weener-acl").exists(), "lockdown didn't finish");
        assert_eq!(std::fs::read(dir.join("acct").join("user.json")).unwrap(), b"{}");
        std::fs::write(dir.join("acct").join("user.json"), b"{\"a\":1}").unwrap();
        std::fs::write(dir.join("acct").join("new.json"), b"x").unwrap();
        assert_eq!(std::fs::read(dir.join("acct").join("new.json")).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("weener-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.json");
        super::write(&p, b"{\"token\":\"abc\"}").unwrap();
        let raw = std::fs::read(&p).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("abc") || cfg!(not(windows)));
        assert_eq!(super::read(&p).unwrap(), b"{\"token\":\"abc\"}");
        std::fs::write(&p, b"plain").unwrap();
        assert_eq!(super::read(&p).unwrap(), b"plain");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
