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

/// One hidden page opening at a time (the new page is told apart from the ones before it).
static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The host of an address ("store.epicgames.com").
fn host_of(url: &str) -> String {
    url.split("://").nth(1).and_then(|r| r.split(['/', '?', '#', ':']).next()).unwrap_or("").to_ascii_lowercase()
}

/// The registered site of a host ("store.epicgames.com" → "epicgames.com"): a page may land on another
/// host of the same site (Epic's account pages).
fn site(host: &str) -> String {
    let parts: Vec<&str> = host.split('.').collect();
    parts[parts.len().saturating_sub(2)..].join(".")
}

/// Opens `url` in an invisible web view called `name`; returns its CDP target id: a page that wasn't
/// there before and is on `url`'s site (not a pop-up or another page that opened meanwhile).
pub fn open(state: &State, name: &str, url: &str) -> Result<String, String> {
    let _one = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let want = host_of(url);
    let before = page_ids(state);
    let r = state.eval(&format!("!!(window.__weener && __weener.hiddenPage && __weener.hiddenPage.open({}, {}))", json!(name), json!(url)))?;
    if r["result"]["value"] != Value::Bool(true) {
        return Err("Steam's UI couldn't open a hidden page".into());
    }
    let started = Instant::now();
    let until = started + Duration::from_secs(15);
    while Instant::now() < until {
        let found = state.cdp.call("Target.getTargets", json!({}), None).ok().and_then(|t| t["targetInfos"].as_array().cloned()).into_iter().flatten().find(|t| {
            t["type"].as_str() == Some("page")
                && t["targetId"].as_str().is_some_and(|id| !before.contains(id))
                // (on the wanted site; after a moment also a page still blank, as a slow line leaves the
                // view: never some other new page, such as a toast or a chat pop-out that opened meanwhile)
                && (t["url"].as_str().is_some_and(|u| site(&host_of(u)) == site(&want)) || (started.elapsed() > Duration::from_secs(3) && t["url"].as_str().is_none_or(|u| u.is_empty() || u == "about:blank")))
        });
        if let Some(id) = found.and_then(|t| t["targetId"].as_str().map(str::to_string)) {
            mute(state, &id);
            return Ok(id);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    close(state, name);
    Err("the hidden page didn't load".into())
}

/// Silences a hidden page: Epic's store page plays the game's trailer with sound, heard from nowhere
/// while a free game was claimed (user, 2026-12-19: "why does steam randomly play videos?", "is it
/// egs claim games", "can you make the hidden window just muted"). Steam's web view has no mute (its
/// BrowserView methods, checked 2026-12-19) and Steam's sound is one process for every page, so the
/// page itself is made silent, now and on each page it loads next (the session stays attached until
/// the page closes): every video and audio element is muted and the page can't unmute or turn it up,
/// and nothing the page builds with Web Audio reaches the speakers.
const MUTE: &str = r#"(() => { if (window.__weenerMuted) return; window.__weenerMuted = true;
const P = HTMLMediaElement.prototype, md = Object.getOwnPropertyDescriptor(P, 'muted'), vd = Object.getOwnPropertyDescriptor(P, 'volume');
const m = (el) => { try { md.set.call(el, true); vd.set.call(el, 0); } catch (e) {} };
try { Object.defineProperty(P, 'muted', { configurable: true, enumerable: true, get() { return md.get.call(this); }, set() { m(this); } }); } catch (e) {}
try { Object.defineProperty(P, 'volume', { configurable: true, enumerable: true, get() { return vd.get.call(this); }, set() { m(this); } }); } catch (e) {}
try { const play = P.play; P.play = function () { m(this); return play.apply(this, arguments); }; } catch (e) {}
for (const ev of ['loadstart', 'play', 'playing']) document.addEventListener(ev, (e) => { if (e.target instanceof HTMLMediaElement) m(e.target); }, true);
try { document.querySelectorAll('video,audio').forEach(m); } catch (e) {}
try { const c = AudioNode.prototype.connect; AudioNode.prototype.connect = function (d) { if (d instanceof AudioDestinationNode) return d; return c.apply(this, arguments); }; } catch (e) {} })()"#;

/// Mutes the page a session is attached to, once more: a page that moves to another site (Epic's Get
/// for 1000xRESIST took the hidden view to Steam's store page, whose trailer played; user, 2026-12-20:
/// "still hear it") loses the mute added when it opened, so code that drives a hidden page calls this
/// on every step.
pub fn mute_session(state: &State, session: &str) {
    let _ = state.cdp.call("Runtime.evaluate", json!({ "expression": MUTE }), Some(session));
}

fn mute(state: &State, target: &str) {
    let Ok(a) = state.cdp.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }), None) else { return };
    let Some(session) = a["sessionId"].as_str() else { return };
    let _ = state.cdp.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": MUTE }), Some(session));
    let _ = state.cdp.call("Runtime.evaluate", json!({ "expression": MUTE }), Some(session));
}

pub fn close(state: &State, name: &str) {
    let _ = state.eval(&format!("window.__weener && __weener.hiddenPage && __weener.hiddenPage.close({})", json!(name)));
}
