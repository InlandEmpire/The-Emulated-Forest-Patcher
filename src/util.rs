//! Hashing and safe file writes.

use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn sha256_hex(data: &[u8]) -> String {
    let d = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in d.iter() {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// `rel` (forward slashes) under `base`.
pub fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut p = base.to_path_buf();
    for part in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// Write via a temp file in the same folder + atomic rename (MoveFileEx REPLACE_EXISTING on Windows), then re-read
/// and compare. On mismatch the previous content is put back and an error returned.
pub fn write_verified(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent dir"))?;
    std::fs::create_dir_all(dir)?;
    let previous = std::fs::read(path).ok();
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.deermuda-tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::read(path) {
        Ok(back) if back == data => Ok(()),
        _ => {
            if let Some(prev) = previous {
                let _ = std::fs::write(path, prev);
            }
            Err(std::io::Error::other(format!("verification after writing {} failed (rolled back)", path.display())))
        }
    }
}

/// Copy only if `dst` does not exist yet (backups are never overwritten).
pub fn write_new(dst: &Path, data: &[u8]) -> std::io::Result<bool> {
    if dst.exists() {
        return Ok(false);
    }
    write_verified(dst, data)?;
    Ok(true)
}
