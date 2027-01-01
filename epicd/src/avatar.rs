//! Account pictures: the Fortnite outfit each Epic account last wore.
//!
//! Epic's avatar service needs a permission weener's login (legendary's launcher client) doesn't
//! have, but Fortnite writes the local player's equipped outfit to its own log every time it
//! reaches the lobby:
//!   `UFortLocalPartyMember::UpdateMemberRepDataWithMpLoadout - publishing character
//!    AthenaCharacter:Character_LethalPoison`
//! The log also names the signed-in account. epicd reads the newest logs, matches them to the
//! signed-in Epic accounts, and caches the outfit's icon from the public Fortnite cosmetics
//! database (fortnite-api.com; only the cosmetic id is sent). Stored as
//! `data\avatars\<accountId>.png` + `data\avatars.json`.
//!
//! Optional (WEENER → Settings, off by default, the user's choice): the avatar picked in the
//! Epic account itself. Only Fortnite's client may read it, so weener turns the account's login
//! into a one-time exchange code, signs in once as Fortnite's client (public client id, as
//! community tools do — not how Epic allows other apps to sign in), reads the avatar, and ends
//! that session right away.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

use crate::log;

const MARKER: &str = "UpdateMemberRepDataWithMpLoadout - publishing character AthenaCharacter:";

/// Fortnite's log folder (Windows: %LOCALAPPDATA%; Linux: inside its Proton prefix).
fn log_dir(data_dir: &Path) -> Option<PathBuf> {
    let local = if cfg!(target_os = "linux") {
        Some(data_dir.join("prefixes").join("Fortnite").join("pfx").join("drive_c").join("users").join("steamuser").join("AppData").join("Local"))
    } else {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    };
    local.map(|d| d.join("FortniteGame").join("Saved").join("Logs"))
}

/// A signed-out account's picture goes too. True if there was one.
pub fn forget(data_dir: &Path, account: &str) -> bool {
    let index_file = data_dir.join("avatars.json");
    let mut index: Value = std::fs::read_to_string(&index_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let known = index.as_object_mut().is_some_and(|m| m.remove(account).is_some());
    if known {
        let _ = std::fs::remove_file(data_dir.join("avatars").join(format!("{account}.png")));
        let _ = crate::sys::write_atomic(&index_file, index.to_string());
    }
    known
}

/// The outfit the log's player published last, and which of `accounts` the log belongs to.
pub fn outfit_in_log(path: &Path, accounts: &[String]) -> Option<(String, String)> {
    let f = std::fs::File::open(path).ok()?;
    let (mut outfit, mut owner) = (None, None);
    for line in BufReader::new(f).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        if let Some(i) = line.find(MARKER) {
            let id: String = line[i + MARKER.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !id.is_empty() {
                outfit = Some(id);
            }
        }
        if owner.is_none() {
            owner = accounts.iter().find(|a| line.contains(a.as_str())).cloned();
        }
    }
    Some((owner?, outfit?))
}

const FORTNITE_CLIENT: &str = "3f69e56c7649492c8cc29f1af08a8a12:b51ee9cb12234f50a69efa67ef53812e";
const ACCOUNT_API: &str = "https://account-public-service-prod.ol.epicgames.com/account/api/oauth";

/// The cosmetic id of the avatar picked in the Epic account (needs the opt-in setting).
fn epic_avatar(cfg: &Path, account: &str) -> Option<String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let token = user["access_token"].as_str()?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    // Logs each Epic call's status (never tokens or codes), so a refused call can be traced.
    let read = |mut r: ureq::http::Response<ureq::Body>| -> Option<Value> {
        let status = r.status().as_u16();
        let v: Option<Value> = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok());
        log(&format!("epic avatar step: HTTP {status} {}", v.as_ref().and_then(|v| v["errorCode"].as_str()).unwrap_or("")));
        if status >= 400 { None } else { v }
    };
    // 1. A one-time exchange code from the account's own (legendary) login.
    let code = read(agent.get(&format!("{ACCOUNT_API}/exchange")).header("Authorization", &format!("bearer {token}")).call().ok()?)?["code"].as_str()?.to_string();
    // 2. Fortnite's client token for the same account.
    let basic = base64::engine::general_purpose::STANDARD.encode(FORTNITE_CLIENT);
    let form = format!("grant_type=exchange_code&exchange_code={code}&token_type=eg1");
    let fn_token = read(
        agent.post(&format!("{ACCOUNT_API}/token")).header("Authorization", &format!("basic {basic}")).header("Content-Type", "application/x-www-form-urlencoded").send(form).ok()?,
    )?["access_token"]
        .as_str()?
        .to_string();
    // 3. The avatar, e.g. [{ accountId, namespace, avatarId: "ATHENACHARACTER:CID_…" }].
    let url = format!("https://avatar-service-prod.identity.live.on.epicgames.com/v1/avatar/fortnite/ids?accountIds={account}");
    let avatar = agent.get(&url).header("Authorization", &format!("bearer {fn_token}")).call().ok().and_then(read);
    // 4. End the Fortnite session at once.
    let kill = agent.delete(&format!("{ACCOUNT_API}/sessions/kill/{fn_token}")).header("Authorization", &format!("bearer {fn_token}")).call();
    log(&format!("epic avatar: Fortnite session ended: HTTP {}", kill.map(|r| r.status().as_u16()).unwrap_or(0)));
    let id = avatar?.as_array()?.iter().find_map(|a| a["avatarId"].as_str().map(str::to_string))?;
    let cosmetic = id.rsplit(':').next()?.to_string();
    (!cosmetic.is_empty()).then_some(cosmetic)
}

