//! Requests from the UI (`__weener.call(method, params)`), each handled on its own thread so
//! long work (sign-in, legendary) never blocks Steam's UI or other requests.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::state::State;
use crate::{VERSION, art, egl, jobs, legendary, log, login, msg};


pub fn handle(state: Arc<State>, payload: String) {
    std::thread::spawn(move || {
        let Ok(req) = serde_json::from_str::<Value>(&payload) else {
            log(&format!("bad IPC payload ({} bytes)", payload.len()));
            return;
        };
        let id = req["id"].as_u64().unwrap_or(0);
        let method = req["method"].as_str().unwrap_or("").to_string();
        let params = req["params"].clone();
        // A panic in a handler answers with an error instead of leaving the UI's promise waiting forever
        // (review 2026-12-15 R11); the shared mutexes are taken poison-tolerant, so it can't cascade.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(&state, &method, &params))).unwrap_or_else(|_| Err(msg::err("internalError", json!({}), "internal error (see weener's crash report)")));
        if let Err(e) = &result {
            // The same failure of the same call is logged once a minute (with no account signed
            // in, achievements.get failed three times a second; second-PC tester, 2026-12-09).
            // Logs stay English: a message's code is taken off (msg.rs).
            let plain = msg::english(e);
            if log_once_a_minute(&method, &plain) {
                log(&format!("{method} failed: {plain}"));
            }
        }
        // The English text as before; a message with a code also gives the code and its values (4th argument).
        let expr = msg::reply_expr(id, &result);
        if let Err(e) = state.eval(&expr) {
            log(&format!("IPC reply to {method} failed: {e}"));
        }
    });
}

/// The imported games not yet back in the folder they were in before the import (and still
/// installed): (AppName, Steam app id, old folder).
fn import_remaining(state: &State, journal: &Value) -> Vec<(String, Value, String)> {
    let lib = read_library(state);
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    journal["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let (app, from) = (g["appName"].as_str()?, g["from"].as_str()?);
            let now = lib["games"].as_array().into_iter().flatten().find(|x| x["appName"].as_str() == Some(app)).and_then(|x| x["installed"]["path"].as_str())?;
            (norm(now) != norm(from)).then(|| (app.to_string(), g["appId"].clone(), from.to_string()))
        })
        .collect()
}

/// A launcher game's title: its own, else Epic's public catalog, else its AppName.
fn launcher_title(g: &Value) -> String {
    let app = g["appName"].as_str().unwrap_or_default();
    g["title"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .or_else(|| crate::links::catalog_title(g["namespace"].as_str().unwrap_or(""), g["catalogItemId"].as_str().unwrap_or("")))
        .unwrap_or_else(|| app.to_string())
}

/// Epic could not be reached (the UI turns code `epicUnreachable` into Steam's "no connection" failure, installs.ts).
pub fn epic_unreachable() -> String {
    msg::err("epicUnreachable", json!({}), "Epic can't be reached. Check your internet connection and try again.")
}

/// "Sign in to an Epic account that owns this game first" (the UI sends the person to weener's sign-in on code `noOwner`).
pub fn no_owner() -> String {
    msg::err("noOwner", json!({}), "Sign in to an Epic account that owns this game first")
}

/// True when this call's failure wasn't logged in the last minute (keyed by call and message).
fn log_once_a_minute(method: &str, error: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static SEEN: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let key = format!("{method}\u{1}{error}");
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    if m.get(&key).is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60)) {
        return false;
    }
    if m.len() > 500 {
        m.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
    }
    m.insert(key, now);
    true
}

/// One of epicd's own calls, from another part of epicd (the local network's requests).
pub fn call_local(state: &Arc<State>, method: &str, p: &Value) -> Result<Value, String> {
    dispatch(state, method, p)
}

