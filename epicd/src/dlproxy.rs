//! Steam's download speed limit for Epic downloads (user, 2026-12-15: "Steam's download speed limit
//! and 'Allow downloads during gameplay' for Epic downloads").
//!
//! legendary has no bandwidth cap, but it is Python `requests` underneath: its chunk workers use a
//! plain `requests.session()` (legendary/downloader/mp/workers.py), which honours `HTTPS_PROXY`, and
//! the 2026-12-14 bad-network run (tools/badnet.py, history.md) saw a real legendary download's
//! chunks tunnel through such a proxy (`egs-cloudfront-chunks.epicgamescdn.com`). So every
//! install / update / repair that epicd starts goes through this small local proxy, which counts
//! the bytes coming back and paces them with one token bucket shared by all connections:
//!
//! - Listens on 127.0.0.1 only, on a random port, and answers only requests that carry this run's
//!   random secret (the userinfo of the proxy URL legendary gets; never logged): another program
//!   on the PC can't use it.
//! - HTTPS: `CONNECT host:443` tunnels bytes both ways without looking at them (no TLS is opened
//!   here). Plain HTTP (absolute-form `GET http://host/…`, only port 80) is forwarded as one request
//!   per connection. Nothing else is allowed.
//! - Only the downstream direction (Epic → this PC) is paced; the cap is `kbit/s * 125` bytes/s from
//!   Steam's own setting (`download_throttle_rate`, Settings → Downloads → Limit download speed), 0
//!   (also while "Suspend Download Limit" is on) = no pacing. It changes live: the next read obeys it.
//! - Not used (the download runs direct, uncapped) when the user has a proxy of their own that
//!   legendary already uses (HTTPS_PROXY/HTTP_PROXY/ALL_PROXY or Windows' system proxy), when the
//!   dev test proxy of `legendary::test_proxy` is set, or when the proxy can't start.
//! - weener's local-network copies are not paced (Steam's own limit isn't shown or applied for a
//!   local-network transfer: its banner hides when a peer is named).

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;

use crate::log;

/// A byte pacer shared by every connection: `pace(n)` returns once `n` more bytes may pass.
pub struct Limiter {
    /// Bytes per second; 0 = unlimited.
    rate: AtomicU64,
    /// Bumped on every change of rate: sleepers re-check at once.
    epoch: AtomicU64,
    /// When the bytes already promised will have passed.
    next: Mutex<Instant>,
    /// Connections that are carrying data now (a slice is smaller the more there are).
    conns: AtomicUsize,
}

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { rate: AtomicU64::new(0), epoch: AtomicU64::new(0), next: Mutex::new(Instant::now()), conns: AtomicUsize::new(0) }
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Connections open through the proxy now.
    pub fn open(&self) -> usize {
        self.conns.load(Ordering::Relaxed)
    }

    /// Sets the cap in bytes per second (0 = none). True when it changed.
    pub fn set_rate(&self, bps: u64) -> bool {
        if self.rate.swap(bps, Ordering::Relaxed) == bps {
            return false;
        }
        self.epoch.fetch_add(1, Ordering::Relaxed);
        *self.next.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        true
    }

    /// How many bytes to read at a time: small enough that every connection gets a share every
    /// second or so (legendary gives up on a chunk that sends nothing for 10 s).
    pub fn slice(&self) -> usize {
        let rate = self.rate();
        if rate == 0 {
            return 64 * 1024;
        }
        let conns = self.conns.load(Ordering::Relaxed).max(1) as u64;
        (rate / (2 * conns)).clamp(1024, 64 * 1024) as usize
    }

    /// Waits until `n` more bytes may pass: each caller reserves its place in line, so the total
    /// over all connections stays at the rate and nobody starves.
    pub fn pace(&self, n: usize) {
        let rate = self.rate();
        if rate == 0 || n == 0 {
            return;
        }
        let epoch = self.epoch.load(Ordering::Relaxed);
        let start = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let start = if *next > now { *next } else { now };
            *next = start + Duration::from_secs_f64(n as f64 / rate as f64);
            start
        };
        // slept in short steps: a changed or lifted cap is seen within 100 ms
        loop {
            let now = Instant::now();
            if now >= start || self.epoch.load(Ordering::Relaxed) != epoch {
                return;
            }
            std::thread::sleep((start - now).min(Duration::from_millis(100)));
        }
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter::new()
    }
}

