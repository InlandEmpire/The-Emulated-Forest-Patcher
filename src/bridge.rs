//! The bridge: while the game runs, the launcher listens on [`crate::rules::BRIDGE_HOST`] port 80 (a loopback
//! address: only programs on this PC can reach it), where the patched game sends its web requests. Each request is
//! checked and forwarded to the Deermuda server over the pinned TLS connection ([`crate::tls`]); the game can only
//! speak plain HTTP, so this is what keeps its login off the network in readable form.
//!
//! What it forwards: only the game's own requests, GET or HEAD under `/TheEndlessForest/`, without a body. When the
//! request names the logged-in account, its `pass=` value is replaced with the session token, so the game never
//! needs the password (its saved login holds a placeholder). Requests that look like they come from a web browser
//! (an `Origin`, `Referer` or `Sec-Fetch-*` header, or a `Host` other than the bridge) are refused, so a web page
//! can't use the bridge.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::rules::{Server, BRIDGE_HOST};
use crate::session::Login;
use crate::tls;

/// Where the bridge listens.
pub fn bridge_addr() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 77], 80))
}

const MAX_HEAD: usize = 16 * 1024;
const MAX_ANSWER: usize = 1024 * 1024;
/// A game connection that sends nothing for this long is closed.
const IDLE: Duration = Duration::from_secs(120);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(20);
/// Game connections at once (the game uses one or two).
const MAX_CONNECTIONS: u64 = 16;

pub type Log = Arc<dyn Fn(String) + Send + Sync>;

/// What the bridge forwards to.
#[derive(Clone)]
pub struct Upstream {
    pub server: Server,
    /// The trusted key's fingerprint.
    pub pin: String,
    /// The launcher's login: its token replaces the password in requests for this account.
    pub login: Option<Login>,
}

/// A running bridge; stops when dropped or with [`Bridge::stop`].
pub struct Bridge {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub addr: SocketAddr,
    /// Requests forwarded so far.
    pub forwarded: Arc<AtomicU64>,
}

