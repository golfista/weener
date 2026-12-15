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
}