fn dispatch(state: &Arc<State>, method: &str, p: &Value) -> Result<Value, String> {
    match method {
        // weener's UI failed to start or threw while starting (ui/src/boot/early.ts): into the log
        "uiError" => {
            let stage = p["stage"].as_str().unwrap_or("?");
            let msg: String = p["message"].as_str().unwrap_or("").chars().take(1500).collect();
            log(&format!("UI error ({stage}): {}", msg.replace('\n', " | ")));
            // before the UI said hello it didn't start: ask; after, quietly (with stats on)
            if crate::UI_HELLO.load(std::sync::atomic::Ordering::SeqCst) {
                crate::crash::report(&format!("ui-{stage}"), &msg);
            } else {
                crate::crash::ask_and_report(&format!("ui-{stage}"), &msg);
            }
            Ok(json!(true))
        }
        "hello" => {
            crate::UI_HELLO.store(true, std::sync::atomic::Ordering::SeqCst);
            log(&format!("UI says hello: {p}"));
            Ok(json!({ "epicd": VERSION }))
        }
        "status" => Ok(json!({
            "version": VERSION,
            "pid": std::process::id(),
            "webhelperPid": state.webhelper_pid,
            "uptimeSecs": state.started.elapsed().as_secs(),
            "legendary": state.legendary.available(),
        })),

        "accounts.list" => Ok(accounts_json(state)),
        "accounts.login" => {
            // a free-game claim for another account stops and puts the active session back first
            let _pause = crate::freegames::pause_claims();
            // The UI shows the login in Steam's main-window browser, with Steam's own browser
            // identity (presenting it as Chrome made Epic's Cloudflare check loop).
            // Adding an account: Steam's browser may still be signed in to Epic's website, which
            // would hand back the same account. The active account's website session is kept in
            // its folder and the browser is signed out locally (Epic's logout page would end that
            // session for good); it comes back when the add ends or is left.
            let fresh = p["fresh"].as_bool() == Some(true);
            // A sign-in already under way is cancelled (and the active account's website session put
            // back) before this one starts: the button never stays grey (2026-12-09).
            if LOGIN_WATCHING.load(std::sync::atomic::Ordering::SeqCst) {
                login::CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
                let until = std::time::Instant::now() + Duration::from_secs(5);
                while LOGIN_WATCHING.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            login::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
            if fresh {
                if let Some(dir) = active_dir(state) {
                    match login::save_web_session(&state.cdp, &dir) {
                        Ok(kept) => log(&format!("adding an account: active account's website session kept: {kept}")),
                        Err(e) => log(&format!("adding an account: couldn't keep the website session: {e}")),
                    }
                }
                let _ = login::clear_web_session(&state.cdp);
            }
            start_browser_login(state.clone(), fresh);
            Ok(json!({ "started": true, "loginUrl": login::LOGIN_URL }))
        }
        // The sign-in's Cancel: ends it; an add puts the active account's website session back.
        // Steam's main browser address during a sign-in (login.rs: when its pages aren't debug targets)
        "accounts.browserUrl" => {
            crate::login::note_browser_url(p["url"].as_str().unwrap_or(""));
            Ok(json!(true))
        }
        "accounts.loginCancel" => {
            if LOGIN_WATCHING.load(std::sync::atomic::Ordering::SeqCst) {
                login::CANCEL.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(json!(true))
        }
        "accounts.importLauncher" => {
            let state = state.clone();
            std::thread::spawn(move || finish_login(&state, false, |cfg| state.legendary.run(cfg, &["auth", "--import"]).map(|o| (o.ok, o.stderr))));
            Ok(json!({ "started": true }))
        }
        // A link that signs Steam's browser in to Epic's website as an account (default: the
        // active one) and then opens `url`. Contains a one-time exchange code.
        "accounts.webSession" => {
            let cfg = {
                let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                let id = match p["id"].as_str() {
                    Some(id) => id.to_string(),
                    None => a.list.iter().find(|x| x.active).or(a.list.first()).map(|x| x.id.clone()).ok_or_else(|| msg::err("noAccount", json!({}), "no Epic account"))?,
                };
                a.config_dir(&id)
            };
            let code = match login::exchange_code(&cfg) {
                Some(c) => c,
                None => {
                    // Expired token: any legendary command refreshes it.
                    let _ = state.legendary.run(&cfg, &["status", "--json"]);
                    login::exchange_code(&cfg).ok_or_else(|| msg::err("noSignInCode", json!({}), "couldn't get a sign-in code from Epic"))?
                }
            };
            // Only Epic's own sites as the page to open after (the link holds a one-time sign-in
            // code; security review, 2026-12-09).
            // (host cut at \ and @ too: a browser reads "evil.com\.epicgames.com" as evil.com; review 2026-12-15 nit)
            let target = p["url"].as_str().unwrap_or("https://store.epicgames.com/");
            let host = target.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#', '\\', '@']).next()).unwrap_or("").to_ascii_lowercase();
            if !["epicgames.com", "fortnite.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}"))) {
                return Err("not an Epic page".into());
            }
            Ok(json!({ "url": login::web_session_url(&code, target) }))
        }
        // Whether Steam's browser is signed in to Epic's website/store (cookies, read locally).
        "accounts.webStatus" => Ok(json!({ "signedIn": login::web_signed_in(&state.cdp)? })),
        // An Epic account linked to a Steam account (user, 2026-12-09: "everytime i switch to that
        // user it will switch the egs account as well … but i can still manually only change the egs
        // acc"): settings.json "steamLinks" { steamId64: epicAccountId }.
        // Steam's saved sign-ins (config/loginusers.vdf): login name → SteamID64, so the link
        // picker (Steam's Change account window) can link the Steam account chosen there.
        "steam.loginUsers" => {
            let steam = state.data_dir.parent().and_then(|w| w.parent()).ok_or("no Steam folder")?;
            let text = std::fs::read_to_string(steam.join("config").join("loginusers.vdf")).unwrap_or_default();
            Ok(json!(login_users(&text).into_iter().map(|(id, name)| json!({ "steamId": id, "accountName": name })).collect::<Vec<_>>()))
        }
        "accounts.steamLink" => {
            let steam = p["steamId"].as_str().filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())).ok_or("steamId missing")?;
            let file = state.data_dir.join("settings.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut s: Value = read_settings_file(&file)?;
            if !s["steamLinks"].is_object() {
                s["steamLinks"] = json!({});
            }
            match p["id"].as_str() {
                Some(id) => s["steamLinks"][steam] = json!(id),
                None => {
                    s["steamLinks"].as_object_mut().map(|m| m.remove(steam));
                }
            }
            write_settings_file(&file, &s)?;
            state.emit("settings.changed", json!({ "key": "steamLinks", "value": s["steamLinks"] }));
            Ok(json!(true))
        }
        // Steam started signed in to this Steam account: its linked Epic account becomes active, once
        // per Steam start (a UI reload or an epicd restart doesn't undo a manual switch). Steam's web
        // helper is new at every Steam start, and only then.
        "accounts.steamLogin" => {
            let steam = p["steamId"].as_str().unwrap_or("").to_string();
            let marker = state.data_dir.join("steam-link-applied.json");
            let now = json!({ "steam": steam, "webhelper": state.webhelper_pid });
            let seen: Value = std::fs::read_to_string(&marker).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            if steam.is_empty() || seen == now {
                return Ok(json!(false));
            }
            let _ = crate::sys::write_atomic(&marker, now.to_string());
            let settings: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
            let Some(id) = settings["steamLinks"][steam.as_str()].as_str().map(str::to_string) else { return Ok(json!(false)) };
            let usable = {
                let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                let exists = a.list.iter().any(|x| x.id == id && !x.active);
                exists && a.config_dir(&id).join("user.json").exists()
            };
            if !usable {
                return Ok(json!(false));
            }
            log("Steam account with a linked Epic account: switching to it");
            dispatch(state, "accounts.setActive", &json!({ "id": id }))?;
            Ok(json!(true))
        }
        "accounts.setActive" => {
            let _pause = crate::freegames::pause_claims();
            let id = p["id"].as_str().ok_or("id missing")?;
            let (before, after) = {
                let mut accts = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                let before = accts.list.iter().find(|a| a.active).map(|a| accts.config_dir(&a.id));
                let switched = accts.list.iter().find(|a| a.active).map(|a| a.id.as_str()) != Some(id);
                accts.set_active(id)?;
                accts.save()?;
                (before.filter(|_| switched), accts.config_dir(id))
            };
            // Steam's browser follows the active account: the old account's Epic website session
            // is kept in its folder and the new account's kept session (if any) comes back.
            if let Some(before) = before {
                let kept = login::save_web_session(&state.cdp, &before);
                match login::restore_web_session(&state.cdp, &after) {
                    Ok(back) => log(&format!("account switch: old website session kept: {}, new account's restored: {back}", kept.unwrap_or(false))),
                    Err(e) => log(&format!("account switch: website session: {e}")),
                }
                // Epic's pages open in Steam's browser show the new account (user, 2026-12-09).
                reload_epic_pages(state);
            }
            state.emit("accounts.changed", accounts_json(state));
            library_follow_active(state);
            Ok(json!(true))
        }
        "accounts.remove" => {
            let _pause = crate::freegames::pause_claims();
            let id = p["id"].as_str().ok_or("id missing")?.to_string();
            let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&id);
            if state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().any(|a| a.id == id && a.active) {
                let _ = login::clear_web_session(&state.cdp);
            }
            // its queued and running downloads would fail against the deleted folder (review 2026-12-15 nit)
            jobs::drop_for_account(state, &id);
            let _ = state.legendary.run(&cfg, &["auth", "--delete"]);
            // The sign-in really goes; while it can't, the account stays in the list, with what is still here.
            for f in ["user.json", "web-session.json"] {
                let _ = std::fs::remove_file(cfg.join(f));
                if cfg.join(f).exists() {
                    log(&format!("signing out: {f} couldn't be deleted"));
                    state.emit("accounts.changed", accounts_json(state));
                    return Err(format!("{f} couldn't be deleted"));
                }
            }
            {
                let mut accts = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                accts.remove(&id);
                accts.save()?;
            }
            // Its installed games stay in the library (Steam's Purchase button until an owner signs in).
            let others: Vec<std::path::PathBuf> = {
                let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                a.list.iter().map(|x| a.config_dir(&x.id)).collect()
            };
            let kept = crate::orphans::keep_from(&state.data_dir, &cfg, &others, &read_library(state));
            if kept > 0 {
                log(&format!("account removed: {kept} installed game(s) kept in the library"));
            }
            let _ = std::fs::remove_dir_all(&cfg);
            if crate::avatar::forget(&state.data_dir, &id) {
                state.emit("avatars.changed", crate::avatar::all(&state.data_dir));
            }
            state.emit("accounts.changed", accounts_json(state));
            refresh_library_async(state.clone());
            Ok(json!(true))
        }

        "library.list" => Ok(read_library(state)),
        // Epic friends (social.rs): who's online / playing, chat.
        "social.state" => Ok(crate::social::state_json()),
        // Only what the pill polls every 30 s from social.state (163 KB with 445 friends): where our own account
        // plays elsewhere (performance review 2026-12-15 #6).
        "social.me" => Ok(crate::social::me_json()),
        // "Friends who play" on an Epic game's page (played.rs).
        "social.played" => Ok(crate::played::for_product(p["product"].as_str().ok_or("product missing")?)),
        // The Epic window's status menu: 1 online, 3 away, 7 invisible / 0 offline.
        "social.status" => {
            crate::social::set_epic_status(p["state"].as_i64().unwrap_or(1));
            Ok(json!(true))
        }
        "social.name" => Ok(json!(crate::eos::display_name(p["id"].as_str().ok_or("id missing")?)?)),
        "social.addFriend" => crate::social::add_friend(&state, p["id"].as_str().ok_or("id missing")?),
        "social.setNickname" => crate::social::set_nickname(&state, p["id"].as_str().ok_or("id missing")?, p["name"].as_str().unwrap_or("")),
        "social.block" => crate::social::block(&state, p["id"].as_str().ok_or("id missing")?, p["block"] != json!(false)),
        "social.removeFriend" => crate::social::remove_friend(&state, p["id"].as_str().ok_or("id missing")?),
        "social.addByName" => crate::social::add_by_name(&state, p["name"].as_str().ok_or("name missing")?),
        "social.sendParty" => crate::social::send_party_message(p["text"].as_str().ok_or("text missing")?),
        "social.askToJoin" => {
            crate::eos::request_to_join(p["id"].as_str().ok_or("id missing")?)?;
            Ok(json!(true))
        }
        "social.inviteToParty" => {
            crate::eos::invite_to_party(p["id"].as_str().ok_or("id missing")?)?;
            Ok(json!(true))
        }
        "social.leaveParty" => {
            crate::eos::leave_party()?;
            Ok(json!(true))
        }
        "social.joinParty" => {
            crate::eos::join_party(p["partyId"].as_str().ok_or("partyId missing")?)?;
            Ok(json!(true))
        }
        // Free games (freegames.rs; the claiming is the opt-in add-on, addon.rs): the Free games page.
        "free.status" => Ok(crate::freegames::status(state)),
        "free.list" => Ok(crate::freegames::list_for_ui()),
        "free.claimNow" => {
            crate::addon::claim_now();
            Ok(json!(true))
        }
        "free.waitReason" => Ok(json!(crate::freegames::busy_reason(state))),
        "free.hideList" => Ok(crate::quality::hide_list(state)),
        "free.unplayedList" => Ok(crate::quality::free_unplayed(state)),
        // the active account's order history now (its session is already in Steam's browser), then scores
        "free.recheck" => {
            crate::freegames::recheck(state, p["id"].as_str().ok_or("id missing")?);
            Ok(json!(true))
        }
        // One account's store session signed in by weener (exchange code, hidden page); asked for
        // per account (freegames::web_sign_in_now).
        "free.webSignIn" => {
            // An exchange-code website sign-in is an extra Epic sign-in (CLAUDE.md 1.5): dev installs only,
            // the UI doesn't call it (review 2026-12-15, 2.11)
            if !state.weener_dir.join("dev").exists() {
                return Err("dev installs only".into());
            }
            crate::freegames::web_sign_in_now(state, p["id"].as_str().ok_or("id missing")?);
            Ok(json!(true))
        }
        "free.readOrdersFor" => {
            crate::freegames::read_orders_now(state, p["id"].as_str().ok_or("id missing")?);
            Ok(json!(true))
        }
        "free.readOrders" => {
            let _pause = crate::freegames::pause_claims();
            let id = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone()).ok_or_else(|| msg::err("noActiveAccount", json!({}), "no active account"))?;
            let n = crate::quality::read_orders(state, &id)?;
            let st = state.clone();
            std::thread::spawn(move || crate::quality::refresh(&st));
            Ok(json!({ "orders": n }))
        }
        "social.steamGame" => {
            crate::social::set_steam_game(p["name"].as_str().unwrap_or(""));
            Ok(json!(true))
        }
        "social.dnd" => {
            crate::social::set_dnd(p["on"].as_bool().unwrap_or(false));
            Ok(json!(true))
        }
        "social.away" => {
            crate::social::set_away(p["away"].as_bool().unwrap_or(false));
            Ok(json!(true))
        }
        "social.presenceProps" => {
            *crate::eos::EXTRA_PROPS.lock().unwrap_or_else(|e| e.into_inner()) = Some(p["props"].clone()).filter(|v| v.is_object());
            crate::eos::republish();
            Ok(json!(true))
        }
        // The store country (Steam's), for prices in its currency on both stores' pages.
        // Steam store categories of Epic games' Steam versions (controller support info).
        "steam.categories" => {
            let ids: Vec<u64> = p["appids"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()).take(500).collect();
            Ok(crate::prices::steam_categories(&ids))
        }
        // Steam's notification list (the bell), for weener's own items in it (free games claimed).
        "steam.notificationStore" => crate::steamscope::expose_notification_store(state).map(|ok| json!(ok)),
        "steam.country" => {
            crate::prices::set_country(p["country"].as_str().unwrap_or(""));
            Ok(json!(true))
        }
        "social.rawPresence" => Ok(crate::social::raw_presence(p["id"].as_str().ok_or("id missing")?)),
        "social.xmppPresence" => {
            crate::social::xmpp_presence(p["mode"].as_str().unwrap_or("available"))?;
            Ok(json!(true))
        }
        // Dev installs only: drops the live Epic connection once, as a network blip would (checks
        // that friends stay put through a reconnect).
        "social.testDrop" => {
            if !state.weener_dir.join("dev").exists() {
                return Err("dev installs only".into());
            }
            crate::eos::TEST_DROP.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(json!(true))
        }
        "social.testInGame" => {
            if !state.weener_dir.join("dev").exists() {
                return Err("dev installs only".into());
            }
            crate::eos::test_in_game(p["on"].as_bool().unwrap_or(false));
            Ok(json!(true))
        }
        "social.offline" => {
            crate::social::set_offline(p["offline"].as_bool().unwrap_or(false));
            Ok(json!(true))
        }
        "social.history" => Ok(crate::social::history(p["id"].as_str().ok_or("id missing")?)),
        "social.send" => crate::social::send_message(p["to"].as_str().ok_or("to missing")?, p["text"].as_str().ok_or("text missing")?),
        // Epic launches in progress (Steam's Launching / Stopping states); see launch::Steps.
        "launch.list" => Ok(launches(state)),
        // Steam's answer to its cloud dialog during an Epic launch: "continue" or "retry" (launch.rs).
        // The active Epic account's merged balance (Epic wallet + Epic Rewards) for Steam's balance spot.
        // Steam's own play time for shortcuts (Big Picture's "Last two weeks"), by signed app id.
        "steam.shortcutPlaytime" => {
            let grid = grid_dir(state, &p)?;
            let cfg = grid.parent().ok_or("no config folder")?.join("localconfig.vdf");
            let text = std::fs::read_to_string(&cfg).map_err(|e| e.to_string())?;
            Ok(Value::Object(shortcut_playtime(&text)))
        }
        "wallet.get" => {
            crate::wallet::refresh_async(state.clone(), Duration::from_secs(60));
            Ok(crate::wallet::get(state))
        }
        // Steam's Play already asked which Epic account to use: the launcher doesn't ask again.
        "launch.asked" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let dir = state.data_dir.join("launch");
            let _ = std::fs::create_dir_all(&dir);
            crate::sys::write_atomic(dir.join(format!("{}.asked", crate::launch::file_name(app))), crate::accounts::now().to_string()).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        // The account question of a launch is open / over, for a PC's own program over Steam (ask.rs).
        "ask.open" => crate::ask::open(state, &p, &accounts_json(state)["accounts"]),
        // Epic's sign-in page opens for an "add" asked for outside Steam (outside.rs).
        "accounts.addOpened" => Ok(json!(crate::outside::opened(&state.data_dir, p["id"].as_str().unwrap_or("")))),
        "ask.close" => {
            crate::ask::close(&state.data_dir, p["id"].as_str());
            Ok(json!(true))
        }
        // The texts of a launch's known errors in the page's language (launchtext.rs).
        "launch.texts" => crate::launchtext::store(&state.data_dir, &p["texts"]).map(|_| json!(true)),
        "launch.choice" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            // "retry", Steam's Cloud Conflict answers, a launch choice's index (Steam's chooser), else "continue"
            let choice = match p["choice"].as_str() {
                Some("retry") => "retry",
                Some("keeplocal") => "keeplocal",
                Some("keepremote") => "keepremote",
                Some(s) if !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) => s,
                _ => "continue",
            };
            // only while the launch waits for an answer: a stale file answered the next launch's first dialog (review 2026-12-15 R3)
            if !crate::launch::waiting_for_answer(&state.data_dir, app) {
                return Ok(json!(false));
            }
            crate::sys::write_atomic(state.data_dir.join("launch").join(format!("{}.choice", crate::launch::file_name(app))), choice).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        // A launch's choices (Epic's catalog), for Steam's "choose how to launch" dialog.
        "launch.options" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let file = state.data_dir.join("launch").join(format!("{}.options", crate::launch::file_name(app)));
            Ok(std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!([])))
        }
        // The agreements a launch waits on (eula.rs), for Steam's license dialog; and the person's I Agree.
        "launch.eula" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let file = state.data_dir.join("launch").join(format!("{}.agreements", crate::launch::file_name(app)));
            Ok(std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| v["items"].clone()).unwrap_or(json!([])))
        }
        "launch.eulaAccept" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let key = p["key"].as_str().ok_or("key missing")?;
            let version = p["version"].as_u64().ok_or("version missing")?;
            let file = state.data_dir.join("launch").join(format!("{}.agreements", crate::launch::file_name(app)));
            let v: Value = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no agreement waiting")?;
            // only an agreement this launch is waiting on, for the launch's own account
            if !v["items"].as_array().into_iter().flatten().any(|i| i["key"].as_str() == Some(key) && i["version"].as_u64() == Some(version)) {
                return Err("not an agreement this launch waits on".into());
            }
            let account = v["account"].as_str().filter(|a| a.chars().all(|c| c.is_ascii_hexdigit())).ok_or("no account")?;
            crate::eula::accept(&state.data_dir.join("accounts").join(account), key, version, &state.legendary)?;
            Ok(json!(true))
        }
        // Steam's STOP / CANCEL on an Epic game: the launch closes the game the normal way.
        "launch.stop" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let dir = state.data_dir.join("launch");
            let name = crate::launch::file_name(app);
            // the launch this STOP is for: the fallback below acts only if it is still the same one (review 2026-12-15 B2)
            let Some((launcher_pid, _)) = crate::launch::launch_state(&state.data_dir, app) else {
                return Ok(json!({ "running": false }));
            };
            crate::sys::write_atomic(dir.join(format!("{name}.stop")), b"").map_err(|e| e.to_string())?;
            log(&format!("{app}: stop requested from Steam"));
            // The launcher closes the game (and ends it after 20 s). If it can't (it's gone, or the
            // game left its process group), Fortnite "never stops" (user, 2026-12-15): 30 s after
            // STOP, whatever still runs from the game's own folder is ended here.
            let st = state.clone();
            let app = app.to_string();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(30));
                // The launcher ended the game itself (its .stop file is gone), or the person started the
                // game again (another launcher process): nothing to end.
                if !crate::launch::stop_still_pending(&st.data_dir, &app, launcher_pid) {
                    return;
                }
                let lib = read_library(&st);
                let find = |a: &str| lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(a)).cloned();
                let Some(mut g) = find(&app) else { return };
                if let Some(base) = g["launchVia"].as_str().map(str::to_string) {
                    match find(&base) {
                        Some(b) => g = b,
                        None => return,
                    }
                }
                let Some(folder) = g["installed"]["path"].as_str().filter(|p| !p.is_empty()) else { return };
                let n = crate::sys::end_processes_in(std::path::Path::new(folder));
                if n > 0 {
                    log(&format!("{app}: still running 30 s after STOP; ended {n} process(es) from its folder"));
                }
            });
            Ok(json!({ "running": true }))
        }
        // An Epic game's news for Steam's activity feed and news reader; see news.rs.
        // An Epic Games Launcher link opened inside Steam's browser (ui/src/epic/launcherLinks.ts):
        // a store page or the library is shown by the UI; a game link goes the way of the
        // system's link handler (uri.rs: play or install through Steam).
        // Each Epic game's Steam twin (the same game's Steam app, found by the art pipeline):
        // `{ AppName: steamAppId }`, for the Steam page's news on the Epic game (news.ts).
        "games.steamApps" => Ok(json!(crate::storedata::steam_apps(&state.data_dir))),
        // Steam store data of every Epic game (tags, categories, reviews, Metacritic, languages, Steam Deck
        // rating) from the Steam twin / Epic's tags / ProtonDB, for the UI to write into the overviews
        // (storedata.rs, ui/src/library/storeFields.ts). Answers from the cache; fetches the rest in the
        // background and says `store.changed` when it has more.
        "store.fields" => Ok(crate::storedata::fields(state)),
        // Party invites still open (Steam's UI shows them again after a reload).
        "social.invites" => Ok(crate::eos::pending_invites()),
        "links.open" => {
            let url = p["url"].as_str().ok_or("url missing")?.to_string();
            crate::log("links: Epic Games Launcher link in Steam's browser");
            Ok(match crate::uri::parse(&url) {
                crate::uri::Request::Store(page) => json!({ "store": page }),
                crate::uri::Request::Library => json!({ "library": true }),
                crate::uri::Request::App { .. } => {
                    std::thread::spawn(move || {
                        crate::uri::main(&url);
                    });
                    json!({})
                }
                crate::uri::Request::Other => json!({}),
            })
        }
        "games.news" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            Ok(crate::news::news(&state.data_dir, &app, p["older"] == json!(true)))
        }
        // The links row on an Epic game's page (store page, add-ons, support); see links.rs.
        "games.links" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            let lib = read_library(state);
            let game = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(&app)).cloned().ok_or("not in the library")?;
            let namespace = game["namespace"].as_str().unwrap_or_default().to_string();
            let metadata: Option<Value> = game["owners"].as_array().into_iter().flatten().filter_map(|o| o.as_str()).find_map(|o| {
                let dir = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(o);
                std::fs::read_to_string(dir.join("metadata").join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|m| m["metadata"].clone())
            });
            Ok(crate::links::for_game(&state.data_dir, &app, &namespace, metadata.as_ref()))
        }
        "library.refresh" => {
            refresh_library_async(state.clone());
            Ok(json!({ "started": true }))
        }

        // TabMaster's "Epic Games" tab, once per Steam account (tabmaster.rs): `{ steamAccount, collectionId,
        // title, running }`.
        // Feedback to the developer's private page, with the attachments the person ticked (feedback.rs).
        "feedback.send" => crate::feedback::send(state, &p),
        "tabmaster.ensure" => {
            let acct = p["steamAccount"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())).ok_or("steamAccount missing")?;
            let coll = p["collectionId"].as_str().filter(|c| !c.is_empty()).ok_or("collectionId missing")?;
            Ok(crate::tabmaster::ensure(&state.data_dir, acct, coll, p["title"].as_str().unwrap_or("Epic Games"), p["running"] == json!(true)))
        }
        "launcher.scan" => {
            let lib = read_library(state);
            let imported: Vec<String> = lib["games"].as_array().into_iter().flatten().filter(|g| g["installed"]["accountId"].is_string()).filter_map(|g| g["appName"].as_str().map(str::to_string)).collect();
            let games: Vec<Value> = egl::scan()
                .into_iter()
                .map(|mut g| {
                    let done = g["appName"].as_str().is_some_and(|a| imported.iter().any(|i| i == a));
                    g["imported"] = json!(done);
                    // The per-user launcher's records have no display name: the library's title.
                    if g["title"].is_null() {
                        let app = g["appName"].as_str().unwrap_or_default();
                        // Library first; else Epic's public catalog by namespace and item id (no account
                        // is needed: hex AppNames showed before sign-in; second-PC tester, 2026-12-09).
                        let t = lib["games"].as_array().into_iter().flatten().find(|x| x["appName"].as_str() == Some(app)).and_then(|x| x["title"].as_str()).map(str::to_string);
                        let t = t.unwrap_or_else(|| launcher_title(&g));
                        g["title"] = json!(t);
                    }
                    g
                })
                .collect();
            // the other launchers found, and whether this is Linux (no Windows launcher to look for there)
            let others = crate::thirdparty::found(&games);
            Ok(json!({ "games": games, "launcher": egl::locate(), "others": others, "linux": cfg!(target_os = "linux") }))
        }
        // WEENER's guide, "Find manually": the folder the person chose for the Epic Games Launcher
        // (its program folder or either layout's data folder; empty = back to finding it alone).
        "launcher.setPath" => {
            let path = p["path"].as_str().unwrap_or("").trim().to_string();
            let file = state.data_dir.join("settings.json");
            {
                let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut s: Value = read_settings_file(&file)?;
                s["eglPath"] = if path.is_empty() { Value::Null } else { json!(path) };
                write_settings_file(&file, &s)?;
            }
            log(&format!("launcher: {}", if path.is_empty() { "finding it automatically again".to_string() } else { "folder chosen by hand".to_string() }));
            Ok(egl::locate())
        }
        // Onboarding: SteamGridDB in one click (the person's own key, read from the site while
        // signed in with Steam in Steam's browser). The key is stored, never returned or logged.
        "sgdb.setup" => {
            let key = match crate::sgdb::fetch_own_key(state, p["username"].as_str().unwrap_or("")) {
                Ok(k) => k,
                // no SteamGridDB account yet: the setup shows a username box
                // (offered with the Steam name from loginusers.vdf: the UI's own source can be missing
                // before Steam's friends part has loaded; second PC, 2026-12-12)
                Err(e) if e == crate::sgdb::NEEDS_USERNAME => {
                    let steam = Some(state.steam_dir.join("config").join("loginusers.vdf"));
                    let name = steam.and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| recent_persona(&t)).unwrap_or_default();
                    let suggested: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(25).collect();
                    return Ok(json!({ "needsUsername": true, "suggested": suggested }));
                }
                Err(e) => return Err(e),
            };
            let file = state.data_dir.join("settings.json");
            {
                let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut s: Value = read_settings_file(&file)?;
                s["steamGridDbKey"] = json!(key);
                write_settings_file(&file, &s)?;
            }
            log("steamgriddb setup: key saved");
            state.emit("library.changed", read_library(state));
            Ok(json!({ "connected": true }))
        }
        // Onboarding: the Epic Games Launcher's games into Steam's library folders. Each game is taken
        // over where it is (nothing downloaded), then moved like Steam's Move (a rename on the same
        // drive, a copy across drives) to <library>steamappsepic; the launcher's own files follow
        // (egl::repoint). The launcher is closed first (it would rewrite its files) and, if asked,
        // taken out of Windows startup. It is never uninstalled (user, 2026-12-08).
        // WEENER → Undo Epic Games Launcher import (user, 2026-12-09, "hidden in settings"): the
        // import in reverse, game by game. Each game moves back with Steam's move; when that move
        // finishes, the move job points the launcher at the game's old folder (egl::repoint, as
        // the import did), so a game whose move fails stays pointed at its Steam copy, and nothing
        // the launcher recorded after the import is lost (the whole backup is NOT put back; the
        // second-PC tester's review, 2026-12-09). Windows startup comes back once (the classic Run
        // value, or the per-user launcher's startOnBoot from the backup). Undo stays available
        // until every game is back in its old folder, so a failed move can be undone again.
        // The first-run guide's pictures (Steam with weener, cropped so nothing personal shows).
        // Kept in epicd, asked for only when the guide opens, so Steam's injected script stays small.
        "guide.images" => {
            use base64::Engine as _;
            let jpg = |b: &[u8]| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(b));
            Ok(json!({
                "fortnite": jpg(include_bytes!("../assets/guide-fortnite.jpg")),
                "game": jpg(include_bytes!("../assets/guide-alanwake2.jpg")),
            }))
        }
        "launcher.importInfo" => {
            let j: Value = std::fs::read_to_string(state.data_dir.join("launcher-import.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let remaining = import_remaining(state, &j).len();
            Ok(json!({ "canUndo": remaining > 0, "at": j["at"], "games": remaining }))
        }
        "launcher.undoImport" => {
            let file = state.data_dir.join("launcher-import.json");
            let mut j: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(|| msg::err("noImportToUndo", json!({}), "There is no Epic Games Launcher import to undo"))?;
            if egl::launcher_busy().is_some() {
                return Err(msg::err("launcherDownloading", json!({}), "The Epic Games Launcher is downloading. Let it finish or pause it, then try again."));
            }
            if !egl::close_launcher() {
                return Err(msg::err("launcherWontClose", json!({}), "The Epic Games Launcher didn't close. Close it and try again."));
            }
            if j["startupRestored"] != json!(true) {
                if let Some(v) = j["runValue"].as_str() {
                    egl::restore_startup(v);
                }
                if j["removedStartup"] == json!(true) {
                    if let Some(b) = j["backup"].as_str() {
                        egl::restore_start_on_boot(std::path::Path::new(b));
                    }
                }
                j["startupRestored"] = json!(true);
            }
            let mut queued = 0;
            for (app, app_id, from) in import_remaining(state, &j) {
                let base = std::path::Path::new(&from).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                match dispatch(state, "games.move", &json!({ "appName": app, "appId": app_id, "basePath": base })) {
                    Ok(_) => queued += 1,
                    Err(e) => log(&format!("undo import: couldn't move {app} back: {e}")),
                }
            }
            let _ = crate::sys::write_atomic(&file, serde_json::to_string_pretty(&j).unwrap_or_default());
            log(&format!("undo import: {queued} move(s) back queued"));
            Ok(json!({ "moves": queued }))
        }
        // Puts the launcher's files back from the newest backup (or the one named): the import's
        // backup, before weener changed them.
        "launcher.restoreBackup" => {
            let dir = p["dir"].as_str().map(std::path::PathBuf::from).or_else(|| egl::latest_backup(&state.data_dir)).ok_or_else(|| msg::err("noLauncherBackup", json!({}), "No backup of the Epic Games Launcher's files"))?;
            let n = egl::restore(&dir)?;
            Ok(json!({ "restored": n, "dir": dir.to_string_lossy() }))
        }
        "launcher.migrate" => {
            let games: Vec<(String, u64, String)> = p["games"]
                .as_array()
                .ok_or("games missing")?
                .iter()
                .filter_map(|g| Some((g["appName"].as_str()?.to_string(), g["appId"].as_u64().unwrap_or(0), g["base"].as_str()?.to_string())))
                .collect();
            // The launcher is always closed for the import (it keeps its install list in memory and
            // would write it back over weener's changes); the guide's tick is only "remove it from
            // Windows startup" (second-PC tester, 2026-12-09).
            let startup = p["removeStartup"].as_bool() == Some(true);
            // No Epic account yet (the guide can be finished without one): nothing can be imported
            // (every game needs an owner), so nothing is touched now; the import waits and the UI runs
            // it after the first sign-in (second-PC tester, 2026-12-13).
            if state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().is_none() {
                let _ = crate::sys::write_atomic(state.data_dir.join("launcher-import-pending.json"), serde_json::to_string_pretty(&json!({ "games": p["games"], "removeStartup": startup })).unwrap_or_default());
                log(&format!("launcher migrate: no Epic account yet; {} game(s) wait for the first sign-in", games.len()));
                return Ok(json!({ "started": false, "waiting": true }));
            }
            let _ = std::fs::remove_file(state.data_dir.join("launcher-import-pending.json"));
            let state = state.clone();
            std::thread::spawn(move || {
                let fail = |why: String| {
                    log(&format!("launcher migrate stopped: {}", msg::english(&why)));
                    state.emit("launcher.migrateFailed", msg::event(json!({}), "message", &why));
                };
                // Never in the middle of one of its downloads: it can't be asked to quit, only ended.
                if let Some(app) = egl::launcher_busy() {
                    let lib = read_library(&state);
                    let title = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app.as_str())).and_then(|g| g["title"].as_str()).map(str::to_string);
                    return fail(match title.or((!app.is_empty()).then(|| app.clone())) {
                        Some(t) => msg::err("launcherDownloadingGame", json!({ "game": t }), format!("The Epic Games Launcher is still downloading {t}. Let it finish or pause it, then press Finish again.")),
                        None => msg::err("launcherDownloadingFinish", json!({}), "The Epic Games Launcher is still downloading. Let it finish or pause it, then press Finish again."),
                    });
                }
                if !egl::close_launcher() {
                    return fail(msg::err("launcherWontCloseFinish", json!({}), "The Epic Games Launcher didn't close. Close it and press Finish again."));
                }
                // Before anything changes: a copy of the launcher files the import touches. No copy,
                // no import.
                let backup = match egl::backup(&state.data_dir) {
                    Ok(dir) => {
                        state.emit("launcher.backup", json!({ "dir": dir.as_ref().map(|d| d.to_string_lossy().to_string()) }));
                        dir
                    }
                    Err(e) => return fail(e),
                };
                let run_value = if startup { egl::remove_from_startup() } else { None };
                let pending: Vec<String> = {
                    let lib = read_library(&state);
                    games
                        .iter()
                        .filter(|(app, _, _)| !lib["games"].as_array().into_iter().flatten().any(|g| g["appName"].as_str() == Some(app) && g["installed"]["accountId"].is_string()))
                        .map(|(app, _, _)| app.clone())
                        .collect()
                };
                if !pending.is_empty() {
                    import_from_launcher(&state, &pending);
                    let _ = refresh_library(&state);
                }
                let lib = read_library(&state);
                let mut queued = 0;
                let mut moved_ids: Vec<u64> = Vec::new();
                let mut moved_names: Vec<String> = Vec::new();
                // What the import did, for WEENER's "Undo import" (user, 2026-12-09): the backup,
                // the startup value and each game's folder before the move.
                let mut journal = json!({ "at": crate::accounts::now(), "backup": backup.map(|d| d.to_string_lossy().to_string()), "runValue": run_value, "removedStartup": startup, "games": [] });
                for (app, app_id, _) in &games {
                    if let Some(path) = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).and_then(|g| g["installed"]["path"].as_str()) {
                        journal["games"].as_array_mut().unwrap().push(json!({ "appName": app, "appId": app_id, "from": path }));
                    }
                }
                let _ = crate::sys::write_atomic(state.data_dir.join("launcher-import.json"), serde_json::to_string_pretty(&journal).unwrap_or_default());
                for (app, app_id, base) in &games {
                    let Some(g) = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)) else { continue };
                    let Some(path) = g["installed"]["path"].as_str() else { continue };
                    // imported where it is (a game another launcher installed, or "Keep it where it is")
                    if base.is_empty() {
                        continue;
                    }
                    let parent = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if parent == base.trim_end_matches(['\\', '/']).to_lowercase() {
                        continue; // already in that library
                    }
                    match dispatch(&state, "games.move", &json!({ "appName": app, "appId": app_id, "basePath": base })) {
                        Ok(_) => {
                            queued += 1;
                            moved_ids.push(*app_id);
                            moved_names.push(app.clone());
                        }
                        Err(e) => log(&format!("launcher migrate: couldn't move {app}: {e}")),
                    }
                }
                log(&format!("launcher migrate: {} game(s), {queued} move(s) queued", games.len()));
                state.emit("launcher.migrated", json!({ "games": games.len(), "moves": queued, "movedAppIds": moved_ids, "movedAppNames": moved_names }));
            });
            Ok(json!({ "started": true }))
        }
        // Support-A-Creator through fortnite.com's own requests (sac.rs).
        "sac.current" => Ok(json!({ "creator": crate::sac::current(state)? })),
        "sac.apply" => {
            let creator = crate::sac::apply(state, p["code"].as_str().unwrap_or(""))?;
            let _ = crate::sys::write_atomic(state.data_dir.join("sac.json"), json!({ "at": crate::accounts::now() }).to_string());
            Ok(json!({ "creator": creator }))
        }
        "launcher.import" => {
            let apps: Vec<String> = p["apps"].as_array().ok_or("apps missing")?.iter().filter_map(|a| a.as_str().map(str::to_string)).collect();
            let state = state.clone();
            std::thread::spawn(move || import_from_launcher(&state, &apps));
            Ok(json!({ "started": true }))
        }

        "paths" => Ok(json!({
            "epicd": state.weener_dir.join(crate::sys::exe("epicd")),
            "weenerDir": state.weener_dir,
        })),
        "shortcuts.get" => Ok(crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(json!({}))),
        "shortcuts.remove" => {
            let file = state.data_dir.join("shortcuts.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            let app = p["appName"].as_str().ok_or("appName missing")?;
            // The record of the art weener applied stays, so if the game comes back (same app
            // id) weener still recognises its own grid files and keeps them up to date.
            let removed = map[app].is_object();
            if removed {
                let art = map[app]["artApplied"].take();
                let by = map[app]["artAppliedBy"].take();
                map[app] = json!({ "removed": true, "artApplied": art, "artAppliedBy": by });
            }
            crate::sys::write_keep_bak(&file, map.to_string()).map_err(|e| e.to_string())?;
            Ok(json!(removed))
        }
        "shortcuts.set" => {
            let file = state.data_dir.join("shortcuts.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            let app = p["appName"].as_str().ok_or("appName missing")?;
            // Merge, so fields epicd keeps in the entry (artApplied) survive the UI's updates.
            if !map[app].is_object() {
                map[app] = json!({});
            }
            for (k, v) in p["entry"].as_object().into_iter().flatten() {
                map[app][k.as_str()] = v.clone();
            }
            crate::sys::write_keep_bak(&file, map.to_string()).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        // Art to apply now for one game: only what changed at the source, never the user's own.
        "art.pending" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let app_id = p["appId"].as_u64().ok_or("appId missing")?;
            let env = ArtEnv::new(state, &p)?;
            let lib = read_library(state);
            let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).ok_or("unknown game")?;
            let mut map: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(json!({}));
            let vdf = env.read_vdf();
            art_pending_core(&env, game, &mut map, vdf.as_deref(), app, app_id, true)
        }
        // art.pending for many games at once (performance review 2026-12-15 #2a): `{ steamAccount, games:
        // [{ appName, appId }], maxBytes? }` -> `{ AppName: <art.pending's answer> | { error } }`. The
        // library, shortcuts.json and the account's shortcuts.vdf are parsed once for all of them (the
        // sync made those three parses 213 times). With `maxBytes`, a game whose pictures would take the
        // answer past that many bytes of base64 comes back `{ deferred: true }`: ask it by itself (or in
        // the next batch).
        // Another PC's copy of a game gets this PC's pictures (cover, wide cover, hero, logo) under its
        // id, so Steam's stream screen for it shows the game (acrossPcs.ts): copied only where that id
        // has none of that kind.
        // A weener game's list icon as data for Steam's overview (icons.ts): Steam drops a shortcut's
        // icon when its icon path is set and reads the new one only at its next start (user,
        // 2026-12-16: "steam still needs a restart for some stuff like icons"). The file the shortcut
        // points at, from Steam's file; only weener's own icons (under weener\data\icons).
        "art.iconData" => {
            use base64::Engine as _;
            let grid = grid_dir(state, &p)?;
            let vdf = grid.parent().ok_or("no config folder")?.join("shortcuts.vdf");
            let top = std::fs::read(&vdf).ok().and_then(|b| crate::shortcutsvdf::parse(&b).ok()).ok_or("shortcuts.vdf unreadable")?;
            let mut out = serde_json::Map::new();
            let icons = state.data_dir.join("icons");
            for id in p["appIds"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()) {
                let Some(path) = crate::shortcutsvdf::icon_of(&top, id as u32) else { continue };
                let path = std::path::PathBuf::from(path.trim_matches('"'));
                let inside = path.parent().map(|d| d.to_string_lossy().to_lowercase()) == Some(icons.to_string_lossy().to_lowercase());
                if !inside {
                    continue;
                }
                let fmt = match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
                    Some("ico") => "ico",
                    Some("png") => "png",
                    _ => continue,
                };
                if let Ok(b) = std::fs::read(&path) {
                    if b.len() <= 512 * 1024 {
                        out.insert(id.to_string(), json!({ "data": base64::engine::general_purpose::STANDARD.encode(&b), "format": fmt }));
                    }
                }
            }
            Ok(Value::Object(out))
        }
        "art.mirror" => {
            let grid = grid_dir(state, &p)?;
            let mut copied = 0;
            // ids that have every kind of picture this PC has for the game (nothing left to copy)
            let mut complete: Vec<u64> = Vec::new();
            let names: Vec<String> = std::fs::read_dir(&grid).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            for pair in p["pairs"].as_array().into_iter().flatten() {
                let (Some(from), Some(to)) = (pair[0].as_u64(), pair[1].as_u64()) else { continue };
                let mut has_source = false;
                let mut all = true;
                for suffix in ["", "p", "_hero", "_logo"] {
                    let kind = |id: u64, n: &str| {
                        let stem = format!("{id}{suffix}.");
                        n.starts_with(&stem) && matches!(n[stem.len()..].to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp")
                    };
                    let src = names.iter().find(|n| kind(from, n));
                    has_source |= src.is_some();
                    if names.iter().any(|n| kind(to, n)) {
                        continue;
                    }
                    if let Some(src) = src {
                        let ext = &src[src.rfind('.').map_or(0, |i| i + 1)..];
                        if std::fs::copy(grid.join(src), grid.join(format!("{to}{suffix}.{ext}"))).is_ok() {
                            copied += 1;
                        } else {
                            all = false;
                        }
                    }
                }
                // done when that id has all four kinds (this PC's art may still be arriving: a kind
                // it doesn't have yet is copied on a later try; review 2026-12-16)
                let names_now: Vec<String> = std::fs::read_dir(&grid).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with(&to.to_string())).collect();
                let has_all = ["", "p", "_hero", "_logo"].iter().all(|suffix| {
                    let stem = format!("{to}{suffix}.");
                    names_now.iter().any(|n| n.starts_with(&stem) && matches!(n[stem.len()..].to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"))
                });
                if has_source && all && has_all {
                    complete.push(to);
                }
            }
            Ok(json!({ "copied": copied, "complete": complete }))
        }
        "art.pendingAll" => {
            let games = p["games"].as_array().ok_or("games missing")?;
            let env = ArtEnv::new(state, &p)?;
            let lib = read_library(state);
            let index: HashMap<&str, &Value> = lib["games"].as_array().into_iter().flatten().filter_map(|g| Some((g["appName"].as_str()?, g))).collect();
            let mut map: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(json!({}));
            let vdf = env.read_vdf();
            let max_bytes = p["maxBytes"].as_u64();
            let mut bytes = 0u64;
            let mut out = serde_json::Map::new();
            // the games with no current record are looked up together first (art::warm)
            let batch: Vec<&Value> = games.iter().filter_map(|g| index.get(g["appName"].as_str()?).copied()).collect();
            let mut looked_up = art::warm(&batch, &env.data_dir.join("art"), env.key.as_deref());
            for g in games {
                let (Some(app), Some(app_id)) = (g["appName"].as_str(), g["appId"].as_u64()) else { continue };
                let r = match index.get(app) {
                    None => Err("unknown game".to_string()),
                    Some(game) => art_pending_with(&env, game, &mut map, vdf.as_deref(), app, app_id, true, looked_up.remove(app)),
                };
                out.insert(
                    app.to_string(),
                    match r {
                        Ok(v) => {
                            let size: u64 = v["assets"].as_object().into_iter().flatten().map(|(_, a)| a["b64"].as_str().map_or(0, |b| b.len() as u64)).sum();
                            if size > 0 && max_bytes.is_some_and(|m| bytes > 0 && bytes + size > m) {
                                json!({ "deferred": true })
                            } else {
                                bytes += size;
                                v
                            }
                        }
                        Err(e) => json!({ "error": e }),
                    },
                );
            }
            Ok(Value::Object(out))
        }
        // Per-game settings Steam's Properties pages edit for Epic games
        // (data\gamesettings.json: { AppName: { launchOptions, cloudSync, autoUpdate, … } }).
        // The Proton a game runs with when none is picked (Steam's "Default (…)" line for an Epic game,
        // Linux): `{ name, display }`, or null when no Proton is installed.
        // `installed`: the internal names of the Protons on this PC (Steam's menu lists ones it would download
        // when picked; weener keeps the pick, so Steam wouldn't).
        "proton.default" => {
            let tools = crate::proton::installed(&crate::proton::steam_dir());
            let installed: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
            Ok(crate::proton::choose(&tools, None, None).map(|t| json!({ "name": t.name, "display": t.display, "installed": installed })).unwrap_or(Value::Null))
        }
        // Linux: tools Steam itself has mapped to apps (`{ "<appid>": name }`); for a weener shortcut Steam
        // would run epicd through Proton (the UI sends Play to Properties → Compatibility, which clears it).
        "proton.steamMapped" => {
            let text = std::fs::read_to_string(crate::proton::steam_dir().join("config").join("config.vdf")).unwrap_or_default();
            Ok(Value::Object(crate::proton::steam_mappings(&text).into_iter().filter(|(a, _)| *a != 0).map(|(a, n)| (a.to_string(), json!(n))).collect()))
        }
        "gameSettings.get" => Ok(crate::sys::read_json_or_bak(&state.data_dir.join("gamesettings.json")).unwrap_or(json!({}))),
        "gameSettings.set" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            // compatTool / compatToolLabel: the Proton picked in Steam's Properties → Compatibility (Linux;
            // Steam's internal name and what its menu showed; proton.rs)
            let key = p["key"].as_str().filter(|k| ["launchOptions", "cloudSync", "autoUpdate", "backgroundDownloads", "compatTool", "compatToolLabel"].contains(k)).ok_or("unknown setting")?;
            let file = state.data_dir.join("gamesettings.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut all: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            if !all[app].is_object() {
                all[app] = json!({});
            }
            all[app][key] = p["value"].clone();
            crate::sys::write_keep_bak(&file, all.to_string()).map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        // A game's Epic achievements with the player's progress (`legendary achievements --json`),
        // for Steam's achievements section. Cached in data\achievements\<app>.json; a cached
        // answer older than ACHIEVEMENTS_MAX_AGE is returned and refreshed in the background.
        "achievements.get" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            let file = cache_file(state, "achievements", &app);
            let cached: Option<Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok());
            if let Some(c) = cached {
                if p["refresh"].as_bool() == Some(true) || crate::accounts::now().saturating_sub(c["at"].as_u64().unwrap_or(0)) > ACHIEVEMENTS_MAX_AGE {
                    let st = state.clone();
                    std::thread::spawn(move || {
                        if let Ok(v) = fetch_achievements(&st, &app) {
                            st.emit("achievements.changed", json!({ "appName": app, "data": v }));
                        }
                    });
                }
                return Ok(c);
            }
            fetch_achievements(state, &app)
        }
        // Last cloud-save sync per game (written by `epicd launch`): { AppName: { lastSync, direction, ok, message } }.
        "cloud.get" => {
            let mut out = serde_json::Map::new();
            for e in std::fs::read_dir(state.data_dir.join("cloud")).into_iter().flatten().flatten() {
                let path = e.path();
                let Some(app) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                if let Some(v) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                    out.insert(app, v);
                }
            }
            Ok(json!({ "records": Value::Object(out), "checking": crate::cloud::checking() }))
        }
        // Checks every installed game's saves against Epic's cloud (cloud.rs), at most every 2 minutes.
        "cloud.check" => {
            crate::cloud::check_async(state.clone(), 120);
            Ok(json!(crate::cloud::checking()))
        }
        // Steam's Retry on an Epic game's cloud status: a sync (a conflict moves nothing).
        "cloud.sync" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            crate::cloud::sync_now(state.clone(), app)?;
            Ok(json!(true))
        }
        // weener's own settings (WEENER → Settings): datasettings.json.
        // Steam's Cloud Conflict dialog outside a launch (SteamClient.Cloud.ResolveAppSyncConflict from the
        // Conflict status): keep the local saves (they go up) or the cloud save (it comes down).
        "cloud.resolve" => {
            let app = cloud_app(state, p["appName"].as_str().ok_or("appName missing")?);
            crate::cloud::resolve_now(state.clone(), app, p["keepLocal"].as_bool().ok_or("keepLocal missing")?)?;
            Ok(json!(true))
        }
        // The two times Steam's Cloud Conflict dialog shows (SteamClient.Apps.GetConflictingFileTimestamps):
        // { local, cloud }, Unix seconds, 0 = unknown.
        "cloud.conflict" => {
            let app = cloud_app(state, p["appName"].as_str().ok_or("appName missing")?);
            Ok(crate::cloud::conflict_times(&state.data_dir, &app))
        }
        "settings.get" => Ok(read_settings_file(&state.data_dir.join("settings.json")).unwrap_or(json!({}))),
        "settings.set" => {
            let key = p["key"].as_str().filter(|k| ["cloudSync", "steamGridDbKey", "sgdbOwnKey", "epicPill", "epicPillAfterSteam", "pills", "epicShowBalance", "accountNicknames", "epicAvatar", "homeShelfAdded", "showSteamGameOnEpic", "askAccountOnLaunch", "onboardingDone", "creatorCode", "creatorCodeAuto", "creatorCodeAskedAt", "hideEpicInNonSteam", "hideRestartWhenNotNeeded", "showInSteamOnEpic", "shareStats", "freeGames", "freeGamesClaimer", "freeGamesSteam", "freeGamesOff", "freeGamesHideSlop", "freeGamesHideUnplayed", "socialLogin"].contains(k)).ok_or("unknown setting")?;
            // Which Epic connection weener uses (eos.rs): none or "eos" (the default EOS connection with
            // "In Steam"), "ol" (Epic launcher's own, opt-in), "launcher" (the 2026-12-09 test path).
            if key == "socialLogin" && !(p["value"].is_null() || p["value"].as_str().is_some_and(|v| ["ol", "eos", "launcher"].contains(&v))) {
                return Err("socialLogin: null, \"ol\", \"eos\" or \"launcher\"".into());
            }
            // the account pills' order and which show: [{ id: "epic" | "steam" | "roblox", show }]
            if key == "pills" && !p["value"].as_array().is_some_and(|a| a.len() <= 8 && a.iter().all(|v| v["id"].as_str().is_some_and(|i| ["epic", "steam", "roblox"].contains(&i)) && v["show"].is_boolean())) {
                return Err("pills: a list of { id, show }".into());
            }
            // nicknames for your own Epic accounts: { account id: name } (a name ≤ 32 characters, no
            // control characters; an empty one removes it)
            if key == "accountNicknames"
                && !p["value"].as_object().is_some_and(|o| o.len() <= 32 && o.iter().all(|(k, v)| k.len() <= 64 && v.as_str().is_some_and(|n| n.chars().count() <= 32 && !n.chars().any(char::is_control))))
            {
                return Err("accountNicknames: { account id: name of 32 characters at most }".into());
            }
            if key == "freeGamesOff" && !p["value"].as_array().is_some_and(|a| a.iter().all(|v| v.is_string())) {
                return Err("freeGamesOff: a list of account ids".into());
            }
            let file = state.data_dir.join("settings.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut s: Value = read_settings_file(&file)?;
            s[key] = p["value"].clone();
            write_settings_file(&file, &s)?;
            state.emit("settings.changed", json!({ "key": key, "value": p["value"] }));
            if key == "accountNicknames" {
                drop(_guard);
                state.emit("accounts.changed", accounts_json(state));
                return Ok(json!(true));
            }
            if key == "freeGamesClaimer" {
                crate::addon::wake();
            }
            Ok(json!(true))
        }
        // After the SteamGridDB key changes: the UI re-syncs art (caches see the new input).
        "art.refreshAll" => {
            state.emit("library.changed", read_library(state));
            Ok(json!(true))
        }
        // Account pictures (the Fortnite outfit each account last wore): { accountId: { name, dataUrl } }.
        "avatars.get" => Ok(crate::avatar::all(&state.data_dir)),
        // ...and as finished images for a PC's own program (outside.rs): which are missing, and one drawn.
        "avatars.wanted" => Ok(crate::outside::faces_wanted(state, &accounts_json(state))),
        "avatars.face" => crate::outside::take_face(state, &accounts_json(state), p),
        "art.saveIcon" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let path = art::save_icon(&state.data_dir, app, p["b64"].as_str().ok_or("b64 missing")?)?;
            // an updated icon (not the first): the shortcut moves to the icon's other name, so Steam
            // redraws it (it ignores a rewritten file), unless the person set their own icon
            if p["first"] == false {
                if let (Some(app_id), Ok(grid)) = (p["appId"].as_u64(), grid_dir(state, &p)) {
                    let vdf = grid.parent().map(|c| c.join("shortcuts.vdf"));
                    let current = vdf.and_then(|f| std::fs::read(f).ok()).and_then(|b| crate::shortcutsvdf::parse(&b).ok()).and_then(|top| crate::shortcutsvdf::icon_of(&top, app_id as u32));
                    if let Some(to) = art::icon_repoint(&path, current.as_deref()) {
                        return Ok(json!({ "path": to.to_string_lossy(), "repoint": true }));
                    }
                }
            }
            Ok(json!({ "path": path.to_string_lossy() }))
        }
        // The person set (set: true) or cleared (false) a game's custom art through Steam's own
        // action (the UI watches SetCustomArtworkForApp / ClearCustomArtworkForApp): set art is
        // theirs and kept; cleared art goes back to weener's current art, like a Steam game's.
        "art.userSet" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let kind = p["kind"].as_str().filter(|k| ["capsule", "header", "hero", "logo"].contains(k)).ok_or("unknown kind")?;
            let acct = p["steamAccount"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())).ok_or("steamAccount missing")?;
            let file = state.data_dir.join("shortcuts.json");
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            if !map[app].is_object() {
                return Ok(json!(false));
            }
            if p["set"] == true {
                map[app]["userArt"][acct][kind] = json!(true);
            } else {
                if let Some(m) = map[app]["userArt"][acct].as_object_mut() {
                    m.remove(kind);
                }
                if let Some(m) = map[app]["artAppliedBy"][acct].as_object_mut() {
                    m.remove(kind);
                }
            }
            crate::sys::write_keep_bak(&file, map.to_string()).map_err(|e| e.to_string())?;
            crate::log(&format!("art: {app} {kind} {}", if p["set"] == true { "set by the user (kept)" } else { "cleared by the user (weener's again)" }));
            Ok(json!(true))
        }
        "art.applied" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let app_id = p["appId"].as_u64().ok_or("appId missing")?;
            let grid = grid_dir(state, &p)?;
            let file = state.data_dir.join("shortcuts.json");
            // the wait for Steam's files is outside the library lock (review 2026-12-15 R1: it held it 5 s per kind)
            art::wait_for_written(&grid, app_id, &p["kinds"]);
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            if !map[app].is_object() {
                map[app] = json!({ "appId": app_id });
            }
            // Kept per Steam account (art::applied_for); the old shared `artApplied` is left as
            // it is for accounts that haven't had art applied since.
            let acct = p["steamAccount"].as_str().unwrap_or_default();
            let mut applied = art::applied_for(&map[app], acct, &grid, app_id);
            art::record_applied_keeping(&grid, app_id, &p["kinds"], &mut applied, false, Some(&art_backup(state, acct)));
            for k in p["cleared"].as_array().into_iter().flatten().filter_map(|k| k.as_str()) {
                if let Some(m) = applied.as_object_mut() {
                    m.remove(k);
                }
            }
            map[app]["artAppliedBy"][acct] = applied.clone();
            crate::sys::write_keep_bak(&file, map.to_string()).map_err(|e| e.to_string())?;
            Ok(applied)
        }
        "art.resolve" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let lib = read_library(state);
            let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).cloned().ok_or("unknown game")?;
            art::resolve(&game, &state.data_dir.join("art"), sgdb_key(state).as_deref())
        }

        // Sizes for Steam's install dialog. Cached on disk (data\installinfo\<app>.json) so the
        // dialog opens instantly; a cached answer older than INSTALL_INFO_MAX_AGE is refreshed in
        // the background. `prefetch` (from the game page) only warms the cache.
        "games.installInfo" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            let asked = p["prefetch"].as_bool() != Some(true);
            // Someone else on this PC downloads it: the copy shares its disk space, nothing more is needed.
            if asked && (crate::shared::coming(state, &app) || crate::shared::stage_of(state, &app).is_some()) {
                return Ok(json!({ "installSize": 0, "downloadSize": 0, "shared": true }));
            }
            let (file, file_app) = (install_info_file(state, &app), app.clone());
            if let Some(c) = cached_install_info(&file, &app) {
                if crate::accounts::now().saturating_sub(c["at"].as_u64().unwrap_or(0)) > INSTALL_INFO_MAX_AGE {
                    let st = state.clone();
                    std::thread::spawn(move || {
                        let _ = fetch_install_info(&st, &app);
                    });
                }
                return Ok(if asked { with_finished(state, &file_app, &p["folders"], c) } else { c });
            }
            if p["prefetch"].as_bool() == Some(true) {
                let st = state.clone();
                std::thread::spawn(move || {
                    let _ = fetch_install_info(&st, &app);
                });
                return Ok(json!({ "prefetching": true }));
            }
            fetch_install_info(&state, &app).map(|c| with_finished(state, &app, &p["folders"], c))
        }
        // Every cached install size (bytes) by AppName: Steam's "Space required" on game pages.
        "games.installSizes" => Ok(install_sizes(state)),
        "disk.free" => {
            let path = p["path"].as_str().ok_or("path missing")?;
            Ok(json!({ "free": crate::space::free(state, std::path::Path::new(path)) }))
        }
        "downloads.state" => Ok(jobs::snapshot(state)),
        // Properties → DLC checkbox: install or remove one DLC of an installed game (a job on the
        // base game's row in Steam's Downloads). DLC without content can't be toggled.
        "dlc.set" => {
            let base_app = p["appName"].as_str().ok_or("appName missing")?;
            let dlc_app = p["dlc"].as_str().ok_or("dlc missing")?;
            let enable = p["enable"].as_bool().unwrap_or(true);
            // never 0: jobs are paused, resumed and removed by Steam app id (review 2026-12-15 R10)
            let app_id = p["appId"].as_u64().filter(|a| *a != 0).unwrap_or_else(|| app_id_of(state, base_app));
            let lib = read_library(state);
            let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(base_app))).cloned().ok_or("not in the library")?;
            let account = game["installed"]["accountId"].as_str().map(str::to_string).ok_or_else(|| msg::err("installFirst", json!({}), "Install the game first"))?;
            let dlc = game["dlcs"].as_array().and_then(|d| d.iter().find(|x| x["appName"].as_str() == Some(dlc_app))).cloned().ok_or("not one of this game's DLC")?;
            // An install component (sdl.rs): the game itself is updated to the new set of components.
            if let Some(comp) = dlc["component"].as_str() {
                let entry = crate::sdl::cached(&state.data_dir, base_app).ok_or_else(|| msg::err("componentsUnknown", json!({}), "This game's components aren't known yet"))?;
                // Start from the set a waiting or running component change will leave, else from
                // what's installed (two ticks in a row both count).
                let pending = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().rev().find(|j| j.app_name == base_app && j.kind == "update" && j.install_tags.is_some() && j.state != "done" && j.state != "error").and_then(|j| j.install_tags.clone());
                let mut chosen: std::collections::BTreeSet<String> = match pending {
                    Some(t) => crate::sdl::installed(&entry, &t),
                    None => game["dlcs"].as_array().into_iter().flatten().filter(|d| d["installed"].as_bool() == Some(true)).filter_map(|d| d["component"].as_str().map(str::to_string)).collect(),
                };
                if enable {
                    chosen.insert(comp.to_string());
                } else {
                    chosen.remove(comp);
                }
                let tags = crate::sdl::tags_for(&entry, &chosen);
                let title = game["title"].as_str().unwrap_or(base_app).to_string();
                let mut job = jobs::new_job(base_app, &title, app_id, &account, "update", None);
                job.install_tags = Some(tags);
                // Like Steam (user, 2026-12-11): a DLC change is an update that starts by itself
                // inside Steam's auto-update hours, otherwise it waits (UPDATE QUEUED + UPDATE).
                if p["start"].as_bool() == Some(false) {
                    job.state = "scheduled".into();
                }
                let id = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).add(job);
                log(&format!("components of {base_app}: {} {}", if enable { "add" } else { "remove" }, dlc["title"].as_str().unwrap_or(comp)));
                state.emit("downloads.state", jobs::snapshot(state));
                return Ok(json!({ "jobId": id }));
            }
            if dlc["installable"].as_bool() != Some(true) {
                return Err(msg::err("dlcNothing", json!({}), "This DLC has nothing to install"));
            }
            let title = dlc["title"].as_str().unwrap_or(dlc_app).to_string();
            let mut job = jobs::new_job(dlc_app, &title, app_id, &account, if enable { "install" } else { "uninstall" }, None);
            // removing a DLC deletes its files (it sits in the game's folder, so legendary removes only its own);
            // without this the job passed --keep-files and only forgot it (review 2026-12-15 B6)
            if !enable {
                job.addon = true;
            }
            if p["start"].as_bool() == Some(false) {
                job.state = "scheduled".into();
            }
            let id = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).add(job);
            log(&format!("DLC {title} for {base_app}: {}", if enable { "install" } else { "remove" }));
            state.emit("downloads.state", jobs::snapshot(state));
            Ok(json!({ "jobId": id }))
        }
        "downloads.install" | "games.verify" | "games.repair" | "games.uninstall" | "games.update" | "games.move" => {
            let mut app = p["appName"].as_str().ok_or("appName missing")?;
            let mut app_id = p["appId"].as_u64().unwrap_or(0);
            let lib = read_library(state);
            let find = |a: &str| lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(a))).cloned().unwrap_or(json!({}));
            let mut game = find(app);
            // A mode of a game (add_launch_modes) is that game's files: installing, updating,
            // verifying or moving it acts on the game; it isn't uninstalled on its own.
            let via = game["launchVia"].as_str().map(str::to_string);
            if let Some(base) = via.as_deref() {
                if method == "games.uninstall" {
                    let (title, base_title) = (game["title"].as_str().unwrap_or(app).to_string(), find(base)["title"].as_str().unwrap_or(base).to_string());
                    return Err(msg::err("partOfBase", json!({ "game": title, "base": base_title }), format!("{title} is part of {base_title}: uninstall {base_title} to remove it.")));
                }
                game = find(base);
                app_id = app_id_of(state, base);
                app = game["appName"].as_str().unwrap_or(app);
            }
            if app_id == 0 {
                app_id = app_id_of(state, app);
            }
            let app = app.to_string();
            let app = app.as_str();
            let title = game["title"].as_str().unwrap_or(app).to_string();
            // A kept install no signed-in account owns can still be uninstalled (Steam allows it too).
            let orphan_uninstall = method == "games.uninstall" && game["installed"]["source"].as_str() == Some("orphan");
            let account = game["installed"]["accountId"].as_str().map(str::to_string).or_else(|| owning_account(state, app)).or_else(|| orphan_uninstall.then(String::new)).ok_or_else(no_owner)?;
            let kind = match method {
                "downloads.install" => "install",
                "games.verify" => "verify",
                "games.repair" => "repair",
                "games.update" => "update",
                "games.move" => "move",
                _ => "uninstall",
            };
            let base = p["basePath"].as_str().map(str::to_string);
            if kind == "install" {
                // Steam's install dialog ticks (Start menu on, desktop off by default, as Steam's).
                crate::winapps::want(state, app, p["startMenu"].as_bool().unwrap_or(true), p["desktop"].as_bool().unwrap_or(false));
            }
            if kind == "uninstall" {
                jobs::drop_for_uninstall(state, app);
                // what an unfinished download recorded is for files about to be deleted
                if !account.is_empty() {
                    let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
                    let _ = std::fs::remove_file(crate::lan::resume_file(&cfg, app));
                }
            }
            let mut job = jobs::new_job(app, &title, app_id, &account, kind, base);
            if kind == "move" || kind == "uninstall" {
                // Steam's move dialog shows bytes copied and its uninstall a percent: the game's size,
                // and its folder.
                job.total_bytes = game["installed"]["size"].as_u64().unwrap_or(0);
                job.move_from = game["installed"]["path"].as_str().map(str::to_string);
            }
            // An add-on with its own entry (Unreal Editor for Fortnite) lives in its base game's
            // folder: uninstalling it must never delete that folder (legendary removes its files).
            if kind == "uninstall" && game["standaloneOf"].is_string() {
                job.move_from = None;
                job.addon = true;
            }
            let id = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).add(job);
            state.emit("downloads.state", jobs::snapshot(state));
            Ok(json!({ "jobId": id }))
        }
        "downloads.pause" => (jobs::pause(state, p["appId"].as_u64().unwrap_or(0)), Ok(json!(true))).1,
        // `user`: Steam's own Resume / Download now (not weener's timers): it also lifts a hold for a running game
        "downloads.resume" => {
            jobs::resume(state, p["appId"].as_u64().unwrap_or(0));
            if p["user"].as_bool() == Some(true) {
                jobs::release_hold(state);
            }
            Ok(json!(true))
        }
        // Steam's Downloads settings and the running games (jobs::policy), Resume All while held, Launch when Complete
        "downloads.policy" => (jobs::policy(state, &p), Ok(json!(true))).1,
        "downloads.release" => (jobs::release_hold(state), Ok(json!(true))).1,
        "downloads.launchWhenComplete" => Ok(json!(jobs::launch_when_complete(state, p["appId"].as_u64().unwrap_or(0)))),
        "downloads.remove" => (jobs::remove(state, p["appId"].as_u64().unwrap_or(0)), Ok(json!(true))).1,
        "downloads.move" => (jobs::move_by(state, p["appId"].as_u64().unwrap_or(0), p["delta"].as_i64().unwrap_or(0)), Ok(json!(true))).1,

        // Local network (lan.rs): this PC's key and the weener PCs heard; Steam's setting and the
        // user's PCs from the UI; Steam's actions for another PC; Downloads' Stop Transfer.
        // weener's Restart Steam: the exit step applies the shared ids, then starts Steam again.
        "steam.restartRequested" => {
            crate::sys::write_atomic(state.data_dir.join("restart-steam.json"), json!({ "at": crate::accounts::now() }).to_string()).map_err(|e| e.to_string())?;
            log("Restart Steam asked for");
            Ok(json!(true))
        }
        "steam.restartCancelled" => {
            if std::fs::remove_file(state.data_dir.join("restart-steam.json")).is_ok() {
                log("Restart Steam: Steam didn't close; cancelled");
            }
            Ok(json!(true))
        }
        // The current Steam account's Epic shortcuts still waiting for their shared id (§10): ids as
        // Steam has them now (it writes shortcuts.vdf after every change). An action that would keep
        // such an id (a desktop shortcut, a controller layout) asks to restart Steam first.
        // weener's own update (user, 2026-12-10): what's waiting for the next Steam start, and a
        // check when Steam checks for its own updates
        "update.status" => {
            let steam = state.steam_dir.clone();
            let paths = crate::update::Paths { steam, weener: state.weener_dir.clone() };
            let staged = crate::update::staged_version(&paths);
            let (checking, last) = crate::update::check_state();
            Ok(json!({
                "current": crate::VERSION,
                "label": crate::version_label(),
                "staged": staged.as_ref().map(|v| json!({ "version": v, "label": crate::label_of(v) })),
                "checking": checking,
                "lastCheck": last.map(|(at, err)| json!({ "at": at, "error": err })),
                "dev": state.weener_dir.join("dev").exists(),
                "available": crate::update::available().map(|v| json!({ "version": v, "label": crate::label_of(&v) })),
                "enabled": crate::update::ENABLED,
            }))
        }
        // weener → Advanced → Uninstall weener (user, 2026-12-13: "in advanced options add a uninstall
        // option"): weener's own uninstaller (weener-setup's copy, `weener-uninstall.exe --uninstall`),
        // which asks keep-or-remove-everything, closes Steam, removes weener and starts Steam again.
        "weener.uninstallInfo" => Ok(json!({ "available": uninstaller(state).is_some() })),
        // weener → Advanced → Install for everyone on this PC: the installer's own step (it asks
        // Windows for administrator rights), from weener's copy of it (winapps.rs).
        "weener.allUsersInfo" => Ok(json!({ "everyone": crate::winapps::installed_for_everyone(), "available": uninstaller(state).is_some() })),
        "weener.allUsers" => {
            let exe = uninstaller(state).ok_or_else(|| msg::err("installerMissing", json!({}), "weener's installer isn't in the weener folder: run weener's setup and pick \"everyone on this pc\""))?;
            std::process::Command::new(&exe).args(["--service", "upgrade"]).spawn().map_err(|e| format!("couldn't start weener's installer: {e}"))?;
            log("windows: install for everyone asked for (the installer asks for administrator rights)");
            Ok(json!(true))
        }
        "weener.uninstall" => {
            let exe = uninstaller(state).ok_or_else(|| msg::err("uninstallerMissing", json!({}), "weener's uninstaller isn't in the weener folder: use Windows' Installed apps"))?;
            start_outside_steam(&exe, &["--uninstall"])?;
            log("uninstall: weener's uninstaller started");
            Ok(json!(true))
        }
        "update.check" => {
            let steam = state.steam_dir.clone();
            let paths = crate::update::Paths { steam, weener: state.weener_dir.clone() };
            Ok(json!({ "started": crate::update::check_now(paths, crate::VERSION, state.weener_dir.join("dev").exists()) }))
        }
        // Steam's own shortcut ids now (user, 2026-12-16): nothing waits for a preset id.
        "presetIds.pending" if !crate::presetid::ENABLED => Ok(json!({ "pending": [] })),
        "presetIds.pending" => {
            let acct = p["accountId"].as_u64().ok_or("accountId missing")?;
            let steam = state.steam_dir.clone();
            let vdf = steam.join("userdata").join(acct.to_string()).join("config").join("shortcuts.vdf");
            // Steam's file, plus what Steam has right now (the UI's `shortcuts`: every shortcut's id,
            // and weener's by AppName): on a first start Steam hadn't written the file yet, so no
            // game counted as waiting and Restart Steam wasn't offered (user, 2026-12-12).
            let top = std::fs::read(&vdf).ok().and_then(|b| crate::shortcutsvdf::parse(&b).ok()).unwrap_or_default();
            let mut ids: Vec<u32> = crate::shortcutsvdf::entries(&top).iter().map(|e| e.0).collect();
            // weener's shortcuts in this account (what they launch), not the shared shortcuts.json
            let mut weener = crate::shortcutsvdf::weener_games(&top);
            for id in p["shortcuts"]["all"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()) {
                if !ids.contains(&(id as u32)) {
                    ids.push(id as u32);
                }
            }
            for (app, id) in p["shortcuts"]["weener"].as_object().into_iter().flatten() {
                let Some(id) = id.as_u64().map(|i| i as u32) else { continue };
                weener.retain(|(a, _)| a != app);
                weener.push((app.clone(), id));
            }
            let plan = crate::presetid::plan(&ids, &weener, &read_library(state));
            let pending: Vec<u32> = plan.iter().filter(|c| c.2 != c.3).map(|c| c.2).collect();
            Ok(json!({ "pending": pending }))
        }
        // Steam's dialog's Accept (accounts.terms): Epic's updated Privacy Policy / EULA (user approved, 2026-12-09).
        "accounts.acceptTerms" => {
            let action = p["action"].as_str().ok_or("action missing")?;
            let continuation = p["continuation"].as_str().ok_or("continuation missing")?;
            login::accept_terms(action, continuation)?;
            Ok(json!({ "redirect": login::REDIRECT_URL }))
        }
        "lan.peers" => Ok(crate::lan::get().map(|l| l.peers_json()).unwrap_or(json!({ "available": false }))),
        "lan.configure" => {
            let l = crate::lan::get().ok_or_else(|| msg::err("lanUnavailable", json!({}), "local network unavailable"))?;
            l.configure(p);
            Ok(json!(true))
        }
        "lan.act" => {
            let l = crate::lan::get().ok_or_else(|| msg::err("lanUnavailable", json!({}), "local network unavailable"))?;
            let device = p["device"].as_str().ok_or("device missing")?.to_string();
            let msg = json!({ "action": p["action"], "appName": p["appName"], "extra": p["extra"] });
            // Off the RPC thread: the other PC may take a moment to answer.
            std::thread::spawn(move || {
                if let Err(e) = l.request(&device, "act", msg) {
                    log(&format!("local network: action for another PC failed: {e}"));
                }
            });
            Ok(json!(true))
        }
        // "Stream from <PC>" with "Choose the Epic account when launching": this PC asked which of
        // that PC's accounts plays; that PC makes it active and its launcher doesn't ask again. The
        // answer comes as the "lan.streamAccount" event (that PC may take a moment).
        "lan.streamAccount" => {
            let l = crate::lan::get().ok_or_else(|| msg::err("lanUnavailable", json!({}), "local network unavailable"))?;
            let device = p["device"].as_str().ok_or("device missing")?.to_string();
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            let msg = json!({ "action": "streamAccount", "appName": app, "extra": p["account"] });
            let st = state.clone();
            std::thread::spawn(move || {
                let r = l.request(&device, "act", msg);
                if let Err(e) = &r {
                    log(&format!("local network: account for a stream failed: {e}"));
                }
                st.emit("lan.streamAccount", json!({ "appName": app, "ok": r.is_ok() }));
            });
            Ok(json!(true))
        }
        "lan.stopTransfer" => {
            crate::shared::stop();
            if let Some(l) = crate::lan::get() {
                l.stop_transfer();
            }
            Ok(json!(true))
        }

        other => Err(format!("unknown method {other}")),
    }
}

