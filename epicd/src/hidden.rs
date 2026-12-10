//! Web pages nobody needs to see, loaded headless (user, 2026-12-09: "no opening weird chromium
//! windows, do everything headless in the background"). Steam's browser engine ignores CDP's
//! `hidden` and opens a window for any new target, so the UI opens an invisible Steam web view
//! (SteamClient.BrowserView, never shown; ui/src/steam/hiddenPage.ts) and epicd drives the page it
//! loads over CDP like any other.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::State;

fn page_ids(state: &State) -> HashSet<String> {
    state
        .cdp
        .call("Target.getTargets", json!({}), None)
        .ok()
        .and_then(|t| t["targetInfos"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter(|t| t["type"].as_str() == Some("page"))
        .filter_map(|t| t["targetId"].as_str().map(str::to_string))
        .collect()
}

/// Opens `url` in an invisible web view called `name`; returns its CDP target id.
pub fn open(state: &State, name: &str, url: &str) -> Result<String, String> {
    let before = page_ids(state);
    let r = state.eval(&format!("!!(window.__weener && __weener.hiddenPage && __weener.hiddenPage.open({}, {}))", json!(name), json!(url)))?;
    if r["result"]["value"] != Value::Bool(true) {
        return Err("Steam's UI couldn't open a hidden page".into());
    }
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        if let Some(id) = page_ids(state).into_iter().find(|id| !before.contains(id)) {
            return Ok(id);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    close(state, name);
    Err("the hidden page didn't load".into())
}

pub fn close(state: &State, name: &str) {
    let _ = state.eval(&format!("window.__weener && __weener.hiddenPage && __weener.hiddenPage.close({})", json!(name)));
}
