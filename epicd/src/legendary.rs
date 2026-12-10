//! Driver for the bundled legendary CLI (pinned version, `weener\legendary\legendary.exe`).
//! Each Epic account has its own config folder, passed as `LEGENDARY_CONFIG_PATH`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;


#[derive(Clone)]
pub struct Legendary {
    pub exe: PathBuf,
}

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Legendary {
    pub fn available(&self) -> bool {
        self.exe.exists()
    }

    /// Runs `legendary -y <args>` with the account's config folder. Never interactive.
    pub fn run(&self, config: &Path, args: &[&str]) -> Result<Output, String> {
        if !self.available() {
            return Err(format!("legendary not found at {}", self.exe.display()));
        }
        let _ = std::fs::create_dir_all(config);
        let out = crate::sys::hide_window(&mut Command::new(&self.exe))
            .arg("-y")
            .args(args)
            .env("LEGENDARY_CONFIG_PATH", config)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run legendary: {e}"))?;
        Ok(Output {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// Runs a command that prints JSON on stdout.
    pub fn json(&self, config: &Path, args: &[&str]) -> Result<Value, String> {
        let out = self.run(config, args)?;
        if !out.ok {
            return Err(last_error(&out.stderr));
        }
        serde_json::from_str(out.stdout.trim()).map_err(|e| format!("legendary {} returned invalid JSON: {e}", args.join(" ")))
    }
}

/// The most useful line of legendary's stderr (its log lines look like `[cli] ERROR: ...`).
pub fn last_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines
        .iter()
        .rev()
        .find(|l| l.contains("ERROR") || l.contains("CRITICAL"))
        .or(lines.last())
        .map(|l| l.to_string())
        .unwrap_or_else(|| "legendary failed".into())
}

/// Reads `user.json` from an account's config folder: (account_id, display name).
pub fn read_user(config: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(config.join("user.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let id = v["account_id"].as_str()?.to_string();
    let name = v["displayName"].as_str().unwrap_or(&id).to_string();
    Some((id, name))
}