fn accounts_json(state: &State) -> Value {
    // nicknames for your own accounts (user, 2026-12-15: "make it so i can nickname accounts so they
    // dont reveal the actual username"): every view of weener's shows the nickname as the name;
    // `realName` keeps Epic's for the settings page
    let nicknames = crate::accounts::nicknames(&state.data_dir);
    let accts = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
    // needsSignIn: the account's login is gone (legendary deletes it when Epic refuses it).
    let list: Vec<Value> = accts
        .by_last_used()
        .into_iter()
        .map(|a| {
            let mut v = serde_json::to_value(a).unwrap_or(json!({}));
            v["needsSignIn"] = json!(!accts.config_dir(&a.id).join("user.json").exists());
            if let Some(nick) = crate::accounts::nickname_of(&nicknames, &a.id) {
                v["realName"] = v["displayName"].clone();
                v["displayName"] = json!(nick);
                v["nickname"] = json!(nick);
            }
            v
        })
        .collect();
    json!({ "accounts": list, "legendary": state.legendary.available(), "launcherLogin": egl::classic_login_available() })
}

/// Waits for the Epic login (opened by the UI in Steam's main-window browser) and finishes
/// sign-in when the authorization code appears. Only one watcher runs at a time.
/// A browser sign-in is being watched (one at a time).
static LOGIN_WATCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn start_browser_login(state: Arc<State>, adding: bool) {
    if LOGIN_WATCHING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        state.emit("accounts.login", json!({ "state": "waiting" }));
        let st = state.clone();
        let on_terms = move |action: &str, continuation: &str| st.emit("accounts.terms", json!({ "action": action, "continuation": continuation }));
        match login::wait_for_code(&state.cdp, Duration::from_secs(900), &on_terms) {
            Ok(code) => finish_login(&state, adding, |cfg| state.legendary.run(cfg, &["auth", "--code", &code]).map(|o| (o.ok, o.stderr))),
            Err(e) => {
                if adding {
                    restore_active_web_session(&state, "add ended");
                    // Epic pages open in Steam's browser show the account put back.
                    reload_epic_pages(&state);
                }
                if e == login::ABANDONED {
                    state.emit("accounts.login", json!({ "state": "left" }));
                } else {
                    state.emit("accounts.login", msg::event(json!({ "state": "error" }), "message", &e));
                }
            }
        }

        LOGIN_WATCHING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// The Steam name (PersonaName) of the most recently signed-in account in loginusers.vdf's text.
fn recent_persona(text: &str) -> Option<String> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(['"', '{', '}']) {
        let c = rest.as_bytes()[i];
        if c == b'"' {
            let after = &rest[i + 1..];
            let end = after.find('"').unwrap_or(after.len());
            tokens.push(after[..end].to_string());
            rest = &after[(end + 1).min(after.len())..];
        } else {
            tokens.push((c as char).to_string());
            rest = &rest[i + 1..];
        }
    }
    // (PersonaName, MostRecent) per user block, in order
    let mut users: Vec<(Option<String>, bool)> = Vec::new();
    for w in tokens.windows(2) {
        if w[1] == "{" && w[0].len() == 17 && w[0].chars().all(|c| c.is_ascii_digit()) {
            users.push((None, false));
        } else if let Some(u) = users.last_mut() {
            if w[0].eq_ignore_ascii_case("PersonaName") {
                u.0 = Some(w[1].clone());
            } else if w[0].eq_ignore_ascii_case("MostRecent") {
                u.1 = w[1] == "1";
            }
        }
    }
    users.iter().find(|u| u.1).or(users.first()).and_then(|u| u.0.clone())
}

