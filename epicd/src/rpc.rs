//! Requests from the UI (`__weener.call(method, params)`), each handled on its own thread so
//! long work (sign-in, legendary) never blocks Steam's UI or other requests.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::state::State;
use crate::{VERSION, art, egl, jobs, legendary, log, login};


pub fn handle(state: Arc<State>, payload: String) {
    std::thread::spawn(move || {
        let Ok(req) = serde_json::from_str::<Value>(&payload) else {
            log(&format!("bad IPC payload ({} bytes)", payload.len()));
            return;
        };
        let id = req["id"].as_u64().unwrap_or(0);
        let method = req["method"].as_str().unwrap_or("").to_string();
        let params = req["params"].clone();
        let result = dispatch(&state, &method, &params);
        if let Err(e) = &result {
            // The same failure of the same call is logged once a minute (with no account signed
            // in, achievements.get failed three times a second; second-PC tester, 2026-12-09).
            if log_once_a_minute(&method, e) {
                log(&format!("{method} failed: {e}"));
            }
        }
        let (ok, value) = match result {
            Ok(v) => (true, v),
            Err(e) => (false, json!(e)),
        };
        let expr = format!("window.__weener && window.__weener.ipc.reply({id}, {ok}, {value})");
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

/// True when this call's failure wasn't logged in the last minute (keyed by call and message).
fn log_once_a_minute(method: &str, error: &str) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static SEEN: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let key = format!("{method}\u{1}{error}");
    let mut g = SEEN.lock().unwrap();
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
                let a = state.accounts.lock().unwrap();
                let id = match p["id"].as_str() {
                    Some(id) => id.to_string(),
                    None => a.list.iter().find(|x| x.active).or(a.list.first()).map(|x| x.id.clone()).ok_or("no Epic account")?,
                };
                a.config_dir(&id)
            };
            let code = match login::exchange_code(&cfg) {
                Some(c) => c,
                None => {
                    // Expired token: any legendary command refreshes it.
                    let _ = state.legendary.run(&cfg, &["status", "--json"]);
                    login::exchange_code(&cfg).ok_or("couldn't get a sign-in code from Epic")?
                }
            };
            // Only Epic's own sites as the page to open after (the link holds a one-time sign-in
            // code; security review, 2026-12-09).
            let target = p["url"].as_str().unwrap_or("https://store.epicgames.com/");
            let host = target.strip_prefix("https://").and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("").to_ascii_lowercase();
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
            let _guard = state.library_lock.lock().unwrap();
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
                let a = state.accounts.lock().unwrap();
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
                let mut accts = state.accounts.lock().unwrap();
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
            let cfg = state.accounts.lock().unwrap().config_dir(&id);
            if state.accounts.lock().unwrap().list.iter().any(|a| a.id == id && a.active) {
                let _ = login::clear_web_session(&state.cdp);
            }
            let _ = state.legendary.run(&cfg, &["auth", "--delete"]);
            {
                let mut accts = state.accounts.lock().unwrap();
                accts.remove(&id);
                accts.save()?;
            }
            // Its installed games stay in the library (Steam's Purchase button until an owner signs in).
            let others: Vec<std::path::PathBuf> = {
                let a = state.accounts.lock().unwrap();
                a.list.iter().map(|x| a.config_dir(&x.id)).collect()
            };
            let kept = crate::orphans::keep_from(&state.data_dir, &cfg, &others, &read_library(state));
            if kept > 0 {
                log(&format!("account removed: {kept} installed game(s) kept in the library"));
            }
            let _ = std::fs::remove_dir_all(&cfg);
            state.emit("accounts.changed", accounts_json(state));
            refresh_library_async(state.clone());
            Ok(json!(true))
        }

        "library.list" => Ok(read_library(state)),
        // Epic friends (social.rs): who's online / playing, chat.
        "social.state" => Ok(crate::social::state_json()),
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
            crate::freegames::web_sign_in_now(state, p["id"].as_str().ok_or("id missing")?);
            Ok(json!(true))
        }
        "free.readOrdersFor" => {
            crate::freegames::read_orders_now(state, p["id"].as_str().ok_or("id missing")?);
            Ok(json!(true))
        }
        "free.readOrders" => {
            let _pause = crate::freegames::pause_claims();
            let id = state.accounts.lock().unwrap().active().map(|a| a.id.clone()).ok_or("no active account")?;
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
            *crate::eos::EXTRA_PROPS.lock().unwrap() = Some(p["props"].clone()).filter(|v| v.is_object());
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
        "launch.choice" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            // "retry", a launch choice's index (Steam's chooser), else "continue"
            let choice = match p["choice"].as_str() {
                Some("retry") => "retry",
                Some(s) if !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) => s,
                _ => "continue",
            };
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
            if !dir.join(format!("{name}.json")).exists() {
                return Ok(json!({ "running": false }));
            }
            crate::sys::write_atomic(dir.join(format!("{name}.stop")), b"").map_err(|e| e.to_string())?;
            log(&format!("{app}: stop requested from Steam"));
            Ok(json!({ "running": true }))
        }
        // An Epic game's news for Steam's activity feed and news reader; see news.rs.
        // An Epic Games Launcher link opened inside Steam's browser (ui/src/epic/launcherLinks.ts):
        // a store page or the library is shown by the UI; a game link goes the way of the
        // system's link handler (uri.rs: play or install through Steam).
        // Each Epic game's Steam twin (the same game's Steam app, found by the art pipeline):
        // `{ AppName: steamAppId }`, for the Steam page's news on the Epic game (news.ts).
        "games.steamApps" => {
            let mut out = serde_json::Map::new();
            for e in std::fs::read_dir(state.data_dir.join("art")).into_iter().flatten().flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) != Some("json") {
                    continue;
                }
                let Some(app) = path.file_stem().and_then(|x| x.to_str()).map(str::to_string) else { continue };
                let v: Value = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
                if let Some(id) = v["steamAppId"].as_u64() {
                    out.insert(app, json!(id));
                }
            }
            Ok(Value::Object(out))
        }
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
                let dir = state.accounts.lock().unwrap().config_dir(o);
                std::fs::read_to_string(dir.join("metadata").join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|m| m["metadata"].clone())
            });
            Ok(crate::links::for_game(&state.data_dir, &app, &namespace, metadata.as_ref()))
        }
        "library.refresh" => {
            refresh_library_async(state.clone());
            Ok(json!({ "started": true }))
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
            Ok(json!({ "games": games, "launcher": egl::locate() }))
        }
        // WEENER's guide, "Find manually": the folder the person chose for the Epic Games Launcher
        // (its program folder or either layout's data folder; empty = back to finding it alone).
        "launcher.setPath" => {
            let path = p["path"].as_str().unwrap_or("").trim().to_string();
            let file = state.data_dir.join("settings.json");
            {
                let _guard = state.library_lock.lock().unwrap();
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
                    let steam = state.weener_dir.parent().map(|s| s.join("config").join("loginusers.vdf"));
                    let name = steam.and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| recent_persona(&t)).unwrap_or_default();
                    let suggested: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(25).collect();
                    return Ok(json!({ "needsUsername": true, "suggested": suggested }));
                }
                Err(e) => return Err(e),
            };
            let file = state.data_dir.join("settings.json");
            {
                let _guard = state.library_lock.lock().unwrap();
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
            let mut j: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("There is no Epic Games Launcher import to undo")?;
            if egl::launcher_busy().is_some() {
                return Err("The Epic Games Launcher is downloading. Let it finish or pause it, then try again.".into());
            }
            if !egl::close_launcher() {
                return Err("The Epic Games Launcher didn't close. Close it and try again.".into());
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
            let dir = p["dir"].as_str().map(std::path::PathBuf::from).or_else(|| egl::latest_backup(&state.data_dir)).ok_or("No backup of the Epic Games Launcher's files")?;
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
            if state.accounts.lock().unwrap().active().is_none() {
                let _ = crate::sys::write_atomic(state.data_dir.join("launcher-import-pending.json"), serde_json::to_string_pretty(&json!({ "games": p["games"], "removeStartup": startup })).unwrap_or_default());
                log(&format!("launcher migrate: no Epic account yet; {} game(s) wait for the first sign-in", games.len()));
                return Ok(json!({ "started": false, "waiting": true }));
            }
            let _ = std::fs::remove_file(state.data_dir.join("launcher-import-pending.json"));
            let state = state.clone();
            std::thread::spawn(move || {
                let fail = |msg: String| {
                    log(&format!("launcher migrate stopped: {msg}"));
                    state.emit("launcher.migrateFailed", json!({ "message": msg }));
                };
                // Never in the middle of one of its downloads: it can't be asked to quit, only ended.
                if let Some(app) = egl::launcher_busy() {
                    let lib = read_library(&state);
                    let title = lib["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app.as_str())).and_then(|g| g["title"].as_str()).map(str::to_string);
                    return fail(match title.or((!app.is_empty()).then(|| app.clone())) {
                        Some(t) => format!("The Epic Games Launcher is still downloading {t}. Let it finish or pause it, then press Finish again."),
                        None => "The Epic Games Launcher is still downloading. Let it finish or pause it, then press Finish again.".into(),
                    });
                }
                if !egl::close_launcher() {
                    return fail("The Epic Games Launcher didn't close. Close it and press Finish again.".into());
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
                    let parent = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if parent == base.trim_end_matches('\\').to_lowercase() {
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
            "epicd": state.weener_dir.join("epicd.exe"),
            "weenerDir": state.weener_dir,
        })),
        "shortcuts.get" => Ok(crate::sys::read_json_or_bak(&state.data_dir.join("shortcuts.json")).unwrap_or(json!({}))),
        "shortcuts.remove" => {
            let file = state.data_dir.join("shortcuts.json");
            let _guard = state.library_lock.lock().unwrap();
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
            let _guard = state.library_lock.lock().unwrap();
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
            let grid = grid_dir(state, &p)?;
            let acct = p["steamAccount"].as_str().unwrap_or_default();
            let lib = read_library(state);
            let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(app))).cloned().ok_or("unknown game")?;
            let art = art::resolve(&game, &state.data_dir.join("art"), sgdb_key(state).as_deref())?;
            let file = state.data_dir.join("shortcuts.json");
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            // Older weener versions applied art once and only noted `art: true`. Those files
            // are weener's: adopt them (as the current source) so they're kept up to date.
            if map[app]["art"] == json!(true) && !map[app]["artApplied"].is_object() && !map[app]["artAppliedBy"][acct].is_object() {
                let _guard = state.library_lock.lock().unwrap();
                let kinds: serde_json::Map<String, Value> = art["assets"].as_object().into_iter().flatten().filter(|(k, _)| k.as_str() != "icon").map(|(k, a)| (k.clone(), a["fp"].clone())).collect();
                let mut applied = Value::Null;
                art::record_applied(&grid, app_id, &Value::Object(kinds), &mut applied, false);
                map[app]["artAppliedBy"][acct] = applied;
                let _ = crate::sys::write_keep_bak(&file, map.to_string());
            }
            // Per Steam account: each has its own grid folder (art::applied_for).
            let mut applied = art::applied_for(&map[app], acct, &grid, app_id);
            // The shortcut has no list icon at all (Steam's generic one): weener's goes back on,
            // even if it was applied before (second-PC tester, 2026-12-11: 11 shortcuts, among them
            // Fortnite, had an empty icon field; a seeded shortcut has none).
            let vdf = grid.parent().map(|c| c.join("shortcuts.vdf"));
            let icon = vdf.and_then(|f| std::fs::read(f).ok()).and_then(|b| crate::shortcutsvdf::parse(&b).ok()).and_then(|top| crate::shortcutsvdf::icon_of(&top, app_id as u32));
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
            Ok(art::pending(&art, &applied, &grid, app_id, &user))
        }
        // Per-game settings Steam's Properties pages edit for Epic games
        // (data\gamesettings.json: { AppName: { launchOptions, cloudSync, autoUpdate, … } }).
        "gameSettings.get" => Ok(crate::sys::read_json_or_bak(&state.data_dir.join("gamesettings.json")).unwrap_or(json!({}))),
        "gameSettings.set" => {
            let app = p["appName"].as_str().ok_or("appName missing")?;
            let key = p["key"].as_str().filter(|k| ["launchOptions", "cloudSync", "autoUpdate", "backgroundDownloads"].contains(k)).ok_or("unknown setting")?;
            let file = state.data_dir.join("gamesettings.json");
            let _guard = state.library_lock.lock().unwrap();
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
        // Steam's Retry on an Epic game's cloud status: a real sync.
        "cloud.sync" => {
            let app = p["appName"].as_str().ok_or("appName missing")?.to_string();
            crate::cloud::sync_now(state.clone(), app)?;
            Ok(json!(true))
        }
        // weener's own settings (WEENER → Settings): datasettings.json.
        "settings.get" => Ok(read_settings_file(&state.data_dir.join("settings.json")).unwrap_or(json!({}))),
        "settings.set" => {
            let key = p["key"].as_str().filter(|k| ["cloudSync", "steamGridDbKey", "epicAvatar", "homeShelfAdded", "showSteamGameOnEpic", "askAccountOnLaunch", "onboardingDone", "creatorCode", "creatorCodeAuto", "creatorCodeAskedAt", "hideEpicInNonSteam", "hideRestartWhenNotNeeded", "showInSteamOnEpic", "shareStats", "freeGames", "freeGamesClaimer", "freeGamesSteam", "freeGamesOff", "freeGamesHideSlop", "freeGamesHideUnplayed", "socialLogin"].contains(k)).ok_or("unknown setting")?;
            // Which Epic connection weener uses (eos.rs): none or "eos" (the default EOS connection with
            // "In Steam"), "ol" (Epic launcher's own, opt-in), "launcher" (the 2026-12-09 test path).
            if key == "socialLogin" && !(p["value"].is_null() || p["value"].as_str().is_some_and(|v| ["ol", "eos", "launcher"].contains(&v))) {
                return Err("socialLogin: null, \"ol\", \"eos\" or \"launcher\"".into());
            }
            if key == "freeGamesOff" && !p["value"].as_array().is_some_and(|a| a.iter().all(|v| v.is_string())) {
                return Err("freeGamesOff: a list of account ids".into());
            }
            let file = state.data_dir.join("settings.json");
            let _guard = state.library_lock.lock().unwrap();
            let mut s: Value = read_settings_file(&file)?;
            s[key] = p["value"].clone();
            write_settings_file(&file, &s)?;
            state.emit("settings.changed", json!({ "key": key, "value": p["value"] }));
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
            let _guard = state.library_lock.lock().unwrap();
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
            let _guard = state.library_lock.lock().unwrap();
            let mut map: Value = crate::sys::read_json_or_bak(&file).unwrap_or(json!({}));
            if !map[app].is_object() {
                map[app] = json!({ "appId": app_id });
            }
            // Kept per Steam account (art::applied_for); the old shared `artApplied` is left as
            // it is for accounts that haven't had art applied since.
            let acct = p["steamAccount"].as_str().unwrap_or_default();
            let mut applied = art::applied_for(&map[app], acct, &grid, app_id);
            art::record_applied(&grid, app_id, &p["kinds"], &mut applied, true);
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
            let file = install_info_file(state, &app);
            let cached: Option<Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok());
            if let Some(c) = cached {
                if crate::accounts::now().saturating_sub(c["at"].as_u64().unwrap_or(0)) > INSTALL_INFO_MAX_AGE {
                    let st = state.clone();
                    std::thread::spawn(move || {
                        let _ = fetch_install_info(&st, &app);
                    });
                }
                return Ok(c);
            }
            if p["prefetch"].as_bool() == Some(true) {
                let st = state.clone();
                std::thread::spawn(move || {
                    let _ = fetch_install_info(&st, &app);
                });
                return Ok(json!({ "prefetching": true }));
            }
            fetch_install_info(&state, &app)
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
            let app_id = p["appId"].as_u64().unwrap_or(0);
            let lib = read_library(state);
            let game = lib["games"].as_array().and_then(|g| g.iter().find(|x| x["appName"].as_str() == Some(base_app))).cloned().ok_or("not in the library")?;
            let account = game["installed"]["accountId"].as_str().map(str::to_string).ok_or("Install the game first")?;
            let dlc = game["dlcs"].as_array().and_then(|d| d.iter().find(|x| x["appName"].as_str() == Some(dlc_app))).cloned().ok_or("not one of this game's DLC")?;
            // An install component (sdl.rs): the game itself is updated to the new set of components.
            if let Some(comp) = dlc["component"].as_str() {
                let entry = crate::sdl::cached(&state.data_dir, base_app).ok_or("This game's components aren't known yet")?;
                // Start from the set a waiting or running component change will leave, else from
                // what's installed (two ticks in a row both count).
                let pending = state.jobs.lock().unwrap().jobs.iter().rev().find(|j| j.app_name == base_app && j.kind == "update" && j.install_tags.is_some() && j.state != "done" && j.state != "error").and_then(|j| j.install_tags.clone());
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
                let id = state.jobs.lock().unwrap().add(job);
                log(&format!("components of {base_app}: {} {}", if enable { "add" } else { "remove" }, dlc["title"].as_str().unwrap_or(comp)));
                state.emit("downloads.state", jobs::snapshot(state));
                return Ok(json!({ "jobId": id }));
            }
            if dlc["installable"].as_bool() != Some(true) {
                return Err("This DLC has nothing to install".into());
            }
            let title = dlc["title"].as_str().unwrap_or(dlc_app).to_string();
            let mut job = jobs::new_job(dlc_app, &title, app_id, &account, if enable { "install" } else { "uninstall" }, None);
            if p["start"].as_bool() == Some(false) {
                job.state = "scheduled".into();
            }
            let id = state.jobs.lock().unwrap().add(job);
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
                    return Err(format!("{} is part of {}: uninstall {} to remove it.", game["title"].as_str().unwrap_or(app), find(base)["title"].as_str().unwrap_or(base), find(base)["title"].as_str().unwrap_or(base)));
                }
                game = find(base);
                app_id = app_id_of(state, base);
                app = game["appName"].as_str().unwrap_or(app);
            }
            let app = app.to_string();
            let app = app.as_str();
            let title = game["title"].as_str().unwrap_or(app).to_string();
            // A kept install no signed-in account owns can still be uninstalled (Steam allows it too).
            let orphan_uninstall = method == "games.uninstall" && game["installed"]["source"].as_str() == Some("orphan");
            let account = game["installed"]["accountId"].as_str().map(str::to_string).or_else(|| owning_account(state, app)).or_else(|| orphan_uninstall.then(String::new)).ok_or("Sign in to an Epic account that owns this game first")?;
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
                    let cfg = state.accounts.lock().unwrap().config_dir(&account);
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
            let id = state.jobs.lock().unwrap().add(job);
            state.emit("downloads.state", jobs::snapshot(state));
            Ok(json!({ "jobId": id }))
        }
        "downloads.pause" => (jobs::pause(state, p["appId"].as_u64().unwrap_or(0)), Ok(json!(true))).1,
        "downloads.resume" => (jobs::resume(state, p["appId"].as_u64().unwrap_or(0)), Ok(json!(true))).1,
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
            let steam = state.weener_dir.parent().ok_or("no Steam folder")?.to_path_buf();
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
            let exe = uninstaller(state).ok_or("weener's installer isn't in the weener folder: run weener's setup and pick \"everyone on this pc\"")?;
            std::process::Command::new(&exe).args(["--service", "upgrade"]).spawn().map_err(|e| format!("couldn't start weener's installer: {e}"))?;
            log("windows: install for everyone asked for (the installer asks for administrator rights)");
            Ok(json!(true))
        }
        "weener.uninstall" => {
            let exe = uninstaller(state).ok_or("weener's uninstaller isn't in the weener folder: use Windows' Installed apps")?;
            start_outside_steam(&exe, &["--uninstall"])?;
            log("uninstall: weener's uninstaller started");
            Ok(json!(true))
        }
        "update.check" => {
            let steam = state.weener_dir.parent().ok_or("no Steam folder")?.to_path_buf();
            let paths = crate::update::Paths { steam, weener: state.weener_dir.clone() };
            Ok(json!({ "started": crate::update::check_now(paths, crate::VERSION, state.weener_dir.join("dev").exists()) }))
        }
        "presetIds.pending" => {
            let acct = p["accountId"].as_u64().ok_or("accountId missing")?;
            let steam = state.weener_dir.parent().ok_or("no Steam folder")?.to_path_buf();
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
            let l = crate::lan::get().ok_or("local network unavailable")?;
            l.configure(p);
            Ok(json!(true))
        }
        "lan.act" => {
            let l = crate::lan::get().ok_or("local network unavailable")?;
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
        "lan.stopTransfer" => {
            if let Some(l) = crate::lan::get() {
                l.stop_transfer();
            }
            Ok(json!(true))
        }

        other => Err(format!("unknown method {other}")),
    }
}

