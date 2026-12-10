//! Stand-in for Steam's browser process (Chromium with `--remote-debugging-pipe`): answers CDP
//! on the handles in `--remote-debugging-io-pipes`, writes to Millennium's loopback handles, and
//! records what it saw in `webhelper-seen.txt` next to the test's steam.exe.

#[cfg(windows)]
fn main() {
    use serde_json::{Value, json};
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::io::FromRawHandle;

    let line: Vec<String> = std::env::args().collect();
    let joined = line.join(" ");
    let dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let mut seen = File::create(dir.join("webhelper-seen.txt")).unwrap();
    let _ = writeln!(seen, "args: {joined}");
    let pair = |key: &str| -> Option<(usize, usize)> {
        let v = line.iter().find_map(|a| a.strip_prefix(key))?;
        let (a, b) = v.split_once(',')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    let Some((r, w)) = pair("--remote-debugging-io-pipes=") else {
        let _ = writeln!(seen, "no debugging pipe");
        return;
    };
    if let Some((_lr, lw)) = pair("--millennium-loopback-ipc-handles=") {
        let mut lb = unsafe { File::from_raw_handle(lw as _) };
        let ok = lb.write_all(b"loopback-ok\0").is_ok();
        let _ = writeln!(seen, "loopback write: {ok}");
    }
    let read = unsafe { File::from_raw_handle(r as _) };
    let mut write = unsafe { File::from_raw_handle(w as _) };
    let send = |m: Value, write: &mut File| {
        let mut b = serde_json::to_vec(&m).unwrap();
        b.push(0);
        let _ = write.write_all(&b);
    };
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    let mut sessions = 0;
    loop {
        buf.clear();
        match reader.read_until(0, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        buf.pop();
        let Ok(msg) = serde_json::from_slice::<Value>(&buf) else { continue };
        let id = msg["id"].clone();
        let method = msg["method"].as_str().unwrap_or_default().to_string();
        let _ = writeln!(seen, "got id={id} method={method} session={}", msg["sessionId"]);
        let result = match method.as_str() {
            "Target.getTargets" => json!({ "marker": "from-webhelper", "targetInfos": [{ "targetId": "SJC", "title": "SharedJSContext", "type": "page", "url": "https://steamloopback.host/" }] }),
            "Target.attachToTarget" => {
                // The test's fake Millennium attaches with a "guest" marker in its params.
                let s = if msg["params"]["guest"] == json!(true) {
                    "GUEST-SESSION".to_string()
                } else {
                    sessions += 1;
                    format!("OWN-SESSION-{sessions}")
                };
                json!({ "sessionId": s })
            }
            "Runtime.evaluate" => json!({ "result": { "type": "string", "value": "ok" } }),
            _ => json!({ "marker": "from-webhelper" }),
        };
        let session = result["sessionId"].as_str().map(str::to_string);
        send(json!({ "id": id, "result": result }), &mut write);
        // An event on each new session, after it exists (as Chromium does): each must reach only
        // the client that attached it.
        if let Some(s) = session {
            let tag = if s == "GUEST-SESSION" { "for-guest" } else { "for-epicd" };
            send(json!({ "method": "Runtime.consoleAPICalled", "sessionId": s, "params": { "tag": tag } }), &mut write);
        }
        let _ = seen.flush();
    }
}

#[cfg(not(windows))]
fn main() {}
