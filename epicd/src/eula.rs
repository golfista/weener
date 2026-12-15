//! Epic's game agreements (EULAs) before a game's first launch, in Steam's own license dialog (user,
//! 2026-12-14: "if someone has never downloaded fortnite/installed, when hitting play can you make it
//! show the terms if they have never been accepted").
//!
//! Like Epic's launcher, weener asks Epic's EULA service whether the account still has to accept each
//! agreement the game names (its catalog's `eulaIds`, plus Fortnite's own `fn`): 204 = accepted, 200 =
//! the agreement to show (title, version, text). The launcher (launch.rs) waits on Steam's EULA dialog
//! (the UI raises Steam's "ShowEula" request); "I Agree" records each one with Epic, Cancel stops the
//! launch. Nothing is ever accepted without the person pressing I Agree.
//!
//! The text comes from Epic as HTML or Markdown; Steam's dialog draws BBCode. It's rebuilt as plain
//! text: every tag of Epic's dropped, the text escaped for Steam's BBCode parser (as Epic chat text,
//! `plainChatText`), with only weener's own [b] for headings and bold.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::log;

const BASE: &str = "https://eulatracking-public-service-prod06.ol.epicgames.com/eulatracking/api/public/agreements";

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(4))).http_status_as_error(false).build().into()
}

fn valid_key(k: &str) -> bool {
    !k.is_empty() && k.len() <= 64 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The agreements a game names: its catalog's `eulaIds` (expressions like "(egstore && paradox)"),
/// and Fortnite's own EULA for Fortnite and its add-ons (its catalog names only Epic's terms).
pub fn keys_for(cfg: &Path, app: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    if app == "Fortnite" || app.starts_with("Fortnite_") {
        keys.push("fn".into());
    }
    let meta = catalog(cfg, app);
    for expr in meta["metadata"]["eulaIds"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
        for k in expr.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).filter(|k| valid_key(k)) {
            if !keys.iter().any(|x| x == k) {
                keys.push(k.to_string());
            }
        }
    }
    keys
}

/// The account id and its legendary login, renewed by a legendary command when under 5 min are left.
/// The game's catalog data (legendary's metadata): this account's, else another signed-in
/// account's (the same catalog), else Null.
pub fn catalog(cfg: &Path, app: &str) -> Value {
    let read = |dir: &Path| -> Option<Value> { std::fs::read_to_string(dir.join("metadata").join(format!("{app}.json"))).ok().and_then(|t| serde_json::from_str(&t).ok()) };
    read(cfg).or_else(|| cfg.parent().and_then(|p| std::fs::read_dir(p).ok()).into_iter().flatten().flatten().find_map(|e| read(&e.path()))).unwrap_or(Value::Null)
}

/// A game's launch choices from its catalog, as Epic's launcher offers them on Play: the normal
/// launch (with `defaultLaunchOption_Args`) first, then each `extraLaunchOption_NNN_Name/_Args`
/// in order (Rocket League's "Launch without Anti-Cheat", Elite Dangerous' "Launch in VR"). Empty
/// when the game has no extra choice.
pub fn launch_choices(cfg: &Path, app: &str) -> Vec<(String, String)> {
    let meta = catalog(cfg, app);
    let attrs = &meta["metadata"]["customAttributes"];
    let val = |k: &str| attrs[k]["value"].as_str().map(str::trim).unwrap_or("").to_string();
    let mut nums: Vec<String> = attrs
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, _)| k.strip_prefix("extraLaunchOption_").and_then(|r| r.strip_suffix("_Args")).map(str::to_string))
        .filter(|n| !n.is_empty() && n.len() <= 4 && n.chars().all(|c| c.is_ascii_digit()))
        .collect();
    nums.sort_by_key(|n| n.parse::<u32>().unwrap_or(0));
    if nums.is_empty() {
        return Vec::new();
    }
    let title = plain(meta["metadata"]["title"].as_str().unwrap_or(app));
    let mut out = vec![(format!("Play {title}"), val("defaultLaunchOption_Args"))];
    for n in nums {
        let name = plain(&val(&format!("extraLaunchOption_{n}_Name")));
        out.push((if name.is_empty() { format!("Play {title} ({n})") } else { name }, val(&format!("extraLaunchOption_{n}_Args"))));
    }
    out.truncate(16);
    out
}

