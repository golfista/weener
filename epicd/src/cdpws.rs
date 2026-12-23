//! Steam's local debug port as epicd's CDP connection (Linux and the Steam Deck; roadmap "Linux
//! attach", user 2026-12-15: "the debug port like Decky"). Decky turns the port on with
//! `<Steam>/.cef-enable-remote-debugging`; it listens on 127.0.0.1 only.
//!
//! [`connect`] hands back a reader and a writer that speak the pipe transport's format (JSON
//! messages each ending in a NUL byte), so [`crate::cdp::Cdp`] runs on it unchanged: one thread
//! carries the messages between them and the websocket.
//!
//! epicd connects to the **browser** endpoint (`/json/version`), not a page, so the Target domain
//! and flattened sessions work exactly as over the pipe. Its id changes at every Steam start, so
//! it is read again for every connection.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use serde_json::Value;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// How long the carrier thread waits for Chromium before it looks at epicd's own messages again.
const POLL: Duration = Duration::from_millis(2);

/// The browser endpoint's websocket address, when the port is Steam's (its user agent says
/// "Valve Steam Client") and the address stays on this PC's loopback port.
pub fn browser_url(port: u16) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(3))).build().into();
    let text = agent
        .get(format!("http://127.0.0.1:{port}/json/version"))
        .call()
        .map_err(|e| format!("debug port {port}: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("debug port {port}: {e}"))?;
    url_from_version(&text, port)
}

/// `/json/version`'s answer → the browser websocket, checked (pure, unit-tested).
pub fn url_from_version(text: &str, port: u16) -> Result<String, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("debug port {port}: not CDP ({e})"))?;
    let ua = v["User-Agent"].as_str().unwrap_or_default();
    if !ua.contains("Valve Steam Client") {
        return Err(format!("debug port {port} isn't Steam's"));
    }
    let url = v["webSocketDebuggerUrl"].as_str().unwrap_or_default();
    let prefix = format!("ws://127.0.0.1:{port}/devtools/browser/");
    if !url.starts_with(&prefix) || url.len() == prefix.len() {
        return Err(format!("debug port {port}: unexpected browser address"));
    }
    Ok(url.to_string())
}

/// Opens the websocket to `url` (a loopback address) and starts the carrier thread.
pub fn connect_url(url: &str, port: u16) -> Result<(ChanReader, ChanWriter), String> {
    let stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(3)).map_err(|e| format!("debug port {port}: {e}"))?;
    let _ = stream.set_nodelay(true);
    // The UI bundle goes out in one message, and Steam's answers (getTargets, big evaluations) can be large.
    let config = WebSocketConfig::default().max_message_size(Some(256 << 20)).max_frame_size(Some(256 << 20));
    let (ws, _) = tungstenite::client::client_with_config(url, stream, Some(config)).map_err(|e| format!("debug port {port}: websocket: {e}"))?;
    ws.get_ref().set_read_timeout(Some(POLL)).map_err(|e| format!("debug port {port}: {e}"))?;
    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
    let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || carry(ws, out_rx, in_tx));
    Ok((ChanReader { rx: in_rx, chunk: Vec::new(), pos: 0 }, ChanWriter { tx: out_tx, buf: Vec::new() }))
}

