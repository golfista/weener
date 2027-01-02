//! Easy Anti-Cheat on Linux ("EAC Linux v2", beta, December 2026), which Fortnite needs through
//! Proton. Epic's requirements (its post of October 2026 as reported by The FPS Review, and the
//! CachyOS wiki; Epic's own page needs a sign-in to read): a kernel and modules signed with a
//! well-known key, Secure Boot and Measured Boot, TPM 2.0, IOMMU without passthrough, kernel
//! lockdown in integrity mode, kexec disabled, the BPF LSM active; not on the Steam Deck. weener
//! checks what it can read before launching such a game and says exactly which one is missing.
//! Easy Anti-Cheat itself always has the last word: this only explains, it changes nothing.
//!
//! No processor or kernel version rule (2026-12-29): "Linux 7.3+" and "AVX-512F" came from
//! areweanticheatyet.com alone; Epic's list names neither, and players run it on processors
//! without AVX-512. The signing key is not checked here (it needs the boot chain's signatures).
//!
//! Every fact is read from the kernel's own files (no root, no external tools):
//!   Secure Boot     efivars SecureBoot-8be4df61-… (4 attribute bytes, then 1 = on)
//!   Measured Boot   the TPM event log /sys/kernel/security/tpm0/binary_bios_measurements exists
//!   TPM 2.0         /sys/class/tpm/tpm0/tpm_version_major = 2
//!   IOMMU           /sys/class/iommu has an entry; passthrough: /proc/cmdline
//!   lockdown        /sys/kernel/security/lockdown, the [selected] mode
//!   kexec           /proc/sys/kernel/kexec_load_disabled = 1 (no such file = not in the kernel)
//!   BPF LSM         "bpf" in /sys/kernel/security/lsm
//!   Steam Deck      DMI board vendor Valve + product Jupiter/Galileo
//! A container (Docker, Podman) usually hides the efivars and /sys/kernel/security: there, what
//! can't be read is unknown, not missing, and goes to the log.
//!
//! Not yet run on a real Linux PC with EAC Linux v2 (needs one).

// The checks only run on Linux; elsewhere only the tests use them.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

/// App names of games that need Easy Anti-Cheat (checked on Linux before launch).
pub const EAC_GAMES: &[&str] = &["Fortnite"];

/// What this PC says about itself. `None` = couldn't be read.
#[derive(Debug, Default, Clone)]
pub struct Facts {
    pub secure_boot: Option<bool>,
    pub measured_boot: Option<bool>,
    pub tpm_major: Option<u32>,
    pub iommu: bool,
    pub iommu_passthrough: bool,
    pub lockdown: Option<String>,
    pub kexec_disabled: bool,
    pub bpf_lsm: Option<bool>,
    pub steam_deck: bool,
    pub container: bool,
}

/// The selected mode in /sys/kernel/security/lockdown, e.g. "none [integrity] confidentiality".
pub fn lockdown_mode(text: &str) -> Option<String> {
    let s = text.find('[')?;
    let e = text[s..].find(']')? + s;
    Some(text[s + 1..e].to_string())
}

/// Whether the kernel command line puts the IOMMU in passthrough mode (the last setting counts).
pub fn passthrough(cmdline: &str) -> bool {
    let mut on = false;
    for a in cmdline.split_whitespace() {
        match a {
            "iommu=pt" | "iommu.passthrough=1" | "amd_iommu=pt" => on = true,
            "iommu=nopt" | "iommu.passthrough=0" => on = false,
            _ => {}
        }
    }
    on
}

/// What's missing, one plain sentence each. Empty = nothing known to be missing.
pub fn missing(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    if f.steam_deck {
        out.push("Steam Deck isn't supported by Easy Anti-Cheat for Linux.".to_string());
        return out;
    }
    match f.secure_boot {
        Some(true) => {}
        Some(false) => out.push("Secure Boot is off. Turn it on in the PC's UEFI settings.".to_string()),
        None if f.container => {}
        None => out.push("Secure Boot isn't available (the PC must boot in UEFI mode with Secure Boot on).".to_string()),
    }
    match f.tpm_major {
        Some(2) => {}
        Some(n) => out.push(format!("A TPM 2.0 is needed (this PC has TPM {n}).")),
        None if f.container => {}
        None => out.push("No TPM was found. Enable TPM 2.0 (fTPM / PTT) in the PC's UEFI settings.".to_string()),
    }
    match f.measured_boot {
        Some(true) => {}
        None if f.container => {}
        _ => out.push("Measured Boot isn't active (the TPM has no boot event log).".to_string()),
    }
    if !f.iommu {
        out.push("IOMMU is off. Enable VT-d / AMD-Vi in the UEFI settings (and intel_iommu=on on Intel).".to_string());
    } else if f.iommu_passthrough {
        out.push("IOMMU is in passthrough mode. Remove iommu=pt from the kernel command line (or add iommu.passthrough=0).".to_string());
    }
    match f.lockdown.as_deref() {
        Some("integrity") | Some("confidentiality") => {}
        Some(m) => out.push(format!("Kernel lockdown must be in integrity mode (it's \"{m}\"). Add lockdown=integrity to the kernel command line.")),
        None if f.container => {}
        None => out.push("Kernel lockdown isn't available in this kernel (integrity mode is needed).".to_string()),
    }
    if !f.kexec_disabled {
        out.push("Kexec must be disabled. Add sysctl.kernel.kexec_load_disabled=1 to the kernel command line.".to_string());
    }
    match f.bpf_lsm {
        Some(true) => {}
        None if f.container => {}
        _ => out.push("The BPF security module isn't active. Add bpf to the lsm= list on the kernel command line.".to_string()),
    }
    out
}

