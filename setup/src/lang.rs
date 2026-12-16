//! The installer's language (user, 2026-12-15: "i want to make translations easy", Spanish first).
//!
//! Every text a person sees is an id in `locales/<language>/installer.json` (English, `en`, is the
//! source). build.rs embeds every language folder that has that file, so a new language needs no code
//! change; an id a language doesn't have shows in English (`t`, `tf!`).
//!
//! The language is Steam's own setting (`HKCU\Software\Valve\Steam`, value `Language`: "latam",
//! "brazilian"…, mapped to a folder like ui/src/i18n.ts's STEAM table), else Windows' display language.
//! `WEENER_LANG` (a folder code, a Steam language name or a Windows language tag) overrides both, for
//! testing: `set WEENER_LANG=es` then run the setup (or `--demo`).

use std::sync::OnceLock;

include!(concat!(env!("OUT_DIR"), "/installer_locales.rs"));

type Table = &'static [(&'static str, &'static str)];

/// Steam's language names → weener's language folder (ui/src/i18n.ts `STEAM`; keep them equal).
const STEAM: &[(&str, &str)] = &[
    ("english", "en"),
    ("latam", "es"),
    ("spanish", "es"),
    ("german", "de"),
    ("french", "fr"),
    ("italian", "it"),
    ("portuguese", "pt"),
    ("brazilian", "pt-BR"),
    ("russian", "ru"),
    ("polish", "pl"),
    ("japanese", "ja"),
    ("koreana", "ko"),
    ("schinese", "zh-CN"),
    ("tchinese", "zh-TW"),
    ("turkish", "tr"),
    ("ukrainian", "uk"),
    ("dutch", "nl"),
    ("swedish", "sv"),
    ("danish", "da"),
    ("norwegian", "no"),
    ("finnish", "fi"),
    ("czech", "cs"),
    ("hungarian", "hu"),
    ("romanian", "ro"),
    ("greek", "el"),
    ("bulgarian", "bg"),
    ("thai", "th"),
    ("vietnamese", "vi"),
    ("indonesian", "id"),
    ("malay", "ms"),
];

fn table(code: &str) -> Option<Table> {
    LANGS.iter().find(|(l, _)| l.eq_ignore_ascii_case(code)).map(|(_, t)| *t)
}

/// A language folder that exists for `code`: itself, else its base ("pt-BR" → "pt").
fn folder_for(code: &str) -> Option<&'static str> {
    let has = |c: &str| LANGS.iter().find(|(l, _)| l.eq_ignore_ascii_case(c)).map(|(l, _)| *l);
    has(code).or_else(|| code.split(['-', '_']).next().and_then(has))
}

/// A Windows language tag ("es-MX", "pt-BR", "zh-Hans-CN", "nb-NO") as weener's folder code.
fn code_from_windows_tag(tag: &str) -> String {
    let lower = tag.to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    let primary = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    match primary {
        "zh" => {
            if rest.iter().any(|p| matches!(*p, "hant" | "tw" | "hk" | "mo")) { "zh-TW".into() } else { "zh-CN".into() }
        }
        "pt" => if rest.contains(&"br") { "pt-BR".into() } else { "pt".into() },
        "nb" | "nn" => "no".into(),
        other => other.into(),
    }
}

/// Which language folder to use: the override, else Steam's language, else Windows'. Pure (the three
/// inputs are read by `detect`), so it can be tested.
fn pick(over: Option<&str>, steam: Option<&str>, windows: Option<&str>) -> &'static str {
    let by_steam = |name: &str| STEAM.iter().find(|(n, _)| n.eq_ignore_ascii_case(name.trim())).map(|(_, code)| *code);
    if let Some(o) = over.map(str::trim).filter(|o| !o.is_empty()) {
        if let Some(code) = by_steam(o) {
            return folder_for(code).unwrap_or("en");
        }
        if let Some(f) = folder_for(&code_from_windows_tag(o)).or_else(|| folder_for(o)) {
            return f;
        }
    }
    // Steam's own setting wins when it names a language weener knows (no folder for it yet: English)
    if let Some(code) = steam.and_then(by_steam) {
        return folder_for(code).unwrap_or("en");
    }
    if let Some(tag) = windows.filter(|t| !t.is_empty()) {
        return folder_for(&code_from_windows_tag(tag)).unwrap_or("en");
    }
    "en"
}

