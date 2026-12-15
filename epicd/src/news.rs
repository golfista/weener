//! News for an Epic game's page (CLAUDE.md 2.7 "news feed"): shown in Steam's own activity feed
//! and news reader (ui/src/epic/news.ts).
//!
//! Source: Epic's own posts on Fortnite Communities (communities.epicgames.com, the "Epic Games"
//! community; user's choice, 2026-12-08). It is Epic's forum, so a post has what Steam's news
//! posts have: title, date, picture, full text, a reaction count (Steam's rating) and a reply
//! thread (Steam's "Discuss"). The site is a React Router app that serves each page's data at
//! `<page>.data` (turbo-stream JSON, decoded below); no sign-in and no Cloudflare challenge.
//! Epic's article feeds elsewhere (fortnite.com blog, store news) are behind Cloudflare challenges,
//! which weener never solves (2.2).
//!
//! What is read, from the site's own JSON API (what its pages load; cursor-paged): the "Epic
//! Games" community's highlights (Epic's own posts across its channels, back to the site's start
//! in December 2025) and the newest threads of the channels those posts are in; only Epic's own
//! posts (`firstParty`). Older highlights pages are read when Steam's feed or reader scrolls past
//! the last post. A post's text comes from its thread page (`<page>.data`), fetched once and kept,
//! with the list and the paging, in `data\news\<AppName>.json`.

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const SITE: &str = "https://communities.epicgames.com";
const CDN: &str = "https://fn-creator-community-cdn.qstv.on.epicgames.com";
/// How long a fetched list is reused before asking again.
const REFRESH_SECS: u64 = 30 * 60;
/// Posts kept per game (older ones are loaded page by page as Steam's feed scrolls).
const KEEP: usize = 2000;
/// Post texts fetched per call (the rest on later calls; a post without one shows its summary).
const FETCH_BODIES: usize = 40;

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).user_agent("weener/0.1").build().into()
}

/// weener's news cache (stats.cantv.us; user, 2026-12-12: "also the news as well so they are faster
/// cache them in the server"): the same pages of Epic's community site, kept and refreshed there.
const CACHE: &str = "https://stats.cantv.us/api/news/";

fn read_all(mut res: ureq::http::Response<ureq::Body>) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    res.body_mut().as_reader().read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// A page of Epic's community site (`rel`: path and query, no leading slash): from weener's cache,
/// or, when that doesn't answer (said once in epicd.log), from the site itself.
fn fetch(agent: &ureq::Agent, rel: &str) -> Option<Vec<u8>> {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // One agent for every request to the cache, so its connection is reused: a new TLS connection
    // per request cost several round trips each on a high-ping line (second PC, 2026-12-12: 121 s
    // for Fortnite's news at +250 ms).
    static QUICK: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    // 60 s: on a very slow line the cache still answers, just late, and the site itself is slower
    let quick = QUICK.get_or_init(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).user_agent("weener/0.1").build().new_agent());
    if let Some(b) = quick.get(&format!("{CACHE}{rel}")).call().ok().and_then(read_all).filter(|b| !b.is_empty()) {
        WARNED.store(false, std::sync::atomic::Ordering::Relaxed);
        return Some(b);
    }
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::log("news: weener's news cache (stats.cantv.us) didn't answer; reading Epic's community site directly");
    }
    agent.get(&format!("{SITE}/{rel}")).call().ok().and_then(read_all)
}

fn get_data(agent: &ureq::Agent, path: &str) -> Option<Value> {
    let buf = fetch(agent, &format!("{path}.data"))?;
    let arr: Vec<Value> = serde_json::from_slice(&buf).ok()?;
    Some(TurboStream { arr: &arr }.decode(0, 0))
}

