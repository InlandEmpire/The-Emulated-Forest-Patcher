//! Account symbol ("pictogram"): which symbols the game can draw, and asking a Deermuda server to give an account
//! the symbol its player chose.
//!
//! A symbol is four characters, each from its own range, optionally preceded by the glyph set (generation) 1-4;
//! without it the game draws set 1. The rules match Deermuda's (`deermuda-interop`, `symbol`).
//!
//! The only network use of the patcher: [`set_symbol`] sends one small HTTP request to the server the player
//! entered, with their account name and password (the same plain HTTP the game itself logs in with), and shows the
//! server's answer.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::rules::Server;

/// Optional first character: which glyph set the game draws.
pub const GENERATIONS: &[u8] = b"1234";
/// The characters with a glyph, for each of the four positions.
pub const POSITIONS: [&[u8]; 4] = [b"ABCDEFGHIJKLMNO", b"PQRSTUVWXYZabcd", b"efghijklmnopqrs", b"tuvwxyz01234567"];

/// How to write a symbol, for messages.
pub const FORMAT_HELP: &str = "4 characters, one from each group: A-O, then P-Z or a-d, then e-s, then t-z or 0-7 (e.g. AQet). \
     Glyph set 2, 3 or 4 may come first (e.g. 2AQet).";

/// Where a Deermuda server takes symbol changes (Deermuda 0.5.0 and newer).
pub const SYMBOL_PATH: &str = "/deermuda/symbol";

/// Result of validating a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolCheck {
    Empty,
    Ok,
    Warning(String),
}

/// The glyph set (1-4) and the four glyph characters, if the game can draw `s`.
pub fn parse(s: &str) -> Option<(u8, [u8; 4])> {
    let b = s.as_bytes();
    let (generation, glyphs) = match b {
        [g, rest @ ..] if rest.len() == 4 && GENERATIONS.contains(g) => (g - b'0', rest),
        _ if b.len() == 4 => (1, b),
        _ => return None,
    };
    let ok = glyphs.iter().zip(POSITIONS).all(|(c, set)| set.contains(c));
    ok.then(|| (generation, [glyphs[0], glyphs[1], glyphs[2], glyphs[3]]))
}

pub fn check(s: &str) -> SymbolCheck {
    let s = s.trim();
    if s.is_empty() {
        return SymbolCheck::Empty;
    }
    if parse(s).is_some() {
        return SymbolCheck::Ok;
    }
    // say which character is wrong where possible
    let b = s.as_bytes();
    let glyphs = match b {
        [g, rest @ ..] if rest.len() == 4 && g.is_ascii_digit() => {
            if !GENERATIONS.contains(g) {
                return SymbolCheck::Warning(format!("'{s}': the glyph set must be 1, 2, 3 or 4. A symbol is {FORMAT_HELP}"));
            }
            rest
        }
        _ if b.len() == 4 => b,
        _ => return SymbolCheck::Warning(format!("'{s}' is not a symbol the game can draw. A symbol is {FORMAT_HELP}")),
    };
    let names = ["first", "second", "third", "fourth"];
    let ranges = ["A-O", "P-Z or a-d", "e-s", "t-z or 0-7"];
    for (i, (c, set)) in glyphs.iter().zip(POSITIONS).enumerate() {
        if !set.contains(c) {
            let shown = if c.is_ascii_graphic() { format!("'{}'", *c as char) } else { "that character".to_string() };
            return SymbolCheck::Warning(format!("'{s}': {shown} can't be the {} character (it must be {}). A symbol is {FORMAT_HELP}", names[i], ranges[i]));
        }
    }
    SymbolCheck::Warning(format!("'{s}' is not a symbol the game can draw. A symbol is {FORMAT_HELP}"))
}

/// `application/x-www-form-urlencoded` value.
pub fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What came back from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// The `X-Deermuda` header (the server's version): present only on Deermuda servers.
    pub deermuda: Option<String>,
    pub body: String,
}

