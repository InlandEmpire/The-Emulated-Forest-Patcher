//! Quest3D `.cgr` container (The Endless Forest 3).
//!
//! Scrambled file: `__3_NEWP`, header chunks `tag u32-len value` (`NFCT`, `NPDS` = body length, `NPMS`, `NPNE`,
//! `NPE3`), then `NPDS` bytes of body, then an optional plaintext trailer (`__METADATA__\0<guid>\0<16 bytes>` on
//! 11 of the installed graphs; it is not a checksum: the 16 bytes are a random v4 GUID). With `NPE3` = 1 the body
//! is run through a byte permutation built by Fisher-Yates with MSVC `rand()` after `srand(body length)`
//! (HighPoly.dll 0x1000B956), so a patch that changes the length needs a fresh permutation and a new `NPDS`.
//! Plain files (the downloaded patches) are the bare chunk stream starting `QVRS`.
//!
//! The decryption/permutation code is ported from tef-emulator's `tef-cgr` crate (GPL-3.0).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CgrError {
    UnknownMagic,
    Truncated(&'static str),
    UnsupportedEncryption([u8; 4]),
    MissingBodySize,
}

impl std::fmt::Display for CgrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CgrError::UnknownMagic => write!(f, "not a .cgr file (unknown magic)"),
            CgrError::Truncated(w) => write!(f, "truncated .cgr ({w})"),
            CgrError::UnsupportedEncryption(t) => write!(f, "unsupported .cgr encryption {}", String::from_utf8_lossy(t)),
            CgrError::MissingBodySize => write!(f, ".cgr header has no NPDS"),
        }
    }
}

impl std::error::Error for CgrError {}

/// MSVC CRT `rand()`.
struct MsRand(u32);
impl MsRand {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(214_013).wrapping_add(2_531_011);
        (self.0 >> 16) & 0x7fff
    }
}

/// The encryption permutation for a body of `len` bytes (`encrypted = table[plain]`).
pub fn permutation(len: u32) -> [u8; 256] {
    let mut r = MsRand(len);
    let mut a: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut b = [0u8; 256];
    for i in 0..256usize {
        let top = 255 - i;
        if i <= 0xFD {
            let x = (r.next() % top as u32) as usize;
            b[i] = a[x];
            a[x] = a[top];
        } else {
            b[i] = a[top];
        }
    }
    b
}

