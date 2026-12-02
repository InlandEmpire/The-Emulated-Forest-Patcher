//! Account symbol ("pictogram"): which symbols the game can draw, and reading a Deermuda server's form answers.
//! Asking the server for a symbol is [`crate::client::set_symbol`].
//!
//! A symbol is four characters, each from its own range, optionally preceded by the glyph set (generation) 1-4;
//! without it the game draws set 1. The rules match Deermuda's (`deermuda-interop`, `symbol`).

/// Optional first character: which glyph set the game draws.
pub const GENERATIONS: &[u8] = b"1234";
/// The characters with a glyph, for each of the four positions.
pub const POSITIONS: [&[u8]; 4] = [b"ABCDEFGHIJKLMNO", b"PQRSTUVWXYZabcd", b"efghijklmnopqrs", b"tuvwxyz01234567"];

/// How to write a symbol, for messages.
pub const FORMAT_HELP: &str = "4 characters, one from each group: A-O, then P-Z or a-d, then e-s, then t-z or 0-7 (e.g. AQet). \
     Glyph set 2, 3 or 4 may come first (e.g. 2AQet).";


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
    /// The body made safe to show: one line, printable characters, at most a few hundred.
    pub body: String,
    /// The body as sent (lossy UTF-8, at most 4 KB), for answers with fields.
    pub text: String,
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
    let text: String = String::from_utf8_lossy(&body[..body.len().min(4096)]).into_owned();
    Ok(Reply { status, deermuda, body: clean(&String::from_utf8_lossy(body)), text })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nX-Deermuda: 0.6.0\r\nContent-Length: 12\r\n\r\nYour symbol\nXtrailing").unwrap();
        assert_eq!(r, Reply { status: 200, deermuda: Some("0.6.0".into()), body: "Your symbol".into(), text: "Your symbol\n".into() });
        let other = parse_reply(b"HTTP/1.1 404 Not Found\r\nServer: other\r\n\r\n<html>").unwrap();
        assert_eq!(other.deermuda, None);
        // control characters from the server never reach the window
        let evil = parse_reply(b"HTTP/1.1 409 Conflict\r\nX-Deermuda: 1\r\n\r\nline1\r\n\x1b[31mline2\x07").unwrap();
        assert_eq!(evil.body, "line1 [31mline2");
        assert!(parse_reply(b"garbage\r\n\r\n").is_err());
        assert!(parse_reply(b"HTTP/1.1 200 OK\r\nX-Deer").is_err());
    }
}