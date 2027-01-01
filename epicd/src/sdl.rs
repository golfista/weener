//! A game's optional install components as Steam DLC (user, 2026-12-10: "there were download
//! options … can you show them as dlc? for every game?").
//!
//! Epic calls them selective downloads: the Epic Games Launcher's "Installed Components" (Fortnite:
//! High Quality Assets, Epic Quality Assets). Epic's download answer for a build (the same request
//! legendary makes before every download, `launcher/api/public/assets/v2/…/label/Live`) carries a
//! `selectiveDownload` link to a `.sdmeta` file: `{ DataType: "SelDlMeta", Data: [ { Title,
//! Description, UniqueId, IsRequired ("true" | "false" | a rule), IsDefaultSelected, Tags, Invisible,
//! InvisibleSelectedExpression, … } ] }`. A component is a set of legendary install tags; legendary
//! installs a set of tags with `install --install-tag …` (new tags' files download, files of tags
//! left out are deleted).
//!
//! Here: the component list per installed game (cached per build in `data\sdl\<AppName>.json`,
//! fetched in the background), each optional visible component's size (from the build's file list),
//! the components installed now (from legendary's install tags), and the tags for a new choice.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::log;
use crate::state::State;

const UA: &str = "UELauncher/11.0.1-14907503+++Portal+Release-Live Windows/10.0.19041.1.256.64bit";

fn file(data: &Path, app: &str) -> PathBuf {
    data.join("sdl").join(format!("{}.json", app.replace(['/', '\\', ':'], "_")))
}