fn login(cfg: &Path, legendary: &crate::legendary::Legendary) -> Option<(String, String)> {
    let read = || -> Option<(String, String, i64)> {
        let u: Value = std::fs::read_to_string(cfg.join("user.json")).ok().and_then(|t| serde_json::from_str(&t).ok())?;
        let left = u["expires_at"].as_str().and_then(crate::rpc::iso_to_unix).map(|e| e - now() as i64).unwrap_or(0);
        Some((u["account_id"].as_str()?.to_string(), u["access_token"].as_str()?.to_string(), left))
    };
    if let Some((me, t, left)) = read() {
        if left > 300 {
            return Some((me, t));
        }
    }
    // (no tries again, and not at all while Epic is known to be unreachable: this check never holds a launch up)
    if !crate::legendary::network_down() {
        let _ = legendary.run_no_retry(cfg, &["status", "--json"]);
    }
    read().filter(|(_, _, left)| *left > 60).map(|(me, t, _)| (me, t))
}

/// Agreements Epic said were accepted, per account, so most launches don't wait on Epic:
/// `data\eula-ok.json` { "<account>:<key>": unix seconds }, trusted for a day.
const OK_FOR: u64 = 24 * 3600;
fn ok_file(cfg: &Path) -> Option<std::path::PathBuf> {
    Some(cfg.parent()?.parent()?.join("eula-ok.json"))
}
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
fn remember_ok(cfg: &Path, me: &str, keys: &[String]) {
    let Some(f) = ok_file(cfg) else { return };
    let mut m: serde_json::Map<String, Value> = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let t = now();
    m.retain(|_, v| v.as_u64().is_some_and(|at| t.saturating_sub(at) < OK_FOR));
    for k in keys {
        m.insert(format!("{me}:{k}"), json!(t));
    }
    let _ = crate::sys::write_atomic(&f, Value::Object(m).to_string());
}

/// The game's agreements this account still has to accept: `{ key, version, title, text }` each.
/// Asked in parallel, 4 s each; a failure counts as nothing to show (it never blocks a launch).
pub fn pending(cfg: &Path, app: &str, legendary: &crate::legendary::Legendary) -> Vec<Value> {
    let Some((me, token)) = login(cfg, legendary) else { return Vec::new() };
    if !me.chars().all(|c| c.is_ascii_hexdigit()) {
        return Vec::new();
    }
    let known: Value = ok_file(cfg).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let t = now();
    let keys: Vec<String> = keys_for(cfg, app).into_iter().filter(|k| !known[format!("{me}:{k}")].as_u64().is_some_and(|at| t.saturating_sub(at) < OK_FOR)).collect();
    if keys.is_empty() {
        return Vec::new();
    }
    let found: Vec<Option<Value>> = std::thread::scope(|s| {
        let handles: Vec<_> = keys
            .iter()
            .map(|k| {
                let (me, token) = (&me, &token);
                s.spawn(move || {
                    let url = format!("{BASE}/{k}/account/{me}?locale=en");
                    let v = crate::eos::read(&format!("eula {k}"), agent().get(&url).header("Authorization", &format!("Bearer {token}")).call()).ok()?;
                    // 204 (accepted): no agreement to show
                    let Some(version) = v["version"].as_u64() else { return Some(json!({ "key": k, "accepted": true })) };
                    let body = v["body"].as_str().filter(|b| !b.is_empty())?;
                    Some(json!({
                        "key": k,
                        "version": version,
                        "title": plain(v["title"].as_str().unwrap_or(k)),
                        "text": steam_text(body, v["bodyFormat"].as_str().unwrap_or("HTML")),
                    }))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().ok().flatten()).collect()
    });
    let found: Vec<Value> = found.into_iter().flatten().collect();
    let accepted: Vec<String> = found.iter().filter(|v| v["accepted"] == json!(true)).filter_map(|v| v["key"].as_str().map(String::from)).collect();
    if !accepted.is_empty() {
        remember_ok(cfg, &me, &accepted);
    }
    let out: Vec<Value> = found.into_iter().filter(|v| v["accepted"] != json!(true)).collect();
    if !out.is_empty() {
        log(&format!("{app}: {} agreement(s) to accept before the first launch", out.len()));
    }
    out
}

/// Records the person's "I Agree" with Epic, as Epic's launcher does. Status code only in the log.
pub fn accept(cfg: &Path, key: &str, version: u64, legendary: &crate::legendary::Legendary) -> Result<(), String> {
    if !valid_key(key) {
        return Err("not an agreement".into());
    }
    let (me, token) = login(cfg, legendary).ok_or("the account's Epic login needs a sign-in")?;
    let url = format!("{BASE}/{key}/version/{version}/account/{me}/accept?locale=en");
    crate::eos::read(&format!("eula accept {key}"), agent().post(&url).header("Authorization", &format!("Bearer {token}")).send(""))?;
    log(&format!("agreement {key} v{version} accepted"));
    remember_ok(cfg, &me, &[key.to_string()]);
    Ok(())
}

/// A title as plain text (no tags).
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(out.trim())
}

fn decode_entities(s: &str) -> String {
    s.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&")
}

/// Text Steam's BBCode parser shows as is (no tag can start).
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('[', "\\[")
}

/// Epic's agreement text for Steam's dialog: all of Epic's markup dropped (block ends become line
/// breaks, list items "• "), the text escaped for BBCode, then only weener's own [b].
pub fn steam_text(body: &str, format: &str) -> String {
    let text = if format.eq_ignore_ascii_case("HTML") {
        let mut out = String::new();
        let mut tag = String::new();
        let mut in_tag = false;
        for c in body.chars() {
            if in_tag {
                if c == '>' {
                    in_tag = false;
                    let t = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
                    match t.as_str() {
                        "br" => out.push('\n'),
                        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "ul" | "ol" | "table" => out.push_str("\n\n"),
                        "li" if !tag.starts_with('/') => out.push_str("\n• "),
                        _ => {}
                    }
                    tag.clear();
                } else {
                    tag.push(c);
                }
            } else if c == '<' {
                in_tag = true;
            } else {
                out.push(c);
            }
        }
        decode_entities(&out)
    } else {
        body.to_string()
    };
    let markdown = !format.eq_ignore_ascii_case("HTML");
    let mut paras: Vec<String> = Vec::new();
    for para in text.replace("\r\n", "\n").split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let lines: Vec<String> = para
            .lines()
            .map(|l| {
                let l = l.trim();
                if markdown {
                    let heading = l.starts_with('#');
                    let l = l.trim_start_matches('#').trim();
                    let l = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).map(|r| format!("• {r}")).unwrap_or_else(|| l.to_string());
                    let e = bold_markdown(&escape(&l));
                    if heading { format!("[b]{e}[/b]") } else { e }
                } else {
                    escape(l)
                }
            })
            .collect();
        paras.push(lines.join("\n"));
    }
    paras.join("\n\n")
}

