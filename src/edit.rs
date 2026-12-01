//! Editing a decrypted chunk stream while keeping every dependent length consistent.
//!
//! Length fields found in the shipped graphs (verified on all 387 installed graphs + the 3 downloaded patches):
//! - the chunk's own `u32` length (for `STVA` it includes the trailing NUL);
//! - `CHSS` (u32): byte size of a channel, counted from the end of the `CHSS` chunk to the next `CHIX`/`CHLS`/
//!   `CHCO` (42,005 of 42,005 `CHSS` chunks land exactly there);
//! - `PROS` (u32): size of the property section that follows it;
//! - `BUDZ` (u32): size of the `BUDA` buffer chunk right after it;
//! - `NPDS` in the file header (handled by [`crate::cgr::CgrFile::to_bytes`]).
//!
//! A value edit at offset X adds its delta to every `CHSS`/`PROS` whose range contains X (so nested channels are
//! handled too) and to a `BUDZ` directly before an edited `BUDA`.

use crate::cgr::{chunks, Chunk};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Replace the whole value of the length-prefixed chunk starting at `chunk_off`.
    Value { chunk_off: usize, new: Vec<u8> },
    /// Overwrite `bytes.len()` bytes at absolute offset `at` (inside some value); no length changes.
    Overwrite { at: usize, bytes: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    NoSuchChunk(usize),
    OutOfRange(usize),
    Overlap(usize),
    TooLarge,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::NoSuchChunk(o) => write!(f, "no length chunk at offset {o:#x}"),
            EditError::OutOfRange(o) => write!(f, "edit outside the data at {o:#x}"),
            EditError::Overlap(o) => write!(f, "overlapping edits at {o:#x}"),
            EditError::TooLarge => write!(f, "value too large"),
        }
    }
}

fn edit_pos(e: &Edit) -> usize {
    match e {
        Edit::Value { chunk_off, .. } => *chunk_off,
        Edit::Overwrite { at, .. } => *at,
    }
}

