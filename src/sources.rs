//! Where the originals of the static bootstrap files come from. No network here.

use crate::rules::{Original, ORIGINALS};
use crate::util::{join_rel, sha256_hex};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Pristine (unpatched) copies kept inside the install once obtained, so a later Apply with another host needs
/// no source again. Part of the backup area: Restore keeps it.
pub const PRISTINE_DIR: &str = "tefmod/original/bootstrap/TheEndlessForest";

#[derive(Debug, Clone)]
pub struct Obtained {
    pub data: Vec<u8>,
    pub source: String,
    pub sha256: String,
    /// Set when the copy is acceptable but not the known original.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Originals {
    pub files: BTreeMap<&'static str, Obtained>,
}

impl Originals {
    pub fn missing(&self) -> Vec<&'static str> {
        ORIGINALS.iter().map(|o| o.rel).filter(|r| !self.files.contains_key(r)).collect()
    }
    pub fn complete(&self) -> bool {
        self.missing().is_empty()
    }
}

/// Size tolerance for a copy that is not byte-identical to the known original (a different site revision).
fn size_ok(o: &Original, n: u64) -> bool {
    let lo = o.size - o.size / 4;
    let hi = o.size + o.size / 4 + 64;
    (lo..=hi).contains(&n)
}

/// Check one candidate. Ok(None) = the known original, Ok(Some(w)) = plausible but different, Err = rejected.
pub fn validate(o: &Original, data: &[u8]) -> Result<Option<String>, String> {
    if let Some(m) = o.magic {
        if !data.starts_with(m) {
            return Err(format!("{}: wrong file type (expected {} header)", o.rel, String::from_utf8_lossy(m)));
        }
    } else if data.is_empty() || data.iter().any(|&b| b == 0) || data.starts_with(b"<") {
        return Err(format!("{}: not a plain text file", o.rel));
    }
    if o.rel.ends_with(".cgr") {
        crate::cgr::CgrFile::parse(data).map_err(|e| format!("{}: {e}", o.rel))?;
    }
    let h = sha256_hex(data);
    if h == o.sha256 && data.len() as u64 == o.size {
        return Ok(None);
    }
    if !size_ok(o, data.len() as u64) {
        return Err(format!("{}: unexpected size {} bytes (original is {})", o.rel, data.len(), o.size));
    }
    Ok(Some(format!("{}: not byte-identical to the known original (sha256 {h}); using it anyway", o.rel)))
}

/// `%APPDATA%\Quest3D\The Endless Forest 3_<id>\Cache\Web\Tale-of-Tales.com\TheEndlessForest` folders.
pub fn client_cache_dirs() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let q = PathBuf::from(appdata).join("Quest3D");
    let Ok(rd) = std::fs::read_dir(&q) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("the endless forest 3") && e.path().is_dir() {
            let d = e.path().join("Cache").join("Web").join("Tale-of-Tales.com").join("TheEndlessForest");
            if d.is_dir() {
                out.push(d);
            }
        }
    }
    out.sort();
    out
}

/// A user-picked folder may be the `TheEndlessForest` folder itself or one that contains it (e.g. the emulator's
/// `serve`).
pub fn normalize_user_folder(p: &Path) -> PathBuf {
    let sub = p.join("TheEndlessForest");
    if sub.is_dir() && !p.join("patches").is_dir() {
        sub
    } else {
        p.to_path_buf()
    }
}

fn try_dir(dir: &Path, label: &str, out: &mut Originals, log: &mut dyn FnMut(String)) {
    for o in ORIGINALS {
        if out.files.contains_key(o.rel) {
            continue;
        }
        let p = join_rel(dir, o.rel);
        let Ok(data) = std::fs::read(&p) else { continue };
        match validate(o, &data) {
            Ok(warning) => {
                if let Some(w) = &warning {
                    log(format!("warning: {w}"));
                }
                let sha256 = sha256_hex(&data);
                out.files.insert(o.rel, Obtained { data, source: format!("{label} ({})", p.display()), sha256, warning });
            }
            Err(e) => log(format!("skipped {}: {e}", p.display())),
        }
    }
}

/// Gather the originals: (0) pristine copies from an earlier Apply, (1) the client's own web cache, (2) the
/// user's folder, (3) whatever an explicit web fetch returned.
pub fn gather(install: &Path, user_folder: Option<&Path>, fetched: Option<&Originals>, log: &mut dyn FnMut(String)) -> Originals {
    gather_from(install, &client_cache_dirs(), user_folder, fetched, log)
}

pub fn gather_from(install: &Path, caches: &[PathBuf], user_folder: Option<&Path>, fetched: Option<&Originals>, log: &mut dyn FnMut(String)) -> Originals {
    let mut out = Originals::default();
    try_dir(&join_rel(install, PRISTINE_DIR), "kept copy from an earlier Apply", &mut out, log);
    for d in caches {
        try_dir(d, "client web cache", &mut out, log);
    }
    if let Some(u) = user_folder {
        try_dir(&normalize_user_folder(u), "chosen folder", &mut out, log);
    }
    if let Some(f) = fetched {
        for (k, v) in &f.files {
            out.files.entry(k).or_insert_with(|| v.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tefmod-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn validation_rules() {
        let wi = &ORIGINALS[0];
        assert!(validate(wi, b"<html>not found</html>").is_err());
        let mut fake = b"QVRS".to_vec();
        fake.resize(1300, 0);
        assert!(validate(wi, &fake).unwrap().is_some()); // plausible, not identical
        fake.resize(10, 0);
        assert!(validate(wi, &fake).is_err()); // too small
        let t = &ORIGINALS[3];
        assert!(validate(t, b"<!DOCTYPE html>").is_err());
        assert!(validate(t, b"abc\r\ndef\r\nghi jkl mno pqr stu vwx yz0 123 456 789 abc def ghi jkl mno pqr stu vwx yz").unwrap().is_some());
    }

    #[test]
    fn source_order_and_folder_forms() {
        let inst = tmpdir("src-inst");
        let user = tmpdir("src-user");
        // user folder in "serve" form: <user>/TheEndlessForest/register/ticket.txt
        let t = join_rel(&user, "TheEndlessForest/register/ticket.txt");
        std::fs::create_dir_all(t.parent().unwrap()).unwrap();
        std::fs::write(&t, b"ticket line one\r\nexample.invalid\r\nA Festival\r\n//////////////\r\nexample.invalid").unwrap();
        let mut log = |_s: String| {};
        let g = gather_from(&inst, &[], Some(&user), None, &mut log);
        let got = g.files.get("register/ticket.txt").expect("ticket from user folder");
        assert!(got.source.starts_with("chosen folder"));
        // A pristine copy wins over the user folder.
        let p = join_rel(&inst, &format!("{PRISTINE_DIR}/register/ticket.txt"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"pristine ticket\r\nexample.invalid\r\nA Festival\r\n//////////////\r\nexample.invalid line").unwrap();
        let g = gather_from(&inst, &[user.join("TheEndlessForest")], Some(&user), None, &mut log);
        assert!(g.files["register/ticket.txt"].source.starts_with("kept copy"));
        assert!(!g.complete());
        let _ = std::fs::remove_dir_all(&inst);
        let _ = std::fs::remove_dir_all(&user);
    }
}
