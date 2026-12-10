//! Easy Anti-Cheat on Linux ("EAC Linux v2", beta, late 2026), which Fortnite needs through
//! Proton. Its requirements (see CLAUDE.md §1.4): Linux kernel 7.3+, Secure Boot and Measured
//! Boot, TPM 2.0, IOMMU, kernel lockdown in integrity mode and an AVX-512F CPU; not supported on
//! Steam Deck (or Steam Frame without a PC). weener checks them before launching such a game and
//! says exactly which one is missing.
//!
//! Every fact is read from the kernel's own files (no root, no external tools):
//!   kernel          /proc/sys/kernel/osrelease
//!   Secure Boot     efivars SecureBoot-8be4df61-… (4 attribute bytes, then 1 = on)
//!   Measured Boot   the TPM event log /sys/kernel/security/tpm0/binary_bios_measurements exists
//!   TPM 2.0         /sys/class/tpm/tpm0/tpm_version_major = 2
//!   IOMMU           /sys/class/iommu has an entry
//!   lockdown        /sys/kernel/security/lockdown, the [selected] mode
//!   AVX-512F        "avx512f" in /proc/cpuinfo flags
//!   Steam Deck      DMI board vendor Valve + product Jupiter/Galileo
//!
//! Not yet run on a real Linux PC with EAC Linux v2 (needs one).

// The checks only run on Linux; elsewhere only the tests use them.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// App names of games that need Easy Anti-Cheat (checked on Linux before launch).
pub const EAC_GAMES: &[&str] = &["Fortnite"];

#[derive(Debug, Default, Clone)]
pub struct Facts {
    pub kernel: Option<String>,
    pub secure_boot: Option<bool>,
    pub measured_boot: bool,
    pub tpm_major: Option<u32>,
    pub iommu: bool,
    pub lockdown: Option<String>,
    pub avx512f: bool,
    pub steam_deck: bool,
}

/// (major, minor) of a kernel release such as "7.3.1-arch1-1".
pub fn kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut it = release.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty());
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// The selected mode in /sys/kernel/security/lockdown, e.g. "none [integrity] confidentiality".
pub fn lockdown_mode(text: &str) -> Option<String> {
    let s = text.find('[')?;
    let e = text[s..].find(']')? + s;
    Some(text[s + 1..e].to_string())
}

/// What's missing, one plain sentence each. Empty = all requirements met.
pub fn missing(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    if f.steam_deck {
        out.push("Steam Deck isn't supported by Easy Anti-Cheat for Linux.".to_string());
        return out;
    }
    match f.kernel.as_deref().and_then(kernel_version) {
        Some(v) if v >= (7, 3) => {}
        Some((a, b)) => out.push(format!("Linux kernel 7.3 or newer is needed (this PC runs {a}.{b}).")),
        None => out.push("Couldn't read the Linux kernel version (7.3 or newer is needed).".to_string()),
    }
    match f.secure_boot {
        Some(true) => {}
        Some(false) => out.push("Secure Boot is off. Turn it on in the PC's UEFI settings.".to_string()),
        None => out.push("Secure Boot isn't available (the PC must boot in UEFI mode with Secure Boot on).".to_string()),
    }
    match f.tpm_major {
        Some(2) => {}
        Some(n) => out.push(format!("A TPM 2.0 is needed (this PC has TPM {n}).")),
        None => out.push("No TPM was found. Enable TPM 2.0 (fTPM / PTT) in the PC's UEFI settings.".to_string()),
    }
    if !f.measured_boot {
        out.push("Measured Boot isn't active (the TPM has no boot event log).".to_string());
    }
    if !f.iommu {
        out.push("IOMMU is off. Enable VT-d / AMD-Vi in the UEFI settings (and intel_iommu=on on Intel).".to_string());
    }
    match f.lockdown.as_deref() {
        Some("integrity") | Some("confidentiality") => {}
        Some(m) => out.push(format!("Kernel lockdown must be in integrity mode (it's \"{m}\"). Add lockdown=integrity to the kernel command line.")),
        None => out.push("Kernel lockdown isn't available in this kernel (integrity mode is needed).".to_string()),
    }
    if !f.avx512f {
        out.push("This CPU doesn't support AVX-512F, which Easy Anti-Cheat for Linux needs.".to_string());
    }
    out
}