fn get_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// Apply `edits` to `body` (whose chunk walk is `cs`). Edits are applied from the highest offset down, so every
/// offset in `cs` stays valid for the fields before the edit.
pub fn apply(body: &[u8], cs: &[Chunk], mut edits: Vec<Edit>) -> Result<Vec<u8>, EditError> {
    edits.sort_by_key(|e| std::cmp::Reverse(edit_pos(e)));
    for w in edits.windows(2) {
        if edit_pos(&w[0]) == edit_pos(&w[1]) {
            return Err(EditError::Overlap(edit_pos(&w[0])));
        }
    }
    let mut out = body.to_vec();
    let sizes: Vec<&Chunk> = cs.iter().filter(|c| matches!(&c.tag, b"CHSS" | b"PROS") && c.val.map(|(s, e)| e - s) == Some(4)).collect();
    for e in edits {
        match e {
            Edit::Overwrite { at, bytes } => {
                let end = at.checked_add(bytes.len()).ok_or(EditError::OutOfRange(at))?;
                if end > out.len() {
                    return Err(EditError::OutOfRange(at));
                }
                out[at..end].copy_from_slice(&bytes);
            }
            Edit::Value { chunk_off, new } => {
                let idx = cs.iter().position(|c| c.off == chunk_off && c.val.is_some()).ok_or(EditError::NoSuchChunk(chunk_off))?;
                let c = cs[idx];
                let (s, en) = c.val.unwrap_or((0, 0));
                if en > out.len() {
                    return Err(EditError::OutOfRange(chunk_off));
                }
                let old_len = en - s;
                let new_len = u32::try_from(new.len()).map_err(|_| EditError::TooLarge)?;
                let delta = new.len() as i64 - old_len as i64;
                out.splice(s..en, new.iter().copied());
                put_u32(&mut out, chunk_off + 4, new_len);
                if delta != 0 {
                    for sz in &sizes {
                        let so = sz.off;
                        if so >= chunk_off {
                            continue;
                        }
                        let n = get_u32(&out, so + 8) as i64;
                        let start = so + 12;
                        if (start as i64) <= chunk_off as i64 && (chunk_off as i64) < start as i64 + n {
                            let v = u32::try_from(n + delta).map_err(|_| EditError::TooLarge)?;
                            put_u32(&mut out, so + 8, v);
                        }
                    }
                    if &c.tag == b"BUDA" && idx > 0 {
                        let p = cs[idx - 1];
                        if &p.tag == b"BUDZ" && p.val.map(|(a, b)| b - a) == Some(4) && p.off + 12 == chunk_off && get_u32(&out, p.off + 8) as usize == old_len {
                            put_u32(&mut out, p.off + 8, new_len);
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Structural self-check used after every patch: every `CHSS` must land on the start of the next channel or
/// group, and the chunk walk must see the same tag sequence as `reference` (same chunks, only values changed).
pub fn check_structure(body: &[u8], reference: Option<&[u8]>) -> Result<(), String> {
    let cs = chunks(body);
    for c in &cs {
        if &c.tag == b"CHSS" {
            if let Some(n) = c.u32(body) {
                let end = c.off + 12 + n as usize;
                match body.get(end..end + 4) {
                    Some(b"CHIX") | Some(b"CHLS") | Some(b"CHCO") => {}
                    _ => return Err(format!("CHSS at {:#x} does not end on a channel boundary", c.off)),
                }
            }
        }
    }
    if let Some(r) = reference {
        let rc = chunks(r);
        if rc.len() != cs.len() || rc.iter().zip(&cs).any(|(a, b)| a.tag != b.tag || a.val.is_some() != b.val.is_some()) {
            return Err("chunk sequence changed".into());
        }
    }
    Ok(())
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

    /// QVRS, A3DG, then two channels each with CHSS, the first holding an STVA and a BUDZ/BUDA pair.
    fn sample() -> Vec<u8> {
        let mut b = chunk(b"QVRS", &63u32.to_le_bytes());
        b.extend_from_slice(b"A3DG");
        let mut ch1 = chunk(b"CHNA", b"URL txt\0");
        ch1.extend(chunk(b"STVA", b"http://example.invalid/a.cgr\0"));
        ch1.extend(chunk(b"BUDZ", &5u32.to_le_bytes()));
        ch1.extend(chunk(b"BUDA", b"hello"));
        b.extend(chunk(b"CHIX", &0u32.to_le_bytes()));
        b.extend_from_slice(b"CHAL");
        b.extend(chunk(b"CHSS", &(ch1.len() as u32).to_le_bytes()));
        b.extend(ch1);
        let ch2 = chunk(b"CHNA", b"Other\0");
        b.extend(chunk(b"CHIX", &1u32.to_le_bytes()));
        b.extend_from_slice(b"CHAL");
        b.extend(chunk(b"CHSS", &(ch2.len() as u32).to_le_bytes()));
        b.extend(ch2);
        b.extend(chunk(b"CHLS", b"2CR8A4C1-2K8E32\0"));
        b
    }

    fn find(body: &[u8], tag: &[u8; 4]) -> Chunk {
        *chunks(body).iter().find(|c| &c.tag == tag && c.val.is_some()).unwrap()
    }

    #[test]
    fn grow_and_shrink_keep_structure() {
        let b = sample();
        check_structure(&b, None).unwrap();
        for new in [&b"x\0"[..], b"deermuda/local/TheEndlessForest/patches/WebInterface3.4.cgr-and-a-much-longer-tail\0"] {
            let cs = chunks(&b);
            let st = find(&b, b"STVA");
            let out = apply(&b, &cs, vec![Edit::Value { chunk_off: st.off, new: new.to_vec() }]).unwrap();
            check_structure(&out, Some(&b)).unwrap();
            assert_eq!(find(&out, b"STVA").value(&out).unwrap(), new);
            // Second channel unchanged and still found.
            assert_eq!(chunks(&out).iter().filter(|c| &c.tag == b"CHNA").count(), 2);
        }
    }

    #[test]
    fn buda_updates_budz() {
        let b = sample();
        let cs = chunks(&b);
        let bu = find(&b, b"BUDA");
        let out = apply(&b, &cs, vec![Edit::Value { chunk_off: bu.off, new: b"hello world".to_vec() }]).unwrap();
        assert_eq!(find(&out, b"BUDZ").u32(&out), Some(11));
        check_structure(&out, Some(&b)).unwrap();
    }

    #[test]
    fn multiple_edits_any_order() {
        let b = sample();
        let cs = chunks(&b);
        let st = find(&b, b"STVA");
        let bu = find(&b, b"BUDA");
        let e1 = Edit::Value { chunk_off: bu.off, new: b"h".to_vec() };
        let e2 = Edit::Value { chunk_off: st.off, new: b"http://a-longer-host.example.invalid:8080/a.cgr\0".to_vec() };
        let x = apply(&b, &cs, vec![e1.clone(), e2.clone()]).unwrap();
        let y = apply(&b, &cs, vec![e2, e1]).unwrap();
        assert_eq!(x, y);
        check_structure(&x, Some(&b)).unwrap();
    }

    #[test]
    fn bad_edits_are_errors() {
        let b = sample();
        let cs = chunks(&b);
        assert!(apply(&b, &cs, vec![Edit::Value { chunk_off: 3, new: vec![] }]).is_err());
        assert!(apply(&b, &cs, vec![Edit::Overwrite { at: b.len() - 1, bytes: vec![0; 8] }]).is_err());
    }
}