/// The cached component data for a game: `{ build, components: [...], sizes: { id: bytes } }`,
/// or `{ build, components: [] }` for a game without components.
pub fn cached(data: &Path, app: &str) -> Option<Value> {
    std::fs::read_to_string(file(data, app)).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// A component: Epic's fields, with the tag list normalised.
#[derive(Clone, Debug)]
pub struct Component {
    pub id: String,
    pub title: String,
    pub description: String,
    pub required: String,
    pub tags: Vec<String>,
    pub invisible: bool,
    pub invisible_selected: String,
}

fn components(v: &Value) -> Vec<Component> {
    v["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Component {
                id: c["UniqueId"].as_str()?.to_string(),
                title: c["Title"].as_str().unwrap_or("").to_string(),
                description: c["Description"].as_str().unwrap_or("").to_string(),
                required: c["IsRequired"].as_str().unwrap_or("false").to_string(),
                tags: match &c["Tags"] {
                    Value::Array(a) => a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect(),
                    Value::String(s) => s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect(),
                    _ => vec![],
                },
                invisible: c["Invisible"].as_str() == Some("true"),
                invisible_selected: c["InvisibleSelectedExpression"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect()
}

// ---- Epic's rules: IsComponentSelected(ID), !, &&, ||, parentheses, true / false -------------------

fn eval(expr: &str, selected: &BTreeSet<String>) -> bool {
    let toks = tokens(expr);
    let mut pos = 0;
    let v = or(&toks, &mut pos, selected);
    v.unwrap_or(false)
}

fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if (ch == '&' || ch == '|') && c.get(i + 1) == Some(&ch) {
            out.push(format!("{ch}{ch}"));
            i += 2;
        } else if "!()".contains(ch) {
            out.push(ch.to_string());
            i += 1;
        } else {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            if i == start {
                i += 1; // an unknown character: skipped
            } else {
                out.push(c[start..i].iter().collect());
            }
        }
    }
    out
}

fn or(t: &[String], p: &mut usize, s: &BTreeSet<String>) -> Option<bool> {
    let mut v = and(t, p, s)?;
    while t.get(*p).map(String::as_str) == Some("||") {
        *p += 1;
        let r = and(t, p, s)?;
        v = v || r;
    }
    Some(v)
}

fn and(t: &[String], p: &mut usize, s: &BTreeSet<String>) -> Option<bool> {
    let mut v = unary(t, p, s)?;
    while t.get(*p).map(String::as_str) == Some("&&") {
        *p += 1;
        let r = unary(t, p, s)?;
        v = v && r;
    }
    Some(v)
}

fn unary(t: &[String], p: &mut usize, s: &BTreeSet<String>) -> Option<bool> {
    match t.get(*p).map(String::as_str)? {
        "!" => {
            *p += 1;
            Some(!unary(t, p, s)?)
        }
        "(" => {
            *p += 1;
            let v = or(t, p, s)?;
            if t.get(*p).map(String::as_str) == Some(")") {
                *p += 1;
            }
            Some(v)
        }
        "true" => {
            *p += 1;
            Some(true)
        }
        "false" => {
            *p += 1;
            Some(false)
        }
        "IsComponentSelected" => {
            *p += 1;
            if t.get(*p).map(String::as_str) == Some("(") {
                *p += 1;
            }
            let id = t.get(*p)?.clone();
            *p += 1;
            if t.get(*p).map(String::as_str) == Some(")") {
                *p += 1;
            }
            Some(s.contains(&id))
        }
        _ => {
            *p += 1;
            Some(false) // a rule weener doesn't know: not selected
        }
    }
}

/// The visible components chosen → every component that ends up selected (required ones, ones
/// a choice makes required, hidden ones whose rule holds).
fn resolve(comps: &[Component], chosen: &BTreeSet<String>) -> BTreeSet<String> {
    let mut sel: BTreeSet<String> = chosen.clone();
    for _ in 0..4 {
        for c in comps {
            let on = if c.invisible { !c.invisible_selected.is_empty() && eval(&c.invisible_selected, &sel) } else { c.required == "true" || eval(&c.required, &sel) || chosen.contains(&c.id) };
            if on {
                sel.insert(c.id.clone());
            } else if c.invisible {
                sel.remove(&c.id);
            }
        }
    }
    sel
}

/// legendary's install tags for a choice of visible components ("" = files without a tag).
pub fn tags_for(entry: &Value, chosen: &BTreeSet<String>) -> Vec<String> {
    let comps = components(entry);
    let sel = resolve(&comps, chosen);
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for c in comps.iter().filter(|c| sel.contains(&c.id)) {
        tags.extend(c.tags.iter().cloned());
    }
    let mut out = vec![String::new()];
    out.extend(tags.into_iter().filter(|t| !t.is_empty()));
    out
}

// ---- What an install without choices brings (legendary's --skip-sdl) ---------------------------------

/// legendary's name for a game it installs in parts (`get_sdl_appname`: its two built-in ones, then the
/// list in its cached version.json; the game's name starts with it). None = it installs every file.
fn parts_name(cfg: &Path, app: &str) -> Option<(String, u64)> {
    let v: Value = std::fs::read_to_string(cfg.join("version.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
    let list = v["data"]["game_overrides"]["sdl_config"].as_object()?;
    ["Fortnite", "Ginger"].into_iter().chain(list.keys().map(String::as_str)).find(|k| !k.ends_with("_Mac") && app.starts_with(k)).map(|k| (k.to_string(), list.get(k).and_then(Value::as_u64).unwrap_or(0)))
}

/// Whether legendary installs the game in parts.
pub fn has_parts(cfg: &Path, app: &str) -> bool {
    may_have_parts(app) || parts_name(cfg, app).is_some()
}

/// Games whose stored size may be from before the parts were counted (2027-01-01).
pub fn may_have_parts(app: &str) -> bool {
    ["Fortnite", "Ginger", "UE_"].iter().any(|k| app.starts_with(k))
}

/// The install tags legendary installs a game with when nothing is chosen (`--skip-sdl`): the files
/// without a tag and the required part. Its list for the game comes from legendary's own cache
/// (`tmp/<name>.json`), or from its server, as legendary gets it, and is then kept in that cache, so the
/// install doesn't ask again. None: no parts (every file), or the list couldn't be had.
pub fn default_tags(cfg: &Path, app: &str) -> Option<BTreeSet<String>> {
    let (name, latest) = parts_name(cfg, app)?;
    let file = cfg.join("tmp").join(format!("{name}.json"));
    let kept: Option<Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok());
    let data = match kept.filter(|k| k["data"].is_object() && k["version"].as_u64().unwrap_or(0) >= latest) {
        Some(k) => k["data"].clone(),
        None => {
            let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(10))).build().new_agent();
            let mut buf = Vec::new();
            let mut res = agent.get(&format!("https://api.legendary.gl/v1/sdl/{name}.json")).call().ok()?;
            std::io::Read::read_to_end(&mut std::io::Read::take(res.body_mut().as_reader(), 4 * 1024 * 1024), &mut buf).ok()?;
            let data: Value = serde_json::from_slice(&buf).ok().filter(Value::is_object)?;
            let _ = std::fs::create_dir_all(cfg.join("tmp"));
            let _ = crate::sys::write_atomic(&file, json!({ "data": data, "version": latest }).to_string());
            data
        }
    };
    let required = data["__required"]["tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string));
    Some(std::iter::once(String::new()).chain(required).collect())
}

/// Whether an install with these tags brings a file (`legendary list-files --json`).
pub fn wanted(f: &Value, tags: &BTreeSet<String>) -> bool {
    match f["install_tags"].as_array() {
        Some(t) if !t.is_empty() => t.iter().any(|t| t.as_str().is_some_and(|t| tags.contains(t))),
        _ => tags.contains(""),
    }
}

/// The install tags of a game folder nobody here chose parts for (taken over from a drive, another person
/// or the Epic launcher): what every install needs, and each further part that is there (nine of ten of its
/// files, so a part with a damaged file is repaired, not dropped).
fn tags_on_disk(files: &Value, required: &BTreeSet<String>, there: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut parts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for f in files.as_array().into_iter().flatten().filter(|f| !wanted(f, required)) {
        let here = f["filename"].as_str().is_some_and(&there);
        for t in f["install_tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str()) {
            let n = parts.entry(t.to_string()).or_default();
            n.0 += 1;
            n.1 += usize::from(here);
        }
    }
    required.iter().cloned().chain(parts.into_iter().filter(|(_, (all, here))| here * 10 >= all * 9).map(|(t, _)| t)).collect()
}

/// The parts legendary installs or updates of a game: the ones it has noted, else what every install needs.
/// None: every file.
pub fn chosen_tags(cfg: &Path, app: &str) -> Option<BTreeSet<String>> {
    if !has_parts(cfg, app) {
        return None;
    }
    let ini = std::fs::read_to_string(cfg.join("config.ini")).unwrap_or_default();
    match noted_tags(&ini, app) {
        Some(t) => Some(t),
        None if parts_noted(&ini, app) => None,
        None => default_tags(cfg, app),
    }
}

/// `install_tags` of a game in legendary's config.ini.
fn noted_tags(ini: &str, app: &str) -> Option<BTreeSet<String>> {
    let header = format!("[{app}]");
    let mut section = ini.lines().map(str::trim).skip_while(|l| *l != header).skip(1).take_while(|l| !l.starts_with('['));
    section.find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "install_tags").map(|(_, v)| v.split(',').map(|t| t.trim().to_string()).collect()))
}