/// The one pacer of this run (set from Steam's setting, see `jobs::policy`).
pub fn limiter() -> Arc<Limiter> {
    static L: OnceLock<Arc<Limiter>> = OnceLock::new();
    L.get_or_init(|| Arc::new(Limiter::new())).clone()
}

pub struct Proxy {
    port: u16,
    secret: String,
    limiter: Arc<Limiter>,
    connect_ports: Vec<u16>,
    http_ports: Vec<u16>,
    open: AtomicUsize,
    /// Tunnels and plain requests carried since the start.
    served: AtomicUsize,
}

const MAX_CONNECTIONS: usize = 512;

impl Proxy {
    /// Starts a proxy on 127.0.0.1 (random port). `connect_ports`: where CONNECT may go (443),
    /// `http_ports`: where plain requests may go (80). Tests use other ports.
    pub fn start(limiter: Arc<Limiter>, connect_ports: Vec<u16>, http_ports: Vec<u16>) -> std::io::Result<Arc<Proxy>> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let mut raw = [0u8; 24];
        getrandom::getrandom(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
        let secret: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let p = Arc::new(Proxy { port, secret, limiter, connect_ports, http_ports, open: AtomicUsize::new(0), served: AtomicUsize::new(0) });
        let q = p.clone();
        std::thread::Builder::new().name("dlproxy".into()).spawn(move || {
            for c in listener.incoming().flatten() {
                if q.open.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
                    q.open.fetch_sub(1, Ordering::Relaxed);
                    let mut c = c;
                    let _ = c.write_all(b"HTTP/1.1 503 Busy\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
                    continue;
                }
                let q2 = q.clone();
                let r = std::thread::Builder::new().name("dlproxy-conn".into()).spawn(move || {
                    handle(&q2, c);
                    q2.open.fetch_sub(1, Ordering::Relaxed);
                });
                if r.is_err() {
                    q.open.fetch_sub(1, Ordering::Relaxed);
                }
            }
        })?;
        Ok(p)
    }

    /// What legendary's HTTPS_PROXY / HTTP_PROXY is set to (carries the secret).
    pub fn url(&self) -> String {
        format!("http://w:{}@127.0.0.1:{}", self.secret, self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    fn expected_auth(&self) -> String {
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("w:{}", self.secret)))
    }
}

/// The proxy of this run, started on first use; None when it couldn't start.
fn global() -> Option<Arc<Proxy>> {
    static P: OnceLock<Option<Arc<Proxy>>> = OnceLock::new();
    P.get_or_init(|| match Proxy::start(limiter(), vec![443], vec![80]) {
        Ok(p) => {
            log(&format!("download proxy: listening on 127.0.0.1:{}", p.port()));
            Some(p)
        }
        Err(e) => {
            log(&format!("download proxy: couldn't start ({e}); downloads run without Steam's speed limit"));
            None
        }
    })
    .clone()
}

/// A proxy of the user's own that legendary would use today (environment or Windows' system proxy).
fn user_proxy_in_use() -> bool {
    ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"].iter().any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty())) || system_proxy_enabled()
}

#[cfg(windows)]
fn system_proxy_enabled() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (k, v) = (wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings"), wide("ProxyEnable"));
    let (mut out, mut len): (u32, u32) = (0, 4);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut out as *mut u32 as *mut _, &mut len) };
    r == 0 && out == 1
}
#[cfg(not(windows))]
fn system_proxy_enabled() -> bool {
    false
}

