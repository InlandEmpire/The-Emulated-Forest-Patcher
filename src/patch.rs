//! Byte-level patching of one file (no filesystem access here).

use crate::cgr::{chunks, CgrFile, Chunk};
use crate::edit::{self, Edit};
use crate::rules::{self, Config, Kind};
use crate::table::{Site, Target};

/// The `CHES` record of a ChannelCaller that links to a channel inside a dynamically loaded group stores that
/// group's file name in a fixed, zero-padded field at this offset (News.cgr / PreferencesInterface.cgr:
/// "Store News cc" -> "News text" in `.../News.cgr`).
pub const CHES_FILE_FIELD: usize = 0xa0;
pub const CHES_FILE_WIDTH: usize = 260;

/// Value chunks whose text we rewrite.
const TEXT_TAGS: &[&[u8; 4]] = &[b"STVA", b"CHCC", b"BUDA"];

/// A reference found in (or expected at) a concrete place in a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundSite {
    pub tag: [u8; 4],
    /// Index among the value chunks with this tag.
    pub ordinal: u32,
    pub chunk_off: usize,
    /// Fixed field offset inside the value (CHES), or None for "the whole value".
    pub field: Option<usize>,
    pub kind: Kind,
    /// Original text (without the trailing NUL for whole values / fields).
    pub orig: Vec<u8>,
    pub has_nul: bool,
    /// Gets the Deermuda line appended ([`crate::table::LABEL_SITES`]).
    pub label: bool,
}