impl Bridge {
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Start listening on `addr` (normally [`bridge_addr`]).
pub fn start(addr: SocketAddr, up: Upstream, log: Log) -> std::io::Result<Bridge> {
    let listener = TcpListener::bind(addr).map_err(|e| {
        let why = if e.kind() == std::io::ErrorKind::AddrInUse { "another program already uses it" } else { "see the error" };
        std::io::Error::new(e.kind(), format!("can't listen on {addr} for the game ({why}): {e}"))
    })?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let stop = Arc::new(AtomicBool::new(false));
    let forwarded = Arc::new(AtomicU64::new(0));
    let open = Arc::new(AtomicU64::new(0));
    let (s, f) = (stop.clone(), forwarded.clone());
    let up = Arc::new(up);
    let thread = std::thread::spawn(move || {
        while !s.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((sock, peer)) => {
                    if !peer.ip().is_loopback() || open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                        continue;
                    }
                    open.fetch_add(1, Ordering::SeqCst);
                    let (up, log, f, open, s) = (up.clone(), log.clone(), f.clone(), open.clone(), s.clone());
                    std::thread::spawn(move || {
                        let _ = sock.set_nonblocking(false);
                        game_connection(sock, &up, &log, &f, &s);
                        open.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    Ok(Bridge { stop, thread: Some(thread), addr, forwarded })
}

/// A request from the game, as the bridge understands it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRequest {
    pub method: String,
    pub target: String,
    pub keep_alive: bool,
    /// Headers passed on (User-Agent, Cache-Control, Pragma, If-Modified-Since, If-None-Match).
    pub pass_on: Vec<(String, String)>,
}

/// Parse and check one request head (without the final blank line). Err: the status line to answer with.
pub fn check_request(head: &str) -> Result<GameRequest, &'static str> {
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let (method, target, version) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if parts.next().is_some() || !version.starts_with("HTTP/1.") {
        return Err("400 Bad Request");
    }
    if method != "GET" && method != "HEAD" {
        return Err("405 Method Not Allowed");
    }
    let lower = target.to_ascii_lowercase();
    if !lower.starts_with("/theendlessforest/") || lower.contains("/../") || lower.contains("/./") || target.bytes().any(|b| b <= b' ' || b >= 0x7f) {
        return Err("404 Not Found");
    }
    let mut keep_alive = version == "HTTP/1.1";
    let mut pass_on = Vec::new();
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { return Err("400 Bad Request") };
        let (k, v) = (k.trim(), v.trim());
        if v.bytes().any(|b| b < b' ' && b != b'\t') {
            return Err("400 Bad Request");
        }
        let kl = k.to_ascii_lowercase();
        match kl.as_str() {
            // a web page in a browser: never forwarded
            "origin" | "referer" => return Err("403 Forbidden"),
            _ if kl.starts_with("sec-fetch-") => return Err("403 Forbidden"),
            "host" => {
                let h = v.to_ascii_lowercase();
                if h != BRIDGE_HOST && h != format!("{BRIDGE_HOST}:80") {
                    return Err("403 Forbidden");
                }
            }
            "content-length" if v != "0" => return Err("400 Bad Request"),
            "transfer-encoding" => return Err("400 Bad Request"),
            "connection" => keep_alive = v.eq_ignore_ascii_case("keep-alive") || (keep_alive && !v.eq_ignore_ascii_case("close")),
            "user-agent" | "cache-control" | "pragma" | "if-modified-since" | "if-none-match" => pass_on.push((k.to_string(), v.to_string())),
            _ => {}
        }
    }
    Ok(GameRequest { method: method.to_string(), target: target.to_string(), keep_alive, pass_on })
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Form-decoded bytes (`+` = space, `%xx`); None for a broken escape.
fn form_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                out.push(hex(*b.get(i + 1)?)? << 4 | hex(*b.get(i + 2)?)?);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    Some(out)
}

/// The target with the `pass=` value replaced by `login`'s token, when the request's `name=` is the logged-in
/// account (ASCII letters compared without case, like the server). Also the cache check's `script.php_name=..` form.
/// Other targets are returned unchanged.
pub fn with_token(target: &str, login: Option<&Login>) -> String {
    let Some(login) = login else { return target.to_string() };
    let q_start = match target.find('?') {
        Some(i) => i + 1,
        None => match target.to_ascii_lowercase().find(".php_") {
            Some(i) => i + 5,
            None => return target.to_string(),
        },
    };
    let (path, query) = target.split_at(q_start);
    let pairs: Vec<&str> = query.split('&').collect();
    let named = pairs.iter().any(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        k.eq_ignore_ascii_case("name") && form_decode(v).is_some_and(|n| n.eq_ignore_ascii_case(login.name.as_bytes()))
    });
    if !named {
        return target.to_string();
    }
    let out: Vec<String> = pairs
        .iter()
        .map(|kv| {
            let k = kv.split_once('=').map_or(*kv, |(k, _)| k);
            if k.eq_ignore_ascii_case("pass") {
                format!("{k}={}", login.token)
            } else {
                kv.to_string()
            }
        })
        .collect();
    format!("{path}{}", out.join("&"))
}

/// The path of a target without its query, for the log (never the name or the password).
fn shown(target: &str) -> String {
    let t = target.split('?').next().unwrap_or("");
    let t = match t.to_ascii_lowercase().find(".php_") {
        Some(i) => &t[..i + 4],
        None => t,
    };
    t.chars().take(120).collect()
}

fn answer(sock: &mut TcpStream, status: &str, text: &str) {
    let body = format!("{text}\n");
    let r = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = sock.write_all(r.as_bytes());
}

fn game_connection(mut sock: TcpStream, up: &Upstream, log: &Log, forwarded: &AtomicU64, stop: &AtomicBool) {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = sock.set_write_timeout(Some(UPSTREAM_TIMEOUT));
    let mut buf: Vec<u8> = Vec::new();
    let mut upstream: Option<tls::Stream> = None;
    loop {
        // one request head
        let idle_since = Instant::now();
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            if buf.len() > MAX_HEAD || stop.load(Ordering::SeqCst) || idle_since.elapsed() > IDLE {
                return;
            }
            let mut tmp = [0u8; 4096];
            match sock.read(&mut tmp) {
                Ok(0) => return,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
                Err(_) => return,
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        buf.drain(..end + 4);
        let req = match check_request(&head) {
            Ok(r) => r,
            Err(status) => {
                log(format!("bridge: refused a request ({status})"));
                return answer(&mut sock, status, "Deermuda-Client-Launcher only forwards the game's own requests.");
            }
        };
        let target = with_token(&req.target, up.login.as_ref());
        let mut out = format!("{} {} HTTP/1.1\r\nHost: {}\r\n", req.method, target, up.server.http_authority());
        for (k, v) in &req.pass_on {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("Connection: keep-alive\r\n\r\n");
        // forward; a kept connection the server has closed in the meantime is replaced once
        let mut result = Err(std::io::Error::other("not sent"));
        for attempt in 0..2 {
            if upstream.is_none() {
                match tls::connect(&up.server, &up.pin, UPSTREAM_TIMEOUT) {
                    Ok(s) => upstream = Some(s),
                    Err(e) => {
                        log(format!("bridge: {e}"));
                        return answer(&mut sock, "502 Bad Gateway", "The Deermuda server can't be reached.");
                    }
                }
            }
            let s = upstream.as_mut().expect("connected");
            result = s.write_all(out.as_bytes()).and_then(|_| s.flush()).and_then(|_| tls::read_response(s, req.method == "HEAD", MAX_ANSWER));
            if result.is_ok() || attempt == 1 {
                break;
            }
            upstream = None;
        }
        let raw = match result {
            Ok(r) => r,
            Err(e) => {
                log(format!("bridge: no answer from the server for {} ({e})", shown(&req.target)));
                return answer(&mut sock, "502 Bad Gateway", "The Deermuda server didn't answer.");
            }
        };
        let status = String::from_utf8_lossy(&raw[..raw.len().min(64)]).split("\r\n").next().unwrap_or("").chars().filter(|c| !c.is_control()).collect::<String>();
        log(format!("bridge: {} {} -> {}", req.method, shown(&req.target), status.trim_start_matches("HTTP/1.1 ")));
        forwarded.fetch_add(1, Ordering::SeqCst);
        let server_closes = {
            let h = String::from_utf8_lossy(&raw[..raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(raw.len())]).to_ascii_lowercase();
            h.contains("\r\nconnection: close")
        };
        if server_closes {
            upstream = None;
        }
        if sock.write_all(&raw).and_then(|_| sock.flush()).is_err() || !req.keep_alive || server_closes {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> Login {
        Login { server: "forest.example.org:80".into(), name: "Deer Fawn".into(), symbol: "AQet".into(), token: "dmt_abc123".into() }
    }

    #[test]
    fn requests_from_the_game_only() {
        let ok = "GET /TheEndlessForest/register/logingetdata.php?name=x&pass=y HTTP/1.1\r\nUser-Agent: Quest3D/3.0\r\nHost: 127.0.0.77\r\nCache-Control: no-cache";
        let r = check_request(ok).unwrap();
        assert_eq!((r.method.as_str(), r.keep_alive), ("GET", true));
        assert_eq!(r.pass_on, vec![("User-Agent".to_string(), "Quest3D/3.0".to_string()), ("Cache-Control".to_string(), "no-cache".to_string())]);
        assert!(check_request("HEAD /TheEndlessForest/register/x.php_name=a&pass=b HTTP/1.0").is_ok(), "no Host: fine (no browser omits it)");
        assert!(!check_request("GET /TheEndlessForest/x HTTP/1.0\r\nConnection: close").unwrap().keep_alive);
        for (bad, status) in [
            ("POST /TheEndlessForest/x HTTP/1.1\r\nHost: 127.0.0.77", "405 Method Not Allowed"),
            ("GET /deermuda/session HTTP/1.1\r\nHost: 127.0.0.77", "404 Not Found"),
            ("GET /TheEndlessForest/../deermuda/session HTTP/1.1", "404 Not Found"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nHost: evil.example.org", "403 Forbidden"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nHost: 127.0.0.77\r\nOrigin: http://evil.example.org", "403 Forbidden"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nHost: 127.0.0.77\r\nReferer: http://evil.example.org/", "403 Forbidden"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nHost: 127.0.0.77\r\nSec-Fetch-Mode: no-cors", "403 Forbidden"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nHost: 127.0.0.77\r\nContent-Length: 5", "400 Bad Request"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nTransfer-Encoding: chunked", "400 Bad Request"),
            ("GET /TheEndlessForest/x HTTP/1.1\r\nbroken header", "400 Bad Request"),
            ("GET /TheEndlessForest/x extra HTTP/1.1", "400 Bad Request"),
        ] {
            assert_eq!(check_request(bad), Err(status), "{bad}");
        }
    }

    #[test]
    fn the_token_replaces_the_password_for_the_logged_in_account() {
        let l = login();
        let t = "/TheEndlessForest/register/logingetdata.php?name=deer+fawn&pass=placeholder";
        assert_eq!(with_token(t, Some(&l)), "/TheEndlessForest/register/logingetdata.php?name=deer+fawn&pass=dmt_abc123");
        assert_eq!(with_token("/TheEndlessForest/register/logingetdata.php?pass=x&name=Deer%20Fawn", Some(&l)), "/TheEndlessForest/register/logingetdata.php?pass=dmt_abc123&name=Deer%20Fawn");
        // the cache check's form
        assert_eq!(with_token("/TheEndlessForest/register/logingetdata.php_name=Deer+Fawn&pass=p", Some(&l)), "/TheEndlessForest/register/logingetdata.php_name=Deer+Fawn&pass=dmt_abc123");
        // spell saving keeps its data
        assert_eq!(
            with_token("/TheEndlessForest/register/saveplayerdata.php?name=Deer+Fawn&pass=p&spellData=1,2,3,4", Some(&l)),
            "/TheEndlessForest/register/saveplayerdata.php?name=Deer+Fawn&pass=dmt_abc123&spellData=1,2,3,4"
        );
        // another account typed into the game: forwarded as it is (still encrypted on the way)
        let other = "/TheEndlessForest/register/logingetdata.php?name=Other&pass=theirs";
        assert_eq!(with_token(other, Some(&l)), other);
        assert_eq!(with_token(t, None), t);
        assert_eq!(with_token("/TheEndlessForest/News.cgr", Some(&l)), "/TheEndlessForest/News.cgr");
        assert_eq!(with_token("/TheEndlessForest/register/x.php?name=Deer%zzFawn&pass=p", Some(&l)), "/TheEndlessForest/register/x.php?name=Deer%zzFawn&pass=p");
    }

    #[test]
    fn the_log_never_shows_names_or_passwords() {
        assert_eq!(shown("/TheEndlessForest/register/logingetdata.php?name=Deer&pass=secret"), "/TheEndlessForest/register/logingetdata.php");
        assert_eq!(shown("/TheEndlessForest/register/logingetdata.php_name=Deer&pass=secret"), "/TheEndlessForest/register/logingetdata.php");
    }
}