/// (SteamID64, AccountName) pairs from loginusers.vdf's text.
fn login_users(text: &str) -> Vec<(String, String)> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(['"', '{', '}']) {
        let c = rest.as_bytes()[i];
        if c == b'"' {
            let after = &rest[i + 1..];
            let end = after.find('"').unwrap_or(after.len());
            tokens.push(after[..end].to_string());
            rest = &after[(end + 1).min(after.len())..];
        } else {
            tokens.push((c as char).to_string());
            rest = &rest[i + 1..];
        }
    }
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for w in tokens.windows(2) {
        if w[1] == "{" && w[0].len() == 17 && w[0].chars().all(|c| c.is_ascii_digit()) {
            current = Some(w[0].clone());
        } else if w[0].eq_ignore_ascii_case("AccountName") {
            if let Some(id) = current.take() {
                out.push((id, w[1].clone()));
            }
        }
    }
    out
}

#[cfg(test)]
mod login_users_tests {
    #[test]
    fn reads_ids_and_names() {
        let t = "\"users\"\n{\n\t\"76561198000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"alpha\"\n\t\t\"PersonaName\"\t\t\"A\"\n\t}\n\t\"76561198000000002\"\n\t{\n\t\t\"AccountName\"\t\t\"beta\"\n\t}\n}\n";
        assert_eq!(super::recent_persona(t).as_deref(), Some("A"));
        let r = "\"users\"\n{\n\t\"76561198000000001\"\n\t{\n\t\t\"PersonaName\"\t\t\"A\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n\t\"76561198000000002\"\n\t{\n\t\t\"PersonaName\"\t\t\"B\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t}\n}\n";
        assert_eq!(super::recent_persona(r).as_deref(), Some("B"));
        assert_eq!(super::login_users(t), vec![("76561198000000001".to_string(), "alpha".to_string()), ("76561198000000002".to_string(), "beta".to_string())]);
    }
}

fn active_dir(state: &State) -> Option<std::path::PathBuf> {
    let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
    a.list.iter().find(|x| x.active).map(|x| a.config_dir(&x.id))
}

/// Puts the active account's kept Epic website session back into Steam's browser.
/// Reloads every page of Epic's sites (the Epic Games Store, fortnite.com, …) open in Steam's
/// browser, so it shows the account whose website session was just put in place.
fn reload_epic_pages(state: &State) {
    let Ok(t) = state.cdp.call("Target.getTargets", json!({}), None) else { return };
    for p in t["targetInfos"].as_array().into_iter().flatten() {
        let (Some(id), Some(url)) = (p["targetId"].as_str(), p["url"].as_str()) else { continue };
        let host = url.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("").to_ascii_lowercase();
        let epic = ["epicgames.com", "fortnite.com", "unrealengine.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")));
        if p["type"].as_str() != Some("page") || !epic || url.contains("/id/api/redirect") {
            continue;
        }
        if let Ok(a) = state.cdp.call("Target.attachToTarget", json!({ "targetId": id, "flatten": true }), None) {
            if let Some(sid) = a["sessionId"].as_str() {
                let _ = state.cdp.call("Page.reload", json!({}), Some(sid));
                let _ = state.cdp.call("Target.detachFromTarget", json!({ "sessionId": sid }), None);
            }
        }
    }
}

fn restore_active_web_session(state: &State, why: &str) {
    let Some(dir) = active_dir(state) else { return };
    match login::restore_web_session(&state.cdp, &dir) {
        Ok(back) => log(&format!("{why}: active account's website session restored: {back}")),
        Err(e) => log(&format!("{why}: couldn't restore the website session: {e}")),
    }
}

/// Runs an auth command in a fresh config folder, then files the account under its id.
/// `browser_add`: an account added through Steam's browser while another stays active.
fn finish_login(state: &Arc<State>, browser_add: bool, auth: impl FnOnce(&std::path::Path) -> Result<(bool, String), String>) {
    state.emit("accounts.login", json!({ "state": "signing-in" }));
    let pending = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).pending_dir();
    let result = auth(&pending).and_then(|(ok, stderr)| {
        if !ok {
            return Err(legendary::last_error(&stderr));
        }
        legendary::read_user(&pending).ok_or_else(|| msg::err("accountNotSaved", json!({}), "Signed in, but legendary didn't save the account"))
    });
    match result {
        Ok((id, name)) => {
            let final_dir = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&id);
            let already = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.iter().any(|a| a.id == id);
            // An account signed in again keeps everything legendary knows (installed games,
            // metadata); only its login (user.json) is replaced. Also when its login is gone
            // (legendary deletes user.json when Epic refuses it): the folder still holds the
            // installs.
            let stored = if final_dir.is_dir() {
                std::fs::copy(pending.join("user.json"), final_dir.join("user.json")).map(|_| ()).and_then(|_| std::fs::remove_dir_all(&pending))
            } else {
                let _ = std::fs::remove_dir_all(&final_dir);
                std::fs::rename(&pending, &final_dir)
            };
            if let Err(e) = stored {
                state.emit("accounts.login", msg::event(json!({ "state": "error" }), "message", &msg::err("accountStoreFailed", json!({ "reason": e.to_string() }), format!("Couldn't store the account: {e}"))));
                return;
            }
            let became_active = {
                let mut accts = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                accts.upsert(&id, &name);
                let _ = accts.save();
                accts.list.iter().any(|a| a.id == id && a.active)
            };
            // (the id only: a name in the log would show what a nickname hides; review 2026-12-15 B10)
            log(&format!("signed in Epic account {id}"));
            // Adding an account keeps the current one active (user, 2026-12-07); the sign-in
            // left Steam's browser signed in to Epic's website as the new account, so that
            // website session goes (the browser follows the active account).
            if browser_add && !became_active {
                let kept = login::save_web_session(&state.cdp, &state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&id));
                log(&format!("added account's website session kept: {}", kept.unwrap_or(false)));
                restore_active_web_session(state, "account added");
            }
            state.emit("accounts.login", json!({ "state": "done", "displayName": crate::accounts::shown_name(&crate::accounts::nicknames(&state.data_dir), &id, &name), "already": already }));
            state.emit("accounts.changed", accounts_json(state));
            refresh_library_async(state.clone());
            crate::sac::apply_after_sign_in(state.clone());
            resume_launcher_import(state.clone());
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&pending);
            if browser_add {
                restore_active_web_session(state, "add failed");
            }
            state.emit("accounts.login", msg::event(json!({ "state": "error" }), "message", &e));
        }
    }
}

const INSTALL_INFO_MAX_AGE: u64 = 6 * 3600;
const ACHIEVEMENTS_MAX_AGE: u64 = 30 * 60;

fn cache_file(state: &State, kind: &str, app: &str) -> std::path::PathBuf {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    state.data_dir.join(kind).join(format!("{name}.json"))
}

/// Runs `legendary achievements --json` for the account that owns the game and caches it.
/// Games without achievements are cached as `{ total_achievements: 0 }`.
fn fetch_achievements(state: &State, app: &str) -> Result<Value, String> {
    let lib = read_library(state);
    let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).cloned().unwrap_or(json!({}));
    let account = game["installed"]["accountId"].as_str().map(str::to_string).or_else(|| owning_account(state, app)).ok_or_else(no_owner)?;
    let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
    let out = state.legendary.run(&cfg, &["achievements", app, "--json"])?;
    let mut v: Value = if out.ok { serde_json::from_str(out.stdout.trim()).unwrap_or(json!({ "total_achievements": 0 })) } else { json!({ "total_achievements": 0 }) };
    if !v.is_object() {
        v = json!({ "total_achievements": 0 });
    }
    v["at"] = json!(crate::accounts::now());
    let file = cache_file(state, "achievements", app);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::sys::write_atomic(&file, v.to_string());
    Ok(v)
}

fn install_info_file(state: &State, app: &str) -> std::path::PathBuf {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    state.data_dir.join("installinfo").join(format!("{name}.json"))
}

/// For Steam's install window: what an earlier install finished in each of the
/// window's libraries (`folders`: their Epic folders; `have`: folder → bytes).
fn with_finished(state: &State, app: &str, folders: &Value, mut info: Value) -> Value {
    let Some(account) = info["account"].as_str() else { return info };
    let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(account);
    let have: serde_json::Map<String, Value> = folders
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f.as_str())
        .map(|f| (f.to_string(), json!(crate::lan::finished_bytes(&cfg, app, std::path::Path::new(f)))))
        .collect();
    info["have"] = Value::Object(have);
    info
}

/// A stored size; not one from before the parts of a game were told apart (`fetch_install_info_as`).
fn cached_install_info(file: &std::path::Path, app: &str) -> Option<Value> {
    let v: Value = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    (v["parts"] == json!(true) || !crate::sdl::may_have_parts(app)).then_some(v)
}

fn install_sizes(state: &State) -> Value {
    let lib = read_library(state);
    let mut out = serde_json::Map::new();
    let names: Vec<String> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| std::iter::once(g["appName"].as_str().map(str::to_string)).chain(g["dlcs"].as_array().into_iter().flatten().map(|d| d["appName"].as_str().map(str::to_string))))
        .flatten()
        .collect();
    for app in &names {
        let app = app.as_str();
        let c = cached_install_info(&install_info_file(state, app), app);
        if let Some(size) = c.and_then(|c| c["installSize"].as_u64().filter(|s| *s > 0).or(c["downloadSize"].as_u64())) {
            out.insert(app.to_string(), json!(size));
        }
    }
    Value::Object(out)
}