/// The environment for a legendary process that downloads: through weener's pacing proxy, unless
/// there is a reason not to (see the module notes). Empty = run direct.
pub fn env() -> Vec<(&'static str, String)> {
    static NOTED: OnceLock<()> = OnceLock::new();
    if user_proxy_in_use() {
        NOTED.get_or_init(|| log("download proxy: this PC uses a proxy of its own; Steam's download speed limit isn't applied to Epic downloads"));
        return Vec::new();
    }
    let Some(p) = global() else { return Vec::new() };
    let url = p.url();
    // NO_PROXY emptied: nothing the user's environment excludes may skip the tunnel
    vec![("HTTPS_PROXY", url.clone()), ("HTTP_PROXY", url), ("NO_PROXY", String::new())]
}

// ---- connections ---------------------------------------------------------------------------------

struct Head {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
    /// Bytes read after the blank line.
    rest: Vec<u8>,
}

fn read_head(s: &mut TcpStream) -> std::io::Result<Head> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > 16 * 1024 {
            return Err(std::io::Error::other("request head too long"));
        }
        let n = s.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::Error::other("closed"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let (method, target, version) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let headers = lines.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    Ok(Head { method, target, version, headers, rest: buf[end + 4..].to_vec() })
}

fn reply(s: &mut TcpStream, status: &str) {
    let _ = s.write_all(format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes());
}

fn connect_upstream(host: &str, port: u16) -> std::io::Result<TcpStream> {
    let mut last = std::io::Error::other("no address");
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(15)) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn split_host_port(s: &str, default: Option<u16>) -> Option<(String, u16)> {
    // [v6]:port, host:port, or host (with a default port)
    if let Some(rest) = s.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default?,
        };
        return Some((h.to_string(), port));
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Some((h.to_string(), p.parse().ok()?)),
        _ => Some((s.to_string(), default?)),
    }
}

fn handle(p: &Proxy, mut client: TcpStream) {
    let _ = client.set_nodelay(true);
    let _ = client.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(head) = read_head(&mut client) else { return };
    let authed = head.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("proxy-authorization") && *v == p.expected_auth());
    if !authed {
        let _ = client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"weener\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    }
    let _ = client.set_read_timeout(None);
    if head.method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = split_host_port(&head.target, None).filter(|(_, port)| p.connect_ports.contains(port)) else { return reply(&mut client, "403 Forbidden") };
        let Ok(upstream) = connect_upstream(&host, port) else { return reply(&mut client, "502 Bad Gateway") };
        if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
            return;
        }
        tunnel(p, client, upstream, head.rest);
        return;
    }
    // plain HTTP: GET / HEAD http://host[:port]/path
    if !(head.method.eq_ignore_ascii_case("GET") || head.method.eq_ignore_ascii_case("HEAD")) {
        return reply(&mut client, "405 Method Not Allowed");
    }
    let Some(url) = head.target.strip_prefix("http://") else { return reply(&mut client, "400 Bad Request") };
    let (authority, path) = match url.find('/') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, "/"),
    };
    let Some((host, port)) = split_host_port(authority, Some(80)).filter(|(_, port)| p.http_ports.contains(port)) else { return reply(&mut client, "403 Forbidden") };
    let Ok(upstream) = connect_upstream(&host, port) else { return reply(&mut client, "502 Bad Gateway") };
    // the request the server sees: origin-form, one request per connection, no proxy headers
    let mut req = format!("{} {} {}\r\n", head.method, path, if head.version.is_empty() { "HTTP/1.1" } else { &head.version });
    for (k, v) in &head.headers {
        let lk = k.to_ascii_lowercase();
        if lk.starts_with("proxy-") || lk == "connection" || lk == "keep-alive" {
            continue;
        }
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    let mut first = req.into_bytes();
    first.extend_from_slice(&head.rest);
    tunnel(p, client, upstream, first);
}

/// Releases a connection's share of the pacing when it ends.
struct Counted(Arc<Limiter>);
impl Counted {
    fn new(l: &Arc<Limiter>) -> Counted {
        l.conns.fetch_add(1, Ordering::Relaxed);
        Counted(l.clone())
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.conns.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A tunnel whose server says nothing for this long is closed: legendary gives a request up after 10 s
/// (Epic's API after 20) and asks again on a new connection.
const SILENT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });

/// Carries bytes both ways until either side closes. `to_upstream`: what the client already sent.
/// Only what comes back from the server is paced.
fn tunnel(p: &Proxy, client: TcpStream, upstream: TcpStream, to_upstream: Vec<u8>) {
    let _ = upstream.set_nodelay(true);
    // (read in short steps: on Windows a read that waits isn't ended by the other thread's shutdown)
    let (client_done, server_done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    for s in [&upstream, &client] {
        let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = s.set_write_timeout(Some(SILENT * 2));
    }
    let _share = Counted::new(&p.limiter);
    p.served.fetch_add(1, Ordering::Relaxed);
    let (Ok(mut client_r), Ok(mut up_w)) = (client.try_clone(), upstream.try_clone()) else { return };
    let (up_for_shutdown, client_for_shutdown) = (upstream.try_clone(), client.try_clone());
    let waited = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
    let (done, over) = (client_done.clone(), server_done.clone());
    let sender = std::thread::spawn(move || {
        if !to_upstream.is_empty() && up_w.write_all(&to_upstream).is_err() {
            done.store(true, Ordering::SeqCst);
            return;
        }
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match client_r.read(&mut buf) {
                Err(e) if waited(&e) && !over.load(Ordering::SeqCst) => {}
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if up_w.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        // legendary closed it (it has what it wanted, or gave up on a silent server): so is the other side.
        // Closing only the sending half left the tunnel open for ever when the server never answered (45
        // of them in a download that stood still, 2027-01-01).
        done.store(true, Ordering::SeqCst);
        let _ = up_w.shutdown(Shutdown::Both);
    });
    let (mut up_r, mut client_w) = (upstream, client);
    let mut buf = vec![0u8; 64 * 1024];
    let mut heard = Instant::now();
    loop {
        let want = p.limiter.slice().min(buf.len());
        match up_r.read(&mut buf[..want]) {
            Err(e) if waited(&e) && !client_done.load(Ordering::SeqCst) && heard.elapsed() < SILENT => {}
            Ok(0) | Err(_) => break,
            Ok(n) => {
                heard = Instant::now();
                p.limiter.pace(n);
                if client_w.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    server_done.store(true, Ordering::SeqCst);
    let _ = client_w.shutdown(Shutdown::Both);
    if let Ok(u) = &up_for_shutdown {
        let _ = u.shutdown(Shutdown::Both);
    }
    if let Ok(c) = &client_for_shutdown {
        let _ = c.shutdown(Shutdown::Both);
    }
    let _ = sender.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that sends `n` bytes to whoever connects and then closes.
    fn bytes_server(n: usize) -> u16 {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let mut c = c;
                std::thread::spawn(move || {
                    let mut b = [0u8; 1024];
                    // CONNECT tunnels carry nothing from the client here; plain requests send their head first
                    let _ = c.set_read_timeout(Some(Duration::from_millis(50)));
                    let _ = c.read(&mut b);
                    let data = vec![7u8; n];
                    let _ = c.write_all(&data);
                });
            }
        });
        port
    }

    fn proxy_for(port: u16, rate: u64) -> (Arc<Proxy>, Arc<Limiter>) {
        let l = Arc::new(Limiter::new());
        l.set_rate(rate);
        (Proxy::start(l.clone(), vec![port], vec![port]).unwrap(), l)
    }

    fn auth_line(p: &Proxy) -> String {
        format!("Proxy-Authorization: {}\r\n", p.expected_auth())
    }

    /// Reads a CONNECT through the proxy and counts what comes back; returns (bytes, seconds).
    fn download(p: &Proxy, up_port: u16) -> (usize, f64) {
        let mut c = TcpStream::connect(("127.0.0.1", p.port())).unwrap();
        c.write_all(format!("CONNECT 127.0.0.1:{up_port} HTTP/1.1\r\nHost: 127.0.0.1:{up_port}\r\n{}\r\n", auth_line(p)).as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(c.read(&mut b).unwrap(), 1);
            head.push(b[0]);
        }
        assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&head));
        let t = Instant::now();
        let mut total = 0;
        let mut buf = vec![0u8; 8192];
        loop {
            match c.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
        (total, t.elapsed().as_secs_f64())
    }

    #[test]
    fn pacing_keeps_to_the_rate_and_lifts_at_once() {
        let l = Limiter::new();
        // unlimited: no waiting at all
        let t = Instant::now();
        for _ in 0..100 {
            l.pace(1_000_000);
        }
        assert!(t.elapsed() < Duration::from_millis(100));
        // 1 MB/s: 400 KB take about 0.4 s
        l.set_rate(1_000_000);
        let t = Instant::now();
        for _ in 0..40 {
            l.pace(10_000);
        }
        let s = t.elapsed().as_secs_f64();
        assert!((0.3..0.8).contains(&s), "took {s}");
        // lifting the cap frees a sleeper within its 100 ms step
        l.set_rate(10_000);
        l.pace(10_000);
        let l = Arc::new(l);
        let l2 = l.clone();
        let t = Instant::now();
        let h = std::thread::spawn(move || l2.pace(100_000)); // queued behind ~10 s of promised bytes
        std::thread::sleep(Duration::from_millis(100));
        l.set_rate(0);
        h.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    #[test]
    fn slices_shrink_with_more_connections() {
        let l = Arc::new(Limiter::new());
        assert_eq!(l.slice(), 64 * 1024);
        l.set_rate(100_000);
        let one = l.slice();
        let _a = Counted::new(&l);
        let _b = Counted::new(&l);
        let _c = Counted::new(&l);
        let _d = Counted::new(&l);
        assert!(l.slice() < one);
        l.set_rate(1_000);
        assert_eq!(l.slice(), 1024);
    }

    #[test]
    fn a_tunnel_is_paced_to_the_cap_and_uncapped_without_one() {
        let up = bytes_server(300_000);
        // 600 KB/s: 300 KB take about 0.5 s
        let (p, l) = proxy_for(up, 600_000);
        let (n, s) = download(&p, up);
        assert_eq!(n, 300_000);
        assert!((0.35..1.5).contains(&s), "took {s} s");
        // the cap lifted: much faster
        l.set_rate(0);
        let (n, s) = download(&p, up);
        assert_eq!(n, 300_000);
        assert!(s < 0.3, "took {s} s");
    }

    /// A server that takes connections and never says anything; counts how many it still holds open.
    fn silent_server() -> (u16, Arc<AtomicUsize>) {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let open = Arc::new(AtomicUsize::new(0));
        let o = open.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let o = o.clone();
                o.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut b = [0u8; 64];
                    while c.read(&mut b).is_ok_and(|n| n > 0) {}
                    o.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        (port, open)
    }

    fn connected(p: &Proxy, up: u16) -> TcpStream {
        let mut c = TcpStream::connect(("127.0.0.1", p.port())).unwrap();
        c.write_all(format!("CONNECT 127.0.0.1:{up} HTTP/1.1\r\n{}\r\n", auth_line(p)).as_bytes()).unwrap();
        let (mut head, mut b) = (Vec::new(), [0u8; 1]);
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(c.read(&mut b).unwrap(), 1);
            head.push(b[0]);
        }
        c
    }

    #[test]
    fn nothing_stays_open_after_either_side_is_done() {
        let (up, open) = silent_server();
        let (p, l) = proxy_for(up, 0);
        let soon = |what: &str, done: &dyn Fn() -> bool, within: Duration| {
            let t = Instant::now();
            while !done() {
                assert!(t.elapsed() < within, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // the client gives up: the server's side closes at once, not after its silence
        let c = connected(&p, up);
        soon("connected", &|| open.load(Ordering::SeqCst) == 1 && l.open() == 1, Duration::from_secs(1));
        drop(c);
        soon("closed with the client", &|| open.load(Ordering::SeqCst) == 0 && l.open() == 0, Duration::from_millis(600));
        // the server goes silent: the client is told after SILENT
        let mut c = connected(&p, up);
        let t = Instant::now();
        assert!(matches!(c.read(&mut [0u8; 8]), Ok(0) | Err(_)));
        assert!(t.elapsed() >= SILENT - Duration::from_millis(100) && t.elapsed() < SILENT * 3, "{:?}", t.elapsed());
        soon("closed after the silence", &|| open.load(Ordering::SeqCst) == 0 && l.open() == 0, Duration::from_secs(1));
    }

    #[test]
    fn the_cap_is_shared_by_all_connections() {
        let up = bytes_server(200_000);
        let (p, _l) = proxy_for(up, 800_000);
        let t = Instant::now();
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let p = p.clone();
                std::thread::spawn(move || download(&p, up).0)
            })
            .collect();
        let total: usize = hs.into_iter().map(|h| h.join().unwrap()).sum();
        let s = t.elapsed().as_secs_f64();
        assert_eq!(total, 800_000);
        // 800 KB at 800 KB/s in total, not per connection
        assert!((0.7..2.0).contains(&s), "took {s} s");
    }

    #[test]
    fn requests_without_the_secret_or_for_other_ports_are_refused() {
        let up = bytes_server(10);
        let (p, _l) = proxy_for(up, 0);
        let ask = |req: String| -> String {
            let mut c = TcpStream::connect(("127.0.0.1", p.port())).unwrap();
            c.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            let mut b = [0u8; 256];
            while let Ok(n) = c.read(&mut b) {
                if n == 0 {
                    break;
                }
                out.push_str(&String::from_utf8_lossy(&b[..n]));
                if out.contains("\r\n\r\n") {
                    break;
                }
            }
            out
        };
        assert!(ask(format!("CONNECT 127.0.0.1:{up} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 407"));
        assert!(ask(format!("CONNECT 127.0.0.1:{up} HTTP/1.1\r\nProxy-Authorization: Basic d2Vha2xvbmc=\r\n\r\n")).starts_with("HTTP/1.1 407"));
        // a port that isn't allowed (the secret is right)
        let other = up.wrapping_add(1);
        assert!(ask(format!("CONNECT 127.0.0.1:{other} HTTP/1.1\r\n{}\r\n", auth_line(&p))).starts_with("HTTP/1.1 403"));
        assert!(ask(format!("POST http://127.0.0.1:{up}/ HTTP/1.1\r\n{}\r\n", auth_line(&p))).starts_with("HTTP/1.1 405"));
        assert!(ask(format!("GET /relative HTTP/1.1\r\n{}\r\n", auth_line(&p))).starts_with("HTTP/1.1 400"));
        // the URL legendary gets carries the secret in the form requests turns into this header
        assert!(p.url().starts_with("http://w:") && p.url().ends_with(&format!("@127.0.0.1:{}", p.port())));
    }

    #[test]
    fn plain_http_is_forwarded_in_origin_form() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let up = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut b = [0u8; 2048];
                let n = c.read(&mut b).unwrap_or(0);
                *seen2.lock().unwrap() = String::from_utf8_lossy(&b[..n]).into_owned();
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi");
            }
        });
        let (p, _l) = proxy_for(up, 0);
        let mut c = TcpStream::connect(("127.0.0.1", p.port())).unwrap();
        c.write_all(format!("GET http://127.0.0.1:{up}/a/b?c=1 HTTP/1.1\r\nHost: 127.0.0.1:{up}\r\n{}Proxy-Connection: keep-alive\r\n\r\n", auth_line(&p)).as_bytes()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK") && out.ends_with("hi"), "{out}");
        let req = seen.lock().unwrap().clone();
        assert!(req.starts_with("GET /a/b?c=1 HTTP/1.1\r\n"), "{req}");
        assert!(req.to_ascii_lowercase().contains("connection: close"));
        assert!(!req.to_ascii_lowercase().contains("proxy-"), "{req}");
        assert!(!req.contains(&p.secret));
    }

    /// The real legendary honours HTTPS_PROXY: run by hand (it asks Epic's sign-in service one question with a
    /// made-up code, no account involved): `cargo test -p epicd legendary_goes_through_the_proxy -- --ignored`.
    #[test]
    #[ignore]
    fn legendary_goes_through_the_proxy() {
        let exe = std::env::var("WEENER_LEGENDARY").unwrap_or_else(|_| r"C:\Program Files (x86)\Steam\weener\legendary\legendary.exe".into());
        if !std::path::Path::new(&exe).exists() {
            return;
        }
        let cfg = std::env::temp_dir().join(format!("weener-dlproxy-legendary-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&cfg);
        // the real ports: 443 is what legendary asks for
        let l = Arc::new(Limiter::new());
        let p = Proxy::start(l, vec![443], vec![80]).unwrap();
        let out = std::process::Command::new(&exe)
            .args(["--api-timeout", "20", "-y", "auth", "--token", "weener-proxy-test-not-a-real-code"])
            .env("LEGENDARY_CONFIG_PATH", &cfg)
            .env("HTTPS_PROXY", p.url())
            .env("HTTP_PROXY", p.url())
            .env("NO_PROXY", "")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        let _ = std::fs::remove_dir_all(&cfg);
        assert!(p.served.load(Ordering::Relaxed) >= 1, "legendary didn't use the proxy: {text}");
    }

    /// By hand, real downloads: turns with and without the proxy, each going on where the last stopped.
    /// WEENER_CFG = an account's legendary folder, WEENER_APP = a game not installed, WEENER_TO = a folder
    /// to fill (removed by hand), WEENER_SECS = length of a turn. Prints MB per second of each turn.
    #[test]
    #[ignore]
    fn real_speed_with_and_without() {
        use std::io::BufRead;
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
        let exe = r"C:\Program Files (x86)\Steam\weener\legendary\legendary.exe";
        let secs: u64 = env("WEENER_SECS").parse().unwrap();
        let p = Proxy::start(Arc::new(Limiter::new()), vec![443], vec![80]).unwrap();
        for turn in 0..4 {
            let proxied = turn % 2 == 1;
            let mut cmd = std::process::Command::new(exe);
            cmd.args(["-y", "install", &env("WEENER_APP"), "--no-install", "--skip-dlcs", "--skip-sdl", "--base-path", &env("WEENER_TO")]);
            cmd.env("LEGENDARY_CONFIG_PATH", env("WEENER_CFG")).env("PYTHONUNBUFFERED", "1").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
            if proxied {
                cmd.env("HTTPS_PROXY", p.url()).env("HTTP_PROXY", p.url()).env("NO_PROXY", "");
            }
            let mut child = cmd.spawn().unwrap();
            let (pid, err) = (child.id(), child.stderr.take().unwrap());
            let (mut first, mut last, mut per_sec, mut odd) = (None, 0.0, Vec::new(), 0);
            for line in std::io::BufReader::new(err).split(10).map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).into_owned();
                if line.contains("WARN") || line.contains("ERROR") {
                    odd += 1;
                }
                let Some(mib) = line.split("Downloaded: ").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse::<f64>().ok()) else { continue };
                let t = *first.get_or_insert_with(Instant::now);
                per_sec.push((mib - last).round() as i64);
                last = mib;
                if t.elapsed() > Duration::from_secs(secs) {
                    crate::sys::kill_tree(pid);
                }
            }
            let _ = child.wait();
            let slow = per_sec.iter().skip(2).filter(|n| **n < 5).count();
            println!("{}: {last:.0} MiB, seconds under 5 MiB: {slow} of {}, warnings {odd}, open now {}: {per_sec:?}", if proxied { "proxy " } else { "direct" }, per_sec.len(), p.limiter.open());
        }
    }

    #[test]
    fn host_and_port_are_split() {
        assert_eq!(split_host_port("example.com:443", None), Some(("example.com".into(), 443)));
        assert_eq!(split_host_port("example.com", Some(80)), Some(("example.com".into(), 80)));
        assert_eq!(split_host_port("example.com", None), None);
        assert_eq!(split_host_port("[::1]:443", None), Some(("::1".into(), 443)));
        assert_eq!(split_host_port("[::1]", Some(80)), Some(("::1".into(), 80)));
        assert_eq!(split_host_port("example.com:xx", None), None);
    }
}
