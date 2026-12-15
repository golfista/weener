//! Epic accounts signed in to weener. Stored in `weener\data\accounts.json`; each account's
//! legendary config lives in `weener\data\accounts\<account id>\`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub display_name: String,
    pub active: bool,
    pub added_at: u64,
    /// When it was last used on this PC (signed in, made active); lists show the most recent first,
    /// like Steam's own account list (user, 2026-12-08).
    #[serde(default)]
    pub last_used: u64,
}

pub struct Accounts {
    file: PathBuf,
    root: PathBuf,
    pub list: Vec<Account>,
}

impl Accounts {
    pub fn load(data_dir: &Path) -> Accounts {
        let file = data_dir.join("accounts.json");
        // a damaged accounts.json falls back to its .bak instead of loading as no accounts (and the next
        // sign-in saving a file with one; review 2026-12-15 nit)
        let list = crate::sys::read_json_or_bak(&file).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let root = data_dir.join("accounts");
        // legendary keeps each login in plain text there (it must read it): only this Windows user,
        // SYSTEM and administrators may open the folder (security review, 2026-12-09).
        let _ = std::fs::create_dir_all(&root);
        let r = root.clone();
        let data = data_dir.to_path_buf();
        std::thread::spawn(move || {
            crate::secret::restrict_folder(&r);
            // Sign-ins saved before encryption existed: encrypted now.
            for d in std::fs::read_dir(&r).into_iter().flatten().flatten() {
                crate::secret::migrate(&d.path().join("web-session.json"));
            }
            crate::secret::migrate(&data.join("eos-token.json"));
            crate::secret::migrate(&data.join("social-chat.json"));
            // Also when local-network transfer isn't running (no sockets from the loader).
            crate::secret::migrate(&data.join("lan-identity.json"));
        });
        Accounts { file, root, list }
    }

    pub fn save(&self) -> Result<(), String> {
        let _ = std::fs::create_dir_all(self.file.parent().unwrap());
        let text = serde_json::to_string_pretty(&self.list).map_err(|e| e.to_string())?;
        crate::sys::write_keep_bak(&self.file, text).map_err(|e| e.to_string())
    }

    pub fn config_dir(&self, id: &str) -> PathBuf {
        // Account ids are Epic's 32 hex digits (or weener's "pending-<time>"): nothing else can
        // name a folder here (a ".." would reach outside; security review, 2026-12-09).
        let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        self.root.join(if safe.is_empty() { "invalid".to_string() } else { safe })
    }

    /// A fresh folder for a login that hasn't told us its account id yet.
    pub fn pending_dir(&self) -> PathBuf {
        self.root.join(format!("pending-{}", now()))
    }

    /// The accounts, most recently used on this PC first (the active one counts as just used).
    pub fn by_last_used(&self) -> Vec<&Account> {
        let mut v: Vec<&Account> = self.list.iter().collect();
        v.sort_by_key(|a| std::cmp::Reverse(if a.active { u64::MAX } else { a.last_used.max(a.added_at) }));
        v
    }

    pub fn active(&self) -> Option<&Account> {
        self.list.iter().find(|a| a.active).or(self.list.first())
    }

    /// Adds or refreshes an account. The first account becomes active.
    pub fn upsert(&mut self, id: &str, display_name: &str) {
        if let Some(a) = self.list.iter_mut().find(|a| a.id == id) {
            a.display_name = display_name.to_string();
            a.last_used = now();
        } else {
            let active = self.list.is_empty();
            self.list.push(Account { id: id.to_string(), display_name: display_name.to_string(), active, added_at: now(), last_used: now() });
        }
    }

    pub fn set_active(&mut self, id: &str) -> Result<(), String> {
        if !self.list.iter().any(|a| a.id == id) {
            return Err("unknown account".into());
        }
        let t = now();
        for a in &mut self.list {
            // The account being left was in use until now too: it comes right after the new one,
            // as in Steam's own list.
            if a.active || a.id == id {
                a.last_used = t;
            }
            a.active = a.id == id;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) {
        let was_active = self.list.iter().any(|a| a.id == id && a.active);
        self.list.retain(|a| a.id != id);
        if was_active {
            if let Some(first) = self.list.first_mut() {
                first.active = true;
            }
        }
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The person's nicknames for their accounts (`accountNicknames` in settings.json, `{ id: nickname }`).
pub fn nicknames(data_dir: &Path) -> serde_json::Value {
    std::fs::read_to_string(data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).map(|s| s["accountNicknames"].clone()).unwrap_or(serde_json::Value::Null)
}

/// The nickname an account has, when it has one.
pub fn nickname_of(nicknames: &serde_json::Value, id: &str) -> Option<String> {
    nicknames[id].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

/// The name weener shows for an account: its nickname, else Epic's name. Everything epicd sends the UI
/// as an account's name goes through this (review 2026-12-15 B10: the Free games page showed the real
/// Epic name to people who nicknamed their accounts to hide it).
pub fn shown_name(nicknames: &serde_json::Value, id: &str, real: &str) -> String {
    nickname_of(nicknames, id).unwrap_or_else(|| real.to_string())
}

#[cfg(test)]
mod nickname_tests {
    #[test]
    fn nickname_replaces_the_epic_name() {
        let n = serde_json::json!({ "a1": "  Main ", "a2": "  " });
        assert_eq!(super::shown_name(&n, "a1", "RealName"), "Main");
        assert_eq!(super::shown_name(&n, "a2", "Other"), "Other");
        assert_eq!(super::shown_name(&n, "zz", "Third"), "Third");
        assert_eq!(super::shown_name(&serde_json::Value::Null, "a1", "RealName"), "RealName");
    }
}
