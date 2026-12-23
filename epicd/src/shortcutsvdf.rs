//! Steam's binary shortcuts.vdf (userdata\<acct>\config\shortcuts.vdf): read and write it exactly,
//! for preset shortcut ids (CLAUDE.md §10). Format: 0x00 = nested map, 0x01 = string, 0x02 = int32
//! (LE), 0x08 = end of map; keys and strings are NUL-terminated.

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Map(Vec<(String, Node)>),
    Str(Vec<u8>),
    Int(u32),
}

fn cstr(b: &[u8], i: &mut usize) -> Result<Vec<u8>, String> {
    let start = *i;
    while *i < b.len() && b[*i] != 0 {
        *i += 1;
    }
    if *i >= b.len() {
        return Err("unterminated string".into());
    }
    let s = b[start..*i].to_vec();
    *i += 1;
    Ok(s)
}

fn map(b: &[u8], i: &mut usize) -> Result<Vec<(String, Node)>, String> {
    let mut out = Vec::new();
    loop {
        let t = *b.get(*i).ok_or("truncated")?;
        *i += 1;
        if t == 0x08 {
            return Ok(out);
        }
        let key = String::from_utf8_lossy(&cstr(b, i)?).into_owned();
        let v = match t {
            0x00 => Node::Map(map(b, i)?),
            0x01 => Node::Str(cstr(b, i)?),
            0x02 => {
                let v = b.get(*i..*i + 4).ok_or("truncated int")?;
                *i += 4;
                Node::Int(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
            }
            t => return Err(format!("unknown type {t:#x}")),
        };
        out.push((key, v));
    }
}

/// The whole file: a top-level map ("shortcuts" → { "0" → {...}, … }).
pub fn parse(b: &[u8]) -> Result<Vec<(String, Node)>, String> {
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let t = b[i];
        i += 1;
        if t == 0x08 {
            break;
        }
        if t != 0x00 {
            return Err(format!("unexpected top-level type {t:#x}"));
        }
        let key = String::from_utf8_lossy(&cstr(b, &mut i)?).into_owned();
        out.push((key, Node::Map(map(b, &mut i)?)));
    }
    Ok(out)
}

