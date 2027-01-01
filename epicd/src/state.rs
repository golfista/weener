//! Shared daemon state.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::accounts::Accounts;
use crate::cdp::Cdp;
use crate::legendary::Legendary;
use crate::log;

pub struct State {
    pub cdp: Arc<Cdp>,
    pub weener_dir: PathBuf,
    /// Steam's folder: weener's parent with the loader (<Steam>/weener); given apart on Linux, where
    /// weener lives in ~/.local/share/weener (its parent isn't Steam's; Steam Deck, 2026-12-16).
    pub steam_dir: PathBuf,
    pub data_dir: PathBuf,
    pub legendary: Legendary,
    pub accounts: Mutex<Accounts>,
    /// SharedJSContext session that epicd is currently attached to.
    pub session: Mutex<Option<String>>,
    pub webhelper_pid: u32,
    pub started: std::time::Instant,
    /// Serialises library-changing work (refresh, imports) so they don't overlap.
    pub library_lock: Mutex<()>,
    /// Epic download queue.
    pub jobs: Mutex<crate::jobs::Queue>,
}

impl State {
    pub fn new(cdp: Arc<Cdp>, weener_dir: PathBuf, steam_dir: PathBuf, webhelper_pid: u32) -> State {
        let data_dir = weener_dir.join("data");
        let _ = std::fs::create_dir_all(&data_dir);
        State {
            cdp,
            legendary: Legendary { exe: weener_dir.join("legendary").join(crate::sys::exe("legendary")) },
            accounts: Mutex::new(Accounts::load(&data_dir)),
            data_dir,
            weener_dir,
            steam_dir,
            session: Mutex::new(None),
            webhelper_pid,
            started: std::time::Instant::now(),
            library_lock: Mutex::new(()),
            jobs: Mutex::new(crate::jobs::Queue::default()),
        }
    }

    pub fn session(&self) -> Option<String> {
        self.session.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Evaluates JS in SharedJSContext.
    pub fn eval(&self, expression: &str) -> Result<Value, String> {
        let session = self.session().ok_or("not attached to Steam's UI")?;
        self.cdp.call("Runtime.evaluate", json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }), Some(&session))
    }

    /// Pushes an event to the UI (`__weener.on(event, …)` listeners).
    pub fn emit(&self, event: &str, payload: Value) {
        if event == "accounts.changed" {
            crate::outside::changed(self, &payload);
        }
        let expr = format!("window.__weener && window.__weener.ipc.emit({}, {})", json!(event), payload);
        // Before epicd has attached to Steam's UI there is nobody to tell (the UI asks for the state
        // when it starts): not worth a log line.
        if self.session().is_none() {
            return;
        }
        if let Err(e) = self.eval(&expr) {
            log(&format!("emit {event} failed: {e}"));
        }
    }

    pub fn library_file(&self) -> PathBuf {
        self.data_dir.join("library.json")
    }
}
