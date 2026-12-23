//! Chrome DevTools Protocol client over the `--remote-debugging-pipe` transport:
//! JSON messages separated by a NUL byte, one pipe each way.
//!
//! With Millennium installed too (CLAUDE.md §1.2, milestone M7), Chromium has one debugging
//! pipe and two clients. The loader then hands epicd a second pair of pipes, the *guest*
//! (Millennium's end), and epicd relays it: the guest's requests get ids from a range of their
//! own so replies go back to the right client, and session messages go to the client that owns
//! the session (see [`Router`]).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

pub struct Cdp {
    /// The pipe to Chromium, or the debug port's carrier (cdpws.rs).
    writer: Mutex<Box<dyn Write + Send>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Value>>>,
    closed: AtomicBool,
    router: Mutex<Router>,
    guest: Mutex<Option<File>>,
}

/// Ids at or above this belong to the guest client (epicd's own ids count up from 1).
const GUEST_ID_BASE: u64 = 1 << 40;

/// Where a message from Chromium goes.
#[derive(Debug, PartialEq)]
pub enum Route {
    /// To epicd only (its replies, its sessions' events).
    Own(Value),
    /// To the guest only, already rewritten to the guest's own id.
    Guest(Value),
    /// To both (browser-wide events, sessions neither client claimed).
    Both(Value),
}

/// Id remapping and session ownership for two clients on one CDP connection. Pure logic, so the
/// routing is unit-tested without pipes.
#[derive(Default)]
pub struct Router {
    next_guest: u64,
    /// wire id -> (guest's own id, method)
    guest_calls: HashMap<u64, (Value, String)>,
    /// own wire id -> method, to learn the sessions epicd attaches.
    own_calls: HashMap<u64, String>,
    guest_sessions: HashSet<String>,
    own_sessions: HashSet<String>,
}

impl Router {
    /// A request from the guest: returns it with a wire id. Messages without an id pass as is.
    pub fn from_guest(&mut self, mut msg: Value) -> Value {
        if let Some(id) = msg.get("id").cloned() {
            let wire = GUEST_ID_BASE + self.next_guest;
            self.next_guest += 1;
            let method = msg["method"].as_str().unwrap_or_default().to_string();
            self.guest_calls.insert(wire, (id, method));
            msg["id"] = json!(wire);
        }
        msg
    }

    /// epicd sent a request with this id.
    pub fn own_call(&mut self, id: u64, method: &str) {
        self.own_calls.insert(id, method.to_string());
    }

    pub fn from_chrome(&mut self, mut msg: Value) -> Route {
        if let Some(id) = msg.get("id").and_then(Value::as_u64) {
            if let Some((guest_id, method)) = self.guest_calls.remove(&id) {
                if method == "Target.attachToTarget" {
                    if let Some(s) = msg["result"]["sessionId"].as_str() {
                        self.guest_sessions.insert(s.to_string());
                    }
                }
                msg["id"] = guest_id;
                return Route::Guest(msg);
            }
            if let Some(method) = self.own_calls.remove(&id) {
                if method == "Target.attachToTarget" {
                    if let Some(s) = msg["result"]["sessionId"].as_str() {
                        self.own_sessions.insert(s.to_string());
                    }
                }
            }
            return Route::Own(msg);
        }
        // Events. Session-scoped ones go to the session's owner; attach/detach events name the
        // session in their params.
        let method = msg["method"].as_str().unwrap_or_default();
        let session = msg["sessionId"].as_str().or_else(|| match method {
            "Target.attachedToTarget" | "Target.detachedFromTarget" => msg["params"]["sessionId"].as_str(),
            _ => None,
        });
        let Some(session) = session.map(str::to_string) else { return Route::Both(msg) };
        let detached = method == "Target.detachedFromTarget" && msg.get("sessionId").is_none();
        let route = if self.guest_sessions.contains(&session) {
            Route::Guest(msg)
        } else if self.own_sessions.contains(&session) {
            Route::Own(msg)
        } else {
            Route::Both(msg)
        };
        if detached {
            self.guest_sessions.remove(&session);
            self.own_sessions.remove(&session);
        }
        route
    }
}