fn detect() -> &'static str {
    let over = std::env::var("WEENER_LANG").ok();
    #[cfg(windows)]
    let (steam, windows) = (super::sys::steam_language(), super::sys::windows_ui_language());
    #[cfg(not(windows))]
    let (steam, windows): (Option<String>, Option<String>) = (None, None);
    pick(over.as_deref(), steam.as_deref(), windows.as_deref())
}

/// The language folder in use ("en", "es"…).
pub fn current() -> &'static str {
    static CURRENT: OnceLock<&'static str> = OnceLock::new();
    CURRENT.get_or_init(detect)
}

fn lookup(table: Table, id: &str) -> Option<&'static str> {
    table.binary_search_by_key(&id, |(k, _)| *k).ok().map(|i| table[i].1)
}

/// The text for `id` in `lang`, else English, else the id itself (so a typo shows).
fn text_in(lang: &str, id: &str) -> &'static str {
    table(lang).and_then(|t| lookup(t, id)).filter(|s| !s.is_empty()).or_else(|| table("en").and_then(|t| lookup(t, id))).unwrap_or_else(|| Box::leak(id.to_string().into_boxed_str()))
}

/// The text for `id` in the installer's language.
pub fn t(id: &str) -> String {
    text_in(current(), id).to_string()
}

