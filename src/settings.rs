//! The app's own settings (`%APPDATA%\tef-modder\settings.ini`): only to pre-fill the window. The patch state is
//! always read from the game files, never from here.

use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub install: String,
    pub server: String,
    pub offline: bool,
    pub source_folder: String,
    pub symbol: String,
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("tef-modder").join("settings.ini"))
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings { offline: true, ..Default::default() };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim() {
                "install" => s.install = v,
                "server" => s.server = v,
                "offline" => s.offline = v != "0",
                "source_folder" => s.source_folder = v,
                "symbol" => s.symbol = v,
                _ => {}
            }
        }
        s
    }

    pub fn render(&self) -> String {
        let clean = |v: &str| v.replace(['\r', '\n'], " ");
        format!(
            "install={}\nserver={}\noffline={}\nsource_folder={}\nsymbol={}\n",
            clean(&self.install),
            clean(&self.server),
            if self.offline { 1 } else { 0 },
            clean(&self.source_folder),
            clean(&self.symbol)
        )
    }

    pub fn load() -> Settings {
        path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Settings::parse(&t)).unwrap_or(Settings { offline: true, ..Default::default() })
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
        let s = Settings { install: r"C:\x y".into(), server: "h:81".into(), offline: false, source_folder: String::new(), symbol: "abcd".into() };
        assert_eq!(Settings::parse(&s.render()), s);
        assert!(Settings::parse("").offline);
    }
}