fn write_map(m: &[(String, Node)], out: &mut Vec<u8>) {
    for (k, v) in m {
        match v {
            Node::Map(c) => {
                out.push(0x00);
                out.extend_from_slice(k.as_bytes());
                out.push(0);
                write_map(c, out);
            }
            Node::Str(s) => {
                out.push(0x01);
                out.extend_from_slice(k.as_bytes());
                out.push(0);
                out.extend_from_slice(s);
                out.push(0);
            }
            Node::Int(n) => {
                out.push(0x02);
                out.extend_from_slice(k.as_bytes());
                out.push(0);
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
    out.push(0x08);
}

pub fn write(top: &[(String, Node)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_map(top, &mut out);
    out
}

/// Every shortcut entry: (appid, name, exe).
pub fn entries(top: &[(String, Node)]) -> Vec<(u32, String, String)> {
    let mut v = Vec::new();
    for (_, n) in top {
        if let Node::Map(list) = n {
            for (_, e) in list {
                if let Node::Map(f) = e {
                    let get = |k: &str| f.iter().find(|(x, _)| x.eq_ignore_ascii_case(k)).map(|(_, v)| v);
                    let id = match get("appid") { Some(Node::Int(n)) => *n, _ => 0 };
                    let s = |k: &str| match get(k) { Some(Node::Str(s)) => String::from_utf8_lossy(s).into_owned(), _ => String::new() };
                    v.push((id, s("AppName"), s("Exe")));
                }
            }
        }
    }
    v
}

/// A shortcut's list icon path ("icon"), by app id; None when there's no such shortcut.
pub fn icon_of(top: &[(String, Node)], appid: u32) -> Option<String> {
    for (_, n) in top {
        if let Node::Map(list) = n {
            for (_, e) in list {
                if let Node::Map(f) = e {
                    let get = |k: &str| f.iter().find(|(x, _)| x.eq_ignore_ascii_case(k)).map(|(_, v)| v);
                    if !matches!(get("appid"), Some(Node::Int(n)) if *n == appid) {
                        continue;
                    }
                    return Some(match get("icon") { Some(Node::Str(s)) => String::from_utf8_lossy(s).into_owned(), _ => String::new() });
                }
            }
        }
    }
    None
}

/// weener's own shortcuts in one Steam account's shortcuts.vdf: (AppName, appid), read from what
/// each shortcut launches (Exe ends in epicd.exe, LaunchOptions "launch <AppName>"). Every Steam
/// account has its own shortcuts and ids; weener's data\shortcuts.json is shared by all of them, so
/// planning shared ids from it skipped every account but one (second-PC tester, 2026-12-10).
pub fn weener_games(top: &[(String, Node)]) -> Vec<(String, u32)> {
    let mut v = Vec::new();
    for (_, n) in top {
        if let Node::Map(list) = n {
            for (_, e) in list {
                if let Node::Map(f) = e {
                    let get = |k: &str| f.iter().find(|(x, _)| x.eq_ignore_ascii_case(k)).map(|(_, v)| v);
                    let s = |k: &str| match get(k) { Some(Node::Str(s)) => String::from_utf8_lossy(s).into_owned(), _ => String::new() };
                    let id = match get("appid") { Some(Node::Int(n)) => *n, _ => continue };
                    let exe = s("Exe").trim_matches('"').to_ascii_lowercase();
                    if !(exe.ends_with("\\epicd.exe") || exe.ends_with("/epicd.exe") || exe == "epicd.exe" || exe.ends_with("/epicd")) {
                        continue;
                    }
                    let opts = s("LaunchOptions");
                    let mut words = opts.split_whitespace();
                    if words.next() != Some("launch") {
                        continue;
                    }
                    if let Some(app) = words.next().map(|a| a.trim_matches('"')).filter(|a| !a.is_empty()) {
                        v.push((app.to_string(), id));
                    }
                }
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut b = Vec::new();
        b.extend_from_slice(b"\x00shortcuts\x00\x000\x00\x02appid\x00");
        b.extend_from_slice(&0x8123_4567u32.to_le_bytes());
        b.extend_from_slice(b"\x01AppName\x00Fortnite\x00\x01Exe\x00\"C:/x.exe\"\x00\x00tags\x00\x08\x08\x08\x08");
        let t = parse(&b).unwrap();
        assert_eq!(write(&t), b);
        assert_eq!(entries(&t), vec![(0x8123_4567, "Fortnite".to_string(), "\"C:/x.exe\"".to_string())]);
        assert!(weener_games(&t).is_empty());
    }

    #[test]
    fn weener_games_from_what_they_launch() {
        let mut b = Vec::new();
        b.extend_from_slice(b"\x00shortcuts\x00");
        b.extend_from_slice(b"\x000\x00\x02appid\x00");
        b.extend_from_slice(&3787037956u32.to_le_bytes());
        b.extend_from_slice(b"\x01AppName\x00Fortnite\x00\x01Exe\x00\"c:\\program files (x86)\\steam\\weener\\epicd.exe\"\x00\x01LaunchOptions\x00launch Fortnite\x00\x08");
        b.extend_from_slice(b"\x001\x00\x02appid\x00");
        b.extend_from_slice(&2222222222u32.to_le_bytes());
        b.extend_from_slice(b"\x01AppName\x00Some emulator\x00\x01Exe\x00\"C:/emu.exe\"\x00\x01LaunchOptions\x00launch thing\x00\x08");
        b.extend_from_slice(b"\x08\x08");
        let t = parse(&b).unwrap();
        assert_eq!(weener_games(&t), vec![("Fortnite".to_string(), 3787037956)]);
    }

    /// Round trip on a copy of a real file: WEENER_VDF_SAMPLE=<path> cargo test real_file
    #[test]
    fn real_file() {
        let Ok(p) = std::env::var("WEENER_VDF_SAMPLE") else { return };
        let b = std::fs::read(p).unwrap();
        let t = parse(&b).unwrap();
        assert_eq!(write(&t), b, "re-written file differs");
        assert!(!entries(&t).is_empty());
    }
}
