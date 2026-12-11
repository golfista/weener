//! Library artwork for Epic games, in Steam's own formats.
//!
//! First source that has it wins:
//! 1. Steam's official art, when the game is also sold on Steam (title match via the store
//!    search, checked against the developer). Exact library formats.
//! 2. Epic's store art (portrait key art, wide banner, logo). The UI crops it to Steam's
//!    shapes (`crop` = target width/height) before handing it to SetCustomArtworkForApp.
//! (SteamGridDB, looked up by Epic ID with the user's key, slots in between 1 and 2 later.)
//!
//! Results are cached in `weener\data\art\<AppName>.json`, each asset with a fingerprint of
//! its bytes. The cache is re-resolved when its inputs change (Epic replaced an image, the
//! game updated) or when it is older than `MAX_AGE`, which picks up new art on Steam; the
//! fingerprints then say which assets really changed. `pending()` decides what to apply and
//! never touches art the user set themselves (see there).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("weener/0.1 (Steam client mod)")
        .build()
        .new_agent()
}

fn get_bytes(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut res = agent.get(url).call().ok()?;
    let mut buf = Vec::new();
    res.body_mut().as_reader().read_to_end(&mut buf).ok()?;
    (!buf.is_empty()).then_some(buf)
}

fn get_json(agent: &ureq::Agent, url: &str) -> Option<Value> {
    serde_json::from_slice(&get_bytes(agent, url)?).ok()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Lowercase letters and digits only, so "Rocket League®" == "rocket league".
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Finds the same game on Steam: exact (normalised) title, developer not contradicting.
fn steam_appid(agent: &ureq::Agent, title: &str, developer: Option<&str>) -> Option<u64> {
    // Steam's search finds nothing for "Rocket League®": search without trademark symbols.
    let term: String = title.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
    let search = get_json(agent, &format!("https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US", encode(term.trim())))?;
    let want = norm(title);
    let item = search["items"].as_array()?.iter().find(|i| i["name"].as_str().is_some_and(|n| norm(n) == want))?;
    let id = item["id"].as_u64()?;
    if let Some(dev) = developer.filter(|d| !d.is_empty()) {
        let details = get_json(agent, &format!("https://store.steampowered.com/api/appdetails?appids={id}&filters=basic"));
        let devs: Vec<String> = details
            .as_ref()
            .and_then(|d| d[id.to_string()]["data"]["developers"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().map(norm))
            .collect();
        let d = norm(dev);
        if !devs.is_empty() && !devs.iter().any(|x| x.contains(&d) || d.contains(x.as_str())) {
            return None;
        }
    }
    Some(id)
}

/// Re-check sources after this long even when nothing in the library changed.
const MAX_AGE: u64 = 3 * 24 * 3600;

/// FNV-1a 64: a stable fingerprint of image bytes.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// What the art depends on, besides time: Epic's image versions, the game's title and version.
fn inputs(game: &Value, sgdb: bool) -> String {
    // "v2": bump when the asset set changes (v2 added icons), so caches are re-resolved once.
    // (The game's own .exe icon is added to a cached answer without re-resolving, below.)
    format!("v2|{}|{}|{}|sgdb={sgdb}", game["title"], game["imageVersions"], game["installed"]["version"])
}

/// SteamGridDB (with the user's API key): the game found by exact title, then its top-voted
/// grid (600x900), hero, logo and icon. NSFW / humor / epilepsy-tagged art is excluded (API
/// defaults). Returns the assets found.
fn steamgriddb(agent: &ureq::Agent, key: &str, title: &str) -> serde_json::Map<String, Value> {
    let mut assets = serde_json::Map::new();
    let get = |url: &str| -> Option<Value> {
        let mut res = agent.get(url).header("Authorization", &format!("Bearer {key}")).call().ok()?;
        let mut buf = Vec::new();
        res.body_mut().as_reader().read_to_end(&mut buf).ok()?;
        serde_json::from_slice(&buf).ok()
    };
    let term: String = title.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
    let Some(found) = get(&format!("https://www.steamgriddb.com/api/v2/search/autocomplete/{}", encode(term.trim()))) else { return assets };
    let want = norm(title);
    let Some(id) = found["data"].as_array().and_then(|d| d.iter().find(|g| g["name"].as_str().is_some_and(|n| norm(n) == want))).and_then(|g| g["id"].as_u64()) else {
        return assets;
    };
    let first = |path: &str| -> Option<(Vec<u8>, &'static str)> {
        let v = get(&format!("https://www.steamgriddb.com/api/v2/{path}"))?;
        let url = v["data"].as_array()?.first()?["url"].as_str()?.to_string();
        get_bytes(agent, &url).map(|b| (b, ext_of(&url)))
    };
    if let Some((b, e)) = first(&format!("grids/game/{id}?dimensions=600x900")) {
        assets.insert("capsule".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("grids/game/{id}?dimensions=920x430,460x215")) {
        assets.insert("header".into(), asset(b, e, Some((920, 430))));
    }
    if let Some((b, e)) = first(&format!("heroes/game/{id}")) {
        assets.insert("hero".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("logos/game/{id}")) {
        assets.insert("logo".into(), asset(b, e, None));
    }
    if let Some((b, e)) = first(&format!("icons/game/{id}?mimes=image/png")) {
        assets.insert("icon".into(), asset(b, e, Some((256, 256))));
    }
    assets
}

fn asset(bytes: Vec<u8>, ext: &str, crop: Option<(u32, u32)>) -> Value {
    json!({
        "fp": fingerprint(&bytes),
        "b64": base64::engine::general_purpose::STANDARD.encode(bytes),
        "ext": ext,
        "crop": crop.map(|(w, h)| json!([w, h])),
    })
}

fn ext_of(url: &str) -> &'static str {
    if url.split('?').next().unwrap_or(url).to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" }
}

pub fn resolve(game: &Value, cache_dir: &Path, sgdb_key: Option<&str>) -> Result<Value, String> {
    let app = game["appName"].as_str().ok_or("game has no appName")?;
    let cache = cache_dir.join(format!("{app}.json"));
    let now = crate::accounts::now();
    if let Some(v) = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        let fresh = v["inputs"].as_str() == Some(inputs(game, sgdb_key.is_some()).as_str()) && now.saturating_sub(v["resolvedAt"].as_u64().unwrap_or(0)) < MAX_AGE;
        if fresh {
            // Installed since: the game's own icon replaces the cached one (no other art changes).
            let mut v = v;
            if let Some(b) = exe_icon(cache_dir, game) {
                if v["assets"]["icon"]["fp"].as_str() != Some(fingerprint(&b).as_str()) {
                    if let Some(assets) = v["assets"].as_object_mut() {
                        assets.insert("icon".into(), asset(b, "png", None));
                        let _ = std::fs::write(&cache, v.to_string());
                    }
                }
            }
            return Ok(v);
        }
    }
    let agent = agent();
    let title = game["title"].as_str().unwrap_or(app);
    let mut out = json!({ "source": "epic", "assets": {} });

    if let Some(id) = steam_appid(&agent, title, game["developer"].as_str()) {
        // Steam's own list of the app's art (newer apps keep it under hashed paths), plus the
        // community icon used in the library list.
        let q = format!(r#"{{"ids":[{{"appid":{id}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_assets":true}}}}"#);
        let items = get_json(&agent, &format!("https://api.steampowered.com/IStoreBrowseService/GetItems/v1/?input_json={}", encode(&q)));
        let a = items.as_ref().map(|i| i["response"]["store_items"][0]["assets"].clone()).unwrap_or(Value::Null);
        let format = a["asset_url_format"].as_str().map(str::to_string).unwrap_or_else(|| format!("steam/apps/{id}/${{FILENAME}}"));
        let url_of = |name: &str| format!("https://shared.cloudflare.steamstatic.com/store_item_assets/{}", format.replace("${FILENAME}", name));
        let pick = |names: &[&str]| names.iter().find_map(|n| get_bytes(&agent, &url_of(n)).map(|b| (b, ext_of(n))));
        let named = |keys: &[&str], fallback: &[&str]| -> Vec<String> {
            keys.iter().filter_map(|k| a[*k].as_str().map(str::to_string)).chain(fallback.iter().map(|s| s.to_string())).collect()
        };
        let mut assets = serde_json::Map::new();
        let capsule = named(&["library_capsule_2x", "library_capsule"], &["library_600x900_2x.jpg", "library_600x900.jpg"]);
        if let Some((b, e)) = pick(&capsule.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("capsule".into(), asset(b, e, None));
        }
        let hero = named(&["library_hero"], &["library_hero.jpg"]);
        if let Some((b, e)) = pick(&hero.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("hero".into(), asset(b, e, None));
        }
        if let Some((b, e)) = pick(&["logo.png"]) {
            assets.insert("logo".into(), asset(b, e, None));
        }
        let header = named(&["header"], &["header.jpg"]);
        if let Some((b, e)) = pick(&header.iter().map(String::as_str).collect::<Vec<_>>()) {
            assets.insert("header".into(), asset(b, e, None));
        }
        if let Some(icon) = a["community_icon"].as_str() {
            if let Some(b) = get_bytes(&agent, &format!("https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/{id}/{icon}.jpg")) {
                assets.insert("icon".into(), asset(b, "jpg", None));
            }
        }
        if assets.contains_key("capsule") {
            out = json!({ "source": "steam", "steamAppId": id, "assets": assets });
        }
    }

    // 2. SteamGridDB, when the user set a key (WEENER → Settings).
    if out["source"] == "epic" {
        if let Some(key) = sgdb_key {
            let assets = steamgriddb(&agent, key, title);
            if assets.contains_key("capsule") {
                out = json!({ "source": "steamgriddb", "assets": assets });
            }
        }
    }

    // 3. Epic's own store art.
    if out["source"] == "epic" {
        let images = &game["images"];
        let url = |keys: &[&str]| keys.iter().find_map(|k| images[*k].as_str().map(str::to_string));
        let mut assets = serde_json::Map::new();
        let tall = url(&["DieselGameBoxTall", "OfferImageTall", "Thumbnail"]);
        let wide = url(&["DieselGameBox", "OfferImageWide", "DieselStoreFrontWide"]);
        if let Some(u) = &tall {
            if let Some(b) = get_bytes(&agent, u) {
                // Epic has no icons: the list icon is the middle of the key art.
                assets.insert("icon".into(), asset(b.clone(), ext_of(u), Some((256, 256))));
                assets.insert("capsule".into(), asset(b, ext_of(u), Some((600, 900))));
            }
        }
        if let Some(u) = &wide {
            if let Some(b) = get_bytes(&agent, u) {
                assets.insert("hero".into(), asset(b.clone(), ext_of(u), Some((3840, 1240))));
                assets.insert("header".into(), asset(b, ext_of(u), Some((920, 430))));
            }
        }
        if let Some(u) = url(&["DieselGameBoxLogo"]) {
            if let Some(b) = get_bytes(&agent, &u) {
                assets.insert("logo".into(), asset(b, "png", None));
            }
        }
        out["assets"] = Value::Object(assets);
    }

    // The game's own icon (its .exe's, what Windows and the Epic launcher show) wins for the
    // library list once the game is installed; kept after an uninstall.
    if let Some(b) = exe_icon(cache_dir, game) {
        if let Some(assets) = out["assets"].as_object_mut() {
            assets.insert("icon".into(), asset(b, "png", None));
        }
    }

    out["inputs"] = json!(inputs(game, sgdb_key.is_some()));
    out["resolvedAt"] = json!(now);
    let _ = std::fs::create_dir_all(cache_dir);
    if out["assets"].as_object().is_some_and(|a| !a.is_empty()) {
        let _ = std::fs::write(&cache, out.to_string());
    }
    Ok(out)
}

/// The installed game's executable icon as a 256 px PNG, cached in `dataicons-exe<AppName>.png`
/// (re-read when the game is installed again or updated).
fn exe_icon(cache_dir: &Path, game: &Value) -> Option<Vec<u8>> {
    let app = game["appName"].as_str()?;
    let data = cache_dir.parent()?;
    let out = data.join("icons-exe").join(format!("{}.png", crate::launch::file_name(app)));
    #[cfg(windows)]
    if let (Some(acct), Some(dir)) = (game["installed"]["accountId"].as_str(), game["installed"]["path"].as_str()) {
        let installed: Value = std::fs::read_to_string(data.join("accounts").join(acct).join("installed.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let exe = installed[app]["executable"].as_str().map(|e| Path::new(dir).join(e));
        // Extracted again only when the .exe is newer than the saved icon (an update).
        let stale = |exe: &Path| {
            let m = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            match (m(exe), m(&out)) {
                (Some(e), Some(o)) => e > o,
                _ => true,
            }
        };
        if let Some(exe) = exe.filter(|e| e.is_file() && stale(e)) {
            let _ = std::fs::create_dir_all(out.parent()?);
            const SCRIPT: &str = r#"Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class WeenerIco { [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint PrivateExtractIcons(string f,int i,int cx,int cy,IntPtr[] h,IntPtr[] id,uint n,uint flags); [DllImport("user32.dll")] public static extern bool DestroyIcon(IntPtr h); }'; Add-Type -AssemblyName System.Drawing; $h=New-Object IntPtr[] 1; $id=New-Object IntPtr[] 1; $n=[WeenerIco]::PrivateExtractIcons($env:WEENER_EXE,0,256,256,$h,$id,1,0); if($n -ge 1 -and $h[0] -ne [IntPtr]::Zero){ $ic=[System.Drawing.Icon]::FromHandle($h[0]); $ic.ToBitmap().Save($env:WEENER_OUT,[System.Drawing.Imaging.ImageFormat]::Png); [void][WeenerIco]::DestroyIcon($h[0]) }"#;
            let _ = crate::sys::hide_window(std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]))
                .env("WEENER_EXE", &exe)
                .env("WEENER_OUT", &out)
                .output();
        }
    }
    std::fs::read(&out).ok().filter(|b| b.len() > 100)
}

// ---- Applying, without ever overwriting the user's own art ----------------------------------

/// Writes a game's list icon to `data\icons\<AppName>.png` and returns its path.
pub fn save_icon(data_dir: &Path, app: &str, b64: &str) -> Result<std::path::PathBuf, String> {
    let name: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string())?;
    let dir = data_dir.join("icons");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{name}.png"));
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Steam's custom art files in `userdata\<account>\config\grid` (checked 2026-12-07):
/// `<appid>p` capsule, `<appid>_hero`, `<appid>_logo`, `<appid>` header.
const KINDS: [(&str, &str); 4] = [("capsule", "p"), ("hero", "_hero"), ("logo", "_logo"), ("header", "")];

fn grid_file(grid: &Path, app_id: u64, kind: &str) -> Option<std::path::PathBuf> {
    let suffix = KINDS.iter().find(|k| k.0 == kind)?.1;
    ["png", "jpg", "jpeg", "webp"].iter().map(|e| grid.join(format!("{app_id}{suffix}.{e}"))).find(|p| p.is_file())
}

fn file_fp(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| fingerprint(&b))
}

/// The assets of `art` that should be applied now. `applied` is what weener applied before,
/// `{ kind: { fp, file } }` (`fp` = source asset, `file` = fingerprint of the file Steam wrote).
/// - weener applied it and the file is unchanged: apply only if the source asset changed;
/// - the file differs from what weener wrote, or is gone: the user changed or cleared it, so
///   it is theirs from now on;
/// - weener never applied it but a file exists: the user's own art, left alone.
pub fn pending(art: &Value, applied: &Value, grid: &Path, app_id: u64) -> Value {
    let mut out = serde_json::Map::new();
    for (kind, a) in art["assets"].as_object().into_iter().flatten() {
        let rec = &applied[kind.as_str()];
        // The list icon is weener's own file (data\icons), which the shortcut points at; the
        // user picking another icon points Steam elsewhere, so ours can always be refreshed.
        if kind == "icon" {
            if rec["fp"] != a["fp"] {
                let mut a = a.clone();
                // Only the first time does the shortcut get pointed at weener's file.
                a["first"] = json!(!rec.is_object());
                out.insert(kind.clone(), a);
            }
            continue;
        }
        let file = grid_file(grid, app_id, kind);
        let apply = if rec.is_object() {
            match file.as_deref().and_then(file_fp) {
                Some(now) if rec["file"].as_str() == Some(now.as_str()) => rec["fp"] != a["fp"],
                _ => false,
            }
        } else {
            file.is_none()
        };
        if apply {
            out.insert(kind.clone(), a.clone());
        }
    }
    json!({ "source": art["source"], "assets": out })
}

/// What weener applied for one Steam account: a shortcuts.json entry's `artAppliedBy[account]`.
/// Each Steam account has its own grid folder, but until 2026-12-10 one record (`artApplied`)
/// was shared by every Steam account on the PC: art applied while one account was signed in
/// counted as applied for all of them, and on another account the missing file read as "the
/// user cleared it", so that account never got it (Fortnite, Rocket League and Fall Guys on the
/// second test PC). An old shared record is trusted only for kinds whose file is in this
/// account's grid (and the list icon, which is weener's own file).
pub fn applied_for(entry: &Value, account: &str, grid: &Path, app_id: u64) -> Value {
    let own = &entry["artAppliedBy"][account];
    if own.is_object() {
        return own.clone();
    }
    let mut shared = entry["artApplied"].clone();
    if let Some(m) = shared.as_object_mut() {
        m.retain(|kind, _| kind == "icon" || grid_file(grid, app_id, kind).is_some());
    }
    shared
}

/// After Steam saved the art: remembers, per kind, the source fingerprint and the file's own.
pub fn record_applied(grid: &Path, app_id: u64, kinds: &Value, applied: &mut Value, wait: bool) {
    if !applied.is_object() {
        *applied = json!({});
    }
    for (kind, fp) in kinds.as_object().into_iter().flatten() {
        if kind == "icon" {
            applied["icon"] = json!({ "fp": fp });
            continue;
        }
        // Steam writes the file right after SetCustomArtworkForApp resolves; allow a moment.
        let mut file = None;
        for _ in 0..if wait { 25 } else { 1 } {
            file = grid_file(grid, app_id, kind).as_deref().and_then(file_fp);
            if file.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if let Some(f) = file {
            applied[kind.as_str()] = json!({ "fp": fp, "file": f });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(fp: &str) -> Value {
        json!({ "source": "epic", "assets": { "capsule": { "fp": fp, "b64": "", "ext": "jpg" } } })
    }

    fn grid() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("weener-art-test-{}-{}", std::process::id(), fingerprint(format!("{:?}", std::thread::current().id()).as_bytes())));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn kinds(p: &Value) -> Vec<String> {
        p["assets"].as_object().unwrap().keys().cloned().collect()
    }

    #[test]
    fn new_art_is_applied_when_nothing_is_there() {
        let g = grid();
        assert_eq!(kinds(&pending(&art("a"), &Value::Null, &g, 7)), ["capsule"]);
    }

    #[test]
    fn users_own_art_is_never_touched() {
        let g = grid();
        std::fs::write(g.join("7p.png"), b"user's art").unwrap();
        assert!(kinds(&pending(&art("a"), &Value::Null, &g, 7)).is_empty());
    }

    #[test]
    fn changed_source_is_reapplied_only_over_our_own_file() {
        let g = grid();
        std::fs::write(g.join("7p.jpg"), b"weener's art v1").unwrap();
        let mut applied = Value::Null;
        record_applied(&g, 7, &json!({ "capsule": "a" }), &mut applied, true);
        // Unchanged source: nothing to do.
        assert!(kinds(&pending(&art("a"), &applied, &g, 7)).is_empty());
        // Source changed, file still ours: re-apply.
        assert_eq!(kinds(&pending(&art("b"), &applied, &g, 7)), ["capsule"]);
        // The user replaced the file: theirs from now on.
        std::fs::write(g.join("7p.jpg"), b"user's art").unwrap();
        assert!(kinds(&pending(&art("b"), &applied, &g, 7)).is_empty());
        // The user cleared it: also left alone.
        std::fs::remove_file(g.join("7p.jpg")).unwrap();
        assert!(kinds(&pending(&art("b"), &applied, &g, 7)).is_empty());
    }

    #[test]
    fn art_applied_on_another_steam_account_is_applied_here_too() {
        let (a, b) = (grid(), grid().join("b"));
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("7p.jpg"), b"weener's art").unwrap();
        // Account A got it; an old weener kept that as the one shared record.
        let mut rec = Value::Null;
        record_applied(&a, 7, &json!({ "capsule": "a", "icon": "i" }), &mut rec, true);
        let entry = json!({ "artApplied": rec });
        // Account B has no file: the shared record doesn't count there, so B gets the art.
        assert_eq!(kinds(&pending(&art("a"), &applied_for(&entry, "2", &b, 7), &b, 7)), ["capsule"]);
        // Account A keeps it as weener's (unchanged source: nothing to do).
        assert!(kinds(&pending(&art("a"), &applied_for(&entry, "1", &a, 7), &a, 7)).is_empty());
        // A per-account record wins over the shared one: cleared on B by the user stays cleared.
        let mut own = Value::Null;
        std::fs::write(b.join("7p.jpg"), b"weener's art").unwrap();
        record_applied(&b, 7, &json!({ "capsule": "a" }), &mut own, true);
        std::fs::remove_file(b.join("7p.jpg")).unwrap();
        let entry = json!({ "artApplied": rec, "artAppliedBy": { "2": own } });
        assert!(kinds(&pending(&art("b"), &applied_for(&entry, "2", &b, 7), &b, 7)).is_empty());
    }
}