/// Looks up the sizes of owned games that aren't installed and aren't cached yet, one at a time
/// in the background, so the install dialog opens at once and game pages show "Space required"
/// (each lookup is legendary `info`, a few seconds). Waits while a download runs.
fn warm_install_info(state: Arc<State>, lib: &Value) {
    static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let todo: Vec<String> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["installed"].is_null() && g["owners"].as_array().is_some_and(|o| !o.is_empty()))
        .filter_map(|g| g["appName"].as_str().map(str::to_string))
        .filter(|app| cached_install_info(&install_info_file(&state, app), app).is_none())
        .collect();
    // Installable DLC of installed games (Steam's Size column in Properties → DLC), looked up with
    // the account that installed the game.
    let dlc_todo: Vec<(String, String)> = lib["games"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["installed"]["accountId"].as_str().map(|a| (a.to_string(), g)))
        .flat_map(|(a, g)| g["dlcs"].as_array().into_iter().flatten().filter(|d| d["installable"].as_bool() == Some(true)).filter_map(move |d| d["appName"].as_str().map(|n| (n.to_string(), a.clone()))))
        .filter(|(app, _)| !install_info_file(&state, app).exists())
        .collect();
    if (todo.is_empty() && dlc_todo.is_empty()) || WARMING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        log(&format!("looking up install sizes for {} game(s) in the background", todo.len()));
        let mut done = 0;
        let todo: Vec<(String, Option<String>)> = dlc_todo.into_iter().map(|(a, acct)| (a, Some(acct))).chain(todo.into_iter().map(|a| (a, None))).collect();
        for (app, account) in todo {
            while jobs::busy(&state) {
                std::thread::sleep(Duration::from_secs(30));
            }
            if fetch_install_info_as(&state, &app, account.as_deref()).is_ok() {
                done += 1;
                if done % 10 == 0 {
                    state.emit("installinfo.changed", install_sizes(&state));
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        state.emit("installinfo.changed", install_sizes(&state));
        log(&format!("install sizes looked up: {done}"));
        WARMING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}

/// Asks legendary for a game's sizes and caches the answer.
fn fetch_install_info(state: &State, app: &str) -> Result<Value, String> {
    fetch_install_info_as(state, app, None)
}

/// `account`: who to ask as (a DLC isn't a library game, so its base game's account).
fn fetch_install_info_as(state: &State, app: &str, account: Option<&str>) -> Result<Value, String> {
    let account = match account {
        Some(a) => a.to_string(),
        None => owning_account(state, app).ok_or_else(no_owner)?,
    };
    let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
    // Epic unreachable: the same code the UI turns into Steam's "no connection" failure (installs.ts)
    let info = state.legendary.json(&cfg, &["info", app, "--json"]).map_err(|e| if legendary::network_error(&e) { epic_unreachable() } else { e })?;
    let m = &info["manifest"];
    let size = |keys: &[&str]| keys.iter().find_map(|k| m[*k].as_u64()).unwrap_or(0);
    let (mut install, mut download) = (size(&["disk_size", "install_size"]), size(&["download_size"]));
    // A game that comes in parts: legendary's totals count every optional one (Fortnite: 157 GB shown, and
    // no Install button with less free, for an install of 44; user, 2027-01-01: "I don't know why it says
    // Fortnite requires 157 gigabytes of storage"). Counted: what an install without choices brings.
    let tags = m["install_tags"].as_array().filter(|t| t.len() > 1).and_then(|_| crate::sdl::default_tags(&cfg, app));
    // (no list to be had: the full size stands for now and is looked up again next time)
    let told_apart = tags.is_some() || !crate::sdl::has_parts(&cfg, app);
    if let Some(tags) = tags {
        let files = state.legendary.json(&cfg, &["list-files", app, "--json"])?;
        let part = crate::sdl::size_of(&files, &tags);
        if part > 0 && part < install {
            download = (download as u128 * part as u128 / install as u128) as u64; // (about: packed sizes are per chunk)
            install = part;
        }
    }
    let out = json!({
        "account": account,
        "installSize": install,
        "downloadSize": download,
        "parts": told_apart,
        "at": crate::accounts::now(),
    });
    let file = install_info_file(state, app);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::sys::write_atomic(&file, out.to_string());
    Ok(out)
}

/// What `art.pending` needs besides the game: the Steam account's grid folder and the SteamGridDB key.
struct ArtEnv<'a> {
    data_dir: &'a std::path::Path,
    /// The library lock (State's), taken to write shortcuts.json.
    lock: &'a std::sync::Mutex<()>,
    grid: std::path::PathBuf,
    acct: String,
    key: Option<String>,
}

impl<'a> ArtEnv<'a> {
    fn new(state: &'a State, p: &Value) -> Result<Self, String> {
        Ok(ArtEnv { data_dir: &state.data_dir, lock: &state.library_lock, grid: grid_dir(state, p)?, acct: p["steamAccount"].as_str().unwrap_or_default().to_string(), key: sgdb_key(state) })
    }

    /// The account's shortcuts.vdf, parsed (None when unreadable).
    fn read_vdf(&self) -> Option<Vec<(String, crate::shortcutsvdf::Node)>> {
        let f = self.grid.parent()?.join("shortcuts.vdf");
        std::fs::read(f).ok().and_then(|b| crate::shortcutsvdf::parse(&b).ok())
    }
}

/// One game's `art.pending` answer. `map` is shortcuts.json and `vdf` the account's shortcuts.vdf, read by
/// the caller (once for a batch); `map` is replaced by what an "adopt" (below) writes. `lite` decides from
/// the cache's metadata sidecar without parsing its base64 (the answer is the same; the tests compare).
fn art_pending_core(env: &ArtEnv, game: &Value, map: &mut Value, vdf: Option<&[(String, crate::shortcutsvdf::Node)]>, app: &str, app_id: u64, lite: bool) -> Result<Value, String> {
    art_pending_with(env, game, map, vdf, app, app_id, lite, None)
}

/// `art_pending_core` with the game's record when the caller just looked it up (art::warm).
#[allow(clippy::too_many_arguments)]
fn art_pending_with(env: &ArtEnv, game: &Value, map: &mut Value, vdf: Option<&[(String, crate::shortcutsvdf::Node)]>, app: &str, app_id: u64, lite: bool, record: Option<Value>) -> Result<Value, String> {
    let (grid, acct) = (&env.grid, env.acct.as_str());
    let cache_dir = env.data_dir.join("art");
    let (mut art, is_lite) = if let Some(r) = record { (r, false) } else if lite { art::resolve_lite(game, &cache_dir, env.key.as_deref())? } else { (art::resolve(game, &cache_dir, env.key.as_deref())?, false) };
    // No icon from any source (a Steam app with no community icon, a SteamGridDB game with none, and
    // not installed here, so no exe icon either): the middle of the cover, as for Epic's own art.
    // Without it the shortcut had no icon path and Steam showed Windows' generic program icon (second
    // PC, 2026-12-16: Bloons TD 6, PAYDAY 2, Wuthering Waves, LOVE).
    icon_from_cover(&mut art);
    let file = env.data_dir.join("shortcuts.json");
    // Older weener versions applied art once and only noted `art: true`. Those files
    // are weener's: adopt them (as the current source) so they're kept up to date.
    if map[app]["art"] == json!(true) && !map[app]["artApplied"].is_object() && !map[app]["artAppliedBy"][acct].is_object() {
        let _guard = env.lock.lock().unwrap_or_else(|e| e.into_inner());
        // read again under the lock: a write by another handler since the first read is kept
        // (review 2026-12-15 nit)
        *map = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
        let kinds: serde_json::Map<String, Value> = art["assets"].as_object().into_iter().flatten().filter(|(k, _)| k.as_str() != "icon").map(|(k, a)| (k.clone(), a["fp"].clone())).collect();
        let mut applied = Value::Null;
        art::record_applied_keeping(grid, app_id, &Value::Object(kinds), &mut applied, false, Some(&art_backup_in(env.data_dir, acct)));
        map[app]["artAppliedBy"][acct] = applied;
        let _ = crate::sys::write_keep_bak(&file, map.to_string());
    }
    // Per Steam account: each has its own grid folder (art::applied_for).
    let mut applied = art::applied_for(&map[app], acct, grid, app_id);
    // The shortcut has no list icon at all (Steam's generic one): weener's goes back on,
    // even if it was applied before (second-PC tester, 2026-12-11: 11 shortcuts, among them
    // Fortnite, had an empty icon field; a seeded shortcut has none).
    let icon = vdf.and_then(|top| crate::shortcutsvdf::icon_of(top, app_id as u32));
    // ...or still points at weener's PNG: it moves to the .ico (desktop shortcuts need one).
    if icon.as_deref().is_some_and(|i| i.trim().is_empty() || art::is_weener_png_icon(i)) {
        if let Some(m) = applied.as_object_mut() {
            m.remove("icon");
        }
    }
    // Art the person set through Steam (`art.userSet`), and an icon of their own (the
    // shortcut points at a file that isn't one of weener's)
    let mut user = map[app]["userArt"][acct].clone();
    if icon.as_deref().is_some_and(|i| !i.trim().is_empty() && !art::is_weener_icon(i)) {
        user["icon"] = json!(true);
    }
    let out = art::pending(&art, &applied, grid, app_id, &user);
    // Something to apply: its pictures are needed after all (the record from the sidecar has none).
    if is_lite && out["assets"].as_object().is_some_and(|a| !a.is_empty()) {
        let mut full = art::resolve(game, &cache_dir, env.key.as_deref())?;
        icon_from_cover(&mut full);
        return Ok(art::pending(&full, &applied, grid, app_id, &user));
    }
    Ok(out)
}

/// A record with no icon and a cover gets the cover's middle as its icon (art_pending_core).
fn icon_from_cover(art: &mut Value) {
    if art["assets"]["icon"].is_object() || !art["assets"]["capsule"].is_object() {
        return;
    }
    let mut icon = art["assets"]["capsule"].clone();
    icon["crop"] = json!([256, 256]);
    if let Some(assets) = art["assets"].as_object_mut() {
        assets.insert("icon".into(), icon);
    }
}

/// `<Steam>\userdata\<steamAccount>\config\grid`, where Steam keeps custom library art.
fn grid_dir(state: &State, p: &Value) -> Result<std::path::PathBuf, String> {
    let acct = p["steamAccount"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())).ok_or("steamAccount missing")?;
    let steam = state.steam_dir.as_path();
    Ok(steam.join("userdata").join(acct).join("config").join("grid"))
}

/// Epic's playtime per game for one signed-in account: `(AppName, seconds)`. Uses the
/// account's own legendary session (`user.json`); the endpoint's `artifactId` is the AppName.
fn epic_playtime(cfg: &std::path::Path) -> Result<Vec<(String, u64)>, String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no session")?;
    let (id, token) = (user["account_id"].as_str().ok_or("no account id")?, user["access_token"].as_str().ok_or("no token")?);
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
    let url = format!("https://library-service.live.use1a.on.epicgames.com/library/api/public/playtime/account/{id}/all");
    let mut res = agent.get(&url).header("Authorization", &format!("bearer {token}")).call().map_err(|e| e.to_string())?;
    let body = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let items: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(items.as_array().into_iter().flatten().filter_map(|i| Some((i["artifactId"].as_str()?.to_string(), i["totalTime"].as_u64()?))).collect())
}

/// The user's SteamGridDB API key (WEENER → Settings), if set.
/// The person's own SteamGridDB key, only while "Use my own SteamGridDB key" is on: art otherwise
/// always comes through weener's relay (user, 2026-12-15: "keep the thing in the settings to bypass
/// the relay but always go through the relay").
fn sgdb_key(state: &State) -> Option<String> {
    let s: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    if s["sgdbOwnKey"] != true {
        return None;
    }
    s["steamGridDbKey"].as_str().map(str::trim).filter(|k| !k.is_empty()).map(str::to_string)
}

pub(crate) fn read_library(state: &State) -> Value {
    std::fs::read_to_string(state.library_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({ "games": [], "updatedAt": 0 }))
}

/// Refreshes the library every hour (new games, updates, play time), once per epicd.
pub fn start_refresh_timer(state: Arc<State>) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || loop {
        // Every 10 minutes: new purchases and claims (also ones made outside Steam) and updates
        // show without waiting long; Epic's game list is one request per account.
        std::thread::sleep(Duration::from_secs(600));
        refresh_library_quiet_async(state.clone());
    });
}

static AUTO_IMPORTED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// Current Epic launches: `[{ appName, phase, pid, at }]`. Files of launches that are gone
/// (crash, killed) are cleaned up so Steam never stays on "Launching".
fn launches(state: &State) -> Value {
    let dir = state.data_dir.join("launch");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let v: Option<Value> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
        match v {
            // the launcher itself, not a process that got its id later (Windows reuses ids: an old launch
            // file then counted as running and Steam's STOP went to nobody)
            Some(v) if v["pid"].as_u64().is_some_and(|pid| crate::sys::process_alive(pid as u32) && crate::sys::process_image(pid as u32).is_none_or(|img| img.to_ascii_lowercase().ends_with("epicd.exe") || img.to_ascii_lowercase().ends_with("/epicd"))) => out.push(v),
            _ => {
                let _ = std::fs::remove_file(&path);
                let _ = std::fs::remove_file(path.with_extension("stop"));
            }
        }
    }
    Value::Array(out)
}

/// A game's Steam shortcut id (weener's shortcuts.json).
pub(crate) fn app_id_of(state: &State, app: &str) -> u64 {
    let v: Value = crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(Value::Null);
    let map = if v["map"].is_object() { &v["map"] } else { &v };
    map[app]["appId"].as_u64().unwrap_or(0)
}

/// Tells Steam's UI when an Epic launch changes step (polls the small status files).
pub fn start_launch_watch(state: Arc<State>) {
    std::thread::spawn(move || {
        let mut last = Value::Null;
        loop {
            // A store link from an Epic launcher link (uri.rs): open it in Steam's browser.
            // A game asked for its files to be checked (uri.rs): Steam's Verify, as a repair job.
            let verify = state.data_dir.join("launch").join("verify.txt");
            if let Ok(app) = std::fs::read_to_string(&verify) {
                let _ = std::fs::remove_file(&verify);
                let app = app.trim().to_string();
                let busy = state.jobs.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter().any(|j| j.app_name == app && (j.state == "running" || j.state == "queued"));
                if !busy {
                    let _ = dispatch(&state, "games.repair", &json!({ "appName": app, "appId": app_id_of(&state, &app) }));
                }
            }
            let open = state.data_dir.join("launch").join("open-url.txt");
            if let Ok(url) = std::fs::read_to_string(&open) {
                let _ = std::fs::remove_file(&open);
                state.emit("open.url", json!({ "url": url.trim() }));
            }
            // Uninstall from Windows' Installed apps (winapps.rs, uri.rs): Steam's own confirm, once
            // weener's UI is up (the link may have started Steam); a request over 2 minutes old is dropped.
            let uninstall = state.data_dir.join("launch").join("uninstall.txt");
            if let Ok(app) = std::fs::read_to_string(&uninstall) {
                let age = std::fs::metadata(&uninstall).and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).unwrap_or_default();
                let ready = state.eval("!!(window.__weener && window.__weener.readyAt)").ok().is_some_and(|v| v["result"]["value"].as_bool() == Some(true));
                if ready || age > Duration::from_secs(120) {
                    let _ = std::fs::remove_file(&uninstall);
                    let app = app.trim().to_string();
                    let app_id = app_id_of(&state, &app);
                    if ready && app_id != 0 {
                        log(&format!("uninstall of {app} asked for from Windows: Steam's confirm"));
                        state.emit("games.confirmUninstall", json!({ "appName": app, "appId": app_id }));
                    }
                }
            }
            let now = launches(&state);
            if now != last {
                // A launch that ended: our own "playing" status for that game goes (social::own_game_closed).
                let running = |app: &str| now.as_array().into_iter().flatten().any(|n| n["appName"].as_str() == Some(app));
                for app in last.as_array().into_iter().flatten().filter_map(|l| l["appName"].as_str()).filter(|a| !running(a)) {
                    let lib = read_library(&state);
                    let title = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app)).and_then(|g| g["title"].as_str()).unwrap_or(app).to_string();
                    crate::social::own_game_closed(&state, &title);
                }
                state.emit("launch.status", now.clone());
                last = now;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

/// Updates the library's install state from legendary's local install lists (no Epic calls),
/// then tells the UI: a finished download shows Play at once.
pub fn mark_installs_now(state: &State) {
    let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut lib = read_library(state);
    let accounts = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.clone();
    let mut changed = false;
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&acct.id);
        let installed: Value = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        for (app, i) in installed.as_object().into_iter().flatten() {
            for g in lib["games"].as_array_mut().into_iter().flatten() {
                if i["is_dlc"].as_bool() == Some(true) {
                    for d in g["dlcs"].as_array_mut().into_iter().flatten().filter(|d| d["appName"].as_str() == Some(app)) {
                        if d["installed"] != json!(true) {
                            d["installed"] = json!(true);
                            changed = true;
                        }
                    }
                } else if g["appName"].as_str() == Some(app) && g["installed"].is_null() {
                    g["installed"] = json!({ "accountId": acct.id, "path": i["install_path"], "version": i["version"], "size": i["install_size"], "canRunOffline": i["can_run_offline"] });
                    changed = true;
                } else if g["appName"].as_str() == Some(app) && g["installed"]["accountId"].as_str() == Some(acct.id.as_str()) && i["version"].is_string() && g["installed"]["version"] != i["version"] {
                    // A finished update: the new build at once, not after the library refresh (Fortnite
                    // showed UPDATE REQUIRED for 14 s after its update ended; user, 2026-12-17).
                    g["installed"]["version"] = i["version"].clone();
                    g["installed"]["size"] = i["install_size"].clone();
                    changed = true;
                }
            }
        }
    }
    // And the other way round (an uninstall): a weener install no account lists any more is gone.
    let mut listed: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut read_ok: std::collections::HashSet<String> = std::collections::HashSet::new();
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&acct.id);
        // (Only an account whose list was read: one being written right now changes nothing.)
        let Some(installed) = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        read_ok.insert(acct.id.clone());
        listed.extend(installed.as_object().into_iter().flatten().map(|(k, _)| k.clone()));
    }
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        // A mode is installed exactly when its base game is (copied below), not because legendary lists
        // its DLC: it was wiped after every job (review 2026-12-15 B5).
        if g["launchVia"].is_string() {
            continue;
        }
        let ours = g["installed"]["accountId"].as_str().is_some_and(|a| read_ok.contains(a));
        if ours && g["appName"].as_str().is_some_and(|a| !listed.contains(a)) {
            g["installed"] = Value::Null;
            changed = true;
        }
    }
    changed |= sync_modes_installed(&mut lib);
    if changed && crate::sys::write_atomic(state.library_file(), lib.to_string()).is_ok() {
        state.emit("library.changed", lib);
    }
}

/// A refresh asked for while one runs becomes one more refresh after it, not one each: each
/// game's install-component list arriving in the background asked for its own (second-PC tester,
/// 2026-12-11: six full refreshes ~6 s apart after an account sign-in, each holding the library
/// lock the UI's shortcut saves wait on).
static REFRESHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REFRESH_AGAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn refresh_library_async(state: Arc<State>) {
    refresh_library_spawn(state, false);
}

/// The 10-minute timer's refresh: nothing is announced (no `library.refreshing`) and, when the library
/// turns out the same, nothing is emitted, so Steam's UI does no work for a tick that changed nothing
/// (performance review 2026-12-15 #1: two refreshes 10 minutes apart were byte-identical except
/// `updatedAt`, and each emit cost the Steam UI ~0.5 s of main thread plus 213 `art.pending` calls).
/// Skipped when a refresh already runs: that one is as fresh.
pub fn refresh_library_quiet_async(state: Arc<State>) {
    refresh_library_spawn(state, true);
}

fn refresh_library_spawn(state: Arc<State>, quiet: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    if REFRESHING.swap(true, SeqCst) {
        if !quiet {
            REFRESH_AGAIN.store(true, SeqCst);
        }
        return;
    }
    std::thread::spawn(move || {
        refresh_library_once(state.clone(), quiet);
        REFRESHING.store(false, SeqCst);
        if REFRESH_AGAIN.swap(false, SeqCst) {
            refresh_library_async(state);
        }
    });
}

/// What a finished refresh tells the UI: `library.changed` (with the library) for a real change, and for an
/// unchanged one only when the refresh announced itself; then the light `library.refreshed`.
fn refresh_events(quiet: bool, changed: bool, lib: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    if changed || !quiet {
        out.push(("library.changed", lib.clone()));
    }
    out.push(("library.refreshed", json!({ "changed": changed, "updatedAt": lib["updatedAt"] })));
    out
}

/// True when two library documents are the same apart from `updatedAt` (the refresh stamps every
/// run, so it differs on each refresh whatever changed).
pub(crate) fn library_same(a: &Value, b: &Value) -> bool {
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else { return a == b };
    let rest = |m: &serde_json::Map<String, Value>| m.keys().filter(|k| k.as_str() != "updatedAt").count();
    rest(a) == rest(b) && a.iter().filter(|(k, _)| k.as_str() != "updatedAt").all(|(k, v)| b.get(k) == Some(v))
}

/// A game's modes that Epic sells as their own catalog items but that run the base game (Fortnite
/// Festival, LEGO Fortnite, Rocket Racing, Save the World: catalog `AdditionalCommandLine`
/// "-epicapp=Fortnite -IslandOverride=…"): each its own library entry and Steam game (user,
/// 2026-12-14: "for fortnite just do regular fortnite options no other launch options, do separate
/// games for like uefn festival etc"), as Epic's launcher shows them. `launchVia` names the base
/// game, `launchArgs` the mode's arguments; installed exactly when the base game is (its files).
fn add_launch_modes(state: &State, games: &mut BTreeMap<String, Value>) {
    let Some(any_account) = std::fs::read_dir(state.data_dir.join("accounts")).ok().into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.join("metadata").is_dir()) else { return };
    let mut modes: Vec<(String, Value)> = Vec::new();
    for (base_app, base) in games.iter() {
        if base["standaloneOf"].is_string() {
            continue;
        }
        for d in base["dlcs"].as_array().into_iter().flatten() {
            let Some(dlc) = d["appName"].as_str().filter(|a| !a.starts_with("sdl:")) else { continue };
            // an add-on with its own program (Unreal Editor for Fortnite) already has its own entry
            if games.contains_key(dlc) {
                continue;
            }
            let meta = crate::eula::catalog(&any_account, dlc);
            let attrs = &meta["metadata"]["customAttributes"];
            let line = attrs["AdditionalCommandLine"]["value"].as_str().or(attrs["AdditionalCommandline"]["value"].as_str()).unwrap_or("");
            let Some(args) = mode_args(line, base_app).filter(|a| !a.is_empty()) else { continue };
            let mut installed = base["installed"].clone();
            if installed.is_object() {
                installed["size"] = json!(0);
            }
            modes.push((
                dlc.to_string(),
                json!({
                    "appName": dlc,
                    "title": d["title"].as_str().unwrap_or(dlc).trim_end_matches(" Content"),
                    "namespace": base["namespace"],
                    "catalogItemId": d["catalogItemId"],
                    "developer": base["developer"],
                    "publisher": base["publisher"],
                    "acquired": d["acquired"],
                    "images": mode_images(&meta, d),
                    "owners": base["owners"],
                    "standaloneOf": base_app,
                    "launchVia": base_app,
                    "launchArgs": args,
                    "catalogTitle": d["title"],
                    "installed": installed,
                }),
            ));
        }
    }
    // one entry per mode: Epic lists some twice (LEGO Fortnite's content pack and LEGO Fortnite:
    // Odyssey open the same island); the one not named "… Content" wins
    let mut kept: Vec<(String, Value)> = Vec::new();
    for (app, entry) in modes {
        let content = |e: &Value| e["catalogTitle"].as_str().unwrap_or("").ends_with(" Content");
        match kept.iter_mut().find(|(_, k)| k["launchVia"] == entry["launchVia"] && k["launchArgs"] == entry["launchArgs"]) {
            Some(k) if content(&k.1) && !content(&entry) => *k = (app, entry),
            Some(_) => {}
            None => kept.push((app, entry)),
        }
    }
    for (app, mut entry) in kept {
        if let Some(o) = entry.as_object_mut() {
            o.remove("catalogTitle");
        }
        games.insert(app, entry);
    }
}

