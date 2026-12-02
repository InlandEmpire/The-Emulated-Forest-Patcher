//! The server keys this launcher trusts, one per server address (`trusted-servers.txt` in the app's folder): the
//! first connection to a server shows its key's fingerprint and asks the player; after that only that key is
//! accepted for that address (see [`crate::tls`]).

use std::path::PathBuf;

use crate::rules::Server;

/// `host:port` (the port always written, 80 too).
pub fn key_of(server: &Server) -> String {
    format!("{}:{}", server.host, server.tcp_port())
}

fn path() -> Option<PathBuf> {
    crate::settings::dir().map(|d| d.join("trusted-servers.txt"))
}

fn parse(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once(char::is_whitespace)?;
            let v = v.trim();
            v.starts_with("SHA256:").then(|| (k.to_ascii_lowercase(), v.to_string()))
        })
        .collect()
}

fn render(entries: &[(String, String)]) -> String {
    let mut s = String::from("# Deermuda-Client-Launcher: server keys you chose to trust (address, fingerprint). Delete a line to be asked again.\n");
    for (k, v) in entries {
        s.push_str(&format!("{k} {v}\n"));
    }
    s
}

fn load() -> Vec<(String, String)> {
    path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

/// The trusted fingerprint for `server`, if any.
pub fn get(server: &Server) -> Option<String> {
    let k = key_of(server);
    load().into_iter().find(|(a, _)| *a == k).map(|(_, v)| v)
}

/// Changes to the file happen one at a time (read, change, write).
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Trust `fingerprint` for `server` (replacing an older one).
pub fn set(server: &Server, fingerprint: &str) -> std::io::Result<()> {
    if !fingerprint.starts_with("SHA256:") || fingerprint.contains(char::is_whitespace) {
        return Err(std::io::Error::other("not a fingerprint"));
    }
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let k = key_of(server);
    let mut all: Vec<(String, String)> = load().into_iter().filter(|(a, _)| *a != k).collect();
    all.push((k, fingerprint.to_string()));
    let p = path().ok_or_else(|| std::io::Error::other("no APPDATA"))?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::util::write_verified(&p, render(&all).as_bytes())
}

/// Forget the key of `server`.
pub fn forget(server: &Server) -> std::io::Result<()> {
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let k = key_of(server);
    let all: Vec<(String, String)> = load().into_iter().filter(|(a, _)| *a != k).collect();
    match path() {
        Some(p) if p.exists() => crate::util::write_verified(&p, render(&all).as_bytes()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_format() {
        let e = vec![("forest.example.org:80".to_string(), "SHA256:abc".to_string()), ("203.0.113.5:8857".to_string(), "SHA256:def".to_string())];
        assert_eq!(parse(&render(&e)), e);
        assert_eq!(parse("# c\nFOREST.example.org:80   SHA256:x\nbad line\nh:80 MD5:y\n"), vec![("forest.example.org:80".to_string(), "SHA256:x".to_string())]);
        assert_eq!(key_of(&Server::parse("Forest.example.org").unwrap()), "forest.example.org:80");
        assert_eq!(key_of(&Server::parse("forest.example.org:8857").unwrap()), "forest.example.org:8857");
    }
}