/// `{name}` placeholders replaced in one pass (a value that itself contains "{x}" stays as it is).
fn fill(template: &str, args: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').map(|close| (close, &after[..close])) {
            Some((close, name)) if args.iter().any(|(k, _)| *k == name) => {
                out.push_str(&args.iter().find(|(k, _)| *k == name).unwrap().1);
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text for `id` with its placeholders filled: `tf!("error.write_file", path = p.display(), error = e)`.
pub fn format(id: &str, args: &[(&str, String)]) -> String {
    fill(text_in(current(), id), args)
}

macro_rules! tf {
    ($id:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::lang::format($id, &[$((stringify!($name), $value.to_string())),*])
    };
}

/// `n` with one decimal, written the way the language does ("1,5" in Spanish).
pub fn decimal1(n: f64) -> String {
    let s = format!("{n:.1}");
    let mark = text_in(current(), "meta.decimal");
    if mark == "." { s } else { s.replace('.', mark) }
}

/// What the page needs (`ui.*` and `window.*`, English where the language has no text) as `{ id: text }`.
pub fn page_texts() -> serde_json::Value {
    let en = table("en").unwrap_or(&[]);
    let mut map = serde_json::Map::new();
    for (id, _) in en.iter().filter(|(id, _)| id.starts_with("ui.") || id.starts_with("window.")) {
        map.insert((*id).to_string(), serde_json::Value::String(text_in(current(), id).to_string()));
    }
    serde_json::Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_names_map_to_folders() {
        // both of Steam's Spanish options use the one Spanish
        assert_eq!(pick(None, Some("latam"), None), "es");
        assert_eq!(pick(None, Some("spanish"), None), "es");
        assert_eq!(pick(None, Some("english"), Some("es-MX")), "en");
        // a language Steam has and weener has no folder for: English, not Windows' language
        assert_eq!(pick(None, Some("klingon"), None), "en");
        assert_eq!(pick(None, Some("german"), Some("es-MX")), if folder_for("de").is_some() { "de" } else { "en" });
        // an unknown or empty Steam value: Windows' language
        assert_eq!(pick(None, Some("klingon"), Some("es-AR")), "es");
        assert_eq!(pick(None, Some(""), Some("es-AR")), "es");
        // no Steam: Windows' language, else English
        assert_eq!(pick(None, None, Some("es-419")), "es");
        assert_eq!(pick(None, None, Some("tlh-XX")), "en");
        assert_eq!(pick(None, None, None), "en");
    }

    #[test]
    fn windows_tags_map_to_codes() {
        assert_eq!(code_from_windows_tag("es-MX"), "es");
        assert_eq!(code_from_windows_tag("pt-BR"), "pt-BR");
        assert_eq!(code_from_windows_tag("pt-PT"), "pt");
        assert_eq!(code_from_windows_tag("zh-CN"), "zh-CN");
        assert_eq!(code_from_windows_tag("zh-Hans-CN"), "zh-CN");
        assert_eq!(code_from_windows_tag("zh-Hant-TW"), "zh-TW");
        assert_eq!(code_from_windows_tag("zh-HK"), "zh-TW");
        assert_eq!(code_from_windows_tag("nb-NO"), "no");
        assert_eq!(code_from_windows_tag("en-US"), "en");
    }

    #[test]
    fn override_beats_steam_and_windows() {
        assert_eq!(pick(Some("es"), Some("english"), Some("en-US")), "es");
        assert_eq!(pick(Some("latam"), None, None), "es");
        assert_eq!(pick(Some("es-MX"), Some("english"), None), "es");
        assert_eq!(pick(Some("en"), Some("latam"), Some("es-MX")), "en");
        // nonsense: ignored
        assert_eq!(pick(Some("zz"), Some("latam"), None), "es");
    }

    #[test]
    fn missing_texts_fall_back_to_english() {
        // a language folder that doesn't exist has no texts at all
        assert_eq!(text_in("xx", "ui.install"), text_in("en", "ui.install"));
        assert_eq!(text_in("es", "ui.install"), "instalar");
        // an id no language has shows as itself
        assert_eq!(text_in("es", "nope.nothing"), "nope.nothing");
    }

    #[test]
    fn every_language_matches_english() {
        let en = table("en").unwrap();
        let holes = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split('}').next()).map(str::to_string).collect();
            v.sort();
            v
        };
        for (lang, texts) in LANGS.iter().filter(|(l, _)| *l != "en") {
            for (id, text) in texts.iter() {
                let source = lookup(en, id).unwrap_or_else(|| panic!("{lang}: {id} isn't in English"));
                assert_eq!(holes(text), holes(source), "{lang}: {id} has other {{placeholders}} than English");
            }
        }
        // the table is sorted (binary search)
        for (_, texts) in LANGS {
            assert!(texts.windows(2).all(|w| w[0].0 < w[1].0));
        }
    }

    /// The ids the code and the page use are the ids English has, and English has none that is unused.
    #[test]
    fn ids_in_the_code_exist_and_are_used() {
        let en = table("en").unwrap();
        let lang_code = include_str!("lang.rs").split("#[cfg(test)]").next().unwrap();
        let sources = [include_str!("main.rs"), include_str!("ui.html"), lang_code];
        let areas = ["meta", "window", "ui", "note", "step", "detail", "done", "error", "dialog"];
        let mut used = std::collections::BTreeSet::new();
        for src in sources {
            for quote in ['"', '\''] {
                for part in src.split(quote).skip(1) {
                    let is_id = part != "ui.html" && part.split_once('.').is_some_and(|(a, b)| areas.contains(&a) && !b.is_empty() && b.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
                    if is_id {
                        used.insert(part.to_string());
                    }
                }
            }
        }
        for id in &used {
            assert!(lookup(en, id).is_some(), "{id} is used but isn't in locales/en/installer.json");
        }
        for (id, _) in en.iter() {
            assert!(used.contains(*id), "{id} is in locales/en/installer.json but nothing uses it");
        }
    }

    #[test]
    fn placeholders_fill_once() {
        assert_eq!(fill("couldn't write {path}: {error}", &[("path", "a\\b".into()), ("error", "{path}".into())]), "couldn't write a\\b: {path}");
        assert_eq!(fill("{x} and {y}", &[("x", "1".into())]), "1 and {y}");
        assert_eq!(fill("no holes {", &[]), "no holes {");
    }

    #[test]
    fn spanish_uses_a_decimal_comma() {
        assert_eq!(text_in("es", "meta.decimal"), ",");
        assert_eq!(text_in("en", "meta.decimal"), ".");
    }
}