/// Whether legendary's config.ini says which parts of the game are installed (or that it has none).
fn parts_noted(ini: &str, app: &str) -> bool {
    let header = format!("[{app}]");
    let section = ini.lines().map(str::trim).skip_while(|l| *l != header).skip(1).take_while(|l| !l.starts_with('['));
    section.filter_map(|l| l.split('=').next()).any(|k| matches!(k.trim(), "install_tags" | "disable_sdl"))
}

/// Before the files of a game legendary installs in parts are checked: it is told which parts are there.
/// After an import it doesn't know, checks for every file there is, and then asks for the parts on its
/// console, where nobody answers: the check of every Fortnite taken over ended with "EOF when reading a
/// line" (found 2027-01-01). Nothing is done when it knows.
pub fn note_parts(state: &State, cfg: &Path, app: &str) {
    let ini = cfg.join("config.ini");
    if !has_parts(cfg, app) || parts_noted(&std::fs::read_to_string(&ini).unwrap_or_default(), app) {
        return;
    }
    let (root, _, files) = match crate::lan::installed_files(state, cfg, app) {
        Ok(f) => f,
        Err(e) => return crate::log(&format!("{app}: its parts are not known: {e}")),
    };
    // (its list of parts can't be had: what is there stays, nothing more is fetched)
    let required = default_tags(cfg, app).unwrap_or_else(|| BTreeSet::from([String::new()]));
    let tags = tags_on_disk(&files, &required, |f| crate::lan::safe_join(&root, f).is_some());
    let line = tags.iter().cloned().collect::<Vec<_>>().join(",");
    let _lock = crate::legendary::AccountLock::take(cfg);
    if let Some(new) = crate::proton::with_option(&std::fs::read_to_string(&ini).unwrap_or_default(), app, "install_tags", &line) {
        let ok = crate::sys::write_atomic(&ini, new).is_ok();
        crate::log(&format!("{app}: {} of its parts are here ({} beyond what it needs){}", tags.len(), tags.len() - required.len(), if ok { "" } else { "; not noted" }));
    }
}