fn accounts_json(state: &State) -> Value {
    let accts = state.accounts.lock().unwrap();
    // needsSignIn: the account's login is gone (legendary deletes it when Epic refuses it).
    let list: Vec<Value> = accts
        .by_last_used()
        .into_iter()
        .map(|a| {
            let mut v = serde_json::to_value(a).unwrap_or(json!({}));
            v["needsSignIn"] = json!(!accts.config_dir(&a.id).join("user.json").exists());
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
                    state.emit("accounts.login", json!({ "state": "error", "message": e }));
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
    let a = state.accounts.lock().unwrap();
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
    let pending = state.accounts.lock().unwrap().pending_dir();
    let result = auth(&pending).and_then(|(ok, stderr)| {
        if !ok {
            return Err(legendary::last_error(&stderr));
        }
        legendary::read_user(&pending).ok_or_else(|| "Signed in, but legendary didn't save the account".to_string())
    });
    match result {
        Ok((id, name)) => {
            let final_dir = state.accounts.lock().unwrap().config_dir(&id);
            let already = state.accounts.lock().unwrap().list.iter().any(|a| a.id == id);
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
                state.emit("accounts.login", json!({ "state": "error", "message": format!("Couldn't store the account: {e}") }));
                return;
            }
            let became_active = {
                let mut accts = state.accounts.lock().unwrap();
                accts.upsert(&id, &name);
                let _ = accts.save();
                accts.list.iter().any(|a| a.id == id && a.active)
            };
            log(&format!("signed in Epic account {name} ({id})"));
            // Adding an account keeps the current one active (user, 2026-12-07); the sign-in
            // left Steam's browser signed in to Epic's website as the new account, so that
            // website session goes (the browser follows the active account).
            if browser_add && !became_active {
                let kept = login::save_web_session(&state.cdp, &state.accounts.lock().unwrap().config_dir(&id));
                log(&format!("added account's website session kept: {}", kept.unwrap_or(false)));
                restore_active_web_session(state, "account added");
            }
            state.emit("accounts.login", json!({ "state": "done", "displayName": name, "already": already }));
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
            state.emit("accounts.login", json!({ "state": "error", "message": e }));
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
    let account = game["installed"]["accountId"].as_str().map(str::to_string).or_else(|| owning_account(state, app)).ok_or("Sign in to an Epic account that owns this game first")?;
    let cfg = state.accounts.lock().unwrap().config_dir(&account);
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
        let c: Option<Value> = std::fs::read_to_string(install_info_file(state, app)).ok().and_then(|t| serde_json::from_str(&t).ok());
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
        .filter(|app| !install_info_file(&state, app).exists())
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
        None => owning_account(state, app).ok_or("Sign in to an Epic account that owns this game first")?,
    };
    let cfg = state.accounts.lock().unwrap().config_dir(&account);
    let info = state.legendary.json(&cfg, &["info", app, "--json"])?;
    let m = &info["manifest"];
    let size = |keys: &[&str]| keys.iter().find_map(|k| m[*k].as_u64()).unwrap_or(0);
    let out = json!({
        "account": account,
        "installSize": size(&["disk_size", "install_size"]),
        "downloadSize": size(&["download_size"]),
        "at": crate::accounts::now(),
    });
    let file = install_info_file(state, app);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::sys::write_atomic(&file, out.to_string());
    Ok(out)
}

/// `<Steam>\userdata\<steamAccount>\config\grid`, where Steam keeps custom library art.
fn grid_dir(state: &State, p: &Value) -> Result<std::path::PathBuf, String> {
    let acct = p["steamAccount"].as_str().filter(|a| !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit())).ok_or("steamAccount missing")?;
    let steam = state.weener_dir.parent().ok_or("no Steam folder")?;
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
fn sgdb_key(state: &State) -> Option<String> {
    let s: Value = std::fs::read_to_string(state.data_dir.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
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
        refresh_library_async(state.clone());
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
            Some(v) if v["pid"].as_u64().is_some_and(|pid| crate::sys::process_alive(pid as u32)) => out.push(v),
            _ => {
                let _ = std::fs::remove_file(&path);
                let _ = std::fs::remove_file(path.with_extension("stop"));
            }
        }
    }
    Value::Array(out)
}

/// A game's Steam shortcut id (weener's shortcuts.json).
fn app_id_of(state: &State, app: &str) -> u64 {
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
                let busy = state.jobs.lock().unwrap().jobs.iter().any(|j| j.app_name == app && (j.state == "running" || j.state == "queued"));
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
    let _guard = state.library_lock.lock().unwrap();
    let mut lib = read_library(state);
    let accounts = state.accounts.lock().unwrap().list.clone();
    let mut changed = false;
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap().config_dir(&acct.id);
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
                }
            }
        }
    }
    // And the other way round (an uninstall): a weener install no account lists any more is gone.
    let mut listed: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut read_ok: std::collections::HashSet<String> = std::collections::HashSet::new();
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap().config_dir(&acct.id);
        // (Only an account whose list was read: one being written right now changes nothing.)
        let Some(installed) = std::fs::read_to_string(cfg.join("installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        read_ok.insert(acct.id.clone());
        listed.extend(installed.as_object().into_iter().flatten().map(|(k, _)| k.clone()));
    }
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        let ours = g["installed"]["accountId"].as_str().is_some_and(|a| read_ok.contains(a));
        if ours && g["appName"].as_str().is_some_and(|a| !listed.contains(a)) {
            g["installed"] = Value::Null;
            changed = true;
        }
    }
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
    use std::sync::atomic::Ordering::SeqCst;
    if REFRESHING.swap(true, SeqCst) {
        REFRESH_AGAIN.store(true, SeqCst);
        return;
    }
    std::thread::spawn(move || {
        refresh_library_once(state.clone());
        REFRESHING.store(false, SeqCst);
        if REFRESH_AGAIN.swap(false, SeqCst) {
            refresh_library_async(state);
        }
    });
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
    let _guard = state.library_lock.lock().unwrap();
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

