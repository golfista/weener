//! Preset shortcut ids (user, 2026-12-08): every Epic game gets the same Steam shortcut appid on
//! every weener PC, so friends with weener see the right game, art and icon.
//!
//! - The id is derived from Epic's own catalog ids, which never change for a game (its AppName
//!   can, user 2026-12-08): `0x80000000 | (fnv1a("weener:" + namespace + ":" + catalogItemId)
//!   & 0x7fffffff)` (Steam shortcut ids have the top bit set).
//! - It must never equal another non-Steam shortcut's id on this PC (user, 2026-12-08). On a clash
//!   the game keeps its current id.
//! - Applying it (rewriting shortcuts.vdf and moving art, screenshots and play time) happens only
//!   while Steam is closed, after the user agrees; see CLAUDE.md §10. Not wired up yet.

use std::collections::HashSet;

/// The preset shortcut appid of an Epic game, from its catalog namespace and item id.
/// Preset ids are off (user, 2026-12-16: Steam's own ids, "if you can make it act as a steam game with
/// sync on collections, favorites and such with that, then sure"): Steam keeps a shortcut id unique
/// across every PC signed in to one Steam account and gives a clashing one a new random id at every
/// start, so the same id on two of the person's PCs broke one of them (agents/preset-ids.md). New
/// games keep the id Steam gives them; ids already applied stay. The formula still recognises them.
pub const ENABLED: bool = false;

/// A new shortcut id for a file written while Steam is closed (seed.rs): random like Steam's own (top
/// bit set, at least 0x80001388, which Steam keeps), and none of `taken`.
pub fn random_id(taken: &[u32]) -> u32 {
    loop {
        let mut b = [0u8; 4];
        let _ = getrandom::getrandom(&mut b);
        let id = 0x8000_0000 | (u32::from_le_bytes(b) & 0x7fff_ffff);
        if id >= 0x8000_1388 && !taken.contains(&id) {
            return id;
        }
    }
}

pub fn preset_id(namespace: &str, catalog_item_id: &str) -> u32 {
    let key = format!("weener:{}:{}", namespace.to_lowercase(), catalog_item_id.to_lowercase());
    let id = 0x8000_0000 | (fnv1a(key.as_bytes()) & 0x7fff_ffff);
    if id >= MIN_SHORTCUT_ID {
        return id;
    }
    // Steam gives a shortcut whose id is below its range a new random id at every start
    // (steamclient's id sanitizer, found 2026-12-09): such a game hashes again, salted, until it
    // lands in the range. Every other game keeps the id it has always had.
    (1u32..)
        .map(|n| 0x8000_0000 | (fnv1a(format!("{key}#{n}").as_bytes()) & 0x7fff_ffff))
        .find(|id| *id >= MIN_SHORTCUT_ID)
        .unwrap_or(MIN_SHORTCUT_ID)
}

