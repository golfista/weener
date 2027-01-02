//! A launch's known errors ("isn't installed yet", "Epic couldn't be reached"): shown in Steam's language, and
//! without the question for a crash report, which is for things that broke (found 2027-01-01 by a player on
//! the user's streaming PC, with Steam in Spanish).
//!
//! The launcher is its own process with no page and no translations. weener's page leaves the texts of its
//! language in `data/launch-texts.json` (rpc `launch.texts`, `{ code: text }`, from locales/<lang>/errors.json);
//! an error coded with `msg::err` takes its text from there, English when it has none.

use serde_json::{Map, Value};
use std::path::Path;

const FILE: &str = "launch-texts.json";

/// Keeps the page's texts: short ones with a plain name. Written only when they changed.
pub fn store(data: &Path, texts: &Value) -> Result<(), String> {
    let good: Map<String, Value> = texts
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| k.len() <= 40 && k.chars().all(|c| c.is_ascii_alphanumeric()) && v.as_str().is_some_and(|t| !t.is_empty() && t.len() <= 2000))
        .take(50)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let (file, text) = (data.join(FILE), Value::Object(good).to_string());
    if std::fs::read_to_string(&file).is_ok_and(|t| t == text) {
        return Ok(());
    }
    crate::sys::write_atomic(&file, text).map_err(|e| e.to_string())
}

/// What the person reads for an error, and whether it's a known one (no crash report).
pub fn shown(data: &Path, error: &str) -> (String, bool) {
    let (english, coded) = crate::msg::split(error);
    let Some((code, params)) = coded else { return (english, false) };
    let texts: Value = std::fs::read_to_string(data.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let text = texts[&code].as_str().map(|t| fill(t, &params));
    (text.unwrap_or(english), true)
}

/// `{name}` → its value; a value with braces of its own isn't looked at again.
fn fill(text: &str, params: &Value) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(a) = rest.find('{') {
        let Some(len) = rest[a..].find('}') else { break };
        out.push_str(&rest[..a]);
        match params[&rest[a + 1..a + len]].as_str() {
            Some(v) => out.push_str(v),
            None => out.push_str(&rest[a..=a + len]),
        }
        rest = &rest[a + len + 1..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_errors_are_translated_and_need_no_report() {
        let d = std::env::temp_dir().join(format!("weener-launchtext-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = crate::msg::err("launchNotInstalled", json!({ "game": "A {game} B" }), "A isn't installed yet.");
        assert_eq!(shown(&d, &e), ("A isn't installed yet.".to_string(), true));
        store(&d, &json!({ "launchNotInstalled": "{game} no está instalado {x}", "bad key": "x", "empty": "", "n": 3 })).unwrap();
        assert_eq!(shown(&d, &e), ("A {game} B no está instalado {x}".to_string(), true));
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap().matches(':').count(), 1);
        // anything else is an error to report
        assert_eq!(shown(&d, "it broke"), ("it broke".to_string(), false));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Every code a launch uses has its text in the translations.
    #[test]
    fn every_language_has_the_texts() {
        let source = include_str!("launch.rs");
        let codes: Vec<&str> = source.split("msg::err(").skip(1).filter_map(|s| s.split('"').nth(1)).collect();
        assert!(codes.len() >= 6, "{codes:?}");
        for texts in [include_str!("../../locales/en/errors.json"), include_str!("../../locales/es/errors.json")] {
            let v: Value = serde_json::from_str(texts).unwrap();
            assert!(codes.iter().all(|c| v[c].is_string()), "{codes:?}");
        }
    }
}
