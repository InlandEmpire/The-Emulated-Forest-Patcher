//! The app's own settings (`%APPDATA%\Deermuda-Client-Launcher\settings.ini`): only to pre-fill the window. The patch
//! state is always read from the game files, never from here. The same folder holds the trusted server keys
//! ([`crate::trust`]) and the login ([`crate::session`]).

use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub install: String,
    pub server: String,
    pub source_folder: String,
    pub symbol: String,
    /// The account name last used (the password is never saved).
    pub account: String,
}

/// The app's folder in `%APPDATA%` (`DEERMUDA_LAUNCHER_HOME` instead, for tests).
pub fn dir() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("DEERMUDA_LAUNCHER_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Deermuda-Client-Launcher"))
}

pub fn path() -> Option<PathBuf> {
    dir().map(|d| d.join("settings.ini"))
}

/// Where Deermuda-Client-Patcher 0.3-0.4 and tef-modder 0.2 and older kept them (read while there are no settings of
/// our own yet).
fn legacy_paths() -> Vec<PathBuf> {
    if std::env::var_os("DEERMUDA_LAUNCHER_HOME").is_some_and(|h| !h.is_empty()) {
        return Vec::new();
    }
    let Some(a) = std::env::var_os("APPDATA").map(PathBuf::from) else { return Vec::new() };
    vec![a.join("Deermuda-Client-Patcher").join("settings.ini"), a.join("tef-modder").join("settings.ini")]
}

impl Settings {
    /// Unknown keys (such as the old `offline`) are ignored.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "install" => s.install = v,
                "server" => s.server = v,
                "source_folder" => s.source_folder = v,
                "symbol" => s.symbol = v,
                "account" => s.account = v,
                _ => {}
            }
        }
        s
    }

    pub fn render(&self) -> String {
        let clean = |v: &str| v.replace(['\r', '\n'], " ");
        format!(
            "install={}\nserver={}\nsource_folder={}\nsymbol={}\naccount={}\n",
            clean(&self.install),
            clean(&self.server),
            clean(&self.source_folder),
            clean(&self.symbol),
            clean(&self.account)
        )
    }

    pub fn load() -> Settings {
        path().into_iter().chain(legacy_paths()).find_map(|p| std::fs::read_to_string(p).ok()).map(|t| Settings::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = path().ok_or_else(|| std::io::Error::other("no APPDATA"))?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, self.render())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let s = Settings { install: r"C:\x y".into(), server: "h:81".into(), source_folder: String::new(), symbol: "2AQet".into(), account: "Deer Fawn".into() };
        assert_eq!(Settings::parse(&s.render()), s);
        assert!(!s.render().contains("pass"), "no password is ever written");
        // an old settings file with the removed `offline` key still loads
        assert_eq!(Settings::parse("install=C:\\g\noffline=0\nserver=h\n").server, "h");
    }
}