/// What a container hid from the check (for the log).
pub fn unknown(f: &Facts) -> Vec<&'static str> {
    if !f.container {
        return Vec::new();
    }
    [
        (f.secure_boot.is_none(), "Secure Boot"),
        (f.tpm_major.is_none(), "TPM"),
        (f.measured_boot.is_none(), "Measured Boot"),
        (f.lockdown.is_none(), "kernel lockdown"),
        (f.bpf_lsm.is_none(), "BPF LSM"),
    ]
    .into_iter()
    .filter_map(|(u, n)| u.then_some(n))
    .collect()
}

/// Reads the facts from this PC.
#[cfg(target_os = "linux")]
pub fn gather() -> Facts {
    use std::fs::read_to_string as read;
    use std::path::Path;
    let trim = |p: &str| read(p).ok().map(|s| s.trim().to_string());
    let container = Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists();
    let efivar = "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";
    let secure_boot = match std::fs::read(efivar) {
        Ok(b) => Some(b.get(4) == Some(&1)),
        Err(_) if !container && Path::new("/sys/firmware/efi").exists() => Some(false),
        Err(_) => None,
    };
    // Mounted and filled only where the kernel's security files can be seen.
    let lsm = trim("/sys/kernel/security/lsm");
    let vendor = trim("/sys/class/dmi/id/board_vendor").unwrap_or_default();
    let product = trim("/sys/class/dmi/id/product_name").unwrap_or_default();
    Facts {
        secure_boot,
        measured_boot: lsm.is_some().then(|| Path::new("/sys/kernel/security/tpm0/binary_bios_measurements").exists()),
        tpm_major: trim("/sys/class/tpm/tpm0/tpm_version_major").and_then(|s| s.parse().ok()),
        iommu: std::fs::read_dir("/sys/class/iommu").map(|mut d| d.next().is_some()).unwrap_or(false),
        iommu_passthrough: read("/proc/cmdline").map(|c| passthrough(&c)).unwrap_or(false),
        lockdown: read("/sys/kernel/security/lockdown").ok().and_then(|t| lockdown_mode(&t)),
        kexec_disabled: trim("/proc/sys/kernel/kexec_load_disabled").map(|v| v == "1").unwrap_or(true),
        bpf_lsm: lsm.map(|l| l.split(',').any(|m| m == "bpf")),
        steam_deck: vendor.eq_ignore_ascii_case("valve") && ["jupiter", "galileo"].contains(&product.to_ascii_lowercase().as_str()),
        container,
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
        let facts = gather();
        let hidden = unknown(&facts);
        if !hidden.is_empty() {
            crate::log(&format!("{title}: Easy Anti-Cheat check runs in a container that hides: {}", hidden.join(", ")));
        }
        let miss = missing(&facts);
        if !miss.is_empty() {
            // (a known state, not a crash: no text for it in the translations yet, so English)
            return Err(crate::msg::err("launchAntiCheat", serde_json::json!({}), format!("{title} uses Easy Anti-Cheat, which can't run on this PC yet:\n\n• {}", miss.join("\n• "))));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Facts {
        Facts {
            secure_boot: Some(true),
            measured_boot: Some(true),
            tpm_major: Some(2),
            iommu: true,
            iommu_passthrough: false,
            lockdown: Some("integrity".into()),
            kexec_disabled: true,
            bpf_lsm: Some(true),
            steam_deck: false,
            container: false,
        }
    }

    #[test]
    fn parses_lockdown_and_passthrough() {
        assert_eq!(lockdown_mode("none [integrity] confidentiality\n"), Some("integrity".into()));
        assert_eq!(lockdown_mode("[none] integrity confidentiality"), Some("none".into()));
        assert!(passthrough("quiet iommu=pt splash"));
        assert!(!passthrough("iommu=pt iommu.passthrough=0"));
        assert!(!passthrough("quiet amd_iommu=on"));
    }

    #[test]
    fn names_exactly_whats_missing() {
        assert!(missing(&ready()).is_empty());
        let mut f = ready();
        f.kexec_disabled = false;
        f.lockdown = Some("none".into());
        let m = missing(&f);
        assert_eq!(m.len(), 2);
        assert!(m[0].contains("lockdown=integrity"));
        assert!(m[1].contains("kexec_load_disabled=1"));
        let mut deck = ready();
        deck.steam_deck = true;
        assert_eq!(missing(&deck), vec!["Steam Deck isn't supported by Easy Anti-Cheat for Linux.".to_string()]);
        assert_eq!(missing(&Facts::default()).len(), 7);
    }

    #[test]
    fn a_container_hides_facts_without_calling_them_missing() {
        let hidden = Facts { container: true, iommu: true, kexec_disabled: true, ..Facts::default() };
        assert!(missing(&hidden).is_empty());
        assert_eq!(unknown(&hidden).len(), 5);
        assert!(unknown(&ready()).is_empty());
        // What it can read still counts.
        let mut off = hidden.clone();
        off.secure_boot = Some(false);
        off.iommu = false;
        assert_eq!(missing(&off).len(), 2);
    }
}