/// The same install in another account's folder: that account's legendary is told the same parts (without them an
/// update of Fortnite there would bring all 169 GB). Nothing when it knows, or the first one doesn't.
pub fn copy_parts(from: &Path, to: &Path, app: &str) {
    let text = |c: &Path| std::fs::read_to_string(c.join("config.ini")).unwrap_or_default();
    let Some(tags) = noted_tags(&text(from), app) else { return };
    let _lock = crate::legendary::AccountLock::take(to);
    let ini = text(to);
    if parts_noted(&ini, app) {
        return;
    }
    if let Some(new) = crate::proton::with_option(&ini, app, "install_tags", &tags.into_iter().collect::<Vec<_>>().join(",")) {
        let ok = crate::sys::write_atomic(to.join("config.ini"), new).is_ok();
        crate::log(&format!("{app}: its parts {} for the other account", if ok { "noted" } else { "couldn't be noted" }));
    }
}

/// The bytes of a build's files (`legendary list-files --json`) that an install with these tags brings,
/// each file once (a file can have several tags; adding up legendary's per-tag sizes counted 24 GB of
/// Fortnite twice).
pub fn size_of(files: &Value, tags: &BTreeSet<String>) -> u64 {
    files.as_array().into_iter().flatten().filter(|f| wanted(f, tags)).filter_map(|f| f["file_size"].as_u64()).sum()
}

/// Which visible optional components are installed, from the game's install tags (empty = every
/// file, a game installed without choosing). A component whose files come from another choice
/// (Fortnite's High Quality data inside Epic Quality) counts only when chosen for itself.
pub fn installed(entry: &Value, install_tags: &[String]) -> BTreeSet<String> {
    let comps = components(entry);
    let all = install_tags.iter().all(|t| t.is_empty());
    let have: BTreeSet<&str> = install_tags.iter().map(String::as_str).collect();
    let opt: Vec<&Component> = comps.iter().filter(|c| !c.invisible && c.required != "true" && !c.tags.is_empty()).collect();
    let mut s: BTreeSet<String> = opt.iter().filter(|c| all || c.tags.iter().all(|t| have.contains(t.as_str()))).map(|c| c.id.clone()).collect();
    if all {
        return s;
    }
    for c in opt.clone() {
        if !s.contains(&c.id) {
            continue;
        }
        let mut without = s.clone();
        without.remove(&c.id);
        let tags: BTreeSet<String> = tags_for(entry, &without).into_iter().collect();
        if c.tags.iter().all(|t| tags.contains(t)) {
            s = without;
        }
    }
    // What the smallest choice brings: a component another one makes required shows installed
    // (the launcher's greyed tick).
    let ids: BTreeSet<String> = opt.iter().map(|c| c.id.clone()).collect();
    resolve(&comps, &s).into_iter().filter(|id| ids.contains(id)).collect()
}

