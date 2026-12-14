//! Reaches Steam UI objects that Steam keeps inside its own code and never exports, by reading a
//! Steam function's closure scope over CDP (`Runtime.getProperties` → `[[Scopes]]`) and handing the
//! object to weener's UI as a window property. Read-only on Steam's side: nothing of Steam's is changed
//! here, the UI decides what to do with the object.
//!
//! Used for Steam's notification list (the bell's "Notifications" menu; user, 2026-12-13: "make it show
//! here when it claims a free game successfully"): that list is the instance of Steam's server
//! notification store, which only Steam's own code can name.

use serde_json::{json, Value};

use crate::state::State;

const GROUP: &str = "weener-scope";

/// Finds Steam's notification list store and sets it as `window.__weenerSteamNotifStore`.
/// Ok(true) when found.
pub fn expose_notification_store(state: &State) -> Result<bool, String> {
    // A NotificationStore method that names the server store (Steam's Test… helpers call it): its
    // closure holds the store. Found by what it is, never by Steam's minified names.
    let fn_expr = "(() => { const p = window.NotificationStore && Object.getPrototypeOf(window.NotificationStore); \
        return p && ['TestWishlist','TestGift','TestGeneralAnnouncement','TestTradeOffer'].map((k) => p[k]).find((f) => typeof f === 'function'); })()";
    let test = "function (...xs) { const i = xs.findIndex((x) => { try { return !!x && Array.isArray(x.m_rgNotificationRollups) \
        && typeof x.ProcessNewNotificationPayload === 'function' && typeof x.ProcessNotifications === 'function'; } catch (e) { return false; } }); \
        if (i >= 0) window.__weenerSteamNotifStore = xs[i]; return i; }";
    expose(state, fn_expr, test)
}

fn expose(state: &State, fn_expr: &str, test: &str) -> Result<bool, String> {
    let session = state.session().ok_or("not attached to Steam's UI")?;
    let s = Some(session.as_str());
    let cdp = &state.cdp;
    let found = (|| -> Result<bool, String> {
        let f = cdp.call("Runtime.evaluate", json!({ "expression": fn_expr, "objectGroup": GROUP }), s)?;
        let Some(fid) = f["result"]["objectId"].as_str().map(str::to_string) else { return Ok(false) };
        let props = cdp.call("Runtime.getProperties", json!({ "objectId": fid, "ownProperties": true }), s)?;
        let Some(scopes) = props["internalProperties"].as_array().into_iter().flatten().find(|p| p["name"] == json!("[[Scopes]]")).and_then(|p| p["value"]["objectId"].as_str()) else {
            return Ok(false);
        };
        let list = cdp.call("Runtime.getProperties", json!({ "objectId": scopes, "ownProperties": true }), s)?;
        for sc in list["result"].as_array().into_iter().flatten() {
            let Some(id) = sc["value"]["objectId"].as_str() else { continue };
            if sc["value"]["description"] == json!("Global") {
                continue;
            }
            let vars = cdp.call("Runtime.getProperties", json!({ "objectId": id, "ownProperties": true }), s)?;
            // objects made from a class (not plain objects, arrays, maps or functions)
            let cands: Vec<Value> = vars["result"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["value"]["type"] == json!("object") && v["value"]["subtype"].is_null() && !matches!(v["value"]["className"].as_str(), None | Some("Object")))
                .filter_map(|v| v["value"]["objectId"].as_str().map(|o| json!({ "objectId": o })))
                .collect();
            for chunk in cands.chunks(200) {
                let r = cdp.call("Runtime.callFunctionOn", json!({ "objectId": fid, "functionDeclaration": test, "arguments": chunk, "returnByValue": true }), s)?;
                if r["result"]["value"].as_i64().is_some_and(|i| i >= 0) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    })();
    let _ = cdp.call("Runtime.releaseObjectGroup", json!({ "objectGroup": GROUP }), s);
    found
}