/// A mode's pictures, `{ type: url }` like a game's, from its catalog entry (the tall cover is only
/// there: the library's DLC list keeps one wide picture, so the modes had no cover and no list icon);
/// the DLC list's picture when the catalog has none.
fn mode_images(meta: &Value, dlc: &Value) -> Value {
    let mut images = serde_json::Map::new();
    for k in meta["metadata"]["keyImages"].as_array().into_iter().flatten() {
        if let (Some(t), Some(u)) = (k["type"].as_str(), k["url"].as_str()) {
            if u.starts_with("https://") {
                images.entry(t.to_string()).or_insert_with(|| json!(u));
            }
        }
    }
    if images.is_empty() && dlc["image"].is_string() {
        images.insert("DieselGameBox".into(), dlc["image"].clone());
    }
    Value::Object(images)
}

/// The arguments of a mode that runs `base` ("-epicapp=<base> …"), without the -epicapp one; None
/// when the line doesn't launch that base game.
fn mode_args(line: &str, base: &str) -> Option<String> {
    let words: Vec<String> = crate::launch::split_args_pub(line);
    let via = words.iter().any(|w| w.eq_ignore_ascii_case(&format!("-epicapp={base}")));
    via.then(|| words.into_iter().filter(|w| !w.to_ascii_lowercase().starts_with("-epicapp=")).collect::<Vec<_>>().join(" "))
}

/// The Epic launcher's per-game "Additional command line arguments" become the game's launch
/// options in Steam's Properties (user, 2026-12-14: "it also needs to import them from the egs
/// launcher"), once per game: only when weener has no launch options recorded for it (an empty
/// value set in Steam's Properties counts, so a cleared one is never filled again).
fn import_launcher_args(state: &State, lib: &Value) {
    let found = crate::egl::launch_args();
    if found.is_empty() {
        return;
    }
    let in_library = |app: &str| lib["games"].as_array().into_iter().flatten().any(|g| g["appName"].as_str() == Some(app));
    let file = state.data_dir.join("gamesettings.json");
    let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut all: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
    let mut changed = false;
    for (app, args) in found {
        if !in_library(&app) || !all[&app]["launchOptions"].is_null() {
            continue;
        }
        if !all[&app].is_object() {
            all[&app] = json!({});
        }
        all[&app]["launchOptions"] = json!(args);
        log(&format!("{app}: launch options taken from the Epic Games Launcher"));
        changed = true;
    }
    if changed {
        let _ = crate::sys::write_keep_bak(&file, all.to_string());
        state.emit("gameSettings.changed", json!(true));
    }
}

fn refresh_library_once(state: Arc<State>, quiet: bool) {
    {
        if !quiet {
            state.emit("library.refreshing", json!(true));
        }
        match refresh_library_diff(&state) {
            Ok((lib, changed)) => {
                // Only a real change is emitted. A refresh that announced itself (`library.refreshing`: the
                // settings page greys its button until the next `library.changed`) still ends with one when
                // nothing changed, or that button would stay greyed; the quiet timer refresh does not.
                // `library.refreshed` is the light end-of-refresh event for UI that wants to drop that.
                for (event, payload) in refresh_events(quiet, changed, &lib) {
                    state.emit(event, payload);
                }
                // Epic games in Steam's library folders: their manifests, and games found there that
                // aren't installed here yet (a drive or SD card from another PC) taken over in place.
                crate::libscan::write_manifests(&state, &lib);
                // Windows' Installed apps and Start menu, like Steam's games (winapps.rs).
                crate::winapps::sync(&state, &lib);
                import_launcher_args(&state, &lib);
                if crate::libscan::import_found(&state, &lib) > 0 {
                    refresh_library_async(state.clone());
                    return;
                }
                // The Epic balance changes with purchases and account switches, which refresh the library too.
                crate::wallet::refresh_async(state.clone(), Duration::from_secs(30));
                warm_install_info(state.clone(), &lib);
                let accts: Vec<(String, std::path::PathBuf)> = {
                    let a = state.accounts.lock().unwrap_or_else(|e| e.into_inner());
                    a.list.iter().map(|x| (x.id.clone(), a.config_dir(&x.id))).collect()
                };
                let settings: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
                // The opt-in Epic avatar signs in as Fortnite's app: never while an Epic game runs here.
                let opt_in = settings["epicAvatar"].as_bool() != Some(false) && !crate::eos::game_running(&state);
                if crate::avatar::update(&state.data_dir, &accts, opt_in) {
                    state.emit("avatars.changed", crate::avatar::all(&state.data_dir));
                }
                // Games the Epic Games Launcher installed are taken over automatically once an
                // account that owns them is signed in (legendary import: nothing is downloaded).
                let pending: Vec<String> = lib["games"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|g| g["installed"]["source"].as_str() == Some("launcher") && g["owners"].as_array().is_some_and(|o| !o.is_empty()))
                    .filter_map(|g| g["appName"].as_str().map(str::to_string))
                    .filter(|app| AUTO_IMPORTED.lock().unwrap_or_else(|e| e.into_inner()).insert(app.clone())) // once per run: no retry loop
                    .collect();
                if !pending.is_empty() {
                    log(&format!("importing {} game(s) from the Epic Games Launcher", pending.len()));
                    // Refreshes the library itself when done.
                    return import_from_launcher(&state, &pending);
                }
                // Installed games of a removed account that a signed-in account owns: registered
                // with it in place (nothing downloaded).
                let orphans: Vec<(String, String, Vec<String>)> = crate::orphans::pending(&lib).into_iter().filter(|(app, _, _)| AUTO_IMPORTED.lock().unwrap_or_else(|e| e.into_inner()).insert(format!("orphan:{app}"))).collect();
                if !orphans.is_empty() {
                    return import_orphans(&state, &orphans);
                }
                // Real disk usage (legendary reports the full manifest, including optional
                // content that may not be installed): measured once per path+version.
                if update_disk_sizes(&state) {
                    state.emit("library.changed", read_library(&state));
                }
                // Steam's cloud status for every installed game, like Steam Cloud's own check
                // (at start and with the hourly refresh; cloud.rs).
                crate::cloud::check_async(state.clone(), 600);
            }
            Err(e) => {
                log(&format!("library refresh failed: {}", e.chars().take(300).collect::<String>()));
                state.emit("library.error", json!(e));
                state.emit("accounts.changed", accounts_json(&state));
            }
        }
    }
}

pub fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    total
}

/// Replaces each installed game's `size` with what is really on disk (cached in
/// data\disksizes.json by path and version). Returns true if the library changed.
fn update_disk_sizes(state: &State) -> bool {
    let cache_file = state.data_dir.join("disksizes.json");
    let mut cache: Value = std::fs::read_to_string(&cache_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    // Measured first, without holding the library (folder sizes take a while)...
    let mut sizes: HashMap<String, u64> = HashMap::new();
    for g in read_library(state)["games"].as_array().into_iter().flatten() {
        // modes and add-ons with their own entry share their base game's folder: measuring it gave each the
        // whole game's size (review 2026-12-15 R5); they keep legendary's own size
        if g["launchVia"].is_string() || g["standaloneOf"].is_string() {
            continue;
        }
        let Some(path) = g["installed"]["path"].as_str().map(str::to_string) else { continue };
        let key = format!("{}|{}", path, g["installed"]["version"].as_str().unwrap_or_default());
        let size = match cache[&key].as_u64() {
            Some(s) => s,
            None => {
                let s = dir_size(std::path::Path::new(&path));
                cache[&key] = json!(s);
                s
            }
        };
        sizes.insert(key, size);
    }
    let _ = crate::sys::write_atomic(&cache_file, cache.to_string());
    // ...then applied to the library as it is now, under its lock: a refresh that ran meanwhile
    // (e.g. after an uninstall) is never overwritten with the older copy.
    let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut lib = read_library(state);
    let mut changed = false;
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        if g["launchVia"].is_string() || g["standaloneOf"].is_string() {
            continue;
        }
        let Some(path) = g["installed"]["path"].as_str().map(str::to_string) else { continue };
        let key = format!("{}|{}", path, g["installed"]["version"].as_str().unwrap_or_default());
        if let Some(&size) = sizes.get(&key) {
            if size > 0 && g["installed"]["size"].as_u64() != Some(size) {
                g["installed"]["size"] = json!(size);
                changed = true;
            }
        }
    }
    if changed {
        let _ = crate::sys::write_atomic(state.library_file(), lib.to_string());
    }
    changed
}


/// Merges every account's owned games and installs into `data\library.json`.
pub(crate) fn refresh_library(state: &State) -> Result<Value, String> {
    refresh_library_inner(state).map(|(lib, _)| lib)
}

/// `refresh_library` and whether anything but `updatedAt` differs from the library it replaced.
pub(crate) fn refresh_library_diff(state: &State) -> Result<(Value, bool), String> {
    refresh_library_inner(state)
}

/// Epic's totals once a day, per account and game, for "last two weeks" (Epic gives totals only; user,
/// 2026-12-16: "playtime should be with egs"): `data/playtime-history.json` =
/// `{ accountId: { AppName: [[day, seconds], …] } }`, the last value of each day, 15 days kept.
fn record_playtime_day(data: &std::path::Path, acct: &str, items: &[(String, u64)]) {
    let file = data.join("playtime-history.json");
    let mut h: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let day = crate::accounts::now() / 86400;
    if !h[acct].is_object() {
        h[acct] = json!({});
    }
    for (app, secs) in items {
        let mut points: Vec<(u64, u64)> = h[acct][app.as_str()].as_array().into_iter().flatten().filter_map(|p| Some((p[0].as_u64()?, p[1].as_u64()?))).filter(|p| p.0 + 15 > day).collect();
        points.retain(|p| p.0 != day);
        points.push((day, *secs));
        h[acct][app.as_str()] = json!(points.iter().map(|p| json!([p.0, p.1])).collect::<Vec<_>>());
    }
    let _ = crate::sys::write_atomic(&file, h.to_string());
}

/// Seconds played in the last 14 days from the daily totals: the total now less the total 14 days ago
/// (or the oldest kept, while weener has watched for less than that).
pub(crate) fn two_weeks(points: &[(u64, u64)], day: u64, total: u64) -> u64 {
    let base = points.iter().filter(|p| p.0 + 14 <= day).max_by_key(|p| p.0).or_else(|| points.iter().min_by_key(|p| p.0));
    base.map(|p| total.saturating_sub(p.1)).unwrap_or(0)
}