fn invert(t: &[u8; 256]) -> [u8; 256] {
    let mut inv = [0u8; 256];
    for (i, &v) in t.iter().enumerate() {
        inv[v as usize] = i as u8;
    }
    inv
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Container {
    /// Bare `QVRS` chunk stream (the downloaded patch files).
    Plain,
    /// `__3_NEWP` + header chunks (in file order) + body (+ trailer).
    Newp { header: Vec<([u8; 4], Vec<u8>)>, scrambled: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CgrFile {
    pub container: Container,
    /// The decrypted chunk stream (starts with `QVRS`).
    pub body: Vec<u8>,
    /// Bytes after the `NPDS`-sized body, kept verbatim.
    pub trailer: Vec<u8>,
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o.checked_add(4)?).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

impl CgrFile {
    /// Parse any .cgr. Never panics.
    pub fn parse(file: &[u8]) -> Result<CgrFile, CgrError> {
        if file.starts_with(b"QVRS") {
            return Ok(CgrFile { container: Container::Plain, body: file.to_vec(), trailer: Vec::new() });
        }
        if !file.starts_with(b"__3_NEWP") {
            return Err(CgrError::UnknownMagic);
        }
        let mut o = 8usize;
        let mut header = Vec::new();
        let scrambled;
        loop {
            let tag = file.get(o..o + 4).ok_or(CgrError::Truncated("header tag"))?;
            let len = u32_at(file, o + 4).ok_or(CgrError::Truncated("header length"))? as usize;
            let start = o + 8;
            let end = start.checked_add(len).ok_or(CgrError::Truncated("header value"))?;
            let val = file.get(start..end).ok_or(CgrError::Truncated("header value"))?;
            let t = [tag[0], tag[1], tag[2], tag[3]];
            header.push((t, val.to_vec()));
            o = end;
            match &t {
                b"NPE3" => {
                    scrambled = val.first().copied().unwrap_or(0) != 0;
                    break;
                }
                b"NPE2" | b"NPEN" | b"NPCD" => return Err(CgrError::UnsupportedEncryption(t)),
                _ => {}
            }
            if header.len() > 64 {
                return Err(CgrError::Truncated("no NPE3 in header"));
            }
        }
        let npds = header
            .iter()
            .find(|(t, _)| t == b"NPDS")
            .and_then(|(_, v)| if v.len() == 4 { Some(u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize) } else { None })
            .ok_or(CgrError::MissingBodySize)?;
        let body_end = o.checked_add(npds).ok_or(CgrError::Truncated("body"))?;
        let raw = file.get(o..body_end).ok_or(CgrError::Truncated("body"))?;
        let body = if scrambled {
            let inv = invert(&permutation(npds as u32));
            raw.iter().map(|&b| inv[b as usize]).collect()
        } else {
            raw.to_vec()
        };
        Ok(CgrFile { container: Container::Newp { header, scrambled }, body, trailer: file[body_end..].to_vec() })
    }

    /// Serialize: `NPDS` is set to the current body length and the body is scrambled with that length's
    /// permutation. For an unmodified parse this reproduces the input byte for byte (tested on every installed
    /// graph).
    pub fn to_bytes(&self) -> Vec<u8> {
        match &self.container {
            Container::Plain => {
                let mut v = self.body.clone();
                v.extend_from_slice(&self.trailer);
                v
            }
            Container::Newp { header, scrambled } => {
                let mut out = Vec::with_capacity(self.body.len() + 128 + self.trailer.len());
                out.extend_from_slice(b"__3_NEWP");
                for (tag, val) in header {
                    out.extend_from_slice(tag);
                    if tag == b"NPDS" {
                        out.extend_from_slice(&4u32.to_le_bytes());
                        out.extend_from_slice(&(self.body.len() as u32).to_le_bytes());
                    } else {
                        out.extend_from_slice(&(val.len() as u32).to_le_bytes());
                        out.extend_from_slice(val);
                    }
                }
                if *scrambled {
                    let t = permutation(self.body.len() as u32);
                    out.extend(self.body.iter().map(|&b| t[b as usize]));
                } else {
                    out.extend_from_slice(&self.body);
                }
                out.extend_from_slice(&self.trailer);
                out
            }
        }
    }

    /// A scrambled file in the engine's standard header layout (tests and synthetic fixtures).
    pub fn new_scrambled(body: Vec<u8>) -> CgrFile {
        let header = vec![
            (*b"NFCT", 0u32.to_le_bytes().to_vec()),
            (*b"NPDS", (body.len() as u32).to_le_bytes().to_vec()),
            (*b"NPMS", vec![0; 4]),
            (*b"NPNE", vec![1]),
            (*b"NPE3", vec![1]),
        ];
        CgrFile { container: Container::Newp { header, scrambled: true }, body, trailer: Vec::new() }
    }
}

fn is_tag(b: &[u8]) -> bool {
    b.len() == 4 && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

/// One chunk of the stream. `val` is the value range for length-prefixed chunks, None for bare markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub tag: [u8; 4],
    pub off: usize,
    pub val: Option<(usize, usize)>,
}

impl Chunk {
    pub fn value<'a>(&self, body: &'a [u8]) -> Option<&'a [u8]> {
        self.val.and_then(|(s, e)| body.get(s..e))
    }
    pub fn u32(&self, body: &[u8]) -> Option<u32> {
        self.value(body).filter(|v| v.len() == 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }
}

/// Walk the chunk stream (same rule as tef-cgr): a tag whose length fits and lands on another tag (or the end) is
/// a length chunk, otherwise a bare marker. Bytes that are not a tag are skipped. Never panics.
pub fn chunks(body: &[u8]) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let n = body.len();
    while i + 4 <= n {
        let tag = &body[i..i + 4];
        if !is_tag(tag) {
            i += 1;
            continue;
        }
        let t = [tag[0], tag[1], tag[2], tag[3]];
        if i + 8 <= n {
            let len = u32::from_le_bytes([body[i + 4], body[i + 5], body[i + 6], body[i + 7]]) as usize;
            if let Some(j) = (i + 8).checked_add(len) {
                if len < n && j <= n && (j == n || (j + 4 <= n && is_tag(&body[j..j + 4]))) {
                    out.push(Chunk { tag: t, off: i, val: Some((i + 8, j)) });
                    i = j;
                    continue;
                }
            }
        }
        out.push(Chunk { tag: t, off: i, val: None });
        i += 4;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn chunk(tag: &[u8; 4], v: &[u8]) -> Vec<u8> {
        let mut o = tag.to_vec();
        o.extend_from_slice(&(v.len() as u32).to_le_bytes());
        o.extend_from_slice(v);
        o
    }

    #[test]
    fn known_plaintext() {
        // 443-byte body of engine/network/Common/Session ID.cgr: 0x00 encrypts to 0xD2, "S" to 0x1F, "e" to 0x2B.
        let t = permutation(443);
        assert_eq!((t[0x00], t[b'S' as usize], t[b'e' as usize], t[b's' as usize]), (0xD2, 0x1F, 0x2B, 0x8E));
    }

    #[test]
    fn roundtrip_with_trailer() {
        let mut body = b"QVRS".to_vec();
        body.extend_from_slice(&63u32.to_le_bytes());
        body.extend(chunk(b"STVA", b"hello\0"));
        let mut f = CgrFile::new_scrambled(body.clone());
        f.trailer = b"__METADATA__\0xyz".to_vec();
        let bytes = f.to_bytes();
        let g = CgrFile::parse(&bytes).unwrap();
        assert_eq!(g.body, body);
        assert_eq!(g.trailer, f.trailer);
        assert_eq!(g.to_bytes(), bytes);
    }

    #[test]
    fn garbage_never_panics() {
        let mut x = 7u32;
        for n in 0..3000 {
            let b: Vec<u8> = (0..n % 131)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (x >> 16) as u8
                })
                .collect();
            let _ = CgrFile::parse(&b);
            let _ = chunks(&b);
            let mut f = b"__3_NEWP".to_vec();
            f.extend_from_slice(&b);
            let _ = CgrFile::parse(&f);
            let mut f = b"__3_NEWPNPDS\x04\x00\x00\x00".to_vec();
            f.extend_from_slice(&b);
            let _ = CgrFile::parse(&f);
        }
        // Truncations of a valid file.
        let full = CgrFile::new_scrambled(b"QVRS\x04\x00\x00\x00?\x00\x00\x00".to_vec()).to_bytes();
        for k in 0..full.len() {
            let _ = CgrFile::parse(&full[..k]);
        }
    }
}