fn write_frame<W: Write + ?Sized>(w: &mut W, msg: &Value) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    bytes.push(0);
    w.write_all(&bytes)?;
    w.flush()
}

impl Cdp {
    /// Starts the reader thread. Events (messages without an `id`) go to the returned receiver.
    pub fn start(read: impl Read + Send + 'static, write: impl Write + Send + 'static) -> (Arc<Cdp>, Receiver<Value>) {
        let cdp = Arc::new(Cdp {
            writer: Mutex::new(Box::new(write)),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            router: Mutex::new(Router::default()),
            guest: Mutex::new(None),
        });
        let (events_tx, events_rx) = mpsc::channel();
        let reader = cdp.clone();
        std::thread::spawn(move || reader.read_loop(read, events_tx));
        (cdp, events_rx)
    }

    /// Relays a second client (Millennium) over this connection: reads its requests from
    /// `read` and writes Chromium's replies and its events to `write`.
    pub fn start_guest(self: &Arc<Self>, read: File, write: File) {
        *self.guest.lock().unwrap_or_else(|e| e.into_inner()) = Some(write);
        let me = self.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::with_capacity(1 << 20, read);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(0, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if buf.last() == Some(&0) {
                    buf.pop();
                }
                let Ok(msg) = serde_json::from_slice::<Value>(&buf) else { continue };
                let msg = me.router.lock().unwrap_or_else(|e| e.into_inner()).from_guest(msg);
                let mut w = me.writer.lock().unwrap_or_else(|e| e.into_inner());
                if write_frame(&mut **w, &msg).is_err() {
                    break;
                }
            }
            crate::log("guest CDP client (Millennium) disconnected");
            *me.guest.lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
    }

    fn to_guest(&self, msg: &Value) {
        let mut g = self.guest.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = g.as_mut() {
            if write_frame(w, msg).is_err() {
                *g = None;
            }
        }
    }

