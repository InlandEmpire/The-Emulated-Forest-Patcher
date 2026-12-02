//! The launcher's login: the session token a Deermuda server gave it (never the password), kept in `login.dat` in
//! the app's folder, encrypted for the current Windows user (DPAPI: other users and other PCs can't read it).

use crate::rules::Server;

/// A login on one server.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    /// `host:port` of the server ([`crate::trust::key_of`]).
    pub server: String,
    /// The account name as the server spells it.
    pub name: String,
    pub symbol: String,
    /// `dmt_...`: stands in for the password, only over the encrypted connection.
    pub token: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login").field("server", &self.server).field("name", &self.name).field("symbol", &self.symbol).field("token", &"***").finish()
    }
}

impl Login {
    pub fn is_for(&self, server: &Server) -> bool {
        self.server == crate::trust::key_of(server)
    }

    fn render(&self) -> String {
        let clean = |v: &str| v.replace(['\r', '\n'], " ");
        format!("server={}\nname={}\nsymbol={}\ntoken={}\n", clean(&self.server), clean(&self.name), clean(&self.symbol), clean(&self.token))
    }

    fn parse(text: &str) -> Option<Login> {
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('='))).map(str::to_string);
        let l = Login { server: get("server")?, name: get("name")?, symbol: get("symbol").unwrap_or_default(), token: get("token")? };
        (!l.server.is_empty() && !l.name.is_empty() && l.token.starts_with("dmt_")).then_some(l)
    }
}

fn path() -> Option<std::path::PathBuf> {
    crate::settings::dir().map(|d| d.join("login.dat"))
}

/// The saved login, if there is one this Windows user can read.
pub fn load() -> Option<Login> {
    let data = std::fs::read(path()?).ok()?;
    let plain = dpapi::unprotect(&data).ok()?;
    Login::parse(std::str::from_utf8(&plain).ok()?)
}

pub fn save(l: &Login) -> std::io::Result<()> {
    let p = path().ok_or_else(|| std::io::Error::other("no APPDATA"))?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let sealed = dpapi::protect(l.render().as_bytes())?;
    crate::util::write_verified(&p, &sealed)
}

/// Forget the saved login (the server is told separately, see [`crate::client::logout`]).
pub fn clear() -> std::io::Result<()> {
    match path() {
        Some(p) if p.exists() => std::fs::remove_file(p),
        _ => Ok(()),
    }
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    /// Ties the data to this program as well as to the Windows user.
    const ENTROPY: &[u8] = b"Deermuda-Client-Launcher login";

    fn blob(d: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as *mut u8 }
    }

    fn run(data: &[u8], protect: bool) -> std::io::Result<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            if protect {
                CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe {
            LocalFree(out.pbData as HLOCAL);
        }
        Ok(v)
    }

    pub fn protect(data: &[u8]) -> std::io::Result<Vec<u8>> {
        run(data, true)
    }

    pub fn unprotect(data: &[u8]) -> std::io::Result<Vec<u8>> {
        run(data, false)
    }
}

#[cfg(not(windows))]
mod dpapi {
    pub fn protect(_: &[u8]) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::other("saving the login needs Windows (or Wine)"))
    }

    pub fn unprotect(_: &[u8]) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::other("saving the login needs Windows (or Wine)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_form_and_no_token_in_debug() {
        let l = Login { server: "forest.example.org:80".into(), name: "Deer Fawn".into(), symbol: "AQet".into(), token: "dmt_0123".into() };
        assert_eq!(Login::parse(&l.render()), Some(l.clone()));
        assert!(!format!("{l:?}").contains("dmt_"));
        assert_eq!(Login::parse("server=a:80\nname=x\ntoken=nope\n"), None);
        assert!(l.is_for(&Server::parse("Forest.example.org").unwrap()));
        assert!(!l.is_for(&Server::parse("forest.example.org:8857").unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip() {
        let sealed = dpapi::protect(b"token=dmt_secret").unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"dmt_secret"), "encrypted");
        assert_eq!(dpapi::unprotect(&sealed).unwrap(), b"token=dmt_secret");
        let mut bad = sealed.clone();
        let n = bad.len() / 2;
        bad[n] ^= 1;
        assert!(dpapi::unprotect(&bad).is_err());
    }
}
