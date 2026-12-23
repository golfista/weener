//! An "Epic Games" tab in TabMaster, the Decky plugin that arranges Big Picture's library tabs (user,
//! 2026-12-16: "it also needs to add tabs in the library with that plugin that adds tabs", then "Both":
//! weener's own tab without TabMaster, a TabMaster tab with it).
//!
//! TabMaster keeps its tabs in `~/homebrew/settings/TabMaster/settings.json` (`usersDict.<Steam account
//! id>.tabs`), reads them once when it loads and writes its own copy back on every change, so the tab
//! is written only while TabMaster isn't running (not installed, or before it loads); it shows the next
//! time TabMaster loads. Added once per Steam account: a tab the person deletes stays deleted.
//! The tab is TabMaster's own kind: a collection filter on weener's "Epic Games" collection.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

fn settings_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(home.join("homebrew").join("settings").join("TabMaster").join("settings.json"))
}

/// Adds the tab to TabMaster's settings text for this account, unless one with that collection is
/// there. Returns the new text, or None when nothing changes. Pure, unit-tested.
pub fn with_epic_tab(text: &str, account: &str, collection_id: &str, title: &str, tab_id: &str) -> Option<String> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    if !v["usersDict"].is_object() {
        return None;
    }
    if !v["usersDict"][account].is_object() {
        v["usersDict"][account] = json!({ "tabs": {} });
    }
    if !v["usersDict"][account]["tabs"].is_object() {
        v["usersDict"][account]["tabs"] = json!({});
    }
    let tabs = v["usersDict"][account]["tabs"].as_object_mut()?;
    let has = tabs.values().any(|t| t["filters"].as_array().is_some_and(|f| f.iter().any(|f| f["type"] == "collection" && f["params"]["id"].as_str() == Some(collection_id))));
    if has {
        return None;
    }
    let position = tabs.values().filter_map(|t| t["position"].as_i64()).max().map(|p| p + 1).unwrap_or(0);
    tabs.insert(
        tab_id.to_string(),
        json!({
            "id": tab_id,
            "title": title,
            "position": position,
            "filters": [{ "type": "collection", "inverted": false, "params": { "id": collection_id, "name": title } }],
            "filtersMode": "and",
            "categoriesToInclude": 1,
            "autoHide": false,
            "sortByOverride": -1,
        }),
    );
    serde_json::to_string_pretty(&v).ok()
}

/// Once per account: the tab into TabMaster's settings (`running`: TabMaster is loaded now, so it
/// waits). `{ added, reason }`.
pub fn ensure(data: &Path, account: &str, collection_id: &str, title: &str, running: bool) -> Value {
    let done_file = data.join("tabmaster.json");
    let mut done: Value = std::fs::read_to_string(&done_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    if done[account] == json!(true) {
        return json!({ "added": false, "reason": "done" });
    }
    let Some(file) = settings_file() else { return json!({ "added": false, "reason": "noHome" }) };
    let Ok(text) = std::fs::read_to_string(&file) else { return json!({ "added": false, "reason": "noTabMaster" }) };
    if running {
        return json!({ "added": false, "reason": "running" });
    }
    let id = format!("weener-epic-{account}");
    let reason = match with_epic_tab(&text, account, collection_id, title, &id) {
        None => "already",
        Some(new) => {
            let _ = std::fs::write(file.with_extension("json.weener-bak"), &text);
            if let Err(e) = crate::sys::write_atomic(&file, new) {
                crate::log(&format!("TabMaster: couldn't add the Epic Games tab: {e}"));
                return json!({ "added": false, "reason": "writeFailed" });
            }
            crate::log("TabMaster: Epic Games tab added (shows when TabMaster next loads)");
            "added"
        }
    };
    done[account] = json!(true);
    let _ = crate::sys::write_atomic(&done_file, done.to_string());
    json!({ "added": reason == "added", "reason": reason })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_once_after_the_last_tab() {
        let t = r#"{"usersDict":{"42":{"tabs":{"AllGames":{"id":"AllGames","title":"All Games","position":4},"Switch":{"id":"Switch","title":"Switch","position":3,"filters":[{"type":"collection","inverted":false,"params":{"id":"srm-x","name":"Switch"}}]}}}},"tags":[]}"#;
        let out = with_epic_tab(t, "42", "uc-epic", "Epic Games", "weener-epic-42").unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        let tab = &v["usersDict"]["42"]["tabs"]["weener-epic-42"];
        assert_eq!(tab["position"], 5);
        assert_eq!(tab["filters"][0]["params"]["id"], "uc-epic");
        assert_eq!(v["tags"], json!([]));
        // a second time: already there
        assert!(with_epic_tab(&out, "42", "uc-epic", "Epic Games", "weener-epic-42").is_none());
        // another account gets its own list
        let other = with_epic_tab(t, "7", "uc-epic", "Epic Games", "weener-epic-7").unwrap();
        let v: Value = serde_json::from_str(&other).unwrap();
        assert_eq!(v["usersDict"]["7"]["tabs"]["weener-epic-7"]["position"], 0);
        assert!(with_epic_tab("not json", "42", "uc-epic", "Epic Games", "x").is_none());
    }
}