/// The lowest id Steam keeps for a non-Steam shortcut (`0x80001388`; below it Steam rerolls it).
pub const MIN_SHORTCUT_ID: u32 = 0x8000_1388;

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in bytes {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The id an Epic game should use: its preset id unless another shortcut (not this game's) already
/// has it, or another Epic game claimed it first; then its current id.
pub fn choose_id(namespace: &str, catalog_item_id: &str, current: u32, others: &HashSet<u32>, claimed: &mut HashSet<u32>) -> u32 {
    let p = preset_id(namespace, catalog_item_id);
    if p == current || (!others.contains(&p) && !claimed.contains(&p)) {
        claimed.insert(p);
        p
    } else {
        claimed.insert(current);
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_marked_as_shortcut() {
        assert_eq!(preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5"), preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5"));
        assert_ne!(preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5"), preset_id("sugar", "9773aa1aa54f4f7b80e44bef04986cea"));
        assert!(preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5") & 0x8000_0000 != 0);
    }

    #[test]
    fn never_collides() {
        let fortnite = preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5");
        let others: HashSet<u32> = [fortnite].into_iter().collect(); // a non-Steam game already has it
        let mut claimed = HashSet::new();
        assert_eq!(choose_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5", 123, &others, &mut claimed), 123);
        let mut claimed = HashSet::new();
        assert_eq!(choose_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5", 123, &HashSet::new(), &mut claimed), fortnite);
        // a second game wanting the same id keeps its own
        assert_eq!(choose_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5", 456, &HashSet::new(), &mut claimed), 456);
    }
}

/// One planned change: (AppName, title, current id, new id).
pub type Change = (String, String, u32, u32);

/// The plan for this PC (no file is changed): weener's shortcuts (data/shortcuts.json: AppName →
/// appId) against every shortcut in shortcuts.vdf (other non-Steam games keep their ids and are
/// never collided with) and the library (namespace + catalog item id per AppName).
pub fn plan(vdf_ids: &[u32], weener: &[(String, u32)], library: &serde_json::Value) -> Vec<Change> {
    // Only weener's games that are in this account's shortcuts.
    let present: HashSet<u32> = vdf_ids.iter().copied().collect();
    let weener: Vec<(String, u32)> = weener.iter().filter(|(_, id)| present.contains(id)).cloned().collect();
    let weener = &weener[..];
    let ours: HashSet<u32> = weener.iter().map(|(_, id)| *id).collect();
    let others: HashSet<u32> = vdf_ids.iter().copied().filter(|id| !ours.contains(id)).collect();
    let mut claimed = HashSet::new();
    let mut sorted: Vec<&(String, u32)> = weener.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0)); // same order on every PC
    let mut out = Vec::new();
    for (app, current) in sorted {
        let g = library["games"].as_array().into_iter().flatten().find(|g| g["appName"].as_str() == Some(app));
        let (Some(ns), Some(item)) = (g.and_then(|g| g["namespace"].as_str()), g.and_then(|g| g["catalogItemId"].as_str())) else {
            claimed.insert(*current);
            continue;
        };
        let new = choose_id(ns, item, *current, &others, &mut claimed);
        out.push((app.clone(), g.and_then(|g| g["title"].as_str()).unwrap_or(app).to_string(), *current, new));
    }
    out
}

#[cfg(test)]
mod plan_tests {
    use super::*;
    #[test]
    fn keeps_other_shortcuts_safe() {
        let lib = serde_json::json!({ "games": [{ "appName": "Fortnite", "namespace": "fn", "catalogItemId": "4fe75bbc5a674f4f9b356b5c90567da5", "title": "Fortnite" }] });
        let fortnite = preset_id("fn", "4fe75bbc5a674f4f9b356b5c90567da5");
        // another non-Steam game already holds Fortnite's preset id: Fortnite keeps its own
        let p = plan(&[fortnite, 111], &[("Fortnite".into(), 111)], &lib);
        assert_eq!(p, vec![("Fortnite".into(), "Fortnite".into(), 111, 111)]);
        let p = plan(&[222, 111], &[("Fortnite".into(), 111)], &lib);
        assert_eq!(p[0].3, fortnite);
    }
}

// ---- Applying a plan (Steam must be closed; CLAUDE.md §10) -------------------------------------

use std::path::Path;

fn gameid(appid: u32) -> u64 {
    ((appid as u64) << 32) | 0x0200_0000
}

/// Replaces whole numbers `old` → `new` in `text` (digits on both sides are not matched).
fn replace_number(text: &str, old: &str, new: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(pos) = text[i..].find(old) {
        let s = i + pos;
        let e = s + old.len();
        let before = s > 0 && b[s - 1].is_ascii_digit();
        let after = e < b.len() && b[e].is_ascii_digit();
        out.push_str(&text[i..s]);
        out.push_str(if before || after { old } else { new });
        i = e;
    }
    out.push_str(&text[i..]);
    out
}

/// Moves every planned shortcut to its new id in one Steam account folder (userdata\<acct>) and
/// weener's data folder, after copying each file it changes into `backup`. Returns a summary.
pub fn apply(acct: &Path, data: &Path, backup: &Path, plan: &[Change]) -> Result<String, String> {
    let moves: Vec<(u32, u32)> = plan.iter().filter(|c| c.2 != c.3).map(|c| (c.2, c.3)).collect();
    if moves.is_empty() {
        return Ok("nothing to move".into());
    }
    std::fs::create_dir_all(backup).map_err(|e| e.to_string())?;
    let save = |p: &Path, name: &str| -> Result<(), String> {
        if p.exists() {
            std::fs::copy(p, backup.join(name)).map_err(|e| format!("backup {name}: {e}"))?;
        }
        Ok(())
    };
    let cfg = acct.join("config");
    // 1. shortcuts.vdf
    let vdf = cfg.join("shortcuts.vdf");
    save(&vdf, "shortcuts.vdf")?;
    let mut top = crate::shortcutsvdf::parse(&std::fs::read(&vdf).map_err(|e| e.to_string())?)?;
    let mut changed = 0;
    for (_, n) in top.iter_mut() {
        if let crate::shortcutsvdf::Node::Map(list) = n {
            for (_, e) in list.iter_mut() {
                if let crate::shortcutsvdf::Node::Map(f) = e {
                    for (k, v) in f.iter_mut() {
                        if k.eq_ignore_ascii_case("appid") {
                            if let crate::shortcutsvdf::Node::Int(id) = v {
                                if let Some(&(_, new)) = moves.iter().find(|m| m.0 == *id) {
                                    *id = new;
                                    changed += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // 2. custom art (config\grid\<id>{,p,_hero,_logo}.<ext>), skipping a name already taken
    let mut art = 0;
    let grid = cfg.join("grid");
    for f in std::fs::read_dir(&grid).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        for &(old, new) in &moves {
            let o = old.to_string();
            if let Some(rest) = name.strip_prefix(&o) {
                if rest.starts_with('.') || rest.starts_with('p') || rest.starts_with('_') {
                    let target = grid.join(format!("{new}{rest}"));
                    if !target.exists() && std::fs::rename(f.path(), &target).is_ok() {
                        art += 1;
                    }
                }
            }
        }
    }
    // 3. collections (localconfig.vdf, "user-collections" line only)
    let lc = cfg.join("localconfig.vdf");
    if let Ok(text) = std::fs::read_to_string(&lc) {
        save(&lc, "localconfig.vdf")?;
        let out: Vec<String> = text
            .split('\n')
            .map(|line| {
                if line.contains("\"user-collections\"") {
                    moves.iter().fold(line.to_string(), |l, (o, n)| replace_number(&l, &o.to_string(), &n.to_string()))
                } else {
                    line.to_string()
                }
            })
            .collect();
        crate::sys::write_atomic(&lc, out.join("\n")).map_err(|e| e.to_string())?;
    }
    // 4. screenshots (760\remote\<id>, 760\screenshots.vdf by gameid)
    let mut shots = 0;
    for &(old, new) in &moves {
        let from = acct.join("760").join("remote").join(old.to_string());
        let to = acct.join("760").join("remote").join(new.to_string());
        if from.exists() && !to.exists() && std::fs::rename(&from, &to).is_ok() {
            shots += 1;
        }
    }
    let sv = acct.join("760").join("screenshots.vdf");
    if let Ok(text) = std::fs::read_to_string(&sv) {
        save(&sv, "screenshots.vdf")?;
        let t = moves.iter().fold(text, |t, (o, n)| replace_number(&t, &gameid(*o).to_string(), &gameid(*n).to_string()));
        crate::sys::write_atomic(&sv, t).map_err(|e| e.to_string())?;
    }
    // 5. weener's shortcuts.json
    let sj = data.join("shortcuts.json");
    if let Some(mut v) = crate::sys::read_json_or_bak(&sj) {
        save(&sj, "shortcuts.json")?;
        for (_, e) in v.as_object_mut().into_iter().flatten() {
            if let Some(id) = e["appId"].as_u64() {
                if let Some(&(_, new)) = moves.iter().find(|m| m.0 as u64 == id) {
                    e["appId"] = serde_json::json!(new);
                }
            }
        }
        crate::sys::write_keep_bak(&sj, v.to_string()).map_err(|e| e.to_string())?;
    }
    crate::sys::write_atomic(&vdf, crate::shortcutsvdf::write(&top)).map_err(|e| e.to_string())?;
    Ok(format!("{changed} shortcuts, {art} art files, {shots} screenshot folders moved"))
}

#[cfg(test)]
mod apply_tests {
    use super::*;
    #[test]
    fn numbers_only_whole() {
        assert_eq!(replace_number("[111,1112,2111]", "111", "9"), "[9,1112,2111]");
    }
}

#[cfg(test)]
mod range_tests {
    #[test]
    fn preset_ids_are_in_steams_shortcut_range() {
        for i in 0..20000 {
            assert!(super::preset_id("ns", &format!("item{i}")) >= super::MIN_SHORTCUT_ID);
        }
    }
}