/// The game's optional visible components as entries of its DLC list (Steam's DLC section and
/// Properties → DLC). `install_tags`: the installed game's tags.
pub fn dlc_entries(data: &Path, app: &str, install_tags: &[String]) -> Vec<Value> {
    let Some(entry) = cached(data, app) else { return vec![] };
    let on = installed(&entry, install_tags);
    components(&entry)
        .into_iter()
        .filter(|c| !c.invisible && c.required != "true" && !c.tags.is_empty())
        .map(|c| {
            json!({
                "appName": format!("sdl:{app}:{}", c.id),
                "title": c.title,
                "description": c.description,
                "installable": true,
                "installed": on.contains(&c.id),
                "component": c.id,
                "size": entry["sizes"][c.id.as_str()].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

/// Fetches (in the background) the component list of an installed game's build when the cache
/// is missing or for another build; calls `done` when something new was saved.
pub fn refresh(state: &State, cfg: &Path, app: &str, namespace: &str, catalog: &str, build: &str, done: impl FnOnce() + Send + 'static) {
    let data = state.data_dir.clone();
    if cached(&data, app).is_some_and(|c| c["build"].as_str() == Some(build)) {
        return;
    }
    static BUSY: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
    if !BUSY.lock().unwrap_or_else(|e| e.into_inner()).insert(app.to_string()) {
        return;
    }
    let (cfg, app, ns, cat, build) = (cfg.to_path_buf(), app.to_string(), namespace.to_string(), catalog.to_string(), build.to_string());
    let legendary = state.legendary.clone();
    std::thread::spawn(move || {
        let r = fetch(&legendary, &cfg, &app, &ns, &cat, &build);
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).remove(&app);
        match r {
            Ok(v) => {
                let n = v["components"].as_array().map(|a| a.len()).unwrap_or(0);
                let _ = std::fs::create_dir_all(data.join("sdl"));
                if crate::sys::write_atomic(file(&data, &app), v.to_string()).is_ok() {
                    if n > 0 {
                        log(&format!("sdl: {app} has {n} install components"));
                    }
                    done();
                }
            }
            Err(e) => log(&format!("sdl: {app}: {e}")),
        }
    });
}

fn fetch(legendary: &crate::legendary::Legendary, cfg: &Path, app: &str, ns: &str, cat: &str, build: &str) -> Result<Value, String> {
    let user: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or("no login")?;
    let token = user["access_token"].as_str().ok_or("no token")?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(60))).build().new_agent();
    let get = |url: &str, auth: bool| -> Result<Vec<u8>, String> {
        let mut req = agent.get(url).header("User-Agent", UA);
        if auth {
            req = req.header("Authorization", &format!("bearer {token}"));
        }
        let mut res = req.call().map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(res.body_mut().as_reader(), 64 * 1024 * 1024), &mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    };
    let url = format!("https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/v2/platform/Windows/namespace/{ns}/catalogItem/{cat}/app/{app}/label/Live");
    let answer: Value = serde_json::from_slice(&get(&url, true)?).map_err(|e| e.to_string())?;
    let el = &answer["elements"][0];
    let Some(sd) = el["selectiveDownload"].as_array().and_then(|a| a.first()) else {
        return Ok(json!({ "build": build, "components": [] }));
    };
    let q: Vec<String> = sd["queryParams"].as_array().into_iter().flatten().filter_map(|p| Some(format!("{}={}", p["name"].as_str()?, p["value"].as_str()?))).collect();
    let link = format!("{}{}{}", sd["uri"].as_str().ok_or("no link")?, if q.is_empty() { "" } else { "?" }, q.join("&"));
    let meta: Value = serde_json::from_slice(&get(&link, false)?).map_err(|e| format!("components: {e}"))?;
    let comps = meta["Data"].as_array().cloned().unwrap_or_default();
    let mut v = json!({ "build": build, "components": comps });
    // Each optional component's size: the build's files carrying any of its tags (legendary's
    // file list of the latest build; Epic's own sizes are worked out the same way).
    let optional: Vec<Component> = components(&v).into_iter().filter(|c| !c.invisible && c.required != "true" && !c.tags.is_empty()).collect();
    if !optional.is_empty() {
        let files = legendary.json(cfg, &["list-files", app, "--json"]).unwrap_or(json!([]));
        let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
        for f in files.as_array().into_iter().flatten() {
            let size = f["file_size"].as_u64().unwrap_or(0);
            let tags: Vec<&str> = f["install_tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).collect();
            for c in &optional {
                if c.tags.iter().any(|t| tags.contains(&t.as_str())) {
                    *sizes.entry(c.id.clone()).or_default() += size;
                }
            }
        }
        v["sizes"] = json!(sizes);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fortnite() -> Value {
        json!({ "build": "b", "components": [
            { "UniqueId": "CORE", "Title": "Core", "IsRequired": "true", "Tags": ["Core"] },
            { "UniqueId": "HIGH", "Title": "High", "IsRequired": "IsComponentSelected(EPIC)", "Tags": ["HighA", "HighB"] },
            { "UniqueId": "EPIC", "Title": "Epic", "IsRequired": "false", "Tags": ["Epic"] },
            { "UniqueId": "HID", "Invisible": "true", "InvisibleSelectedExpression": "IsComponentSelected(EPIC) && !IsComponentSelected(HIGH)", "Tags": "HighA,HighB" }
        ]})
    }

    #[test]
    fn rules() {
        let s: BTreeSet<String> = ["EPIC".to_string()].into();
        assert!(eval("IsComponentSelected(EPIC) && !IsComponentSelected(HIGH)", &s));
        assert!(!eval("IsComponentSelected(HIGH) || false", &s));
        assert!(eval("(true)", &s));
    }

    #[test]
    fn tags_and_installed() {
        let f = fortnite();
        assert_eq!(tags_for(&f, &BTreeSet::new()), vec!["", "Core"]);
        // Epic makes High required (and its data comes along).
        let epic = tags_for(&f, &["EPIC".to_string()].into());
        assert_eq!(epic, vec!["", "Core", "Epic", "HighA", "HighB"]);
        let tags = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(installed(&f, &tags(&["", "Core"])), BTreeSet::new());
        assert_eq!(installed(&f, &tags(&["", "Core", "HighA", "HighB"])), ["HIGH".to_string()].into());
        assert_eq!(installed(&f, &tags(&["", "Core", "Epic", "HighA", "HighB"])), ["EPIC".to_string(), "HIGH".to_string()].into());
        // Installed without choosing (no tags): everything.
        assert_eq!(installed(&f, &[]).len(), 2);
    }

    #[test]
    fn parts_are_known_from_what_is_there() {
        let f = |n: &str, tags: &[&str]| json!({ "filename": n, "file_size": 1, "install_tags": tags });
        let hd: Vec<Value> = (0..20).map(|i| f(&format!("hd{i}"), &["Hd"])).collect();
        let mut files = vec![f("exe", &[]), f("core", &["Core"]), f("both", &["Core", "Stw"]), f("stw", &["Stw"]), f("de", &["De"])];
        files.extend(hd);
        let files = Value::Array(files);
        let need: BTreeSet<String> = ["".to_string(), "Core".to_string()].into();
        let tags = |gone: &[&str]| tags_on_disk(&files, &need, |f| !gone.contains(&f)).into_iter().collect::<Vec<_>>().join(",");
        assert_eq!(tags(&["stw", "de", "hd3", "hd4"]), ",Core,Hd"); // two of twenty damaged: repaired
        assert_eq!(tags(&["stw", "de", "hd3", "hd4", "hd5"]), ",Core");
        assert_eq!(tags(&["core", "exe", "stw", "de"]), ",Core,Hd"); // what it needs always counts
        assert!(parts_noted("[Other]\ninstall_tags = a\n\n[Fortnite]\nwine_prefix = /x\ninstall_tags = ,Core\n", "Fortnite"));
        assert!(parts_noted("[Fortnite]\ndisable_sdl = true", "Fortnite"));
        assert!(!parts_noted("[Fortnite]\nwine_prefix = /x\n[Other]\ninstall_tags = a", "Fortnite"));
        assert_eq!(noted_tags("[Other]\ninstall_tags = a\n[Fortnite]\ninstall_tags = ,Core\n", "Fortnite"), Some(need.clone()));
        assert_eq!(noted_tags("[Fortnite]\ndisable_sdl = true\n[Other]\ninstall_tags = a", "Fortnite"), None);
        let ini = crate::proton::with_option("[Fortnite]\nwine_prefix = /x\n", "Fortnite", "install_tags", ",Core").unwrap();
        assert_eq!(ini, "[Fortnite]\nwine_prefix = /x\ninstall_tags = ,Core\n");
    }

    /// By hand, with the real list: WEENER_CFG = a folder with legendary's version.json, WEENER_FILES = the
    /// output of `legendary list-files Fortnite --json`.
    #[test]
    #[ignore]
    fn real_size_without_choices() {
        let cfg = PathBuf::from(std::env::var("WEENER_CFG").expect("WEENER_CFG"));
        let files: Value = serde_json::from_str(&std::fs::read_to_string(std::env::var("WEENER_FILES").expect("WEENER_FILES")).unwrap()).unwrap();
        let tags = default_tags(&cfg, "Fortnite").expect("the list");
        println!("{} tags, {} bytes; kept for legendary: {}", tags.len(), size_of(&files, &tags), cfg.join("tmp").join("Fortnite.json").is_file());
        // WEENER_ROOT = the installed game: the parts found there, and legendary's own note of them
        if let Ok(root) = std::env::var("WEENER_ROOT").map(PathBuf::from) {
            let found = tags_on_disk(&files, &tags, |f| crate::lan::safe_join(&root, f).is_some());
            let noted: BTreeSet<String> = std::env::var("WEENER_TAGS").unwrap_or_default().split(',').map(str::to_string).collect();
            println!("found {} ({} bytes), noted {} ({} bytes), only found {:?}, only noted {:?}", found.len(), size_of(&files, &found), noted.len(), size_of(&files, &noted), found.difference(&noted), noted.difference(&found));
        }
    }

    #[test]
    fn size_without_choices() {
        let files = json!([
            { "file_size": 5, "install_tags": [] },
            { "file_size": 7, "install_tags": ["", "Core"] },
            { "file_size": 11, "install_tags": ["Core", "Base"] },
            { "file_size": 1000, "install_tags": ["CoreOptional"] },
            { "file_size": 9000, "install_tags": ["OnDemand"] },
        ]);
        let cfg = std::env::temp_dir().join(format!("weener-parts-{}", std::process::id()));
        std::fs::create_dir_all(cfg.join("tmp")).unwrap();
        std::fs::write(cfg.join("version.json"), json!({ "data": { "game_overrides": { "sdl_config": { "Fortnite": 16, "UE_5.4": 1 } } } }).to_string()).unwrap();
        std::fs::write(cfg.join("tmp").join("Fortnite.json"), json!({ "version": 16, "data": { "__required": { "tags": ["Core", "Base"] }, "hd": { "tags": ["CoreOptional"] } } }).to_string()).unwrap();
        let tags = default_tags(&cfg, "Fortnite").unwrap();
        assert_eq!(size_of(&files, &tags), 23); // each file once, no optional part
        assert!(default_tags(&cfg, "Sugar").is_none()); // no parts: every file
        assert_eq!(parts_name(&cfg, "UE_5.4"), Some(("UE_5.4".into(), 1)));
        let _ = std::fs::remove_dir_all(&cfg);
    }
}