    fn read_loop(&self, read: impl Read, events: Sender<Value>) {
        let mut reader = BufReader::with_capacity(1 << 20, read);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(0, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            if buf.last() == Some(&0) {
                buf.pop();
            }
            let Ok(msg) = serde_json::from_slice::<Value>(&buf) else { continue };
            let own = match self.router.lock().unwrap_or_else(|e| e.into_inner()).from_chrome(msg) {
                Route::Guest(m) => {
                    self.to_guest(&m);
                    continue;
                }
                Route::Both(m) => {
                    self.to_guest(&m);
                    m
                }
                Route::Own(m) => m,
            };
            if let Some(id) = own.get("id").and_then(Value::as_u64) {
                if let Some(tx) = self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) {
                    let _ = tx.send(own);
                }
            } else if events.send(own).is_err() {
                break;
            }
        }
        self.closed.store(true, Ordering::SeqCst);
        // Wake everyone still waiting.
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Sends a raw message (an object with `method`, `params` and optional `sessionId`) and
    /// waits for its reply. The `id` is assigned here.
    pub fn call_raw(&self, mut msg: Value, timeout: Duration) -> Result<Value, String> {
        if self.is_closed() {
            return Err("CDP pipe closed".into());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        msg["id"] = json!(id);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        self.router.lock().unwrap_or_else(|e| e.into_inner()).own_call(id, msg["method"].as_str().unwrap_or_default());
        {
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(e) = write_frame(&mut **w, &msg) {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                return Err(format!("write failed: {e}"));
            }
        }
        let reply = rx.recv_timeout(timeout).map_err(|_| {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            if self.is_closed() { "CDP pipe closed".to_string() } else { format!("timeout waiting for {}", msg["method"]) }
        })?;
        if let Some(err) = reply.get("error") {
            return Err(format!("{} failed: {err}", msg["method"]));
        }
        Ok(reply)
    }

    pub fn call(&self, method: &str, params: Value, session: Option<&str>) -> Result<Value, String> {
        self.call_for(method, params, session, Duration::from_secs(15))
    }

    /// Sends several requests to one session back to back, then collects the answers in order
    /// (one round trip instead of one per request: at Steam's start the UI document runs Steam's
    /// code within ~0.1 s of appearing, and the bundle has to be registered before that).
    pub fn call_batch(&self, calls: &[(&str, Value)], session: &str, timeout: Duration) -> Vec<Result<Value, String>> {
        let mut waits = Vec::new();
        for (method, params) in calls {
            if self.is_closed() {
                waits.push(Err("CDP pipe closed".to_string()));
                continue;
            }
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            let msg = json!({ "id": id, "method": method, "params": params, "sessionId": session });
            let (tx, rx) = mpsc::channel();
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
            self.router.lock().unwrap_or_else(|e| e.into_inner()).own_call(id, method);
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            match write_frame(&mut **w, &msg) {
                Ok(()) => waits.push(Ok((id, rx, method.to_string()))),
                Err(e) => {
                    self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    waits.push(Err(format!("write failed: {e}")));
                }
            }
        }
        let until = std::time::Instant::now() + timeout;
        waits
            .into_iter()
            .map(|w| {
                let (id, rx, method) = w?;
                let left = until.saturating_duration_since(std::time::Instant::now());
                let reply = rx.recv_timeout(left).map_err(|_| {
                    self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                    if self.is_closed() { "CDP pipe closed".to_string() } else { format!("timeout waiting for {method}") }
                })?;
                match reply.get("error") {
                    Some(err) => Err(format!("{method} failed: {err}")),
                    None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
                }
            })
            .collect()
    }

    /// `call` with its own wait for the answer (mouse input in a never-shown page is answered slowly).
    pub fn call_for(&self, method: &str, params: Value, session: Option<&str>, timeout: Duration) -> Result<Value, String> {
        let mut msg = json!({ "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.call_raw(msg, timeout).map(|r| r.get("result").cloned().unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_ids_are_remapped_and_returned() {
        let mut r = Router::default();
        let out = r.from_guest(json!({"id": 1, "method": "Target.getTargets"}));
        let wire = out["id"].as_u64().unwrap();
        assert!(wire >= GUEST_ID_BASE);
        r.own_call(1, "Runtime.evaluate");
        // epicd's id 1 and the guest's id 1 don't collide.
        assert_eq!(r.from_chrome(json!({"id": 1, "result": {}})), Route::Own(json!({"id": 1, "result": {}})));
        assert_eq!(r.from_chrome(json!({"id": wire, "result": {"targetInfos": []}})), Route::Guest(json!({"id": 1, "result": {"targetInfos": []}})));
        // A reply is delivered once.
        assert!(matches!(r.from_chrome(json!({"id": wire, "result": {}})), Route::Own(_)));
    }

    #[test]
    fn sessions_go_to_their_owner() {
        let mut r = Router::default();
        let g = r.from_guest(json!({"id": 7, "method": "Target.attachToTarget", "params": {"targetId": "T", "flatten": true}}));
        r.from_chrome(json!({"id": g["id"], "result": {"sessionId": "GS"}}));
        r.own_call(3, "Target.attachToTarget");
        r.from_chrome(json!({"id": 3, "result": {"sessionId": "OS"}}));

        let ev = |s: &str| json!({"method": "Runtime.consoleAPICalled", "sessionId": s, "params": {}});
        assert!(matches!(r.from_chrome(ev("GS")), Route::Guest(_)));
        assert!(matches!(r.from_chrome(ev("OS")), Route::Own(_)));
        assert!(matches!(r.from_chrome(ev("??")), Route::Both(_)));
        assert!(matches!(r.from_chrome(json!({"method": "Target.targetCreated", "params": {}})), Route::Both(_)));

        // The guest detaching its session doesn't reach epicd (which would re-attach).
        let det = json!({"method": "Target.detachedFromTarget", "params": {"sessionId": "GS"}});
        assert!(matches!(r.from_chrome(det.clone()), Route::Guest(_)));
        assert!(matches!(r.from_chrome(det), Route::Both(_)), "forgotten after detaching");
        assert!(matches!(r.from_chrome(json!({"method": "Target.attachedToTarget", "params": {"sessionId": "OS"}})), Route::Own(_)));
    }

    #[test]
    fn guest_notifications_without_id_pass_unchanged() {
        let mut r = Router::default();
        let m = json!({"method": "Runtime.runIfWaitingForDebugger"});
        assert_eq!(r.from_guest(m.clone()), m);
    }
}
