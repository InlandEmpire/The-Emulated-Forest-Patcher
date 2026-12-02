//! The game's own saved login, so it logs in by itself when the launcher starts it.
//!
//! The game keeps its preferences in `userdata\Preferences.cgr`, including a saved login and two switches: log in
//! with the saved data at start, and connect automatically. The launcher sets the saved account name, a placeholder
//! instead of a password (the bridge puts the session token in its place, see [`crate::bridge`]; no secret is ever
//! written into the game's files), and switches both on. Every other preference is left as it is.
//!
//! ForestViewer.exe has no manifest, so Windows' UAC file virtualization applies to it: when the game folder is
//! write-protected (Program Files), the game reads and writes its own copy under
//! `%LOCALAPPDATA%\VirtualStore\...` instead. The launcher changes the copy the game will read: the VirtualStore one
//! when it exists, and the real file when this user may write it; when neither, it makes the VirtualStore copy.

use std::path::{Path, PathBuf};

use crate::cgr::{chunks, CgrFile};
use crate::edit::{self, Edit};

pub const PREFS_REL: &str = "userdata/Preferences.cgr";

/// Channel names in the preferences graph.
const USERNAME: &str = "Username text";
const PASSWORD: &str = "Password text";
const DIRECT_LOGIN: &str = "Direct Login? val";
const AUTO_CONNECT: &str = "Auto-connect? val";

/// What the game's saved password becomes: not a secret (see the module docs).
pub const PLACEHOLDER: &str = "launcher";

/// Where a channel's value chunk is: the first `tag` chunk after the channel's name, before the next channel.
fn value_chunk(body: &[u8], name: &str, tag: &[u8; 4]) -> Result<usize, String> {
    let cs = chunks(body);
    let want = format!("{name}\0");
    let named: Vec<usize> = cs.iter().enumerate().filter(|(_, c)| &c.tag == b"CHNA" && c.value(body) == Some(want.as_bytes())).map(|(i, _)| i).collect();
    let [i] = named[..] else {
        return Err(format!("the game's preferences have {} \"{name}\" settings (expected one)", named.len()));
    };
    for c in &cs[i + 1..] {
        if matches!(&c.tag, b"CHIX" | b"CHLS" | b"CHCO" | b"CHNA") {
            break;
        }
        if &c.tag == tag && c.val.is_some() {
            return Ok(c.off);
        }
    }
    Err(format!("the game's preferences have no value for \"{name}\""))
}

/// The four settings as they are now: (account name, password is the placeholder, direct login, auto-connect).
/// Only for checks; the password itself is never returned.
pub fn read(file: &[u8]) -> Result<(String, bool, f32, f32), String> {
    let f = CgrFile::parse(file).map_err(|e| e.to_string())?;
    let b = &f.body;
    let text = |name: &str| -> Result<Vec<u8>, String> {
        let off = value_chunk(b, name, b"STVA")?;
        let c = chunks(b).into_iter().find(|c| c.off == off).ok_or("lost")?;
        let v = c.value(b).unwrap_or(&[]);
        Ok(v[..v.iter().position(|&x| x == 0).unwrap_or(v.len())].to_vec())
    };
    let float = |name: &str| -> Result<f32, String> {
        let off = value_chunk(b, name, b"FLVA")?;
        let c = chunks(b).into_iter().find(|c| c.off == off).ok_or("lost")?;
        let v = c.value(b).filter(|v| v.len() == 4).ok_or(format!("\"{name}\" is not a number"))?;
        Ok(f32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    };
    let name = String::from_utf8_lossy(&text(USERNAME)?).into_owned();
    Ok((name, text(PASSWORD)? == PLACEHOLDER.as_bytes(), float(DIRECT_LOGIN)?, float(AUTO_CONNECT)?))
}

/// The preferences file with the launcher's login set. `account` must be plain printable ASCII (the game stores
/// text in the system code page).
pub fn with_auto_login(file: &[u8], account: &str) -> Result<Vec<u8>, String> {
    if account.is_empty() || !account.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Err("the account name has characters the game's saved login can't hold; log in inside the game instead".into());
    }
    let mut f = CgrFile::parse(file).map_err(|e| format!("the game's preferences can't be read: {e}"))?;
    let body = f.body.clone();
    let cs = chunks(&body);
    let nul = |s: &str| {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    };
    let edits = vec![
        Edit::Value { chunk_off: value_chunk(&body, USERNAME, b"STVA")?, new: nul(account) },
        Edit::Value { chunk_off: value_chunk(&body, PASSWORD, b"STVA")?, new: nul(PLACEHOLDER) },
        Edit::Value { chunk_off: value_chunk(&body, DIRECT_LOGIN, b"FLVA")?, new: 1f32.to_le_bytes().to_vec() },
        Edit::Value { chunk_off: value_chunk(&body, AUTO_CONNECT, b"FLVA")?, new: 1f32.to_le_bytes().to_vec() },
    ];
    f.body = edit::apply(&body, &cs, edits).map_err(|e| e.to_string())?;
    edit::check_structure(&f.body, Some(&body))?;
    let out = f.to_bytes();
    // read back what the game will read
    let (n, placeholder, direct, auto) = read(&out)?;
    if n != account || !placeholder || direct != 1.0 || auto != 1.0 {
        return Err("internal check failed: the preferences don't read back as written".into());
    }
    Ok(out)
}