impl FoundSite {
    /// Text the player reads (or a comment): left unchanged unless it is a label site.
    pub fn is_display(&self) -> bool {
        rules::is_display(&self.tag, &self.kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub offset: usize,
    pub host: &'static str,
    pub context: String,
}

/// Every occurrence of an original host in `data`.
pub fn scan_hosts(data: &[u8]) -> Vec<Hit> {
    let lower = data.to_ascii_lowercase();
    let mut out = Vec::new();
    for h in rules::ORIGINAL_HOSTS {
        let n = h.as_bytes();
        let mut i = 0;
        while let Some(p) = find_from(&lower, n, i) {
            let s = p.saturating_sub(40);
            let e = (p + n.len() + 40).min(data.len());
            let context: String = data[s..e].iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
            out.push(Hit { offset: p, host: h, context });
            i = p + 1;
        }
    }
    out.sort_by_key(|h| h.offset);
    out
}

fn find_from(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() || needle.is_empty() {
        return None;
    }
    // memchr on the first byte, then compare.
    let first = needle[0];
    let mut i = from;
    while i + needle.len() <= hay.len() {
        match hay[i..].iter().position(|&b| b == first) {
            Some(k) => {
                let p = i + k;
                if p + needle.len() <= hay.len() && &hay[p..p + needle.len()] == needle {
                    return Some(p);
                }
                i = p + 1;
            }
            None => return None,
        }
    }
    None
}

fn ordinals(cs: &[Chunk]) -> Vec<u32> {
    let mut counts: std::collections::HashMap<[u8; 4], u32> = std::collections::HashMap::new();
    cs.iter()
        .map(|c| {
            if c.val.is_some() {
                let n = counts.entry(c.tag).or_insert(0);
                *n += 1;
                *n - 1
            } else {
                u32::MAX
            }
        })
        .collect()
}

fn cstr(v: &[u8]) -> &[u8] {
    &v[..v.iter().position(|&b| b == 0).unwrap_or(v.len())]
}

/// Find every rewritable reference in a decrypted body, plus the offsets of host occurrences we cannot rewrite.
pub fn find_sites(body: &[u8]) -> (Vec<FoundSite>, Vec<Hit>) {
    let cs = chunks(body);
    let ords = ordinals(&cs);
    let mut sites = Vec::new();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    for (c, &ord) in cs.iter().zip(&ords) {
        let Some((s, e)) = c.val else { continue };
        let v = &body[s..e];
        if !rules::contains_original_host(v) {
            continue;
        }
        if &c.tag == b"CHES" {
            if v.len() >= CHES_FILE_FIELD + CHES_FILE_WIDTH {
                let f = &v[CHES_FILE_FIELD..CHES_FILE_FIELD + CHES_FILE_WIDTH];
                let st = cstr(f);
                if rules::contains_original_host(st) && f[st.len()..].iter().all(|&b| b == 0) {
                    let kind = rules::classify(st);
                    sites.push(FoundSite { tag: c.tag, ordinal: ord, chunk_off: c.off, field: Some(CHES_FILE_FIELD), kind, orig: st.to_vec(), has_nul: true, label: false });
                    covered.push((s + CHES_FILE_FIELD, s + CHES_FILE_FIELD + st.len()));
                }
            }
            continue;
        }
        if !TEXT_TAGS.contains(&&c.tag) {
            continue;
        }
        let has_nul = v.last() == Some(&0);
        let st = if has_nul { &v[..v.len() - 1] } else { v };
        if st.contains(&0) {
            continue; // not a plain string
        }
        let kind = rules::classify(st);
        sites.push(FoundSite { tag: c.tag, ordinal: ord, chunk_off: c.off, field: None, kind, orig: st.to_vec(), has_nul, label: false });
        covered.push((s, e));
    }
    let unpatchable = scan_hosts(body).into_iter().filter(|h| !covered.iter().any(|&(a, b)| a <= h.offset && h.offset < b)).collect();
    (sites, unpatchable)
}

/// Original-host occurrences that the game uses: every occurrence except those inside text the player reads or a
/// comment, which are left as the game ships them.
pub fn functional_hits(body: &[u8]) -> Vec<Hit> {
    let (sites, _) = find_sites(body);
    let cs = chunks(body);
    let display: Vec<(usize, usize)> = sites
        .iter()
        .filter(|s| s.is_display())
        .filter_map(|s| cs.iter().find(|c| c.off == s.chunk_off).and_then(|c| c.val))
        .collect();
    scan_hosts(body).into_iter().filter(|h| !display.iter().any(|&(a, b)| a <= h.offset && h.offset < b)).collect()
}

/// The new text of a site, or None to leave it unchanged.
fn new_text(site: &FoundSite, cfg: &Config) -> Option<Vec<u8>> {
    if site.label {
        let mut v = site.orig.clone();
        v.extend(rules::label(cfg));
        Some(v)
    } else if site.is_display() {
        None
    } else {
        Some(rules::rewrite(&site.kind, &site.orig, cfg))
    }
}

/// Build the edits for `sites` (all located in the original body). `values` gives None for "leave as it is".
fn edits_for(body: &[u8], sites: &[FoundSite], values: impl Fn(&FoundSite) -> Option<Vec<u8>>) -> Result<Vec<Edit>, String> {
    let mut edits = Vec::new();
    for site in sites {
        let Some(mut v) = values(site) else { continue };
        match site.field {
            Some(fo) => {
                if v.len() + 1 > CHES_FILE_WIDTH {
                    return Err(format!("path too long for the CHES field ({} bytes)", v.len()));
                }
                v.resize(CHES_FILE_WIDTH, 0);
                let at = site.chunk_off + 8 + fo;
                if at + CHES_FILE_WIDTH > body.len() {
                    return Err("CHES field out of range".into());
                }
                edits.push(Edit::Overwrite { at, bytes: v });
            }
            None => {
                if site.has_nul {
                    v.push(0);
                }
                edits.push(Edit::Value { chunk_off: site.chunk_off, new: v });
            }
        }
    }
    Ok(edits)
}

/// Rewrite all `sites` of `body` for `cfg`.
pub fn patch_body(body: &[u8], sites: &[FoundSite], cfg: &Config) -> Result<Vec<u8>, String> {
    let cs = chunks(body);
    let edits = edits_for(body, sites, |s| new_text(s, cfg))?;
    let out = edit::apply(body, &cs, edits).map_err(|e| e.to_string())?;
    edit::check_structure(&out, Some(body))?;
    Ok(out)
}

/// Locate the table's sites in a body (original or patched: only values differ). With `expect_original`, also
/// check that each site still holds the original text (the "context" check before patching).
pub fn locate(body: &[u8], sites: &[Site], expect_original: bool) -> Result<Vec<FoundSite>, String> {
    let cs = chunks(body);
    let ords = ordinals(&cs);
    let mut out = Vec::new();
    for site in sites {
        let idx = cs
            .iter()
            .zip(&ords)
            .position(|(c, &o)| c.tag == site.tag && o == site.ordinal && c.val.is_some())
            .ok_or_else(|| format!("{} #{} not found", String::from_utf8_lossy(&site.tag), site.ordinal))?;
        let c = cs[idx];
        let (s, e) = c.val.unwrap_or((0, 0));
        let v = &body[s..e];
        let (kind, orig, has_nul) = if site.text.is_empty() {
            (rules::classify(site.orig), site.orig.to_vec(), site.field != 0 || v.last() == Some(&0))
        } else {
            let subs: Vec<(usize, Vec<u8>)> = site.text.iter().map(|(a, b)| (*a as usize, b.to_vec())).collect();
            (Kind::Text { subs }, Vec::new(), v.last() == Some(&0))
        };
        let field = if site.field == 0 { None } else { Some(site.field as usize) };
        let mut fs = FoundSite { tag: site.tag, ordinal: site.ordinal, chunk_off: c.off, field, kind, orig, has_nul, label: false };
        if let Kind::Text { .. } = fs.kind {
            if expect_original {
                fs.orig = if fs.has_nul { v[..v.len() - 1].to_vec() } else { v.to_vec() };
                if let Kind::Text { subs } = &fs.kind {
                    for (at, sub) in subs {
                        if fs.orig.get(*at..at + sub.len()) != Some(&sub[..]) {
                            return Err(format!("unexpected text in {} #{}", String::from_utf8_lossy(&site.tag), site.ordinal));
                        }
                    }
                }
            }
        } else if expect_original {
            let cur = match field {
                Some(fo) => v.get(fo..fo + CHES_FILE_WIDTH).map(cstr).unwrap_or(&[]),
                None => cstr(v),
            };
            // Prefix-only sites (dynamic URLs) are identified by prefix + SHA-256 of the whole value.
            let ok = if site.sha256.is_empty() { cur == site.orig } else { cur.starts_with(site.orig) && crate::util::sha256_hex(cur) == site.sha256 };
            if !ok {
                return Err(format!("unexpected value in {} #{}", String::from_utf8_lossy(&site.tag), site.ordinal));
            }
            fs.orig = cur.to_vec();
        }
        out.push(fs);
    }
    Ok(out)
}

/// The current text of a located site (whole value without NUL, or the CHES field string).
pub fn current_text(body: &[u8], site: &FoundSite) -> Vec<u8> {
    let cs = chunks(body);
    let Some(c) = cs.iter().find(|c| c.off == site.chunk_off) else { return Vec::new() };
    let Some(v) = c.value(body) else { return Vec::new() };
    match site.field {
        Some(fo) => v.get(fo..fo + CHES_FILE_WIDTH).map(cstr).unwrap_or(&[]).to_vec(),
        None => {
            if site.has_nul && v.last() == Some(&0) {
                v[..v.len() - 1].to_vec()
            } else {
                v.to_vec()
            }
        }
    }
}

/// Turn a patched body back into the original: every table site gets its original text back. Rewritten text sites
/// (data buffers, and the display text tef-modder 0.2 and older rewrote) need the config that produced them; text
/// left unchanged only loses the Deermuda line, if it has one.
pub fn unpatch_body(body: &[u8], sites: &[Site], cfg: &Config) -> Result<Vec<u8>, String> {
    let found = locate(body, sites, false)?;
    let cs = chunks(body);
    let mut originals = Vec::new();
    for fs in &found {
        let orig = match &fs.kind {
            Kind::Text { subs } => {
                let cur = current_text(body, fs);
                let cur = rules::strip_label(&cur);
                let untouched = subs.iter().all(|(at, sub)| cur.get(*at..at + sub.len()) == Some(&sub[..]));
                if untouched {
                    cur.to_vec()
                } else {
                    rules::unrewrite_text(subs, cur, cfg).ok_or("text does not match the configured host")?
                }
            }
            // The patch kept path + query; put the original `http://host` prefix back in front of them.
            Kind::Dynamic { prefix_len } => {
                let cur = current_text(body, fs);
                let after = cur.strip_prefix(b"http://".as_slice()).ok_or("dynamic URL without http://")?;
                let rest = &after[after.iter().position(|&b| b == b'/').unwrap_or(after.len())..];
                let mut v = fs.orig[..(*prefix_len).min(fs.orig.len())].to_vec();
                v.extend_from_slice(rest);
                v
            }
            _ => fs.orig.clone(),
        };
        originals.push(orig);
    }
    let mut edits = edits_for(body, &found, |s| {
        let i = found.iter().position(|f| f.chunk_off == s.chunk_off && f.field == s.field).unwrap_or(0);
        Some(originals[i].clone())
    })?;
    // has_nul for whole values: keep whatever the patched value had.
    for (e, fs) in edits.iter_mut().zip(&found) {
        if let (Edit::Value { new, .. }, None) = (e, fs.field) {
            let cur_has_nul = cs.iter().find(|c| c.off == fs.chunk_off).and_then(|c| c.value(body)).map_or(false, |v| v.last() == Some(&0));
            if cur_has_nul && new.last() != Some(&0) {
                new.push(0);
            } else if !cur_has_nul && new.last() == Some(&0) {
                new.pop();
            }
        }
    }
    let out = edit::apply(body, &cs, edits).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Read the configuration back out of a patched file: (http authority, offline?) where the sites tell.
pub fn infer_config(body: &[u8], sites: &[Site]) -> (Option<String>, Option<bool>, Option<String>) {
    let Ok(found) = locate(body, sites, false) else { return (None, None, None) };
    let (mut auth, mut offline, mut dp) = (None, None, None);
    for fs in &found {
        let cur = current_text(body, fs);
        let cur_s = String::from_utf8_lossy(&cur).into_owned();
        match &fs.kind {
            Kind::Static { online_rel, local_rel } => {
                if rules::is_local_ref(&cur_s, local_rel) {
                    offline = Some(true);
                } else if let Some(rest) = cur_s.strip_prefix("http://") {
                    let suffix = format!("/TheEndlessForest/{online_rel}");
                    if let Some(a) = rest.strip_suffix(&suffix) {
                        auth.get_or_insert(a.to_string());
                        offline = Some(false);
                    }
                }
            }
            Kind::Dynamic { .. } => {
                // The original path always starts with '/', so the authority is everything up to it.
                if let Some(r) = cur_s.strip_prefix("http://") {
                    let a = r.split('/').next().unwrap_or("");
                    if !a.is_empty() {
                        auth.get_or_insert(a.to_string());
                    }
                }
            }
            Kind::DpHost => {
                dp.get_or_insert(cur_s);
            }
            Kind::Text { .. } => {}
        }
    }
    (auth, offline, dp)
}

/// Current values of the static-file sites that point at local copies.
pub fn local_refs(body: &[u8], sites: &[Site]) -> Vec<String> {
    let Ok(found) = locate(body, sites, false) else { return Vec::new() };
    found
        .iter()
        .filter_map(|fs| match &fs.kind {
            Kind::Static { local_rel, .. } => {
                let cur = String::from_utf8_lossy(&current_text(body, fs)).into_owned();
                rules::is_local_ref(&cur, local_rel).then_some(cur)
            }
            _ => None,
        })
        .collect()
}

/// Patch a whole local-copy file (bootstrap originals): generic, no table. `.cgr` files are rewritten through
/// their chunks; anything else is treated as text.
pub fn patch_local_copy(name: &str, data: &[u8], cfg: &Config) -> Result<Vec<u8>, String> {
    if name.to_ascii_lowercase().ends_with(".cgr") {
        let mut f = CgrFile::parse(data).map_err(|e| e.to_string())?;
        let (sites, bad) = find_sites(&f.body);
        if let Some(h) = bad.first() {
            return Err(format!("{name}: cannot rewrite reference to {} at {:#x} ({})", h.host, h.offset, h.context));
        }
        f.body = patch_body(&f.body, &sites, cfg)?;
        let out = f.to_bytes();
        let check = CgrFile::parse(&out).map_err(|e| e.to_string())?;
        if !functional_hits(&check.body).is_empty() || !scan_hosts(&check.trailer).is_empty() {
            return Err(format!("{name}: original hosts remain after patching"));
        }
        Ok(out)
    } else {
        let subs = rules::text_subs(data);
        let out = rules::rewrite(&Kind::Text { subs }, data, cfg);
        if !scan_hosts(&out).is_empty() {
            return Err(format!("{name}: original hosts remain after patching"));
        }
        Ok(out)
    }
}

/// Patch an installed target (original bytes in, patched bytes out) and prove it: no host the game uses remains,
/// structure is intact, and unpatching gives back the exact original.
pub fn patch_target(target: &Target, original: &[u8], cfg: &Config) -> Result<Vec<u8>, String> {
    let mut f = CgrFile::parse(original).map_err(|e| e.to_string())?;
    let mut sites = locate(&f.body, target.sites, true)?;
    for s in &mut sites {
        s.label = crate::table::is_label_site(target.rel, &s.tag, s.ordinal);
    }
    let orig_body = f.body.clone();
    f.body = patch_body(&f.body, &sites, cfg)?;
    let out = f.to_bytes();
    let g = CgrFile::parse(&out).map_err(|e| e.to_string())?;
    if let Some(h) = functional_hits(&g.body).first().or(scan_hosts(&g.trailer).first()) {
        return Err(format!("reference to {} remains at {:#x}: {}", h.host, h.offset, h.context));
    }
    let back = unpatch_body(&g.body, target.sites, cfg)?;
    if back != orig_body {
        return Err("internal check failed: patch is not reversible".into());
    }
    Ok(out)
}

/// Reverse-patch an installed target for one candidate config; returns the restored bytes.
pub fn unpatch_target(target: &Target, patched: &[u8], cfg: &Config) -> Result<Vec<u8>, String> {
    let mut f = CgrFile::parse(patched).map_err(|e| e.to_string())?;
    f.body = unpatch_body(&f.body, target.sites, cfg)?;
    Ok(f.to_bytes())
}