/// React Router's turbo-stream: a flat array; objects are `{ "_<key index>": <value index> }`,
/// arrays hold value indexes, an array starting with a string is a special value (date, promise…),
/// negative indexes are constants (undefined, null, NaN…).
struct TurboStream<'a> {
    arr: &'a [Value],
}
impl TurboStream<'_> {
    fn decode(&self, i: i64, depth: usize) -> Value {
        if i < 0 || depth > 64 {
            return Value::Null;
        }
        let Some(v) = self.arr.get(i as usize) else { return Value::Null };
        match v {
            Value::Array(a) => {
                if let Some(Value::String(tag)) = a.first() {
                    // A date keeps its value; other special values aren't needed here.
                    return if tag == "D" { a.get(1).cloned().unwrap_or(Value::Null) } else { Value::Null };
                }
                Value::Array(a.iter().map(|x| x.as_i64().map(|n| self.decode(n, depth + 1)).unwrap_or(Value::Null)).collect())
            }
            Value::Object(o) => {
                let mut out = Map::new();
                for (k, x) in o {
                    let key = k.strip_prefix('_').and_then(|n| n.parse::<usize>().ok()).and_then(|n| self.arr.get(n)).and_then(|s| s.as_str());
                    if let (Some(key), Some(n)) = (key, x.as_i64()) {
                        out.insert(key.to_string(), self.decode(n, depth + 1));
                    }
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

/// "2026-12-05T21:59:03.702064Z" → Unix seconds (UTC).
pub(crate) fn parse_time(s: &str) -> u64 {
    let n = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let (y, m, d, hh, mm, ss) = (n(0, 4), n(5, 7), n(8, 10), n(11, 13), n(14, 16), n(17, 19));
    if y < 1970 || !(1..=12).contains(&m) {
        return 0;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    (days * 86400 + hh * 3600 + mm * 60 + ss).max(0) as u64
}

fn unescape(s: &str) -> String {
    let mut out = s.to_string();
    for (a, b) in [("&nbsp;", " "), ("&rsquo;", "’"), ("&lsquo;", "‘"), ("&ldquo;", "“"), ("&rdquo;", "”"), ("&mdash;", "—"), ("&ndash;", "–"), ("&hellip;", "…"), ("&quot;", "\""), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        out = out.replace(a, b);
    }
    out
}

/// One paragraph's HTML as Steam's BBCode (the tags Epic's editor makes).
fn html_to_bb(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&unescape(&rest[..start]).replace('[', "&#91;"));
        let Some(end) = rest[start..].find('>') else { break };
        let tag = &rest[start + 1..start + end];
        rest = &rest[start + end + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let attr = |a: &str| -> Option<String> {
            let k = format!("{a}=\"");
            let i = tag.find(&k)? + k.len();
            Some(unescape(&tag[i..i + tag[i..].find('"')?]))
        };
        let bb = match (name.as_str(), closing) {
            ("strong" | "b", false) => "[b]".to_string(),
            ("strong" | "b", true) => "[/b]".to_string(),
            ("em" | "i", false) => "[i]".to_string(),
            ("em" | "i", true) => "[/i]".to_string(),
            ("u", false) => "[u]".to_string(),
            ("u", true) => "[/u]".to_string(),
            ("s" | "strike", false) => "[strike]".to_string(),
            ("s" | "strike", true) => "[/strike]".to_string(),
            ("h1" | "h2", false) => "[h2]".to_string(),
            ("h1" | "h2", true) => "[/h2]".to_string(),
            ("h3" | "h4", false) => "[h3]".to_string(),
            ("h3" | "h4", true) => "[/h3]".to_string(),
            ("br", _) => "\n".to_string(),
            ("a", false) => attr("href").map(|h| format!("[url={}]", if h.starts_with('/') { format!("{SITE}{h}") } else { h })).unwrap_or_default(),
            ("a", true) => "[/url]".to_string(),
            ("img", _) => attr("src").map(|s| format!("[img]{}[/img]", if s.starts_with('/') { format!("{SITE}{s}") } else { s })).unwrap_or_default(),
            _ => String::new(), // <p> and anything else: the block itself is the paragraph
        };
        out.push_str(&bb);
    }
    out.push_str(&unescape(rest).replace('[', "&#91;"));
    out.trim().to_string()
}

fn blocks_to_bb(blocks: &[Value], out: &mut Vec<String>) {
    for b in blocks {
        match b["type"].as_str().unwrap_or("") {
            "paragraph" | "heading" | "text" => {
                let t = html_to_bb(b["content"].as_str().unwrap_or(""));
                if !t.is_empty() {
                    out.push(if b["type"] == "heading" { format!("[h2]{t}[/h2]") } else { format!("[p]{t}[/p]") });
                }
            }
            "list" => {
                let tag = if b["style"] == "ordered" { "olist" } else { "list" };
                let mut items = Vec::new();
                for item in b["items"].as_array().into_iter().flatten() {
                    let mut inner = Vec::new();
                    blocks_to_bb(item.as_array().map(|a| a.as_slice()).unwrap_or(&[]), &mut inner);
                    let text = inner.join(" ").replace("[p]", "").replace("[/p]", "");
                    items.push(format!("[*]{text}"));
                }
                out.push(format!("[{tag}]{}[/{tag}]", items.join("")));
            }
            "image" => {
                if let Some(key) = b["storageKey"].as_str() {
                    let (w, h) = (b["width"].as_u64().unwrap_or(1024), b["height"].as_u64().unwrap_or(576));
                    out.push(format!("[img]{CDN}/{key}/post-image-block_{w}x{h}.webp[/img]"));
                }
            }
            _ => {}
        }
    }
}

/// A post's full text as BBCode, from its thread page.
fn fetch_body(agent: &ureq::Agent, slug: &str, hash: &str) -> Option<String> {
    let v = get_data(agent, &format!("thread/{slug}/{hash}"))?;
    let mut found: Option<Value> = None;
    fn find(v: &Value, out: &mut Option<Value>) {
        if out.is_some() {
            return;
        }
        match v {
            Value::Object(o) => {
                if let Some(p) = o.get("paginatedPosts").and_then(|p| p.as_array()).and_then(|a| a.first()) {
                    *out = Some(p.clone());
                    return;
                }
                o.values().for_each(|x| find(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| find(x, out)),
            _ => {}
        }
    }
    find(&v, &mut found);
    let mut parts = Vec::new();
    blocks_to_bb(found?["blocks"].as_array().map(|a| a.as_slice()).unwrap_or(&[]), &mut parts);
    Some(parts.join("\n"))
}

fn post_from_thread(t: &Value) -> Option<Value> {
    if t["firstParty"] != json!(true) || t["deleted"] == json!(true) {
        return None;
    }
    let hash = t["hashId"].as_str()?;
    let slug = t["slug"].as_str()?;
    let title = t["title"].as_str()?.trim();
    let image = t["thumbnailImageStorageKey"].as_str().map(|k| format!("{CDN}/{k}/thread-thumbnail_832x468.webp"));
    let lower = title.to_ascii_lowercase();
    // Steam's categories: patch notes, or news.
    let kind = if lower.contains("update notes") || lower.contains("patch notes") || lower.contains("loot pool update") || lower.contains("bug fixes") { "patch" } else { "news" };
    Some(json!({
        "id": hash,
        "slug": slug,
        "title": title,
        "summary": t["fortniteDescription"].as_str().or(t["excerpt"].as_str()).unwrap_or(""),
        "image": image,
        "time": parse_time(t["createdAt"].as_str().unwrap_or("")),
        "url": format!("{SITE}/thread/{slug}/{hash}"),
        "votes": t["reactionsCount"].as_u64().unwrap_or(0),
        "comments": t["replyCount"].as_u64().unwrap_or(0),
        "kind": kind,
        "channel": t["channel"]["name"],
        "author": t["profile"]["displayName"],
    }))
}

/// One page (50, newest first) of a thread list from the site's own API: `(threads, next
/// cursor, more after this)`. `list` is `threads?channelHashId=…` (a channel) or
/// `community-highlights?communityHashId=…` (Epic's own posts across its channels).
fn list_page(agent: &ureq::Agent, list: &str, cursor: Option<&str>) -> Option<(Vec<Value>, Option<String>, bool)> {
    let mut rel = format!("api/community/v1/community-web/{list}&size=50&filterForGeneralAudience=false&locale=en&includes=title,replyCount,channel,thumbnailStorageKey,profile,excerpt,reactions");
    if let Some(c) = cursor {
        rel.push_str("&cursor=");
        rel.push_str(&url_encode(c));
    }
    let buf = fetch(agent, &rel)?;
    let v: Value = serde_json::from_slice(&buf).ok()?;
    let items = v["items"].as_array()?.clone();
    Some((items, v["cursor"].as_str().map(str::to_string), v["hasNext"] == json!(true)))
}

fn url_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Epic's posts among `threads`, merged into `posts` (newer data wins; a known text is kept).
fn merge_posts(posts: &mut Vec<Value>, threads: &[Value]) -> usize {
    let mut added = 0;
    for t in threads {
        let Some(mut p) = post_from_thread(t) else { continue };
        if let Some(old) = posts.iter_mut().find(|x| x["id"] == p["id"]) {
            if let Some(b) = old.get("body").cloned() {
                p["body"] = b;
            }
            *old = p;
        } else {
            posts.push(p);
            added += 1;
        }
    }
    posts.sort_by_key(|x| std::cmp::Reverse(x["time"].as_u64().unwrap_or(0)));
    posts.truncate(KEEP);
    added
}

/// Texts for posts that have none yet (newest first, at most `FETCH_BODIES` per call).
fn fill_bodies(agent: &ureq::Agent, posts: &mut [Value]) {
    // the posts without a text yet (newest first), fetched 6 at a time (a slow line waits on round
    // trips, not bandwidth)
    let todo: Vec<usize> = posts.iter().enumerate().filter(|(_, p)| !p["body"].as_str().is_some_and(|b| !b.is_empty())).map(|(i, _)| i).take(FETCH_BODIES).collect();
    for chunk in todo.chunks(6) {
        let found: Vec<(usize, Option<String>)> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|&i| {
                    let slug = posts[i]["slug"].as_str().unwrap_or("").to_string();
                    let id = posts[i]["id"].as_str().unwrap_or("").to_string();
                    s.spawn(move || (i, fetch_body(agent, &slug, &id)))
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for (i, b) in found {
            if let Some(b) = b {
                posts[i]["body"] = json!(b);
            }
        }
    }
}

const HIGHLIGHTS: &str = "community-highlights?communityHashId=HNsq";

/// The newest posts: the first page of Epic's highlights (Epic's own posts) and of each channel
/// those posts are in (an Epic post that isn't highlighted). Older posts already known are kept;
/// the highlights' paging is kept where earlier "older" calls left it.
fn fetch_fortnite(saved: &Value) -> Option<Value> {
    let agent = agent();
    let mut posts: Vec<Value> = saved["items"].as_array().cloned().unwrap_or_default();
    let mut paging = saved["highlights"].clone();
    let (mut threads, cursor, more) = list_page(&agent, HIGHLIGHTS, None)?;
    if !paging.is_object() {
        paging = json!({ "cursor": cursor, "more": more && cursor.is_some() });
    }
    let mut channels: Vec<String> = Vec::new();
    for t in &threads {
        if let Some(h) = t["channel"]["hashId"].as_str() {
            if !channels.iter().any(|x| x == h) {
                channels.push(h.to_string());
            }
        }
    }
    for h in &channels {
        if let Some((page, _, _)) = list_page(&agent, &format!("threads?channelHashId={}&sortBy=createdAt&sortDirection=desc&filterForPinned=all", url_encode(h)), None) {
            threads.extend(page);
        }
    }
    merge_posts(&mut posts, &threads);
    fill_bodies(&agent, &mut posts);
    Some(json!({ "items": posts, "highlights": paging }))
}

/// Older posts: the next pages of Epic's highlights, until a few new posts are found or the
/// list ends.
fn fetch_older(saved: &Value) -> Value {
    let agent = agent();
    let mut posts: Vec<Value> = saved["items"].as_array().cloned().unwrap_or_default();
    let mut paging = saved["highlights"].clone();
    let mut found = 0;
    for _ in 0..4 {
        if paging["more"] != json!(true) {
            break;
        }
        let Some(cur) = paging["cursor"].as_str().map(str::to_string) else { break };
        let Some((page, next, more)) = list_page(&agent, HIGHLIGHTS, Some(&cur)) else { break };
        paging = json!({ "cursor": next, "more": more && next.is_some() });
        found += merge_posts(&mut posts, &page);
        if found >= 6 {
            break;
        }
    }
    fill_bodies(&agent, &mut posts);
    json!({ "items": posts, "highlights": paging })
}

static NEWS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Per game: (when the last failed fetch was, how many failed in a row), for the wait before the next try.
static FAILED: std::sync::Mutex<Vec<(String, u64, u32)>> = std::sync::Mutex::new(Vec::new());

fn wait_after(failures: u32) -> u64 {
    (60u64 << failures.saturating_sub(1).min(5)).min(1800)
}

fn backing_off(app: &str, now: u64) -> bool {
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(a, at, n)| a == app && now.saturating_sub(*at) < wait_after(*n))
}

fn note_fetch(app: &str, now: u64, ok: bool) {
    let mut f = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    let prev = f.iter().find(|(a, _, _)| a == app).map(|(_, _, n)| *n).unwrap_or(0);
    f.retain(|(a, _, _)| a != app);
    if !ok {
        f.push((app.to_string(), now, prev + 1));
    }
}

/// The game's news, newest first: `{ items: [{ id, title, summary, body (BBCode), image, time,
/// url, votes, comments, kind }], more }`. `older`: also load the next older posts (Steam's feed
/// and reader scrolling past the last one); `more` says whether there are older ones still.
pub fn news(data_dir: &Path, app_name: &str, older: bool) -> Value {
    let _guard = NEWS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = data_dir.join("news");
    let file = dir.join(format!("{app_name}.json"));
    let mut saved: Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({ "items": [], "fetched": 0 }));
    // A list from the old in-game source (no "url") is dropped.
    if let Some(items) = saved["items"].as_array_mut() {
        items.retain(|x| x.get("url").is_some());
    }
    let now = crate::accounts::now();
    let stale = now.saturating_sub(saved["fetched"].as_u64().unwrap_or(0)) > REFRESH_SECS || saved.get("highlights").is_none();
    let mut changed = false;
    // After a failed fetch the next one waits (1, 2, 4 ... 30 minutes): every news.get used to retry at once,
    // each holding the lock up to 80 s, so an offline PC stacked threads for minutes (review 2026-12-15)
    if stale && !backing_off(app_name, now) {
        let fresh = match app_name {
            "Fortnite" => fetch_fortnite(&saved),
            _ => None,
        };
        note_fetch(app_name, now, fresh.is_some());
        if let Some(f) = fresh {
            saved["items"] = f["items"].clone();
            saved["highlights"] = f["highlights"].clone();
            saved["fetched"] = json!(now);
            changed = true;
        }
    }
    if older && app_name == "Fortnite" {
        let f = fetch_older(&saved);
        saved["items"] = f["items"].clone();
        saved["highlights"] = f["highlights"].clone();
        changed = true;
    }
    if changed {
        let _ = std::fs::create_dir_all(&dir);
        let _ = crate::sys::write_atomic(&file, serde_json::to_vec_pretty(&saved).unwrap_or_default());
    }
    let more = saved["highlights"]["more"] == json!(true);
    json!({ "items": saved["items"].clone(), "more": more })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_fetch_waits_before_the_next() {
        assert_eq!([1, 2, 3, 6, 9].map(wait_after), [60, 120, 240, 1800, 1800]);
        note_fetch("TestGame", 1000, false);
        assert!(backing_off("TestGame", 1030));
        assert!(!backing_off("TestGame", 1000 + 61));
        note_fetch("TestGame", 2000, true);
        assert!(!backing_off("TestGame", 2001));
    }

    #[test]
    fn dates() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), 0);
        assert_eq!(parse_time("2026-12-05T21:59:03.702064Z"), 1796507943);
    }

    #[test]
    fn html() {
        assert_eq!(html_to_bb("<p><strong>What&rsquo;s New</strong></p>"), "[b]What’s New[/b]");
        assert_eq!(html_to_bb("<p>See <a href=\"/thread/x/1\">this</a> [now]</p>"), "See [url=https://communities.epicgames.com/thread/x/1]this[/url] &#91;now]");
    }

    #[test]
    fn turbo() {
        let arr: Vec<Value> = serde_json::from_str(r#"[{"_1":2},"a",[3,4],"x",{"_5":6},"b",7]"#).unwrap();
        assert_eq!(TurboStream { arr: &arr }.decode(0, 0), json!({ "a": ["x", { "b": 7 }] }));
    }
}
