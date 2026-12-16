//! Messages that reach the screen, made translatable (locales/README.md).
//!
//! epicd keeps its English text (the log stays English). A message a person sees also carries a stable
//! `code` (camelCase, an id in locales/<lang>/errors.json) and its `params` (values for the `{placeholders}`
//! of that text). The code travels inside the `String` that handlers already return as `Err(String)`:
//!
//! ```text
//!   \u{2} {"code":"noOwner","params":{...}} \u{2} English text
//! ```
//!
//! so `?`, `.into()` and every existing `Result<_, String>` keep working. Create one with [`err`] only at the
//! point where the error is returned or emitted (never then wrap it in `format!("...{e}")`: the code would
//! describe the whole text, not the part). Every exit to the screen or the log takes it apart again:
//! [`english`] for logs, [`split`] / [`put`] / [`reply_expr`] for what goes to the UI.
//!
//! The UI (`ui/src/ipc.ts`, `ui/src/epicdText.ts`) shows `t('errors.<code>', params)` when that id exists,
//! else the English text; an old UI reads the English text and ignores `code` / `params`.

use serde_json::{Value, json};

const MARK: char = '\u{2}';

/// A coded error: `english` (kept as the fallback and for logs), `code` and the `params` object
/// (`json!({ "game": title })`, or `json!({})`). Put sizes and counts in params already formatted.
pub fn err(code: &str, params: Value, english: impl AsRef<str>) -> String {
    format!("{MARK}{}{MARK}{}", json!({ "code": code, "params": params }), english.as_ref())
}

/// The English text and the code with its params, if the message has one. JSON never holds a raw U+0002, so
/// the first two markers bound the code even when something put text in front of or behind the message.
pub fn split(s: &str) -> (String, Option<(String, Value)>) {
    let Some(a) = s.find(MARK) else { return (s.to_string(), None) };
    let rest = &s[a + MARK.len_utf8()..];
    let Some(b) = rest.find(MARK) else { return (s.to_string(), None) };
    let coded = serde_json::from_str::<Value>(&rest[..b]).ok().and_then(|v| Some((v["code"].as_str()?.to_string(), v["params"].clone())));
    let english = format!("{}{}", &s[..a], &rest[b + MARK.len_utf8()..]);
    (english, coded)
}

/// The English text alone (for logs and for places that don't carry the code).
pub fn english(s: &str) -> String {
    split(s).0
}

/// Sets `obj[key]` to the English text and, for a coded message, `obj["code"]` and `obj["params"]` next to
/// it: how events and status objects carry a message (`{ "state": "error", "message": …, "code": … }`).
pub fn put(obj: &mut Value, key: &str, s: &str) {
    let (en, coded) = split(s);
    obj[key] = json!(en);
    if let Some((code, params)) = coded {
        obj["code"] = json!(code);
        obj["params"] = params;
    }
}

/// `json!({ "state": …, "message": … })` with the message's code: shorthand for [`put`] on a new object.
pub fn event(mut base: Value, key: &str, s: &str) -> Value {
    put(&mut base, key, s);
    base
}

/// The script that answers the UI's call `id`: `__weener.ipc.reply(id, ok, payload[, { code, params }])`.
/// The payload stays what it always was (the English text of an error), so an old UI works as before; the
/// 4th argument is for a UI that knows codes.
pub fn reply_expr(id: u64, result: &Result<Value, String>) -> String {
    let (ok, value, extra) = match result {
        Ok(v) => (true, v.clone(), None),
        Err(e) => {
            let (en, coded) = split(e);
            (false, json!(en), coded.map(|(code, params)| json!({ "code": code, "params": params })))
        }
    };
    match extra {
        Some(x) => format!("window.__weener && window.__weener.ipc.reply({id}, {ok}, {value}, {x})"),
        None => format!("window.__weener && window.__weener.ipc.reply({id}, {ok}, {value})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_message_has_no_code() {
        assert_eq!(split("nothing special"), ("nothing special".to_string(), None));
        assert_eq!(english("nothing special"), "nothing special");
    }

    #[test]
    fn a_coded_message_keeps_its_english_and_gives_its_code() {
        let e = err("partOfBase", json!({ "game": "A", "base": "B" }), "A is part of B");
        let (en, coded) = split(&e);
        assert_eq!(en, "A is part of B");
        assert_eq!(coded, Some(("partOfBase".to_string(), json!({ "game": "A", "base": "B" }))));
        assert_eq!(english(&e), "A is part of B");
    }

    #[test]
    fn a_wrapped_message_still_gives_its_code_and_clean_english() {
        let e = format!("Couldn't do it: {}", err("noOwner", json!({}), "Sign in first"));
        let (en, coded) = split(&e);
        assert_eq!(en, "Couldn't do it: Sign in first");
        assert_eq!(coded.unwrap().0, "noOwner");
    }

    #[test]
    fn params_with_odd_characters_survive() {
        let title = "Line\u{2}\n\"quote\" \\ \u{2028}";
        let e = err("x", json!({ "game": title }), "english");
        assert_eq!(split(&e).1.unwrap().1["game"], json!(title));
    }

    #[test]
    fn a_broken_marker_is_left_as_text() {
        assert_eq!(split("a\u{2}b").0, "a\u{2}b");
        assert_eq!(split("\u{2}not json\u{2}text"), ("text".to_string(), None));
    }

    #[test]
    fn events_carry_code_and_params_next_to_the_message() {
        let v = event(json!({ "state": "error" }), "message", &err("signInTimedOut", json!({}), "Timed out waiting for Epic sign-in"));
        assert_eq!(v["message"], "Timed out waiting for Epic sign-in");
        assert_eq!(v["code"], "signInTimedOut");
        assert_eq!(v["params"], json!({}));
        let plain = event(json!({ "state": "error" }), "message", "plain");
        assert_eq!(plain, json!({ "state": "error", "message": "plain" }));
    }

    #[test]
    fn the_reply_of_an_error_has_three_arguments_for_a_plain_one_and_four_for_a_coded_one() {
        assert_eq!(reply_expr(7, &Ok(json!({ "a": 1 }))), r#"window.__weener && window.__weener.ipc.reply(7, true, {"a":1})"#);
        assert_eq!(reply_expr(8, &Err("unknown game".into())), r#"window.__weener && window.__weener.ipc.reply(8, false, "unknown game")"#);
        let e = err("noOwner", json!({ "game": "Fortnite" }), "Sign in to an Epic account that owns this game first");
        assert_eq!(
            reply_expr(9, &Err(e)),
            r#"window.__weener && window.__weener.ipc.reply(9, false, "Sign in to an Epic account that owns this game first", {"code":"noOwner","params":{"game":"Fortnite"}})"#
        );
    }
}
