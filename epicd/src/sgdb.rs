//! SteamGridDB in one click (onboarding, user 2026-12-08): signs the person in to SteamGridDB with
//! their Steam account in Steam's own browser (already signed in to Steam Community), and reads
//! *their own* API key from the site, creating one when they have none. Never a shared key.
//!
//! SteamGridDB's login is Steam OpenID 2.0 returning to `/login/steam` (session cookie
//! `PHPSESSID`); the key is `GET /api/public/prefs` → `user.api_key`, created with
//! `POST /api/v2/users/apikey` (what its Preferences → API page does). The page runs in a minimised
//! Steam browser window that closes when done. The key is never written to a log.

use crate::state::State;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ORIGIN: &str = "https://www.steamgriddb.com";

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn openid_url() -> String {
    let ns = "http://specs.openid.net/auth/2.0";
    let sel = "http://specs.openid.net/auth/2.0/identifier_select";
    format!(
        "https://steamcommunity.com/openid/login?openid.ns={}&openid.mode=checkid_setup&openid.identity={}&openid.claimed_id={}&openid.realm={}&openid.return_to={}",
        enc(ns),
        enc(sel),
        enc(sel),
        enc(ORIGIN),
        enc(&format!("{ORIGIN}/login/steam"))
    )
}

/// What the page script reports back.
const STEP: &str = r#"(async () => {
  const host = location.hostname;
  if (host === 'steamcommunity.com') {
    const form = document.querySelector('#openidForm');
    if (form) {
      const btn = form.querySelector('#imageLogin, input[type=submit], button[type=submit]');
      if (btn) btn.click(); else form.submit();
      return { step: 'consent' };
    }
    if (document.querySelector('form[name=logon], #loginForm, .newlogindialog')) return { step: 'steam-signed-out' };
    return { step: 'waiting' };
  }
  if (host.endsWith('steamgriddb.com')) {
    const get = async (u, o) => { const r = await fetch(u, Object.assign({ credentials: 'include' }, o || {})); return { ok: r.ok, status: r.status, body: await r.json().catch(() => null) }; };
    const me = await get('/api/public/user');
    if (!me.ok) return { step: 'sgdb-not-signed-in', status: me.status };
    const prefs = await get('/api/public/prefs');
    const p = prefs.body && (prefs.body.data || prefs.body);
    let key = p && p.user && p.user.api_key;
    if (!key) {
      const made = await get('/api/v2/users/apikey', { method: 'POST' });
      const d = made.body && made.body.data;
      key = typeof d === 'string' ? d : d && (d.api_key || d.key);
      if (!key) return { step: 'create-failed', status: made.status };
    }
    return { step: 'done', key };
  }
  return { step: 'waiting' };
})()"#;

/// Runs the whole flow; returns the person's SteamGridDB API key.
pub fn fetch_own_key(state: &Arc<State>) -> Result<String, String> {
    let cdp = &state.cdp;
    // Headless: an invisible Steam web view (hidden.rs), never a window.
    let target = crate::hidden::open(state, "sgdb", &openid_url())?;
    let result = (|| -> Result<String, String> {
        let attached = cdp.call("Target.attachToTarget", json!({ "targetId": target, "flatten": true }), None)?;
        let session = attached["sessionId"].as_str().unwrap_or_default().to_string();
        let start = Instant::now();
        let mut consents = 0;
        let mut last = String::new();
        while start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(800));
            let r = cdp.call("Runtime.evaluate", json!({ "expression": STEP, "awaitPromise": true, "returnByValue": true }), Some(&session));
            let v: Value = match r {
                Ok(v) => v["result"]["value"].clone(),
                Err(_) => continue, // navigating
            };
            let step = v["step"].as_str().unwrap_or("waiting").to_string();
            if step != last {
                crate::log(&format!("steamgriddb setup: {step}{}", v["status"].as_u64().map(|s| format!(" (HTTP {s})")).unwrap_or_default()));
                last = step.clone();
            }
            match step.as_str() {
                "done" => return v["key"].as_str().filter(|k| !k.is_empty()).map(str::to_string).ok_or_else(|| "SteamGridDB sent no key".to_string()),
                "consent" => {
                    consents += 1;
                    if consents > 3 {
                        return Err("Steam's sign-in page didn't go through".into());
                    }
                }
                "steam-signed-out" => return Err("Steam's browser isn't signed in to Steam Community. Open the Community tab once, then try again.".into()),
                "create-failed" => return Err("SteamGridDB didn't create an API key".into()),
                "sgdb-not-signed-in" if start.elapsed() > Duration::from_secs(20) => return Err("SteamGridDB didn't sign you in".into()),
                // Landed on SteamGridDB's return page without a usable page script: go to the site.
                "sgdb-not-signed-in" => {}
                _ => {}
            }
        }
        Err("SteamGridDB took too long".into())
    })();
    crate::hidden::close(state, "sgdb");
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn openid_url_is_encoded() {
        let u = super::openid_url();
        assert!(u.starts_with("https://steamcommunity.com/openid/login?openid.ns=http%3A%2F%2Fspecs.openid.net%2Fauth%2F2.0&"));
        assert!(u.contains("openid.return_to=https%3A%2F%2Fwww.steamgriddb.com%2Flogin%2Fsteam"));
    }
}