/// Connects to Steam's debug port, waiting for it (Steam not started yet, or restarting).
pub fn connect(port: u16) -> (ChanReader, ChanWriter) {
    let mut said = String::new();
    loop {
        match browser_url(port).and_then(|url| connect_url(&url, port)) {
            Ok(c) => return c,
            Err(e) => {
                if e != said {
                    crate::log(&format!("waiting for Steam's debug port: {e}"));
                    said = e;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Moves messages between epicd and Chromium until either side ends. One thread owns the socket
/// (tungstenite isn't shared between threads): it sends what epicd queued, then reads for up to
/// [`POLL`].
fn carry(mut ws: WebSocket<TcpStream>, out: Receiver<Vec<u8>>, inbound: Sender<Vec<u8>>) {
    'run: loop {
        loop {
            match out.try_recv() {
                Ok(m) => {
                    let text = String::from_utf8_lossy(&m).into_owned();
                    if ws.send(Message::text(text)).is_err() {
                        break 'run;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    break 'run;
                }
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => {
                let mut v = t.as_bytes().to_vec();
                v.push(0);
                if inbound.send(v).is_err() {
                    break;
                }
            }
            Ok(Message::Binary(b)) => {
                let mut v = b.to_vec();
                v.push(0);
                if inbound.send(v).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // a pong for a ping read earlier may still be queued
                let _ = ws.flush();
            }
            Err(_) => break,
        }
    }
    crate::log("Steam's debug port closed");
    // dropping `inbound` ends epicd's reader: the connection counts as closed
}

/// epicd's side of the incoming messages, as a byte stream of NUL-ended messages.
pub struct ChanReader {
    rx: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    pos: usize,
}

impl Read for ChanReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.chunk.len() {
            match self.rx.recv() {
                Ok(c) => {
                    self.chunk = c;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.chunk.len() - self.pos);
        buf[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// epicd's side of the outgoing messages: every NUL ends one message.
pub struct ChanWriter {
    tx: Sender<Vec<u8>>,
    buf: Vec<u8>,
}

impl Write for ChanWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        for &b in data {
            if b == 0 {
                let msg = std::mem::take(&mut self.buf);
                self.tx.send(msg).map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            } else {
                self.buf.push(b);
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn version_checks() {
        let ok = r#"{"User-Agent":"Mozilla/5.0 (X11; Linux x86_64) Valve Steam Client","webSocketDebuggerUrl":"ws://127.0.0.1:8080/devtools/browser/abc"}"#;
        assert_eq!(url_from_version(ok, 8080).unwrap(), "ws://127.0.0.1:8080/devtools/browser/abc");
        let chrome = r#"{"User-Agent":"Mozilla/5.0 Chrome/126","webSocketDebuggerUrl":"ws://127.0.0.1:8080/devtools/browser/abc"}"#;
        assert!(url_from_version(chrome, 8080).is_err());
        let elsewhere = r#"{"User-Agent":"Valve Steam Client","webSocketDebuggerUrl":"ws://10.0.0.2:8080/devtools/browser/abc"}"#;
        assert!(url_from_version(elsewhere, 8080).is_err());
        let page = r#"{"User-Agent":"Valve Steam Client","webSocketDebuggerUrl":"ws://127.0.0.1:8080/devtools/page/abc"}"#;
        assert!(url_from_version(page, 8080).is_err());
        assert!(url_from_version("nope", 8080).is_err());
    }

    /// A stand-in Chromium echoes each request back as a reply with its id; Cdp works over it.
    #[test]
    fn cdp_over_websocket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            // an event first, then answers
            ws.send(Message::text(r#"{"method":"Target.targetCreated","params":{}}"#)).unwrap();
            while let Ok(m) = ws.read() {
                let Message::Text(t) = m else { continue };
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                let reply = serde_json::json!({ "id": v["id"], "result": { "echo": v["method"], "size": v["params"]["big"].as_str().map(str::len) } });
                ws.send(Message::text(reply.to_string())).unwrap();
            }
        });
        let (r, w) = connect_url(&format!("ws://127.0.0.1:{port}/devtools/browser/x"), port).unwrap();
        let (cdp, events) = crate::cdp::Cdp::start(r, w);
        let ev = events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(ev["method"], "Target.targetCreated");
        let res = cdp.call("Browser.getVersion", serde_json::json!({}), None).unwrap();
        assert_eq!(res["echo"], "Browser.getVersion");
        let big = "x".repeat(5 << 20);
        let res = cdp.call("Page.addScriptToEvaluateOnNewDocument", serde_json::json!({ "big": big }), Some("s")).unwrap();
        assert_eq!(res["size"], 5 << 20);
        let batch = cdp.call_batch(&[("A.one", serde_json::json!({})), ("A.two", serde_json::json!({}))], "s", Duration::from_secs(5));
        assert_eq!(batch[1].as_ref().unwrap()["echo"], "A.two");
    }
}