fn refresh_library_once(state: Arc<State>) {
    {
        state.emit("library.refreshing", json!(true));
        match refresh_library(&state) {
            Ok(lib) => {
                state.emit("library.changed", lib.clone());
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
                    let a = state.accounts.lock().unwrap();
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
                    .filter(|app| AUTO_IMPORTED.lock().unwrap().insert(app.clone())) // once per run: no retry loop
                    .collect();
                if !pending.is_empty() {
                    log(&format!("importing {} game(s) from the Epic Games Launcher", pending.len()));
                    // Refreshes the library itself when done.
                    return import_from_launcher(&state, &pending);
                }
                // Installed games of a removed account that a signed-in account owns: registered
                // with it in place (nothing downloaded).
                let orphans: Vec<(String, String, Vec<String>)> = crate::orphans::pending(&lib).into_iter().filter(|(app, _, _)| AUTO_IMPORTED.lock().unwrap().insert(format!("orphan:{app}"))).collect();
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
    let _guard = state.library_lock.lock().unwrap();
    let mut lib = read_library(state);
    let mut changed = false;
    for g in lib["games"].as_array_mut().into_iter().flatten() {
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
    refresh_library_inner(state)
}

/// Each game's Epic hours (epicPlaytime, what Steam's page shows) are the active account's,
/// like Steam shows the signed-in account's (user, 2026-12-08); for a game the active account
/// doesn't own, the account that has played it most. Per-account hours stay in epicPlaytimeBy.
fn apply_active_playtime(lib: &mut Value, active: Option<&str>) {
    for g in lib["games"].as_array_mut().into_iter().flatten() {
        let by = g["epicPlaytimeBy"].as_object();
        let secs = by.and_then(|b| active.and_then(|a| b.get(a)).and_then(Value::as_u64)).or_else(|| by.and_then(|b| b.values().filter_map(Value::as_u64).max()));
        match secs {
            Some(s) => g["epicPlaytime"] = json!(s),
            None => {
                if let Some(o) = g.as_object_mut() {
                    o.remove("epicPlaytime");
                }
            }
        }
    }
}

/// After a switch: the library's hours follow the new active account (no Epic calls).
fn library_follow_active(state: &State) {
    let _guard = state.library_lock.lock().unwrap();
    let mut lib = read_library(state);
    if !lib["games"].is_array() {
        return;
    }
    let active = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
    apply_active_playtime(&mut lib, active.as_deref());
    if crate::sys::write_atomic(state.library_file(), lib.to_string()).is_ok() {
        state.emit("library.changed", lib);
    }
}

fn refresh_library_inner(state: &State) -> Result<Value, String> {
    let _guard = state.library_lock.lock().unwrap();
    let accounts = state.accounts.lock().unwrap().list.clone();
    let mut games: BTreeMap<String, Value> = BTreeMap::new();
    for acct in &accounts {
        let cfg = state.accounts.lock().unwrap().config_dir(&acct.id);
        // Pre-orders have no build yet, so plain `list` leaves them out; with
        // --include-non-installable they come too (user, 2026-12-08: pre-purchases in the library).
        let owned = state.legendary.json(&cfg, &["list", "--include-non-installable", "--json"])?;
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
        let installed = state.legendary.json(&cfg, &["list-installed", "--json"]).unwrap_or(json!([]));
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
                let active_id = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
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
    let active = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
    apply_active_playtime(&mut lib, active.as_deref());
    let text = serde_json::to_string(&lib).map_err(|e| e.to_string())?;
    crate::sys::write_atomic(state.library_file(), text).map_err(|e| e.to_string())?;
    log(&format!("library refreshed: {} games", lib["games"].as_array().map_or(0, |g| g.len())));
    Ok(lib)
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
    let active = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
    for app in apps {
        state.emit("launcher.import", json!({ "appName": app, "state": "importing" }));
        let Some(g) = launcher.iter().find(|g| g["appName"].as_str() == Some(app)) else {
            state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": "Not found in the Epic Games Launcher" }));
            continue;
        };
        let owners: Vec<String> = lib["games"].as_array().into_iter().flatten().find(|x| x["appName"].as_str() == Some(app)).and_then(|x| x["owners"].as_array()).map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let account = active.clone().filter(|a| owners.is_empty() || owners.contains(a)).or_else(|| owners.first().cloned());
        let Some(account) = account else {
            state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": "Sign in to an Epic account that owns this game first" }));
            continue;
        };
        let cfg = state.accounts.lock().unwrap().config_dir(&account);
        let dir = g["installLocation"].as_str().unwrap_or_default().to_string();
        let result = {
            let _guard = state.library_lock.lock().unwrap();
            state.legendary.run(&cfg, &["import", app, &dir, "--with-dlcs"])
        };
        match result {
            Ok(o) if o.ok => state.emit("launcher.import", json!({ "appName": app, "state": "done" })),
            Ok(o) => state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": legendary::last_error(&o.stderr) })),
            Err(e) => state.emit("launcher.import", json!({ "appName": app, "state": "error", "message": e })),
        }
    }
    refresh_library_async(state.clone());
}

/// Kept installs (orphans.rs) registered with an owning account, the active one first.
fn import_orphans(state: &Arc<State>, list: &[(String, String, Vec<String>)]) {
    let active = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
    for (app, dir, owners) in list {
        let account = active.clone().filter(|a| owners.contains(a)).unwrap_or_else(|| owners[0].clone());
        let cfg = state.accounts.lock().unwrap().config_dir(&account);
        let result = {
            let _guard = state.library_lock.lock().unwrap();
            state.legendary.run(&cfg, &["import", app, dir, "--with-dlcs"])
        };
        match result {
            Ok(o) if o.ok => {
                log(&format!("{app}: registered again with a signed-in owner"));
                crate::orphans::forget(&state.data_dir, app);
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
    let active = state.accounts.lock().unwrap().active().map(|a| a.id.clone());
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
    let out = crate::sys::hide_window(&mut std::process::Command::new("powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().map_err(|e| format!("couldn't start it: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("couldn't start it (Windows answered {:?})", out.status.code())) }
}