/// Updates each signed-in account's picture: its Epic avatar when `use_epic_avatar` is on (and
/// readable), else the outfit from the newest Fortnite logs. `accounts` = (id, legendary
/// config dir). Returns true if any picture changed.
pub fn update(data_dir: &Path, accounts: &[(String, PathBuf)], use_epic_avatar: bool) -> bool {
    let index_file = data_dir.join("avatars.json");
    let mut index: Value = std::fs::read_to_string(&index_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let mut changed = false;
    let mut done: Vec<String> = Vec::new();
    if use_epic_avatar {
        // The opt-in avatar signs in as Fortnite's app: at most once every 6 hours per account (the
        // library refreshes every 10 minutes; an outfit rarely changes that often), so extra sign-ins
        // stay rare (CLAUDE.md 1.5).
        let now = crate::accounts::now();
        for (id, cfg) in accounts {
            if now.saturating_sub(index[id]["epicChecked"].as_u64().unwrap_or(0)) < 6 * 3600 {
                if index[id]["source"] == "epic" {
                    done.push(id.clone());
                }
                continue;
            }
            index[id]["epicChecked"] = serde_json::json!(now);
            changed = true;
            let Some(cosmetic) = epic_avatar(cfg, id) else { continue };
            done.push(id.clone());
            changed |= store(data_dir, &mut index, id, &cosmetic, "epic");
        }
    }
    let ids: Vec<String> = accounts.iter().map(|a| a.0.clone()).filter(|a| !done.contains(a)).collect();
    changed |= update_from_logs(data_dir, &mut index, &ids);
    if changed {
        let _ = crate::sys::write_atomic(&index_file, index.to_string());
    }
    changed
}

/// Saves the icon for `cosmetic` as the account's picture (if it isn't already).
fn store(data_dir: &Path, index: &mut Value, account: &str, cosmetic: &str, source: &str) -> bool {
    if index[account]["outfit"].as_str() == Some(cosmetic) && index[account]["colors"].is_array() && data_dir.join("avatars").join(format!("{account}.png")).exists() {
        return false;
    }
    match fetch_icon(cosmetic) {
        Some((name, png, colors)) => {
            let _ = std::fs::create_dir_all(data_dir.join("avatars"));
            if crate::sys::write_atomic(data_dir.join("avatars").join(format!("{account}.png")), &png).is_err() {
                return false;
            }
            let checked = index[account]["epicChecked"].clone();
            index[account] = json!({ "outfit": cosmetic, "name": name, "colors": [colors.0, colors.1], "source": source, "at": crate::accounts::now() });
            if !checked.is_null() {
                index[account]["epicChecked"] = checked;
            }
            log(&format!("account picture: {name} ({cosmetic}, from {source})"));
            true
        }
        None => {
            log(&format!("account picture: couldn't get the icon for {cosmetic}"));
            false
        }
    }
}

fn update_from_logs(data_dir: &Path, index: &mut Value, accounts: &[String]) -> bool {
    let Some(dir) = log_dir(data_dir) else { return false };
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("FortniteGame") && e.file_name().to_string_lossy().ends_with(".log"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    let mut seen: Vec<String> = Vec::new();
    let mut changed = false;
    // Newest first: each account takes the outfit from its most recent log.
    for (_, path) in logs.iter().take(8) {
        let Some((account, outfit)) = outfit_in_log(path, accounts) else { continue };
        if seen.contains(&account) {
            continue;
        }
        seen.push(account.clone());
        changed |= store(data_dir, index, &account, &outfit, "fortnite-log");
    }
    changed
}

/// Fortnite's item background colours (inner, outer): the series' own when it has one, else
/// the rarity's (as in the game's locker and shop).
fn item_colors(d: &Value) -> (String, String) {
    let series: Vec<String> = d["series"]["colors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .map(|c| format!("#{}", &c[..c.len().min(6)]))
        .collect();
    if series.len() >= 2 {
        return (series[0].clone(), series[series.len() - 1].clone());
    }
    let (a, b) = match d["rarity"]["value"].as_str().unwrap_or("") {
        "uncommon" => ("#87e339", "#1e8500"),
        "rare" => ("#37d1ff", "#0a4fa6"),
        "epic" => ("#e95eff", "#5c1494"),
        "legendary" => ("#f0a04b", "#7a3a10"),
        "mythic" | "exotic" | "transcendent" => ("#ffd75e", "#a86a12"),
        _ => ("#b1b1b1", "#4a4a4a"),
    };
    (a.to_string(), b.to_string())
}

/// The outfit's name, small icon (PNG) and background colours from the public Fortnite
/// cosmetics database.
fn fetch_icon(outfit: &str) -> Option<(String, Vec<u8>, (String, String))> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).user_agent("weener/0.1").build().into();
    let get = |url: &str| -> Option<Vec<u8>> {
        let mut res = agent.get(url).call().ok()?;
        let mut buf = Vec::new();
        res.body_mut().as_reader().read_to_end(&mut buf).ok()?;
        Some(buf)
    };
    let info: Value = serde_json::from_slice(&get(&format!("https://fortnite-api.com/v2/cosmetics/br/{outfit}"))?).ok()?;
    let d = &info["data"];
    let url = d["images"]["smallIcon"].as_str().or(d["images"]["icon"].as_str())?;
    Some((d["name"].as_str().unwrap_or(outfit).to_string(), get(url)?, item_colors(d)))
}

/// `{ accountId: { name, dataUrl } }` for the UI.
pub fn all(data_dir: &Path) -> Value {
    let index: Value = std::fs::read_to_string(data_dir.join("avatars.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let mut out = serde_json::Map::new();
    for (id, v) in index.as_object().into_iter().flatten() {
        if let Ok(png) = std::fs::read(data_dir.join("avatars").join(format!("{id}.png"))) {
            out.insert(id.clone(), json!({ "name": v["name"], "outfit": v["outfit"], "colors": v["colors"], "dataUrl": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)) }));
        }
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_local_players_outfit_and_account() {
        let dir = std::env::temp_dir().join(format!("weener-avatar-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let log = dir.join("FortniteGame.log");
        std::fs::write(
            &log,
            "[x]LogOnlineAccount: login uid=aaaa1111\n\
             [x]LogFortCosmeticLoadouts: Warning: UFortLocalPartyMember::UpdateMemberRepDataWithMpLoadout - publishing character AthenaCharacter:Character_Old (SourceHadCharacter=1)\n\
             [x]LogTeamPedestal: pulling character AthenaCharacter:Character_SomeoneElse\n\
             [x]LogFortCosmeticLoadouts: Warning: UFortLocalPartyMember::UpdateMemberRepDataWithMpLoadout - publishing character AthenaCharacter:Character_LethalPoison (SourceHadCharacter=1)\n",
        )
        .unwrap();
        let got = super::outfit_in_log(&log, &["bbbb2222".to_string(), "aaaa1111".to_string()]);
        assert_eq!(got, Some(("aaaa1111".to_string(), "Character_LethalPoison".to_string())));
        assert_eq!(super::outfit_in_log(&log, &["cccc3333".to_string()]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Background colours of many outfits (friends' pictures), from the public Fortnite cosmetics
/// database in batches, cached in data/outfit-colors.json (outfit id → [inner, outer]).
pub fn cache_outfit_colors(data_dir: &Path, outfits: &[String]) {
    let path = data_dir.join("outfit-colors.json");
    let mut cache: serde_json::Map<String, Value> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut missing: Vec<String> = outfits.iter().map(|o| o.to_lowercase()).filter(|o| !cache.contains_key(o)).collect();
    missing.sort();
    missing.dedup();
    if missing.is_empty() {
        return;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).user_agent("weener/0.1").build().into();
    for chunk in missing.chunks(40) {
        let q: Vec<String> = chunk.iter().map(|o| format!("id={o}")).collect();
        let url = format!("https://fortnite-api.com/v2/cosmetics/br/search/ids?{}", q.join("&"));
        let Ok(mut res) = agent.get(&url).call() else { continue };
        let mut buf = Vec::new();
        if res.body_mut().as_reader().read_to_end(&mut buf).is_err() {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
        for d in v["data"].as_array().into_iter().flatten() {
            if let Some(id) = d["id"].as_str() {
                let (x, y) = item_colors(d);
                cache.insert(id.to_lowercase(), json!([x, y]));
            }
        }
    }
    let _ = crate::sys::write_atomic(&path, Value::Object(cache).to_string());
}

/// Cached background colours of an outfit.
pub fn outfit_colors(data_dir: &Path, outfit: &str) -> Option<Value> {
    static CACHE: std::sync::Mutex<Option<(std::time::SystemTime, serde_json::Map<String, Value>)>> = std::sync::Mutex::new(None);
    let path = data_dir.join("outfit-colors.json");
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.as_ref().map(|x| x.0) != Some(modified) {
        let m = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        *c = Some((modified, m));
    }
    c.as_ref()?.1.get(&outfit.to_lowercase()).cloned()
}
