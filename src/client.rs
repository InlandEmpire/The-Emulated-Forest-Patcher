//! Deermuda's own endpoints for the launcher, over the encrypted connection ([`crate::tls`]): log in (the password
//! goes out once and a session token comes back), check a login, log out, choose a symbol.
//!
//! Every call needs the server's trusted key ([`crate::trust`]); nothing is sent to a server whose key the player
//! hasn't confirmed.

use std::time::Duration;

use crate::rules::Server;
use crate::session::Login;
use crate::symbol::{form_encode, Reply};
use crate::tls::{self, ConnectError};

pub const SESSION_PATH: &str = "/deermuda/session";
pub const LOGOUT_PATH: &str = "/deermuda/logout";
pub const SYMBOL_PATH: &str = "/deermuda/symbol";

const TIMEOUT: Duration = Duration::from_secs(15);

/// Why a call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The server's key isn't trusted yet: ask the player ([`tls::probe`]).
    Untrusted,
    Connect(ConnectError),
    /// The server's answer, worded for the player (wrong password, locked out, switched off, ...).
    Refused(String),
    /// The saved login has ended on the server (logged out elsewhere, password changed, unused for 30 days).
    Ended(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Untrusted => write!(f, "The server's key isn't trusted yet."),
            Problem::Connect(e) => write!(f, "{e}"),
            Problem::Refused(s) | Problem::Ended(s) => write!(f, "{s}"),
        }
    }
}

fn pinned(server: &Server) -> Result<String, Problem> {
    crate::trust::get(server).ok_or(Problem::Untrusted)
}

fn call(server: &Server, path: &str, body: &str) -> Result<Reply, Problem> {
    let pin = pinned(server)?;
    let r = tls::post_form(server, &pin, path, body, TIMEOUT).map_err(Problem::Connect)?;
    if r.deermuda.is_none() {
        return Err(Problem::Refused(format!("{} answered, but not as a Deermuda server.", server.http_authority())));
    }
    if r.status == 404 || r.status == 405 {
        return Err(Problem::Refused(format!("This server (Deermuda {}) is too old for the launcher: it needs Deermuda 0.6.0 or newer.", r.deermuda.clone().unwrap_or_default())));
    }
    Ok(r)
}

fn refused(r: &Reply) -> String {
    if r.body.is_empty() {
        format!("The server refused (HTTP {}).", r.status)
    } else {
        r.body.clone()
    }
}

/// The `token=..\nname=..\nsymbol=..\n` answer (the body as sent).
fn parse_login(server: &Server, text: &str) -> Option<Login> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('='))).map(|v| v.trim_end_matches('\r').to_string());
    let (token, name, symbol) = (get("token")?, get("name")?, get("symbol").unwrap_or_default());
    let printable = |s: &str| !s.chars().any(char::is_control);
    let ok = token.starts_with("dmt_") && token.len() <= 128 && token[4..].bytes().all(|b| b.is_ascii_alphanumeric()) && !name.is_empty() && name.len() <= 128 && printable(&name) && symbol.len() <= 8 && printable(&symbol);
    ok.then(|| Login { server: crate::trust::key_of(server), name, symbol, token })
}

/// Log in with the password: returns the login to keep (with its token). Never registers a new account unless the
/// server allows registration.
pub fn login(server: &Server, name: &str, password: &str) -> Result<Login, Problem> {
    if name.trim().is_empty() || password.is_empty() {
        return Err(Problem::Refused("Enter your account name and password.".into()));
    }
    let r = call(server, SESSION_PATH, &format!("name={}&pass={}", form_encode(name.trim()), form_encode(password)))?;
    match r.status {
        200 => parse_login(server, &r.text).ok_or_else(|| Problem::Refused("The server's answer to the login was not understood.".into())),
        _ => Err(Problem::Refused(refused(&r))),
    }
}

/// Is the saved login still good? Returns it with the server's current spelling of the name and the symbol.
pub fn check(server: &Server, l: &Login) -> Result<Login, Problem> {
    let r = call(server, SESSION_PATH, &format!("name={}&token={}", form_encode(&l.name), form_encode(&l.token)))?;
    match r.status {
        200 => parse_login(server, &r.text).filter(|n| n.token == l.token).ok_or_else(|| Problem::Refused("The server's answer was not understood.".into())),
        403 => Err(Problem::Ended(refused(&r))),
        _ => Err(Problem::Refused(refused(&r))),
    }
}

/// End the login on the server (the token stops working).
pub fn logout(server: &Server, l: &Login) -> Result<(), Problem> {
    let r = call(server, LOGOUT_PATH, &format!("name={}&token={}", form_encode(&l.name), form_encode(&l.token)))?;
    match r.status {
        200 => Ok(()),
        _ => Err(Problem::Refused(refused(&r))),
    }
}

/// Ask the server to give the logged-in account `symbol`. Ok: the server's confirmation.
pub fn set_symbol(server: &Server, l: &Login, symbol: &str) -> Result<String, Problem> {
    let symbol = symbol.trim();
    match crate::symbol::check(symbol) {
        crate::symbol::SymbolCheck::Empty => return Err(Problem::Refused("Enter the symbol first.".into())),
        crate::symbol::SymbolCheck::Warning(w) => return Err(Problem::Refused(w)),
        crate::symbol::SymbolCheck::Ok => {}
    }
    let r = call(server, SYMBOL_PATH, &format!("name={}&pass={}&symbol={}", form_encode(&l.name), form_encode(&l.token), form_encode(symbol)))?;
    match r.status {
        200 if !r.body.is_empty() => Ok(r.body.clone()),
        200 => Ok("The server accepted the symbol.".into()),
        403 if r.body.starts_with("Wrong") => Err(Problem::Ended("Your launcher login has ended. Log in again.".into())),
        _ => Err(Problem::Refused(refused(&r))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_answers() {
        let s = Server::parse("forest.example.org").unwrap();
        let l = parse_login(&s, "token=dmt_ab12\nname=Deer  Fawn\nsymbol=2AQet\n").unwrap();
        assert_eq!((l.token.as_str(), l.name.as_str(), l.symbol.as_str(), l.server.as_str()), ("dmt_ab12", "Deer  Fawn", "2AQet", "forest.example.org:80"));
        assert!(parse_login(&s, "token=abc\nname=Deer\nsymbol=AQet\n").is_none(), "not a token");
        assert!(parse_login(&s, "token=dmt_a&b\nname=Deer\n").is_none(), "token characters");
        assert!(parse_login(&s, "Wrong password.\n").is_none());
        assert!(parse_login(&s, "token=dmt_1\nname=\nsymbol=AQet\n").is_none());
    }
}