/// Reads the facts from this PC.
#[cfg(target_os = "linux")]
pub fn gather() -> Facts {
    use std::fs::read_to_string as read;
    use std::path::Path;
    let trim = |p: &str| read(p).ok().map(|s| s.trim().to_string());
    let efivar = "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
    let secure_boot = if Path::new("/sys/firmware/efi").exists() { std::fs::read(efivar).ok().map(|b| b.get(4) == Some(&1)).or(Some(false)) } else { None };
    let vendor = trim("/sys/class/dmi/id/board_vendor").unwrap_or_default();
    let product = trim("/sys/class/dmi/id/product_name").unwrap_or_default();
    Facts {
        kernel: trim("/proc/sys/kernel/osrelease"),
        secure_boot,
        measured_boot: Path::new("/sys/kernel/security/tpm0/binary_bios_measurements").exists(),
        tpm_major: trim("/sys/class/tpm/tpm0/tpm_version_major").and_then(|s| s.parse().ok()),
        iommu: std::fs::read_dir("/sys/class/iommu").map(|mut d| d.next().is_some()).unwrap_or(false),
        lockdown: read("/sys/kernel/security/lockdown").ok().and_then(|t| lockdown_mode(&t)),
        avx512f: read("/proc/cpuinfo").map(|t| t.lines().any(|l| l.starts_with("flags") && l.split_whitespace().any(|f| f == "avx512f"))).unwrap_or(false),
        steam_deck: vendor.eq_ignore_ascii_case("valve") && ["jupiter", "galileo"].contains(&product.to_ascii_lowercase().as_str()),
    }
}

/// Before launching `app` on Linux: Err with the message to show if EAC can't run here.
pub fn check_before_launch(app: &str, title: &str) -> Result<(), String> {
    if !cfg!(target_os = "linux") || !EAC_GAMES.contains(&app) {
        let _ = title;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        let miss = missing(&gather());
        if !miss.is_empty() {
            return Err(format!("{title} uses Easy Anti-Cheat, which can't run on this PC yet:\n\n• {}", miss.join("\n• ")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Facts {
        Facts {
            kernel: Some("7.3.2-arch1-1".into()),
            secure_boot: Some(true),
            measured_boot: true,
            tpm_major: Some(2),
            iommu: true,
            lockdown: Some("integrity".into()),
            avx512f: true,
            steam_deck: false,
        }
    }

    #[test]
    fn parses_kernel_and_lockdown() {
        assert_eq!(kernel_version("7.3.1-arch1-1"), Some((7, 3)));
        assert_eq!(kernel_version("6.12.0-generic"), Some((6, 12)));
        assert_eq!(lockdown_mode("none [integrity] confidentiality\n"), Some("integrity".into()));
        assert_eq!(lockdown_mode("[none] integrity confidentiality"), Some("none".into()));
    }

    #[test]
    fn names_exactly_whats_missing() {
        assert!(missing(&ready()).is_empty());
        let mut f = ready();
        f.kernel = Some("6.14.0".into());
        f.lockdown = Some("none".into());
        let m = missing(&f);
        assert_eq!(m.len(), 2);
        assert!(m[0].contains("7.3") && m[0].contains("6.14"));
        assert!(m[1].contains("lockdown=integrity"));
        let mut deck = ready();
        deck.steam_deck = true;
        assert_eq!(missing(&deck), vec!["Steam Deck isn't supported by Easy Anti-Cheat for Linux.".to_string()]);
        assert_eq!(missing(&Facts::default()).len(), 7);
    }
}