/// The server's text, made safe to show: printable characters only, at most a few hundred.
fn clean(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(400).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse_reply(raw: &[u8]) -> Result<Reply, String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("the server's answer was cut off")?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let status = match (parts.next(), parts.next()) {
        (Some(v), Some(code)) if v.starts_with("HTTP/") => code.parse::<u16>().map_err(|_| "the server's answer is not HTTP".to_string())?,
        _ => return Err("the server's answer is not HTTP".into()),
    };
    let mut deermuda = None;
    let mut length = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        if k.trim().eq_ignore_ascii_case("x-deermuda") {
            deermuda = Some(clean(v));
        } else if k.trim().eq_ignore_ascii_case("content-length") {
            length = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = &raw[end + 4..];
    if let Some(n) = length {
        body = &body[..n.min(body.len())];
    }
    Ok(Reply { status, deermuda, body: clean(&String::from_utf8_lossy(body)) })
}

/// What the player sees for a reply: Ok(message) when the symbol is set, Err(message) otherwise.
pub fn explain(host: &str, r: &Reply) -> Result<String, String> {
    let Some(version) = &r.deermuda else {
        return Err(format!("{host} answered (HTTP {}), but not as a Deermuda server. Check the server address.", r.status));
    };
    match r.status {
        200 if !r.body.is_empty() => Ok(r.body.clone()),
        200 => Ok("The server accepted the symbol.".into()),
        404 | 405 => Err(format!("This Deermuda server ({version}) can't set symbols yet: it needs Deermuda 0.5.0 or newer.")),
        _ if !r.body.is_empty() => Err(r.body.clone()),
        s => Err(format!("The server refused (HTTP {s}).")),
    }
}

/// Send one POST to `host:port` and read the whole answer.
pub fn post(host: &str, port: u16, path: &str, body: &str, timeout: Duration) -> Result<Reply, String> {
    let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|e| format!("can't find the server {host}: {e}"))?.collect();
    let mut last = format!("can't find the server {host}");
    let mut stream = None;
    for a in &addrs {
        match TcpStream::connect_timeout(a, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = format!("can't reach {host} on port {port}: {e}"),
        }
    }
    let mut s = stream.ok_or(last)?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    let authority = if port == 80 { host.to_string() } else { format!("{host}:{port}") };
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: Deermuda-Client-Patcher/{}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        env!("CARGO_PKG_VERSION"),
        body.len()
    );
    s.write_all(req.as_bytes()).map_err(|e| format!("sending to {host} failed: {e}"))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > 64 * 1024 {
                    break;
                }
            }
            // an answer that is already complete counts even if the connection then stalls or resets
            Err(e) if raw.windows(4).any(|w| w == b"\r\n\r\n") => {
                let _ = e;
                break;
            }
            Err(e) => return Err(format!("no answer from {host}: {e}")),
        }
    }
    if raw.is_empty() {
        return Err(format!("{host} closed the connection without an answer"));
    }
    parse_reply(&raw)
}