fn read_playtime_history(data: &std::path::Path) -> Value {
    std::fs::read_to_string(data.join("playtime-history.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

/// Each game's Epic hours (epicPlaytime, what Steam's page shows) are the active account's,
/// like Steam shows the signed-in account's (user, 2026-12-08); for a game the active account
/// doesn't own, the account that has played it most. Per-account hours stay in epicPlaytimeBy.
/// The last two weeks (epicPlaytimeTwoWeeks) come from the same account's daily totals (history).
fn apply_active_playtime(lib: &mut Value, active: Option<&str>, history: &Value) {
    let day = crate::accounts::now() / 86400;
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        let by = g["epicPlaytimeBy"].as_object();
        let chosen = by.and_then(|b| active.and_then(|a| b.get(a).and_then(Value::as_u64).map(|s| (a.to_string(), s)))).or_else(|| by.and_then(|b| b.iter().filter_map(|(a, v)| Some((a.clone(), v.as_u64()?))).max_by_key(|x| x.1)));
        match chosen {
            Some((acct, s)) => {
                g["epicPlaytime"] = json!(s);
                let app = g["appName"].as_str().unwrap_or_default().to_string();
                let points: Vec<(u64, u64)> = history[acct.as_str()][app.as_str()].as_array().into_iter().flatten().filter_map(|p| Some((p[0].as_u64()?, p[1].as_u64()?))).collect();
                g["epicPlaytimeTwoWeeks"] = json!(two_weeks(&points, day, s));
            }
            None => {
                if let Some(o) = g.as_object_mut() {
                    o.remove("epicPlaytime");
                    o.remove("epicPlaytimeTwoWeeks");
                }
            }
        }
    }
}

/// After a switch: the library's hours follow the new active account (no Epic calls).
fn library_follow_active(state: &State) {
    let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut lib = read_library(state);
    if !lib["games"].is_array() {
        return;
    }
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    apply_active_playtime(&mut lib, active.as_deref(), &read_playtime_history(&state.data_dir));
    if crate::sys::write_atomic(state.library_file(), lib.to_string()).is_ok() {
        state.emit("library.changed", lib);
    }
}

fn refresh_library_inner(state: &State) -> Result<(Value, bool), String> {
    let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
    let accounts = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).list.clone();
    let mut games: BTreeMap<String, Value> = BTreeMap::new();
    // An account Epic signed out (no user.json) or whose list failed is skipped, and keeps its last known
    // games; the refresh fails only if no account answered (review 2026-12-15 B3: one signed-out account
    // stopped the refresh for every healthy one).
    let previous = read_library(state);
    let mut skipped: Vec<String> = Vec::new();
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&acct.id);
        if !cfg.join("user.json").exists() {
            log(&format!("library: account {} has no sign-in, keeping its last games", acct.id));
            skipped.push(acct.id.clone());
            continue;
        }
        // Pre-orders have no build yet, so plain `list` leaves them out; with
        // --include-non-installable they come too (user, 2026-12-08: pre-purchases in the library).
        let owned = match state.legendary.json(&cfg, &["list", "--include-non-installable", "--json"]) {
            Ok(o) => o,
            Err(e) => {
                log(&format!("library: list failed for account {}: {e}", acct.id));
                skipped.push(acct.id.clone());
                continue;
            }
        };
        for g in owned.as_array().into_iter().flatten() {
            let Some(app) = g["app_name"].as_str() else { continue };
            if is_engine_asset(g) {
                continue;
            }
            let installable = g["asset_infos"].as_object().is_some_and(|a| !a.is_empty());
            if !installable && !is_preorder(g) {
                continue; // another launcher's game (EA's), or a phone-only one: not playable here
            }
            let entry = games.entry(app.to_string()).or_insert_with(|| game_json(g));
            if !installable {
                entry["preorder"] = json!(true);
            }
            if let Some(owners) = entry["owners"].as_array_mut() {
                owners.push(json!(acct.id));
            }
            // The game's DLC this account owns (Steam's DLC section and Properties → DLC).
            for d in g["dlcs"].as_array().into_iter().flatten() {
                merge_dlc(entry, d);
            }
        }
        // When the game was added to the account (legendary's cached entitlements), for Steam's
        // "acquired" date: the earliest grant in the game's namespace (entitlements point at
        // store offers, not the game's catalog item), in-game items excluded, across accounts.
        let ents: Value = std::fs::read_to_string(cfg.join("entitlements.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!([]));
        for e in ents.as_array().into_iter().flatten() {
            if e["entitlementType"].as_str() == Some("INGAMEITEM") {
                continue;
            }
            let (Some(ns), Some(when)) = (e["namespace"].as_str(), e["grantDate"].as_str().and_then(iso_to_unix)) else { continue };
            // A DLC's own grant: when it was bought (Steam's DLC "Added" column).
            if let Some(cat) = e["catalogItemId"].as_str() {
                for g in games.values_mut() {
                    for d in g["dlcs"].as_array_mut().into_iter().flatten().filter(|d| d["catalogItemId"].as_str() == Some(cat)) {
                        d["acquired"] = json!(when);
                    }
                }
            }
            for entry in games.values_mut().filter(|g| g["namespace"].as_str() == Some(ns)) {
                if entry["acquired"].as_i64().is_none_or(|prev| when < prev) {
                    entry["acquired"] = json!(when);
                }
            }
        }
        // Hours played on Epic (all of this account's history), added to Steam's own count in
        // the UI. `list` just refreshed this account's session, so its token is current.
        match epic_playtime(&cfg) {
            Ok(items) => {
                record_playtime_day(&state.data_dir, &acct.id, &items);
                for (app, secs) in items {
                    if let Some(entry) = games.get_mut(&app) {
                        if !entry["epicPlaytimeBy"].is_object() {
                            entry["epicPlaytimeBy"] = json!({});
                        }
                        entry["epicPlaytimeBy"][acct.id.as_str()] = json!(secs);
                    }
                }
            }
            Err(e) => log(&format!("Epic playtime for {} unavailable: {e}", acct.id)),
        }
        let installed = state.legendary.list_installed(&cfg).unwrap_or(json!([]));
        // Installed DLC: marked on its base game's DLC entry.
        for i in installed.as_array().into_iter().flatten().filter(|i| i["is_dlc"].as_bool() == Some(true)) {
            let Some(dlc) = i["app_name"].as_str() else { continue };
            for g in games.values_mut() {
                for d in g["dlcs"].as_array_mut().into_iter().flatten().filter(|d| d["appName"].as_str() == Some(dlc)) {
                    d["installed"] = json!(true);
                    d["size"] = i["install_size"].clone();
                }
            }
        }
        // An installed add-on with its own program (Unreal Editor for Fortnite, `Fortnite_Studio`) is
        // its own app, like the Epic Games Launcher lists it: its own library entry (and Steam shortcut),
        // launched with its own app name (user, 2026-12-09: "Unreal Editor for Fortnite as its own entry").
        let exe_of = |app: &str| installed.as_array().into_iter().flatten().find(|x| x["app_name"].as_str() == Some(app)).and_then(|x| x["executable"].as_str()).map(|e| e.to_lowercase());
        for i in installed.as_array().into_iter().flatten().filter(|i| i["is_dlc"].as_bool() == Some(true)) {
            let (Some(dlc), Some(exe)) = (i["app_name"].as_str(), i["executable"].as_str()) else { continue };
            let Some((base_app, base)) = games.iter().find(|(_, g)| g["dlcs"].as_array().into_iter().flatten().any(|d| d["appName"].as_str() == Some(dlc))).map(|(k, g)| (k.clone(), g.clone())) else { continue };
            if exe.is_empty() || exe_of(&base_app).as_deref() == Some(exe.to_lowercase().as_str()) {
                continue; // plays inside its base game
            }
            let d = base["dlcs"].as_array().into_iter().flatten().find(|d| d["appName"].as_str() == Some(dlc)).cloned().unwrap_or(json!({}));
            let entry = games.entry(dlc.to_string()).or_insert_with(|| {
                json!({
                    "appName": dlc,
                    "title": d["title"].as_str().or(i["title"].as_str()).unwrap_or(dlc),
                    "namespace": base["namespace"],
                    "catalogItemId": d["catalogItemId"],
                    "developer": base["developer"],
                    "acquired": d["acquired"],
                    "images": if d["image"].is_string() { json!({ "DieselGameBox": d["image"] }) } else { json!({}) },
                    "owners": base["owners"],
                    "standaloneOf": base_app,
                    "installed": null,
                })
            });
            entry["installed"] = json!({
                "accountId": acct.id,
                "path": i["install_path"],
                "version": i["version"],
                "size": i["install_size"],
                "canRunOffline": i["can_run_offline"],
            });
        }
        for i in installed.as_array().into_iter().flatten() {
            if i["is_dlc"].as_bool() == Some(true) {
                continue;
            }
            let Some(app) = i["app_name"].as_str() else { continue };
            if let Some(entry) = games.get_mut(app) {
                // A game registered with two accounts (a launch as the other owner registers it
                // there too): the active account's registration wins, whichever is read last.
                let active_id = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
                if acct.id.as_str() != active_id.as_deref().unwrap_or_default() && entry["installed"]["accountId"].as_str().is_some() && entry["installed"]["accountId"].as_str() == active_id.as_deref() {
                    continue;
                }
                entry["installed"] = json!({
                    "accountId": acct.id,
                    "path": i["install_path"],
                    "version": i["version"],
                    "size": i["install_size"],
                    "canRunOffline": i["can_run_offline"],
                });
                // Its optional install components as DLC (sdl.rs; user, 2026-12-10), the list fetched
                // in the background for this build; the library refreshes again once it's in.
                let tags: Vec<String> = i["install_tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)).collect();
                if let (Some(ns), Some(cat), Some(build)) = (entry["namespace"].as_str(), entry["catalogItemId"].as_str(), i["version"].as_str()) {
                    let st = crate::social::state();
                    crate::sdl::refresh(state, &cfg, app, ns, cat, build, move || {
                        if let Some(st) = st {
                            refresh_library_async(st);
                        }
                    });
                }
                // Each component once: a second account's registration replaces the first's
                // (Fortnite's components were listed twice in Properties → DLC; second-PC tester, 2026-12-11).
                for d in crate::sdl::dlc_entries(&state.data_dir, app, &tags) {
                    if !entry["dlcs"].is_array() {
                        entry["dlcs"] = json!([]);
                    }
                    let list = entry["dlcs"].as_array_mut().unwrap();
                    list.retain(|x| x["appName"] != d["appName"]);
                    list.push(d);
                }
            }
        }
    }
    if !skipped.is_empty() {
        if skipped.len() == accounts.len() {
            return Err(msg::err("noAccountAnswered", json!({}), "no Epic account answered (signed out, or Epic can't be reached)"));
        }
        carry_over_games(&mut games, &previous, &skipped);
    }
    // Games installed by the Epic Games Launcher show up even before they're imported (or
    // before any account is signed in): they're on disk, so they belong in the library.
    // Playing them asks for sign-in/import first.
    for g in egl::scan() {
        let Some(app) = g["appName"].as_str() else { continue };
        let entry = games.entry(app.to_string()).or_insert_with(|| {
            let catalog = crate::links::catalog_item(g["namespace"].as_str().unwrap_or(""), g["catalogItemId"].as_str().unwrap_or(""));
            json!({
                "appName": app,
                // Never empty: the per-user launcher's records have no title (Epic's catalog, else the
                // AppName). A null title made the UI add shortcuts with no name and no id (second-PC
                // tester, 2026-12-09).
                "title": launcher_title(&g),
                "namespace": g["namespace"],
                "catalogItemId": g["catalogItemId"],
                "developer": null,
                // Epic's own pictures from the public catalog, so the art pipeline has its Epic
                // fallback before sign-in (second-PC tester, 2026-12-09).
                "images": catalog["images"].clone(),
                // The catalog gives no hashes: a picture's URL changes when Epic replaces it, so the
                // URLs are its version (the art refresh compares these; second-PC tester).
                "imageVersions": catalog["images"].clone(),
                "owners": [],
                "installed": null,
            })
        });
        if entry["installed"].is_null() {
            entry["installed"] = json!({
                "source": "launcher",
                "path": g["installLocation"],
                "version": g["version"],
                "size": g["installSize"],
            });
        }
    }
    // Installed games of removed accounts (orphans.rs).
    crate::orphans::merge(&state.data_dir, &mut games);
    add_launch_modes(state, &mut games);
    // The store's developer and release date (links.rs cache) over legendary's seller and listing date.
    for (app, g) in games.iter_mut() {
        let Some(info) = crate::links::cached_info(&state.data_dir, app) else { continue };
        if let Some(d) = info["developer"].as_str() {
            g["developer"] = json!(d);
        }
        if let Some(p) = info["publisher"].as_str() {
            g["publisher"] = json!(p);
        }
        if let Some(t) = info["released"].as_str().and_then(iso_to_unix) {
            g["releaseDate"] = json!(t);
        }
    }
    let mut lib = json!({ "games": games.into_values().collect::<Vec<_>>(), "updatedAt": crate::accounts::now() });
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    apply_active_playtime(&mut lib, active.as_deref(), &read_playtime_history(&state.data_dir));
    // The sizes measured on disk before (update_disk_sizes runs after every refresh and replaces legendary's
    // manifest sizes with them): put back here, or the library would differ from the last one by every
    // installed game's size at every refresh, and "nothing changed" never be true (performance review 2026-12-15 #1).
    let measured: Value = std::fs::read_to_string(state.data_dir.join("disksizes.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    apply_measured_sizes(&mut lib, &measured);
    let text = serde_json::to_string(&lib).map_err(|e| e.to_string())?;
    crate::sys::write_atomic(state.library_file(), text).map_err(|e| e.to_string())?;
    let changed = !library_same(&previous, &lib);
    log(&format!("library refreshed: {} games{}", lib["games"].as_array().map_or(0, |g| g.len()), if changed { "" } else { " (unchanged)" }));
    Ok((lib, changed))
}

/// Each installed game's size from `disksizes.json` (`path|version` -> bytes on disk), the way
/// `update_disk_sizes` applies it: only a measured size above 0, and not for a mode or an add-on with its
/// own entry (they share the base game's folder).
fn apply_measured_sizes(lib: &mut Value, measured: &Value) {
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        if g["launchVia"].is_string() || g["standaloneOf"].is_string() {
            continue;
        }
        let Some(path) = g["installed"]["path"].as_str() else { continue };
        let key = format!("{}|{}", path, g["installed"]["version"].as_str().unwrap_or_default());
        if let Some(size) = measured[&key].as_u64().filter(|s| *s > 0) {
            g["installed"]["size"] = json!(size);
        }
    }
}

/// The first paragraph of Epic's description, at most ~300 characters.
fn short_description(s: &str) -> String {
    let first = s.split("

").next().unwrap_or(s).trim();
    if first.chars().count() <= 300 {
        return first.to_string();
    }
    let cut: String = first.chars().take(297).collect();
    format!("{}…", cut.trim_end())
}

/// The game whose saves a Steam entry uses: a mode (Fortnite Festival...) plays its base game.
fn cloud_app(state: &State, app: &str) -> String {
    let lib: Value = std::fs::read_to_string(state.library_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    lib["games"]
        .as_array()
        .and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app)))
        .and_then(|g| g["launchVia"].as_str())
        .unwrap_or(app)
        .to_string()
}
/// "2014-09-11T00:00:00.000Z" -> Unix seconds (UTC date and time).
pub fn iso_to_unix(s: &str) -> Option<i64> {
    let (date, time) = s.split_once('T').unwrap_or((s, "00:00:00"));
    let mut d = date.split('-').map(|x| x.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.trim_end_matches('Z').split(':').map(|x| x.split('.').next().unwrap_or("0").parse::<i64>().unwrap_or(0));
    let (hh, mm, ss) = (t.next().unwrap_or(0), t.next().unwrap_or(0), t.next().unwrap_or(0));
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mode_runs_its_base_game() {
        assert_eq!(super::mode_args("-epicapp=Fortnite -IslandOverride=playlist_juno", "Fortnite").as_deref(), Some("-IslandOverride=playlist_juno"));
        assert_eq!(super::mode_args("-epicapp=Fortnite", "Fortnite").as_deref(), Some(""));
        assert_eq!(super::mode_args("-IslandOverride=x", "Fortnite"), None);
        assert_eq!(super::mode_args("", "Fortnite"), None);
    }

    #[test]
    fn iso_dates() {
        assert_eq!(super::iso_to_unix("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(super::iso_to_unix("2014-09-11T00:00:00.000Z"), Some(1410393600));
        assert_eq!(super::iso_to_unix("2000-03-01T12:30:15Z"), Some(951913815));
    }

    #[test]
    fn engine_assets_are_not_games() {
        let cats = |paths: &[&str]| serde_json::json!({"metadata": {"categories": paths.iter().map(|p| serde_json::json!({"path": p})).collect::<Vec<_>>()}});
        assert!(super::is_engine_asset(&cats(&["projects", "asset-format", "asset-format/game-engine/unreal-engine", "type/format-item"])));
        assert!(super::is_engine_asset(&cats(&["plugins", "plugins/engine", "asset-format/game-engine"])));
        assert!(!super::is_engine_asset(&cats(&["applications", "games", "public"])));
        assert!(!super::is_engine_asset(&cats(&["applications", "public", "software"])));
        assert!(!super::is_engine_asset(&serde_json::json!({"app_name": "x"})));
    }
}

/// Unreal Engine marketplace content (Fab projects, plugins) that `legendary list`
/// returns with the games. The Epic Games Launcher keeps it out of the games library (it lives
/// under Unreal Engine → Library), so weener does too. Epic tags it `asset-format/…`; games and
/// apps are `applications`.
fn is_engine_asset(g: &Value) -> bool {
    g["metadata"]["categories"].as_array().into_iter().flatten().filter_map(|c| c["path"].as_str()).any(|p| p == "asset-format" || p.starts_with("asset-format/"))
}

/// Adds one owned DLC (legendary's `dlcs` entry) to its base game's `dlcs`, once.
fn merge_dlc(entry: &mut Value, d: &Value) {
    let Some(app) = d["app_name"].as_str() else { return };
    if !entry["dlcs"].is_array() {
        entry["dlcs"] = json!([]);
    }
    let list = entry["dlcs"].as_array_mut().unwrap();
    if list.iter().any(|x| x["appName"].as_str() == Some(app)) {
        return;
    }
    let m = &d["metadata"];
    let image = ["OfferImageWide", "DieselStoreFrontWide", "DieselGameBox", "Thumbnail", "OfferImageTall", "DieselGameBoxTall"]
        .iter()
        .find_map(|t| m["keyImages"].as_array().into_iter().flatten().find(|k| k["type"].as_str() == Some(t)).and_then(|k| k["url"].as_str()));
    // DLC without downloadable content (items, passes) can't be installed or removed.
    let installable = d["asset_infos"].as_object().is_some_and(|a| !a.is_empty());
    list.push(json!({
        "appName": app,
        "title": d["app_title"],
        "catalogItemId": m["id"],
        "image": image,
        "installable": installable,
        "installed": false,
        "acquired": m["creationDate"].as_str().and_then(iso_to_unix),
    }));
}

/// An owned game with no build yet that will run on Windows: a pre-order (Steam's "pre-purchased").
/// Not one run by another launcher (`ThirdPartyManagedApp`, e.g. EA's) and not a phone-only one.
fn is_preorder(g: &Value) -> bool {
    let m = &g["metadata"];
    let games = m["categories"].as_array().into_iter().flatten().any(|c| c["path"].as_str() == Some("games"));
    let third_party = m["customAttributes"]["ThirdPartyManagedApp"]["value"].as_str().is_some_and(|v| !v.is_empty());
    let windows = m["releaseInfo"].as_array().into_iter().flatten().any(|r| r["platform"].as_array().into_iter().flatten().any(|p| p.as_str() == Some("Windows")));
    games && !third_party && windows
}

fn game_json(g: &Value) -> Value {
    let m = &g["metadata"];
    let mut images = serde_json::Map::new();
    // Per image: its hash/upload date, so the art refresh notices when Epic replaces it.
    let mut image_versions = serde_json::Map::new();
    for img in m["keyImages"].as_array().into_iter().flatten() {
        if let (Some(t), Some(u)) = (img["type"].as_str(), img["url"].as_str()) {
            if !images.contains_key(t) {
                images.insert(t.to_string(), json!(u));
                image_versions.insert(t.to_string(), json!(img["md5"].as_str().or(img["uploadedDate"].as_str()).unwrap_or(u)));
            }
        }
    }
    // legendary's own test for cloud save support (Game.supports_cloud_saves).
    let attrs = &m["customAttributes"];
    let cloud = attrs.get("CloudSaveFolder").is_some_and(|v| !v.is_null());
    json!({
        "appName": g["app_name"],
        "title": g["app_title"],
        "namespace": m["namespace"],
        "catalogItemId": m["id"],
        "developer": m["developer"],
        "images": images,
        "imageVersions": image_versions,
        "cloudSaves": cloud,
        // The current build on Epic: an installed game whose version differs has an update.
        "latestVersion": g["asset_infos"]["Windows"]["build_version"],
        // For Steam's game info panel: Epic's short description and release date.
        "description": short_description(m["description"].as_str().unwrap_or_default()),
        "releaseDate": m["releaseInfo"].as_array().into_iter().flatten().find_map(|r| r["dateAdded"].as_str()).and_then(iso_to_unix),
        "owners": [],
        "installed": null,
    })
}

/// A launcher import that waited for the first sign-in (launcher.migrate without an account): once
/// the new account's library is in, the UI is asked to run it (it knows the games' Steam ids).
fn resume_launcher_import(state: Arc<State>) {
    let file = state.data_dir.join("launcher-import-pending.json");
    let Some(pending) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return };
    std::thread::spawn(move || {
        let _ = refresh_library(&state);
        log("launcher migrate: signed in; resuming the waiting import");
        state.emit("launcher.resumeImport", pending);
    });
}

/// Imports Epic Games Launcher installs in place (nothing is downloaded), each under an
/// account that owns the game (the active account first).
fn import_from_launcher(state: &Arc<State>, apps: &[String]) {
    let lib = read_library(state);
    let launcher = egl::scan();
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    for app in apps {
        state.emit("launcher.import", json!({ "appName": app, "state": "importing" }));
        let Some(g) = launcher.iter().find(|g| g["appName"].as_str() == Some(app)) else {
            state.emit("launcher.import", msg::event(json!({ "appName": app, "state": "error" }), "message", &msg::err("notInLauncher", json!({}), "Not found in the Epic Games Launcher")));
            continue;
        };
        let owners: Vec<String> = lib["games"].as_array().into_iter().flatten().find(|x| x["appName"].as_str() == Some(app)).and_then(|x| x["owners"].as_array()).map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let account = active.clone().filter(|a| owners.is_empty() || owners.contains(a)).or_else(|| owners.first().cloned());
        let Some(account) = account else {
            state.emit("launcher.import", msg::event(json!({ "appName": app, "state": "error" }), "message", &no_owner()));
            continue;
        };
        let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
        let dir = g["installLocation"].as_str().unwrap_or_default().to_string();
        let result = {
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            crate::addons::import(state, &cfg, app, std::path::Path::new(&dir))
        };
        match result {
            Ok(o) if o.ok => {
                state.emit("launcher.import", json!({ "appName": app, "state": "done" }));
                jobs::check_import(state, &account, app);
            }
            Ok(o) => state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": legendary::last_error(&o.stderr) })),
            Err(e) => state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": e })),
        }
    }
    refresh_library_async(state.clone());
}

/// Kept installs (orphans.rs) registered with an owning account, the active one first.
fn import_orphans(state: &Arc<State>, list: &[(String, String, Vec<String>)]) {
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    for (app, dir, owners) in list {
        let account = active.clone().filter(|a| owners.contains(a)).unwrap_or_else(|| owners[0].clone());
        let cfg = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).config_dir(&account);
        let result = {
            let _guard = state.library_lock.lock().unwrap_or_else(|e| e.into_inner());
            crate::addons::import(state, &cfg, app, std::path::Path::new(dir))
        };
        match result {
            Ok(o) if o.ok => {
                log(&format!("{app}: registered again with a signed-in owner"));
                crate::orphans::forget(&state.data_dir, app);
                jobs::check_import(state, &account, app);
            }
            Ok(o) => log(&format!("{app}: couldn't register the kept install: {}", legendary::last_error(&o.stderr))),
            Err(e) => log(&format!("{app}: couldn't register the kept install: {e}")),
        }
    }
    refresh_library_async(state.clone());
}

/// The account to use for a game: the active account if it owns it, else any owner.
fn owning_account(state: &State, app: &str) -> Option<String> {
    let lib = read_library(state);
    let owners: Vec<String> = lib["games"].as_array().into_iter().flatten().find(|x| x["appName"].as_str() == Some(app)).and_then(|x| x["owners"].as_array()).map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    active.filter(|a| owners.contains(a)).or_else(|| owners.first().cloned())
}

/// Steam's own play time for non-Steam shortcuts, from `<Steam>\userdata\<acct>\config\localconfig.vdf`
/// (its "apps" section keys shortcuts by their app id as a signed 32-bit number): minutes in the last
/// two weeks and in all, as Steam records them. Steam doesn't put these on a shortcut's app overview.
pub(crate) fn shortcut_playtime(vdf: &str) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let mut stack: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    let mut chars = vdf.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let mut s = String::new();
                while let Some(ch) = chars.next() {
                    match ch {
                        '\\' => {
                            if let Some(n) = chars.next() {
                                s.push(n);
                            }
                        }
                        '"' => break,
                        _ => s.push(ch),
                    }
                }
                match pending.take() {
                    None => pending = Some(s),
                    Some(key) => {
                        let n = stack.len();
                        let in_apps = n >= 2 && stack[n - 2].eq_ignore_ascii_case("apps");
                        if in_apps && (key == "Playtime" || key == "Playtime2wks") && stack[n - 1].parse::<i64>().is_ok() {
                            let e = out.entry(stack[n - 1].clone()).or_insert_with(|| json!({}));
                            e[if key == "Playtime" { "total" } else { "twoWeeks" }] = json!(s.parse::<u64>().unwrap_or(0));
                        }
                    }
                }
            }
            '{' => stack.push(pending.take().unwrap_or_default()),
            '}' => {
                pending = None;
                stack.pop();
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod playtime_tests {
    #[test]
    fn two_weeks_from_daily_totals() {
        // the newest point at least 14 days old
        assert_eq!(super::two_weeks(&[(100, 1000), (105, 1500), (110, 1800)], 115, 2000), 1000);
        assert_eq!(super::two_weeks(&[(100, 1000), (101, 1100)], 114, 1600), 600);
        // watched for less than two weeks: since the oldest point
        assert_eq!(super::two_weeks(&[(110, 1800), (112, 1900)], 115, 2000), 200);
        assert_eq!(super::two_weeks(&[], 115, 2000), 0);
    }

    #[test]
    fn reads_shortcut_playtime() {
        let v = "\"UserLocalConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"-1881853290\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"Playtime2wks\"\t\t\"27\"\n\t\t\t\t\t\t\"Playtime\"\t\t\"27\"\n\t\t\t\t\t}\n\t\t\t\t\t\"322170\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1796730716\"\n\t\t\t\t\t\t\"cloud\"\n\t\t\t\t\t\t{\n\t\t\t\t\t\t\t\"Playtime\"\t\t\"5\"\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";
        let m = super::shortcut_playtime(v);
        assert_eq!(m["-1881853290"]["twoWeeks"], 27);
        assert_eq!(m["-1881853290"]["total"], 27);
        assert!(!m.contains_key("322170"));
    }
}

/// weener's settings (`data\settings.json`), for a change: never `{}` in place of a file that
/// exists but can't be read. A settings file emptied by an epicd stopped mid-save once lost every
/// setting on the main PC (2026-12-13: the guide kept showing, the SteamGridDB key was gone): the
/// last good copy (`settings.json.bak`) is used then, and the broken file is kept beside it.
pub(crate) fn read_settings_file(file: &std::path::Path) -> Result<Value, String> {
    let parse = |p: &std::path::Path| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(Value::is_object);
    if let Some(v) = parse(file) {
        return Ok(v);
    }
    let bak = file.with_extension("json.bak");
    let broken = file.with_extension("json.broken");
    if file.exists() && !broken.exists() {
        let _ = std::fs::copy(file, &broken);
        crate::log("settings: settings.json couldn't be read; using its last good copy (the broken file is kept as settings.json.broken)");
    }
    Ok(parse(&bak).unwrap_or_else(|| json!({})))
}

/// Saves weener's settings in one step (a new file swapped in), so a stop mid-save leaves the old
/// file whole; the file it replaces stays as `settings.json.bak`.
pub(crate) fn write_settings_file(file: &std::path::Path, s: &Value) -> Result<(), String> {
    let tmp = file.with_extension("json.tmp");
    crate::sys::write_atomic(&tmp, s.to_string()).map_err(|e| e.to_string())?;
    if std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.is_object()) {
        let _ = std::fs::copy(file, file.with_extension("json.bak"));
    }
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

#[cfg(test)]
mod settings_file_tests {
    use super::*;

    #[test]
    fn a_broken_settings_file_never_wipes_the_settings() {
        let dir = std::env::temp_dir().join(format!("weener-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        write_settings_file(&file, &json!({ "onboardingDone": true, "creatorCode": "x" })).unwrap();
        let mut s = read_settings_file(&file).unwrap();
        s["homeShelfAdded"] = json!(true);
        write_settings_file(&file, &s).unwrap();
        // an epicd stopped mid-save (the old way) left the file empty
        std::fs::write(&file, "").unwrap();
        let s = read_settings_file(&file).unwrap();
        assert_eq!(s["onboardingDone"], json!(true), "the last good copy is used");
        assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("broken")), "the broken file is kept");
        write_settings_file(&file, &s).unwrap();
        assert_eq!(read_settings_file(&file).unwrap()["onboardingDone"], json!(true));
        assert!(!dir.join("settings.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// weener's uninstaller, when this install has one (weener-setup puts it there; tools\install.ps1
/// developer installs have none).
fn uninstaller(state: &State) -> Option<std::path::PathBuf> {
    Some(state.weener_dir.join("weener-uninstall.exe")).filter(|p| p.is_file())
}

/// Starts a program that must outlive Steam (the uninstaller closes Steam, and Steam's job ends
/// everything started inside it; breaking away is refused): Windows' own process service starts it,
/// with its arguments (Explorer would drop them).
fn start_outside_steam(exe: &std::path::Path, args: &[&str]) -> Result<(), String> {
    let quote = |s: &str| format!("\"{}\"", s.replace('"', ""));
    let line = std::iter::once(quote(&exe.to_string_lossy())).chain(args.iter().map(|a| a.to_string())).collect::<Vec<_>>().join(" ");
    let script = format!("$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{ CommandLine = '{}' }}; exit [int]$r.ReturnValue", line.replace('\'', "''"));
    let out = crate::sys::hide_window(&mut crate::sys::windows_command("powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().map_err(|e| format!("couldn't start it: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("couldn't start it (Windows answered {:?})", out.status.code())) }
}

/// Puts back the games of accounts that didn't answer this refresh, from the current library file
/// (entries whose `owners` include the account): a game another account lists keeps its fresh data and
/// gains the owner, any other keeps its last known entry. Modes are rebuilt by `add_launch_modes`.
fn carry_over_games(games: &mut BTreeMap<String, Value>, previous: &Value, skipped: &[String]) {
    for g in previous["games"].as_array().into_iter().flatten() {
        let Some(app) = g["appName"].as_str() else { continue };
        if g["launchVia"].is_string() {
            continue;
        }
        let kept: Vec<&String> = skipped.iter().filter(|id| g["owners"].as_array().is_some_and(|o| o.iter().any(|x| x.as_str() == Some(id.as_str())))).collect();
        if kept.is_empty() {
            continue;
        }
        match games.get_mut(app) {
            Some(entry) => {
                if let Some(owners) = entry["owners"].as_array_mut() {
                    for id in kept {
                        if !owners.iter().any(|x| x.as_str() == Some(id.as_str())) {
                            owners.push(json!(id));
                        }
                    }
                }
                // Installed by the account that didn't answer (two owners, the other one signed out): its
                // install state and installed DLC / components stay, or the game shows Install until the
                // account is back.
                if g["installed"]["accountId"].as_str().is_some_and(|a| skipped.iter().any(|s| s == a)) {
                    if entry["installed"].is_null() {
                        entry["installed"] = g["installed"].clone();
                    }
                    for d in g["dlcs"].as_array().into_iter().flatten().filter(|d| d["installed"] == json!(true) || d["component"].is_string()) {
                        if !entry["dlcs"].is_array() {
                            entry["dlcs"] = json!([]);
                        }
                        let list = entry["dlcs"].as_array_mut().unwrap();
                        match list.iter_mut().find(|x| x["appName"] == d["appName"]) {
                            Some(x) => {
                                if d["installed"] == json!(true) && x["installed"] != json!(true) {
                                    x["installed"] = json!(true);
                                    x["size"] = d["size"].clone();
                                }
                            }
                            None => list.push(d.clone()),
                        }
                    }
                }
            }
            None => {
                let mut entry = g.clone();
                entry["owners"] = json!(kept);
                games.insert(app.to_string(), entry);
            }
        }
    }
}

#[cfg(test)]
mod carry_tests {
    use super::*;

    #[test]
    fn a_signed_out_accounts_games_stay() {
        let previous = json!({ "games": [
            { "appName": "Only", "owners": ["B"], "title": "Old" },
            { "appName": "Both", "owners": ["A", "B"], "title": "Old both" },
            { "appName": "Mine", "owners": ["A"] },
            { "appName": "Mode", "launchVia": "Only", "owners": ["B"] },
        ]});
        let mut games = BTreeMap::new();
        games.insert("Both".to_string(), json!({ "appName": "Both", "owners": ["A"], "title": "Fresh" }));
        carry_over_games(&mut games, &previous, &["B".to_string()]);
        assert_eq!(games["Only"]["title"], "Old");
        assert_eq!(games["Only"]["owners"], json!(["B"]));
        // the healthy account's fresh data wins, the skipped owner is added
        assert_eq!(games["Both"]["title"], "Fresh");
        assert_eq!(games["Both"]["owners"], json!(["A", "B"]));
        // not the skipped account's: not carried; modes are rebuilt elsewhere
        assert!(!games.contains_key("Mine") && !games.contains_key("Mode"));
    }

    #[test]
    fn the_install_of_a_signed_out_account_stays() {
        let previous = json!({ "games": [
            { "appName": "Fortnite", "owners": ["A", "B"], "installed": { "accountId": "B", "path": "D:\\Games\\Fortnite" },
              "dlcs": [{ "appName": "dlc1", "installed": true, "size": 5 }, { "appName": "sdl:x", "component": "x", "installed": true }] },
        ]});
        let mut games = BTreeMap::new();
        games.insert("Fortnite".to_string(), json!({ "appName": "Fortnite", "owners": ["A"], "installed": null, "dlcs": [{ "appName": "dlc1" }] }));
        carry_over_games(&mut games, &previous, &["B".to_string()]);
        assert_eq!(games["Fortnite"]["installed"]["accountId"], "B");
        assert_eq!(games["Fortnite"]["dlcs"][0]["installed"], true);
        assert_eq!(games["Fortnite"]["dlcs"][0]["size"], 5);
        assert_eq!(games["Fortnite"]["dlcs"][1]["appName"], "sdl:x");
        // the healthy account's own install of the game is not replaced
        let mut games = BTreeMap::new();
        games.insert("Fortnite".to_string(), json!({ "appName": "Fortnite", "owners": ["A"], "installed": { "accountId": "A", "path": "E:\\F" } }));
        carry_over_games(&mut games, &previous, &["B".to_string()]);
        assert_eq!(games["Fortnite"]["installed"]["accountId"], "A");
    }
}

/// Each mode (`launchVia`) gets its base game's install state, size 0 (its files are the base game's).
/// Returns whether anything changed.
fn sync_modes_installed(lib: &mut Value) -> bool {
    let bases: HashMap<String, Value> = lib["games"].as_array().into_iter().flatten().filter(|g| !g["launchVia"].is_string()).filter_map(|g| Some((g["appName"].as_str()?.to_string(), g["installed"].clone()))).collect();
    let mut changed = false;
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        let Some(base) = g["launchVia"].as_str().and_then(|b| bases.get(b)) else { continue };
        let mut want = base.clone();
        if want.is_object() {
            want["size"] = json!(0);
        }
        if g["installed"] != want {
            g["installed"] = want;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn modes_follow_their_base_games_install() {
        let mut lib = json!({ "games": [
            { "appName": "Fortnite", "installed": { "accountId": "A", "path": "D:\\Games\\Fortnite", "size": 95 } },
            { "appName": "Festival", "launchVia": "Fortnite", "installed": null },
        ]});
        assert!(sync_modes_installed(&mut lib));
        assert_eq!(lib["games"][1]["installed"], json!({ "accountId": "A", "path": "D:\\Games\\Fortnite", "size": 0 }));
        assert!(!sync_modes_installed(&mut lib));
        lib["games"][0]["installed"] = Value::Null;
        assert!(sync_modes_installed(&mut lib));
        assert!(lib["games"][1]["installed"].is_null());
    }
}

/// Where art weener replaces is kept first: `data\art-replaced\<Steam account>` (inside weener's own
/// folder; the account is digits, as `grid_dir` checks).
fn art_backup(state: &State, steam_account: &str) -> std::path::PathBuf {
    art_backup_in(&state.data_dir, steam_account)
}

fn art_backup_in(data_dir: &std::path::Path, steam_account: &str) -> std::path::PathBuf {
    let acct: String = steam_account.chars().filter(|c| c.is_ascii_digit()).collect();
    data_dir.join("art-replaced").join(if acct.is_empty() { "unknown".to_string() } else { acct })
}

/// `art.pending` (one game, the cache's sidecar, one parse of the shared files for a batch) must give
/// exactly what the per-game logic gave (performance review 2026-12-15 #2).
#[cfg(test)]
mod art_pending_tests {
    use super::*;
    use crate::shortcutsvdf::Node;

    const ACCT: &str = "123";

    struct Fixture {
        root: std::path::PathBuf,
        data: std::path::PathBuf,
        grid: std::path::PathBuf,
        lock: std::sync::Mutex<()>,
        lib: Value,
        shortcuts: String,
        vdf: Vec<u8>,
    }

    impl Fixture {
        fn new(tag: &str) -> Fixture {
            let root = std::env::temp_dir().join(format!("weener-artpend-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            let data = root.join("data");
            let grid = root.join("userdata").join(ACCT).join("config").join("grid");
            std::fs::create_dir_all(data.join("art")).unwrap();
            std::fs::create_dir_all(&grid).unwrap();
            art::offline_art_server();
            Fixture { root, data, grid, lock: std::sync::Mutex::new(()), lib: json!({ "games": [] }), shortcuts: "{}".into(), vdf: Vec::new() }
        }

        fn env(&self) -> ArtEnv<'_> {
            ArtEnv { data_dir: &self.data, lock: &self.lock, grid: self.grid.clone(), acct: ACCT.into(), key: None }
        }

        /// A game whose art is cached (fresh), `bytes` long per picture; returns its game entry and cache record.
        fn add_game(&mut self, app: &str, app_id: u64, kinds: &[&str], bytes: usize) -> Value {
            let game = json!({ "appName": app, "title": app, "installed": null, "imageVersions": { "a": 1 } });
            let mut assets = serde_json::Map::new();
            for (i, kind) in kinds.iter().enumerate() {
                let raw: Vec<u8> = (0..bytes).map(|n| ((n * 31 + i * 7 + app_id as usize) % 251) as u8).collect();
                assets.insert(kind.to_string(), json!({ "fp": art::fingerprint(&raw), "b64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &raw), "ext": "jpg", "crop": null }));
            }
            let rec = json!({ "source": "steamgriddb", "assets": assets, "inputs": art::inputs(&game, false), "resolvedAt": crate::accounts::now() });
            std::fs::write(self.data.join("art").join(format!("{app}.json")), rec.to_string()).unwrap();
            self.lib["games"].as_array_mut().unwrap().push(game.clone());
            game
        }

        /// A picture Steam wrote for the game (`<id>p.jpg` ...), old enough for the memo; returns its fingerprint.
        fn grid_file(&self, app_id: u64, kind: &str, content: &[u8]) -> String {
            let suffix = match kind { "capsule" => "p", "hero" => "_hero", "logo" => "_logo", _ => "" };
            let p = self.grid.join(format!("{app_id}{suffix}.jpg"));
            std::fs::write(&p, content).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
            art::fingerprint(content)
        }

        /// Marks every kind of a cached game as applied: its grid files exist and the record matches.
        fn applied(&mut self, app: &str, app_id: u64) {
            let rec: Value = serde_json::from_str(&std::fs::read_to_string(self.data.join("art").join(format!("{app}.json"))).unwrap()).unwrap();
            let mut by = json!({});
            for (kind, a) in rec["assets"].as_object().unwrap() {
                if kind == "icon" {
                    by[kind.as_str()] = json!({ "fp": a["fp"] });
                    continue;
                }
                let content: Vec<u8> = format!("steam wrote {app} {kind}").into_bytes();
                let file = self.grid_file(app_id, kind, &content);
                by[kind.as_str()] = json!({ "fp": a["fp"], "file": file, "files": [file], "at": crate::accounts::now() - 7200 });
            }
            let mut map: Value = serde_json::from_str(&self.shortcuts).unwrap();
            map[app] = json!({ "appId": app_id, "artAppliedBy": { ACCT: by } });
            self.shortcuts = map.to_string();
        }

        fn set_vdf(&mut self, ids: &[(u64, &str)]) {
            let entries: Vec<(String, Node)> = ids.iter().enumerate().map(|(i, (id, icon))| (i.to_string(), Node::Map(vec![("appid".into(), Node::Int(*id as u32)), ("AppName".into(), Node::Str(b"x".to_vec())), ("icon".into(), Node::Str(icon.as_bytes().to_vec()))]))).collect();
            self.vdf = crate::shortcutsvdf::write(&[("shortcuts".to_string(), Node::Map(entries))]);
        }

        /// Everything `art.pending` answers for each game, the way one call does it (the three shared files
        /// read per game, the whole cache parsed) or the batch way (read once, the sidecar).
        fn run(&self, games: &[(String, u64)], batch: bool) -> Vec<Result<Value, String>> {
            self.run_with(games, batch, batch)
        }

        /// `shared`: the three files are read once for all games (the batch) or for each game (one call each);
        /// `lite`: decided from the sidecars, or by parsing each cache whole (the old way).
        fn run_with(&self, games: &[(String, u64)], shared_files: bool, lite: bool) -> Vec<Result<Value, String>> {
            // an "adopt" writes shortcuts.json: every run starts from the same file
            std::fs::write(self.data.join("shortcuts.json"), &self.shortcuts).unwrap();
            let env = self.env();
            let read_map = || crate::sys::read_json_or_bak(&self.data.join("shortcuts.json")).unwrap_or(json!({}));
            let read_vdf = || crate::shortcutsvdf::parse(&self.vdf).ok();
            let mut shared = (read_map(), read_vdf());
            games
                .iter()
                .map(|(app, id)| {
                    if !shared_files {
                        shared = (read_map(), read_vdf());
                    }
                    let game = self.lib["games"].as_array().unwrap().iter().find(|g| g["appName"].as_str() == Some(app)).ok_or("unknown game")?;
                    art_pending_core(&env, game, &mut shared.0, shared.1.as_deref(), app, *id, lite)
                })
                .collect()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    const ALL: [&str; 5] = ["capsule", "header", "hero", "logo", "icon"];

    #[test]
    fn the_batch_answers_what_each_call_answers() {
        let mut f = Fixture::new("same");
        let mut games: Vec<(String, u64)> = Vec::new();
        // nothing to do: applied and unchanged
        f.add_game("Done", 1001, &ALL, 300);
        f.applied("Done", 1001);
        // new: nothing applied, no files
        f.add_game("Fresh", 1002, &ALL, 300);
        // the source's capsule changed since weener applied it
        f.add_game("Changed", 1003, &ALL, 300);
        f.applied("Changed", 1003);
        let mut rec: Value = serde_json::from_str(&std::fs::read_to_string(f.data.join("art").join("Changed.json")).unwrap()).unwrap();
        rec["assets"]["capsule"]["fp"] = json!("0000000000000000");
        std::fs::write(f.data.join("art").join("Changed.json"), rec.to_string()).unwrap();
        // the person set the capsule themselves, and replaced the header's file
        f.add_game("Theirs", 1004, &ALL, 300);
        f.applied("Theirs", 1004);
        f.grid_file(1004, "header", b"the person's own picture");
        let mut map: Value = serde_json::from_str(&f.shortcuts).unwrap();
        map["Theirs"]["userArt"] = json!({ ACCT: { "capsule": true } });
        f.shortcuts = map.to_string();
        // a kind weener applied that its art no longer has: cleared
        f.add_game("Dropped", 1005, &["capsule", "header", "hero", "icon"], 300);
        f.applied("Dropped", 1005);
        let content = b"steam wrote Dropped logo".to_vec();
        let file = f.grid_file(1005, "logo", &content);
        let mut map: Value = serde_json::from_str(&f.shortcuts).unwrap();
        map["Dropped"]["artAppliedBy"][ACCT]["logo"] = json!({ "fp": "x", "file": file, "files": [file], "at": crate::accounts::now() - 7200 });
        f.shortcuts = map.to_string();
        // art noted by an old weener (`art: true`, no record): adopted
        f.add_game("Old", 1006, &ALL, 300);
        for k in ["capsule", "header", "hero", "logo"] {
            f.grid_file(1006, k, format!("old {k}").as_bytes());
        }
        let mut map: Value = serde_json::from_str(&f.shortcuts).unwrap();
        map["Old"] = json!({ "appId": 1006, "art": true });
        f.shortcuts = map.to_string();
        // the shortcut's icon: still weener's PNG, and one of the person's own
        f.add_game("Png", 1007, &ALL, 300);
        f.applied("Png", 1007);
        f.add_game("OwnIcon", 1008, &ALL, 300);
        f.applied("OwnIcon", 1008);
        f.set_vdf(&[(1007, r"C:\Steam\weener\data\icons\Png.png"), (1008, r"D:\my icons\own.ico")]);
        for (app, id) in [("Done", 1001), ("Fresh", 1002), ("Changed", 1003), ("Theirs", 1004), ("Dropped", 1005), ("Old", 1006), ("Png", 1007), ("OwnIcon", 1008), ("Nobody", 1009)] {
            games.push((app.to_string(), id));
        }

        let each = f.run(&games, false);
        // the batch's first run has no sidecars (migrated on read), the second uses them
        for c in std::fs::read_dir(f.data.join("art")).unwrap().flatten() {
            assert_ne!(c.path().extension().and_then(|e| e.to_str()), Some("meta"), "no sidecar yet");
        }
        art::clear_fp_memo();
        let first = f.run(&games, true);
        assert_eq!(each, first);
        let second = f.run(&games, true);
        assert_eq!(each, second);
        // sanity: the cases did what they are named for
        let get = |r: &Vec<Result<Value, String>>, app: &str| r[games.iter().position(|g| g.0 == app).unwrap()].clone();
        assert!(get(&each, "Done").unwrap()["assets"].as_object().unwrap().is_empty());
        assert_eq!(get(&each, "Fresh").unwrap()["assets"].as_object().unwrap().len(), 5);
        assert!(get(&each, "Fresh").unwrap()["assets"]["capsule"]["b64"].as_str().is_some_and(|b| !b.is_empty()));
        let changed = get(&each, "Changed").unwrap();
        assert_eq!(changed["assets"].as_object().unwrap().keys().collect::<Vec<_>>(), ["capsule"]);
        assert!(changed["assets"]["capsule"]["b64"].is_string());
        let theirs = get(&each, "Theirs").unwrap();
        assert!(!theirs["assets"].as_object().unwrap().contains_key("capsule") && !theirs["assets"].as_object().unwrap().contains_key("header"));
        assert_eq!(get(&each, "Dropped").unwrap()["clear"], json!(["logo"]));
        assert_eq!(get(&each, "Nobody"), Err("unknown game".into()));
        // sidecars exist now, hold no base64, and the cache file itself still has it
        let meta = std::fs::read_to_string(f.data.join("art").join("Fresh.meta")).unwrap();
        assert!(!meta.contains("\"b64\"") && meta.contains("\"fp\""), "{}", &meta[..meta.len().min(400)]);
        assert!(std::fs::read_to_string(f.data.join("art").join("Fresh.json")).unwrap().contains("b64"));
    }

    #[test]
    fn a_changed_cache_is_not_decided_from_an_old_sidecar() {
        let mut f = Fixture::new("stale");
        f.add_game("G", 2001, &ALL, 200);
        f.applied("G", 2001);
        let games = vec![("G".to_string(), 2001)];
        assert!(f.run(&games, true)[0].as_ref().unwrap()["assets"].as_object().unwrap().is_empty());
        // the source's header changed in the cache (another process resolved it): same length, new time
        std::thread::sleep(Duration::from_millis(30));
        let path = f.data.join("art").join("G.json");
        let mut rec: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        rec["assets"]["header"]["fp"] = json!("ffffffffffffffff");
        std::fs::write(&path, rec.to_string()).unwrap();
        let after = f.run(&games, true);
        assert_eq!(after, f.run(&games, false));
        assert_eq!(after[0].as_ref().unwrap()["assets"].as_object().unwrap().keys().collect::<Vec<_>>(), ["header"]);
        // an unreadable sidecar is just rebuilt
        std::fs::write(path.with_extension("meta"), b"{ not json").unwrap();
        assert_eq!(f.run(&games, true), after);
        // a cache that is gone but for its sidecar isn't decided from it
        std::fs::remove_file(&path).unwrap();
        assert!(art::cached_meta(&path).is_none());
    }

    #[test]
    fn unchanged_files_are_not_read_twice() {
        let f = Fixture::new("memo");
        let p = f.grid.join("1p.jpg");
        std::fs::write(&p, b"abcdef").unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
        let g1 = art::grid_files_for_test(&f.grid, 1, "capsule");
        assert_eq!(g1[0].1, art::fingerprint(b"abcdef"));
        // the same size and time with other bytes is what the memo cannot see: nothing else would be, so the
        // memo is kept only for files with an age (the rewrite below is new, so it is read)
        std::fs::write(&p, b"ghijkl").unwrap();
        let g2 = art::grid_files_for_test(&f.grid, 1, "capsule");
        assert_eq!(g2[0].1, art::fingerprint(b"ghijkl"));
        std::fs::write(&p, b"mnopqrs").unwrap();
        assert_eq!(art::grid_files_for_test(&f.grid, 1, "capsule")[0].1, art::fingerprint(b"mnopqrs"));
    }

    /// Timing for the report: 213 games with caches of Steam's real size (about 1.6 MB of base64 each) and
    /// the real shared files, one call per game against one batch. `cargo test --release -p epicd
    /// art_pending_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn art_pending_timing() {
        let mut f = Fixture::new("timing");
        let mut games = Vec::new();
        let mut shortcuts = serde_json::Map::new();
        let mut vdf_ids: Vec<(u64, String)> = Vec::new();
        for i in 0..213u64 {
            let app = format!("Game{i:03}");
            let id = 3_000_000_000 + i;
            f.add_game(&app, id, &ALL, 1_200_000 / 5);
            f.applied(&app, id);
            // the library entry carries what Epic gives (about 1 KB)
            f.lib["games"][i as usize]["description"] = json!("x".repeat(800));
            let m: Value = serde_json::from_str(&f.shortcuts).unwrap();
            shortcuts.insert(app.clone(), m[&app].clone());
            // what the UI keeps in shortcuts.json per game (about 650 bytes)
            shortcuts.get_mut(&app).unwrap().as_object_mut().unwrap().insert("pad".into(), json!("y".repeat(500)));
            vdf_ids.push((id, format!("C:\\Steam\\weener\\data\\icons\\{app}.ico")));
            games.push((app, id));
        }
        f.shortcuts = Value::Object(shortcuts).to_string();
        let ids: Vec<(u64, &str)> = vdf_ids.iter().map(|(i, s)| (*i, s.as_str())).collect();
        f.set_vdf(&ids);
        let time = |label: &str, f: &dyn Fn() -> Vec<Result<Value, String>>| {
            let t = std::time::Instant::now();
            let r = f();
            eprintln!("{label}: {:?}", t.elapsed());
            r
        };
        // (every row warm in the OS file cache; the CDP round trip of each call is not in any of them)
        art::clear_fp_memo();
        let each = time("A. 213 calls, 3 shared files read per call, whole cache parsed per call, no fingerprint memo (the old logic, new code)", &|| {
            art::clear_fp_memo();
            f.run_with(&games, false, false)
        });
        let first = time("B. batch, first run (sidecars built: every cache parsed once)", &|| {
            art::clear_fp_memo();
            f.run_with(&games, true, true)
        });
        let single = time("C. 213 single art.pending calls as shipped (sidecars, memo, 3 files per call)", &|| f.run_with(&games, false, true));
        let again = time("D. art.pendingAll, later syncs (sidecars, memo, files read once)", &|| f.run_with(&games, true, true));
        assert_eq!(each, first);
        assert_eq!(each, single);
        assert_eq!(each, again);
    }
}

#[cfg(test)]
mod refresh_emit_tests {
    use super::*;

    fn lib(updated: u64) -> Value {
        json!({ "updatedAt": updated, "games": [
            { "appName": "Fortnite", "title": "Fortnite", "owners": ["a", "b"], "installed": { "accountId": "a", "version": "1.0", "size": 5 }, "epicPlaytime": 100, "latestVersion": "1.0" },
            { "appName": "Rocket", "title": "Rocket League", "owners": ["a"], "installed": null },
        ] })
    }

    #[test]
    fn two_refreshes_with_nothing_new_emit_nothing() {
        // the 10-minute refreshes of 2026-12-15's measurement: identical but for updatedAt
        let (first, second) = (lib(1000), lib(1600));
        assert!(library_same(&first, &second));
        // the timer's refresh (quiet): no library.changed, only the light end-of-refresh event
        let events = refresh_events(true, !library_same(&first, &second), &second);
        assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), ["library.refreshed"]);
        assert_eq!(events[0].1, json!({ "changed": false, "updatedAt": 1600 }));
        // a refresh that announced itself ends with library.changed so the settings page's button comes back
        let loud = refresh_events(false, false, &second);
        assert_eq!(loud.iter().map(|e| e.0).collect::<Vec<_>>(), ["library.changed", "library.refreshed"]);
    }

    /// What a refresh really builds: legendary's manifest sizes and modes copied from their base game with size 0,
    /// against the library the last refresh left after `update_disk_sizes` put the measured sizes in.
    #[test]
    fn disk_sizes_do_not_make_every_refresh_a_change() {
        let game = |size: u64| json!({ "appName": "Fortnite", "title": "Fortnite", "owners": ["a"], "installed": { "accountId": "a", "path": "D:\\Games\\Fortnite", "version": "1.0", "size": size } });
        let mode = |size: u64| json!({ "appName": "Festival", "title": "Festival", "launchVia": "Fortnite", "installed": { "accountId": "a", "path": "D:\\Games\\Fortnite", "version": "1.0", "size": size } });
        let other = json!({ "appName": "Rocket", "title": "Rocket", "owners": ["a"], "installed": null });
        let measured = json!({ "D:\\Games\\Fortnite|1.0": 123_456_789u64 });
        // last refresh + update_disk_sizes: measured size on the game, 0 on the mode
        let previous = json!({ "updatedAt": 1, "games": [game(123_456_789), mode(0), other.clone()] });
        // this refresh: legendary's size (95 GB manifest), the mode's copy with size 0
        let mut fresh = json!({ "updatedAt": 600, "games": [game(95_000_000_000), mode(0), other] });
        assert!(!library_same(&previous, &fresh), "without the measured sizes it is a change every time");
        apply_measured_sizes(&mut fresh, &measured);
        assert!(library_same(&previous, &fresh));
        // an update (a new version, nothing measured for it yet) is a change
        fresh["games"][0]["installed"]["version"] = json!("1.1");
        apply_measured_sizes(&mut fresh, &measured);
        assert!(!library_same(&previous, &fresh));
        // a measured 0 is not applied (update_disk_sizes skips it too)
        let mut zero = json!({ "games": [game(7)] });
        apply_measured_sizes(&mut zero, &json!({ "D:\\Games\\Fortnite|1.0": 0 }));
        assert_eq!(zero["games"][0]["installed"]["size"], 7);
    }

    #[test]
    fn real_changes_are_emitted() {
        let base = lib(1000);
        let mut changes: Vec<Value> = Vec::new();
        let mut v = lib(2000);
        v["games"][1]["installed"] = json!({ "accountId": "a", "version": "2.0", "size": 9 }); // an install
        changes.push(v);
        let mut v = lib(2000);
        v["games"][0]["epicPlaytime"] = json!(160); // playtime
        changes.push(v);
        let mut v = lib(2000);
        v["games"][0]["owners"].as_array_mut().unwrap().push(json!("c")); // owners
        changes.push(v);
        let mut v = lib(2000);
        v["games"][0]["latestVersion"] = json!("1.1"); // an update came out
        changes.push(v);
        let mut v = lib(2000);
        v["games"].as_array_mut().unwrap().pop(); // a game left
        changes.push(v);
        let mut v = lib(2000);
        v["accounts"] = json!(["a"]); // anything else at the top
        changes.push(v);
        for c in changes {
            assert!(!library_same(&base, &c), "{c}");
            let events = refresh_events(true, true, &c);
            assert_eq!(events.iter().map(|e| e.0).collect::<Vec<_>>(), ["library.changed", "library.refreshed"]);
            assert_eq!(events[0].1, c);
        }
        // a first run with no library file yet
        assert!(!library_same(&json!({ "games": [], "updatedAt": 0 }), &lib(5)));
    }
}