/// The VirtualStore copy of `rel` in `install` (it may not exist).
fn virtual_store(install: &Path, rel: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let s = install.to_string_lossy();
    let rest = s.get(2..).filter(|_| s.as_bytes().get(1) == Some(&b':'))?;
    Some(crate::util::join_rel(&PathBuf::from(local).join("VirtualStore").join(rest.trim_start_matches(['\\', '/'])), rel))
}

fn writable(p: &Path) -> bool {
    std::fs::OpenOptions::new().append(true).open(p).is_ok()
}

/// Set the game's saved login to `account` in the preferences the game will read. Returns the files changed.
pub fn set_auto_login(install: &Path, account: &str) -> Result<Vec<PathBuf>, String> {
    let real = crate::util::join_rel(install, PREFS_REL);
    let vs = if crate::install::is_wine() { None } else { virtual_store(install, PREFS_REL) };
    let mut targets = Vec::new();
    if let Some(v) = vs.as_ref().filter(|v| v.is_file()) {
        targets.push(v.clone());
    }
    if real.is_file() && writable(&real) {
        targets.push(real.clone());
    }
    if targets.is_empty() {
        match vs {
            Some(v) if real.is_file() => targets.push(v), // a write-protected game folder: the game's own copy
            _ => return Err("the game has no preferences file yet: start it once from its own shortcut, then use Play".into()),
        }
    }
    for t in &targets {
        let current = std::fs::read(if t.is_file() { t } else { &real }).map_err(|e| format!("{}: {e}", t.display()))?;
        let new = with_auto_login(&current, account)?;
        if new != current {
            crate::util::write_verified(t, &new).map_err(|e| format!("{}: {e}", t.display()))?;
        }
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(tag: &[u8; 4], v: &[u8]) -> Vec<u8> {
        let mut o = tag.to_vec();
        o.extend_from_slice(&(v.len() as u32).to_le_bytes());
        o.extend_from_slice(v);
        o
    }

    fn channel(idx: u32, name: &str, value: Vec<u8>) -> Vec<u8> {
        let mut inner = chunk(b"CHIT", &[0; 4]);
        inner.extend(chunk(b"CHNA", format!("{name}\0").as_bytes()));
        inner.extend(chunk(b"CHIT", &[0; 4]));
        inner.extend(chunk(b"CHLC", &[0; 4]));
        inner.extend(value);
        let mut b = chunk(b"CHIX", &idx.to_le_bytes());
        b.extend(chunk(b"CHID", &[7; 16]));
        b.extend_from_slice(b"CHAL");
        b.extend(chunk(b"CHSS", &(inner.len() as u32).to_le_bytes()));
        b.extend(inner);
        b
    }

    /// A preferences graph shaped like the game's (same channel layout), with a saved login.
    fn prefs(user: &str, pass: &str, direct: f32) -> Vec<u8> {
        let mut b = chunk(b"QVRS", &63u32.to_le_bytes());
        b.extend_from_slice(b"A3DG");
        b.extend(chunk(b"CGGG", &[1; 16]));
        let s = |v: &str| {
            let mut x = chunk(b"STVA", format!("{v}\0").as_bytes());
            x.extend(chunk(b"STLR", &[0; 16]));
            x
        };
        let fl = |v: f32| chunk(b"FLVA", &v.to_le_bytes());
        b.extend(channel(0, "Auto-connect? val", fl(0.0)));
        b.extend(channel(1, "Volume val", fl(0.5)));
        b.extend(channel(2, "Username text", s(user)));
        b.extend(channel(3, "Password text", s(pass)));
        b.extend(channel(4, "Direct Login? val", fl(direct)));
        b.extend(chunk(b"CHLS", b"2CR8A4C1-2K8E32\0"));
        CgrFile::new_scrambled(b).to_bytes()
    }

    #[test]
    fn sets_the_login_and_nothing_else() {
        let before = prefs("old", "a-saved-password", 0.0);
        let after = with_auto_login(&before, "Deer Fawn").unwrap();
        assert_eq!(read(&after).unwrap(), ("Deer Fawn".to_string(), true, 1.0, 1.0));
        let body = CgrFile::parse(&after).unwrap().body;
        assert!(!body.windows(16).any(|w| w == b"a-saved-password"), "the saved password is gone");
        // the other setting is untouched
        let vol = value_chunk(&body, "Volume val", b"FLVA").unwrap();
        assert_eq!(&body[vol + 8..vol + 12], &0.5f32.to_le_bytes());
        // the same again changes nothing
        assert_eq!(with_auto_login(&after, "Deer Fawn").unwrap(), after);
        assert!(with_auto_login(&before, "Déer").is_err());
        assert!(with_auto_login(&before, "").is_err());
        assert!(with_auto_login(b"not a cgr", "Deer").is_err());
    }

    #[test]
    fn refuses_files_it_does_not_understand() {
        let mut b = chunk(b"QVRS", &63u32.to_le_bytes());
        b.extend(channel(0, "Username text", chunk(b"STVA", b"x\0")));
        let f = CgrFile::new_scrambled(b).to_bytes();
        assert!(with_auto_login(&f, "Deer").unwrap_err().contains("Password text"));
    }
}