/// Ask the Deermuda server `server` (port 80 unless it names one) to give account `name` the symbol `symbol`.
/// Ok: the server's confirmation; Err: why not (switched off on the server, wrong password, taken, unreachable, ...),
/// worded for the player.
pub fn set_symbol(server: &Server, name: &str, password: &str, symbol: &str) -> Result<String, String> {
    let symbol = symbol.trim();
    if let SymbolCheck::Warning(w) = check(symbol) {
        return Err(w);
    }
    if symbol.is_empty() {
        return Err("Enter the symbol first.".into());
    }
    if name.trim().is_empty() || password.is_empty() {
        return Err("Enter your account name and password.".into());
    }
    let body = format!("name={}&pass={}&symbol={}", form_encode(name.trim()), form_encode(password), form_encode(symbol));
    let port = server.port.unwrap_or(80);
    let reply = post(&server.host, port, SYMBOL_PATH, &body, Duration::from_secs(15))?;
    explain(&server.host, &reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn checks() {
        for ok in ["AQet", "Ods7", "1AQet", "2AQet", "4Ods7", " NPft "] {
            assert_eq!(check(ok), SymbolCheck::Ok, "{ok}");
        }
        assert_eq!(check(""), SymbolCheck::Empty);
        for (bad, says) in [
            ("abc", "is not a symbol"),
            ("AQetx", "is not a symbol"),
            ("5AQet", "glyph set must be 1, 2, 3 or 4"),
            ("aQet", "'a' can't be the first character (it must be A-O)"),
            ("AAet", "'A' can't be the second character (it must be P-Z or a-d)"),
            ("AQtt", "'t' can't be the third character (it must be e-s)"),
            ("AQe8", "'8' can't be the fourth character (it must be t-z or 0-7)"),
            ("äbcd", "is not a symbol"),
        ] {
            match check(bad) {
                SymbolCheck::Warning(w) => assert!(w.contains(says), "{bad}: {w}"),
                c => panic!("{bad}: {c:?}"),
            }
        }
        assert_eq!(parse("3Ods7"), Some((3, *b"Ods7")));
        assert_eq!(parse("Ods7"), Some((1, *b"Ods7")));
    }

    #[test]
    fn form_values() {
        assert_eq!(form_encode("Deer Fawn"), "Deer+Fawn");
        assert_eq!(form_encode("p&s=w%d+"), "p%26s%3Dw%25d%2B");
        assert_eq!(form_encode("é"), "%C3%A9");
    }

    #[test]
    fn replies() {
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nX-Deermuda: 0.5.0\r\nContent-Length: 12\r\n\r\nYour symbol\nXtrailing").unwrap();
        assert_eq!(r, Reply { status: 200, deermuda: Some("0.5.0".into()), body: "Your symbol".into() });
        assert_eq!(explain("h", &r), Ok("Your symbol".into()));
        let off = parse_reply(b"HTTP/1.1 403 Forbidden\r\nX-Deermuda: 0.5.0\r\n\r\nThis server doesn't let players choose their own symbol.\n").unwrap();
        assert_eq!(explain("h", &off), Err("This server doesn't let players choose their own symbol.".into()));
        let old = parse_reply(b"HTTP/1.1 404 Not Found\r\nX-Deermuda: 0.4.1\r\n\r\nnot found").unwrap();
        assert!(explain("h", &old).unwrap_err().contains("needs Deermuda 0.5.0 or newer"));
        let other = parse_reply(b"HTTP/1.1 404 Not Found\r\nServer: nginx\r\n\r\n<html>").unwrap();
        assert!(explain("h", &other).unwrap_err().contains("not as a Deermuda server"));
        // control characters from the server never reach the window
        let evil = parse_reply(b"HTTP/1.1 409 Conflict\r\nX-Deermuda: 1\r\n\r\nline1\r\n\x1b[31mline2\x07").unwrap();
        assert_eq!(evil.body, "line1 [31mline2");
        assert!(parse_reply(b"garbage\r\n\r\n").is_err());
        assert!(parse_reply(b"HTTP/1.1 200 OK\r\nX-Deer").is_err());
    }

    /// A one-shot fake server on a free local port: returns its port and the request it received.
    fn fake_server(answer: &'static [u8]) -> (u16, std::thread::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            // read the head and the body it announces
            loop {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len: usize = text.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                    if req.len() >= i + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            s.write_all(answer).unwrap();
            String::from_utf8(req).unwrap()
        });
        (port, h)
    }

    #[test]
    fn sends_one_form_post() {
        let (port, h) = fake_server(b"HTTP/1.1 200 OK\r\nX-Deermuda: 0.5.0\r\nContent-Length: 20\r\nConnection: close\r\n\r\nYour symbol is now 2");
        let server = Server { host: "127.0.0.1".into(), port: Some(port) };
        assert_eq!(set_symbol(&server, " Deer Fawn ", "p&ss word", "2AQet"), Ok("Your symbol is now 2".into()));
        let req = h.join().unwrap();
        assert!(req.starts_with("POST /deermuda/symbol HTTP/1.1\r\n"), "{req}");
        assert!(req.contains(&format!("\r\nHost: 127.0.0.1:{port}\r\n")));
        assert!(req.contains("\r\nContent-Type: application/x-www-form-urlencoded\r\n"));
        assert!(req.ends_with("\r\n\r\nname=Deer+Fawn&pass=p%26ss+word&symbol=2AQet"), "{req}");

        let (port, h) = fake_server(b"HTTP/1.1 403 Forbidden\r\nX-Deermuda: 0.5.0\r\nContent-Length: 57\r\n\r\nThis server doesn't let players choose their own symbol.\n");
        let server = Server { host: "127.0.0.1".into(), port: Some(port) };
        assert_eq!(set_symbol(&server, "Deer", "pw", "AQet"), Err("This server doesn't let players choose their own symbol.".into()));
        h.join().unwrap();
    }

    #[test]
    fn checked_before_anything_is_sent() {
        // port 9 on this machine: nothing may be contacted for these
        let server = Server { host: "127.0.0.1".into(), port: Some(9) };
        assert!(set_symbol(&server, "Deer", "pw", "zzzz").unwrap_err().contains("can't be the first character"));
        assert_eq!(set_symbol(&server, "Deer", "pw", ""), Err("Enter the symbol first.".into()));
        assert_eq!(set_symbol(&server, "", "pw", "AQet"), Err("Enter your account name and password.".into()));
        assert_eq!(set_symbol(&server, "Deer", "", "AQet"), Err("Enter your account name and password.".into()));
    }

    #[test]
    fn unreachable_server() {
        // a port that was free a moment ago: refused
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = Server { host: "127.0.0.1".into(), port: Some(port) };
        let e = set_symbol(&server, "Deer", "pw", "AQet").unwrap_err();
        assert!(e.contains("can't reach 127.0.0.1"), "{e}");
    }
}