/// "**x**" → "[b]x[/b]" in already-escaped text (only complete pairs).
fn bold_markdown(s: &str) -> String {
    let parts: Vec<&str> = s.split("**").collect();
    if parts.len() < 3 {
        return s.to_string();
    }
    let mut out = String::new();
    let pairs = (parts.len() - 1) / 2 * 2;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            if i <= pairs {
                out.push_str(if i % 2 == 1 { "[b]" } else { "[/b]" });
            } else {
                out.push_str("**");
            }
        }
        out.push_str(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agreement_text_never_carries_epics_markup() {
        let h = steam_text("<EULA.Highlight>Last Updated</EULA.Highlight><p>Hi <script>alert(1)</script> &amp; [url=x]y[/url] <img src=x>bye</p><ul><li>one</li><li>two</li></ul>", "HTML");
        assert!(!h.contains("<script") && !h.contains("<img") && !h.contains(" [url"));
        assert!(h.contains("Last Updated") && h.contains("Hi alert(1) & \\[url=x]y\\[/url] bye") && h.contains("• one"));
        let m = steam_text("# Terms\n\nThis **Agreement** [img]x[/img] a\\b\n- item", "MARKDOWN");
        assert!(m.contains("[b]Terms[/b]") && m.contains("[b]Agreement[/b]") && m.contains("\\[img]x\\[/img] a\\\\b") && m.contains("• item"), "{m}");
    }

    #[test]
    fn launch_choices_come_in_catalog_order() {
        let dir = std::env::temp_dir().join(format!("weener-choice-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("metadata")).unwrap();
        std::fs::write(
            dir.join("metadata").join("R.json"),
            r#"{"metadata":{"title":"Rocket","customAttributes":{"extraLaunchOption_010_Args":{"value":"-vr"},"extraLaunchOption_010_Name":{"value":"VR"},"extraLaunchOption_002_Args":{"value":"-noeac"},"extraLaunchOption_002_Name":{"value":"No <b>EAC</b>"}}}}"#,
        )
        .unwrap();
        let c = launch_choices(&dir, "R");
        assert_eq!(c, vec![("Play Rocket".to_string(), String::new()), ("No EAC".into(), "-noeac".into()), ("VR".into(), "-vr".into())]);
        assert!(launch_choices(&dir, "none").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agreements_come_from_the_catalog_and_fortnite() {
        let dir = std::env::temp_dir().join(format!("weener-eula-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("metadata")).unwrap();
        std::fs::write(dir.join("metadata").join("G.json"), r#"{"metadata":{"eulaIds":["(egstore && paradoxinteractive)","egstore"]}}"#).unwrap();
        assert_eq!(keys_for(&dir, "G"), vec!["egstore".to_string(), "paradoxinteractive".to_string()]);
        assert_eq!(keys_for(&dir, "Fortnite"), vec!["fn".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
