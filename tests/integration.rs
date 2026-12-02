//! End-to-end tests on a synthetic install (no game files needed, no network), plus read-only checks against the
//! real installed client when it is present on this machine (patching happens in memory only).

use deermuda_launcher::cgr::{chunks, CgrFile};
use deermuda_launcher::edit::{self, Edit};
use deermuda_launcher::patch;
use deermuda_launcher::patcher::{self, FileState};
use deermuda_launcher::rules::{self, Config, Kind, Server, ORIGINALS};
use deermuda_launcher::sources::{Obtained, Originals};
use deermuda_launcher::table::{Site, Target};
use deermuda_launcher::util::{join_rel, sha256_hex};
use std::path::{Path, PathBuf};

/// The file whose Network-page texts get the Deermuda line (see `table::LABEL_SITES`).
const OPTIONS: &str = "data/Assets/Text/Options.cgr";

fn chunk(tag: &[u8; 4], v: &[u8]) -> Vec<u8> {
    let mut o = tag.to_vec();
    o.extend_from_slice(&(v.len() as u32).to_le_bytes());
    o.extend_from_slice(v);
    o
}

fn channel(idx: u32, inner: Vec<u8>) -> Vec<u8> {
    let mut b = chunk(b"CHIX", &idx.to_le_bytes());
    b.extend(chunk(b"CHID", &[7; 16]));
    b.extend_from_slice(b"CHAL");
    b.extend(chunk(b"CHSS", &(inner.len() as u32).to_le_bytes()));
    b.extend(inner);
    b
}

fn graph(channels: Vec<Vec<u8>>) -> Vec<u8> {
    let mut b = chunk(b"QVRS", &63u32.to_le_bytes());
    b.extend_from_slice(b"A3DG");
    b.extend(chunk(b"CGGG", &[1; 16]));
    for (i, c) in channels.into_iter().enumerate() {
        b.extend(channel(i as u32, c));
    }
    b.extend(chunk(b"CHLS", b"2CR8A4C1-2K8E32\0"));
    b.extend(chunk(b"CINA", b"Synthetic\0"));
    b.extend_from_slice(b"PROD");
    b
}

fn stva(name: &str, value: &[u8]) -> Vec<u8> {
    let mut v = chunk(b"CHNA", format!("{name}\0").as_bytes());
    let mut s = value.to_vec();
    s.push(0);
    v.extend(chunk(b"STVA", &s));
    v
}

fn ches(file: &[u8]) -> Vec<u8> {
    let mut rec = vec![0u8; 696];
    rec[..8].copy_from_slice(b"Caller A");
    rec[0x50..0x59].copy_from_slice(b"Linked tx");
    rec[0xa0..0xa0 + file.len()].copy_from_slice(file);
    let mut v = chunk(b"CHNA", b"Caller A\0");
    v.extend(chunk(b"CHES", &rec));
    v
}

/// Graph A: every kind of reference the real graphs have, in one file. All values are synthetic except the
/// original host names / URLs, which are what the patcher looks for.
fn graph_a() -> Vec<u8> {
    let ticket_default = b"0000\nthalia.ion.lu\nSome Event\n";
    let mut buda = chunk(b"BUDZ", &(ticket_default.len() as u32).to_le_bytes());
    buda.extend(chunk(b"BUDA", ticket_default));
    graph(vec![
        stva("Online Group File Name", b"http://Tale-of-Tales.com/TheEndlessForest/patches/WebInterface3.4.cgr"),
        stva("URL txt", b"http://Tale-of-Tales.com/TheEndlessForest/patches/WebBasedObjects3.3.cgr"),
        stva("Script Path txt", b"http://tale-of-tales.com/TheEndlessForest/register/"),
        stva("Dev", b"http://tale-of-tales.com/TheEndlessForest/register/logingetdataDEV.php?name=someone&pass=secret"),
        stva("Ticket File Path txt", b"http://tale-of-tales.com/TheEndlessForest/register/ticket.txt"),
        stva("Server IP txt", b"thalia.ion.lu"),
        stva("Group File Name", b"http://Tale-of-Tales.com/TheEndlessForest/News.cgr"),
        ches(b"http://Tale-of-Tales.com/TheEndlessForest/News.cgr"),
        stva("English txt", b"\xa9 Example Studio 2004\r\nhttp://Tale-of-Tales.com/TheEndlessForest"),
        stva("Unrelated", b"data/Characters/Deer1.cgr"),
        buda,
    ])
}

const CREDITS: &[u8] = b"CREDITS\r\nSome Studio\r\nhttp://Tale-of-Tales.com/TheEndlessForest";
const NETWORK_INFO: &[u8] = b"Connecting connects you.\r\n\r\nMore at\r\nhttp://Tale-of-Tales.com/TheEndlessForest\r\n";

/// Graph B, shaped like Options.cgr: text only, a credits text (STVA #0) and the Network info text at STVA #33,
/// stored with a __METADATA__ trailer.
fn graph_b() -> Vec<u8> {
    let mut chans = vec![stva("Credits txt", CREDITS)];
    for i in 1..33 {
        chans.push(stva(&format!("Filler {i}"), b"nothing here"));
    }
    chans.push(stva("Network Info Text", NETWORK_INFO));
    graph(chans)
}

fn leak_sites(found: &[patch::FoundSite]) -> &'static [Site] {
    let v: Vec<Site> = found
        .iter()
        .map(|s| match &s.kind {
            Kind::Text { subs } => {
                let t: Vec<(u32, &'static [u8])> = subs.iter().map(|(a, b)| (*a as u32, &*Box::leak(b.clone().into_boxed_slice()))).collect();
                Site { tag: s.tag, ordinal: s.ordinal, field: s.field.unwrap_or(0) as u32, orig: b"", sha256: "", text: Box::leak(t.into_boxed_slice()) }
            }
            // Same form as the generated table: prefix + hash.
            Kind::Dynamic { prefix_len } => Site {
                tag: s.tag,
                ordinal: s.ordinal,
                field: s.field.unwrap_or(0) as u32,
                orig: Box::leak(s.orig[..*prefix_len].to_vec().into_boxed_slice()),
                sha256: Box::leak(sha256_hex(&s.orig).into_boxed_str()),
                text: &[],
            },
            _ => Site { tag: s.tag, ordinal: s.ordinal, field: s.field.unwrap_or(0) as u32, orig: Box::leak(s.orig.clone().into_boxed_slice()), sha256: "", text: &[] },
        })
        .collect();
    Box::leak(v.into_boxed_slice())
}

fn target_for(rel: &'static str, file: &[u8]) -> Target {
    let f = CgrFile::parse(file).unwrap();
    let (sites, bad) = patch::find_sites(&f.body);
    assert!(bad.is_empty(), "{bad:?}");
    Target { rel, size: file.len() as u64, sha256: Box::leak(sha256_hex(file).into_boxed_str()), sites: leak_sites(&sites) }
}

struct Fixture {
    dir: PathBuf,
    targets: Vec<Target>,
    originals: Originals,
    orig_bytes: Vec<(&'static str, Vec<u8>)>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dcp-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("engine/sub")).unwrap();
    std::fs::create_dir_all(dir.join("data/Assets/Text")).unwrap();
    std::fs::write(dir.join("ForestViewer.exe"), b"MZ").unwrap();
    let a = CgrFile::new_scrambled(graph_a()).to_bytes();
    let mut fb = CgrFile::new_scrambled(graph_b());
    fb.trailer = b"__METADATA__\x007E93C628-1E42-44C7-B242-3565000C61D5\x00abcdefghijklmnop".to_vec();
    let b = fb.to_bytes();
    std::fs::write(dir.join("engine/sub/A.cgr"), &a).unwrap();
    std::fs::write(join_rel(&dir, OPTIONS), &b).unwrap();
    // An untouched graph that must never be written.
    std::fs::write(dir.join("data/C.cgr"), CgrFile::new_scrambled(graph(vec![stva("x", b"y")])).to_bytes()).unwrap();
    let targets = vec![target_for("engine/sub/A.cgr", &a), target_for(OPTIONS, &b)];
    // Synthetic startup originals.
    let wi = graph(vec![
        stva("URL txt", b"http://Tale-of-Tales.com/TheEndlessForest/patches/WebBasedObjects3.4.cgr"),
        stva("Telenet URL txt", b"http://users.telenet.be/Tale-of-Tales/WebBasedObjects3.4.cgr"),
    ]);
    let mut cc = chunk(b"CHNA", b"Server IP txt\0");
    cc.extend(chunk(b"CHCC", b"a comment naming thalia.ion.lu\0"));
    cc.extend(chunk(b"STVA", b"thalia.ion.lu\0"));
    let wbo = graph(vec![stva("IP address url", b"http://tale-of-tales.com/TheEndlessForest/patches/server_ip.txt"), cc, stva("Server IP txt", b"80.90.47.170")]);
    let news = graph(vec![stva("Update txt", b"Some text mentioning www.Tale-of-Tales.com/TheEndlessForest.")]);
    // Same shape as the real ticket.txt (5 CRLF lines, two of them hosts), synthetic content.
    let ticket = b"code0000\r\ntales2.demo.ibbt.be\r\nAn Event\r\n----\r\nthalia.ion.lu".to_vec();
    let mut originals = Originals::default();
    for (rel, data) in [(ORIGINALS[0].rel, wi), (ORIGINALS[1].rel, wbo), (ORIGINALS[2].rel, news), (ORIGINALS[3].rel, ticket)] {
        originals.files.insert(rel, Obtained { sha256: sha256_hex(&data), data, source: "test".into(), warning: None });
    }
    Fixture { orig_bytes: vec![("engine/sub/A.cgr", a), (OPTIONS, b)], dir, targets, originals }
}

fn cfg(s: &str) -> Config {
    Config::new(Server::parse(s).unwrap())
}

/// The config apply() really uses for this install (absolute local base).
fn eff(dir: &Path, c: &Config) -> Config {
    let mut c = c.clone();
    c.local_base = patcher::absolute_local_base(dir);
    c
}

fn read(dir: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(join_rel(dir, rel)).unwrap()
}

fn body(dir: &Path, rel: &str) -> Vec<u8> {
    CgrFile::parse(&read(dir, rel)).unwrap().body
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn assert_original(fx: &Fixture) {
    for (rel, b) in &fx.orig_bytes {
        assert_eq!(&read(&fx.dir, rel), b, "{rel} not byte-identical to the original");
    }
}

/// The NUL-terminated value of the `ordinal`-th STVA of a body.
fn stva_value(body: &[u8], ordinal: usize) -> Vec<u8> {
    let c = chunks(body).into_iter().filter(|c| &c.tag == b"STVA" && c.val.is_some()).nth(ordinal).unwrap();
    let v = c.value(body).unwrap();
    v[..v.len() - 1].to_vec()
}

#[test]
fn apply_then_restore_from_backup() {
    let fx = fixture("apply");
    let mut log = Vec::new();
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
    let rep = patcher::apply(&fx.dir, &fx.targets, &cfg("forest.example.org:8080"), &fx.originals, &mut |l| log.push(l)).unwrap();
    assert_eq!(rep.remaining, 0, "{log:#?}");
    assert_eq!(patcher::verify(&fx.dir).len(), 0);
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> forest.example.org:8080", "{st:?}");
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    // Static -> local path; dynamic -> custom host with path+query kept; DirectPlay host -> host only.
    let a = body(&fx.dir, "engine/sub/A.cgr");
    // Local references are absolute paths into this install (the loader does not find relative ones).
    let base = patcher::absolute_local_base(&fx.dir);
    assert!(Path::new(&base).is_absolute() && base.ends_with("\\deermuda\\local\\TheEndlessForest"));
    assert!(has(&a, format!("{base}\\patches\\WebInterface3.4.cgr\0").as_bytes()));
    assert!(has(&a, format!("{base}\\patches\\WebBasedObjects3.4.cgr\0").as_bytes()));
    assert!(has(&a, format!("{base}\\News.cgr").as_bytes())); // also inside the CHES group link
    // Web requests go to the launcher's bridge (which carries them to the server encrypted), not to the server.
    assert!(has(&a, b"http://127.0.0.77/TheEndlessForest/register/logingetdataDEV.php?name=someone&pass=secret\0"));
    assert!(!has(&a, b"http://forest.example.org"));
    assert_eq!(st.ready_for.as_deref(), Some("forest.example.org:8080"));
    assert!(has(&a, b"STVA\x13\x00\x00\x00forest.example.org\0"));
    assert!(has(&a, b"0000\nforest.example.org\nSome Event\n")); // data buffer: rewritten
    // Text the player reads is left exactly as it was, original website included.
    assert!(has(&a, b"\xa9 Example Studio 2004\r\nhttp://Tale-of-Tales.com/TheEndlessForest\0"));
    let b = body(&fx.dir, OPTIONS);
    assert_eq!(stva_value(&b, 0), CREDITS);
    // ...except the one Deermuda line on the Network page.
    let mut want = NETWORK_INFO.to_vec();
    want.extend_from_slice(b"\r\n\r\nDeermuda patch active - server: forest.example.org:8080");
    assert_eq!(stva_value(&b, 33), want);
    edit::check_structure(&a, None).unwrap();
    edit::check_structure(&b, None).unwrap();
    // Local copies, server_ip.txt in the original format; display text in them untouched too.
    let local = |r: &str| read(&fx.dir, &format!("deermuda/local/TheEndlessForest/{r}"));
    assert_eq!(local("patches/server_ip.txt"), b"forest.example.org");
    assert_eq!(local("register/ticket.txt"), b"code0000\r\nforest.example.org\r\nAn Event\r\n----\r\nforest.example.org");
    let wi = CgrFile::parse(&local("patches/WebInterface3.4.cgr")).unwrap().body;
    assert!(has(&wi, format!("{base}\\patches\\WebBasedObjects3.4.cgr\0").as_bytes()));
    assert_eq!(local("News.cgr"), fx.originals.files["News.cgr"].data, "the news text is not changed");
    let wbo = CgrFile::parse(&local("patches/WebBasedObjects3.4.cgr")).unwrap().body;
    assert!(has(&wbo, b"a comment naming thalia.ion.lu\0"));
    // Backups are byte-exact; the untouched graph was not written.
    for (rel, b) in &fx.orig_bytes {
        assert_eq!(&read(&fx.dir, &format!("deermuda/original/{rel}")), b);
    }
    assert!(!fx.dir.join("deermuda/original/data/C.cgr").exists());
    assert!(!fx.dir.join("tefmod").exists());
    // Restore.
    let rep = patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert!(rep.lines.iter().any(|l| l.contains("byte-exact backup")), "{:?}", rep.lines);
    assert_original(&fx);
    assert!(!fx.dir.join("deermuda/local").exists());
    assert!(fx.dir.join("deermuda/original/engine/sub/A.cgr").exists()); // backups kept
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
}

#[test]
fn idempotent_and_host_switching_never_stacks() {
    let fx = fixture("idem");
    let o = &fx.originals;
    let c1 = cfg("a.example.org");
    patcher::apply(&fx.dir, &fx.targets, &c1, o, &mut |_| {}).unwrap();
    let first = (read(&fx.dir, "engine/sub/A.cgr"), read(&fx.dir, OPTIONS));
    patcher::apply(&fx.dir, &fx.targets, &c1, o, &mut |_| {}).unwrap();
    assert_eq!((read(&fx.dir, "engine/sub/A.cgr"), read(&fx.dir, OPTIONS)), first, "apply twice changed a file");
    // Different (longer) host: must equal a fresh patch of the original, with one label only.
    let c2 = cfg("a-much-longer-host-name.example.org");
    patcher::apply(&fx.dir, &fx.targets, &c2, o, &mut |_| {}).unwrap();
    for (i, t) in fx.targets.iter().enumerate() {
        assert_eq!(read(&fx.dir, t.rel), patch::patch_target(t, &fx.orig_bytes[i].1, &eff(&fx.dir, &c2)).unwrap());
    }
    let net = stva_value(&body(&fx.dir, OPTIONS), 33);
    assert_eq!(net.windows(8).filter(|w| w == b"Deermuda").count(), 1);
    assert!(net.ends_with(b"server: a-much-longer-host-name.example.org"));
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Patched -> a-much-longer-host-name.example.org");
    // Shorter host.
    let c3 = cfg("10.0.0.2");
    patcher::apply(&fx.dir, &fx.targets, &c3, o, &mut |_| {}).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), patch::patch_target(&fx.targets[0], &fx.orig_bytes[0].1, &eff(&fx.dir, &c3)).unwrap());
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Patched -> 10.0.0.2");
    assert_eq!(patcher::verify(&fx.dir).len(), 0);
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
}

/// A patch by launcher 0.4 (web requests straight to the server, unencrypted) reads as "older version" and is not
/// ready; patching again moves it to the bridge, and the same server is then ready.
#[test]
fn direct_patch_is_older_and_play_updates_it() {
    let fx = fixture("direct");
    let s = Server::parse("forest.example.org:8080").unwrap();
    patcher::apply(&fx.dir, &fx.targets, &Config::direct(s.clone()), &fx.originals, &mut |_| {}).unwrap();
    assert!(has(&body(&fx.dir, "engine/sub/A.cgr"), b"http://forest.example.org:8080/TheEndlessForest/register/logingetdataDEV.php"));
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> forest.example.org:8080 by an older version (login not encrypted): press Play to update it");
    assert_eq!(st.ready_for, None);
    patcher::apply(&fx.dir, &fx.targets, &Config::new(s), &fx.originals, &mut |_| {}).unwrap();
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> forest.example.org:8080");
    assert_eq!(st.ready_for.as_deref(), Some("forest.example.org:8080"));
    // the same as a fresh patch of the original
    for (i, t) in fx.targets.iter().enumerate() {
        assert_eq!(read(&fx.dir, t.rel), patch::patch_target(t, &fx.orig_bytes[i].1, &eff(&fx.dir, &cfg("forest.example.org:8080"))).unwrap());
    }
    // a different server is not ready
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
    assert_eq!(patcher::status(&fx.dir, &fx.targets).ready_for, None);
}

#[test]
fn restore_by_reverse_patch_without_backup() {
    let fx = fixture("reverse");
    patcher::apply(&fx.dir, &fx.targets, &cfg("rev.example.net:9000"), &fx.originals, &mut |_| {}).unwrap();
    std::fs::remove_dir_all(fx.dir.join("deermuda/original")).unwrap();
    std::fs::remove_file(fx.dir.join("deermuda/manifest.txt")).unwrap();
    let rep = patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert!(rep.lines.iter().filter(|l| l.contains("reverse patch")).count() == 2, "{:?}", rep.lines);
    assert_original(&fx);
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
}

#[test]
fn reapply_without_backup_starts_from_original() {
    let fx = fixture("reapply");
    patcher::apply(&fx.dir, &fx.targets, &cfg("one.example.org"), &fx.originals, &mut |_| {}).unwrap();
    std::fs::remove_dir_all(fx.dir.join("deermuda")).unwrap();
    let c = cfg("two.example.org");
    patcher::apply(&fx.dir, &fx.targets, &c, &fx.originals, &mut |_| {}).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), patch::patch_target(&fx.targets[0], &fx.orig_bytes[0].1, &eff(&fx.dir, &c)).unwrap());
    // The backups written now are the reconstructed, byte-exact originals.
    assert_eq!(read(&fx.dir, "deermuda/original/engine/sub/A.cgr"), fx.orig_bytes[0].1);
    assert_eq!(read(&fx.dir, &format!("deermuda/original/{OPTIONS}")), fx.orig_bytes[1].1);
}

/// What tef-modder 0.2 and older left behind: graphs pointing at `<install>\tefmod\local\...`, the display text
/// rewritten to the server's host (no Deermuda line), and its backups / local copies / manifest in `tefmod\`.
fn make_legacy_install(fx: &Fixture, host: &str) {
    let mut c = Config::direct(Server::parse(host).unwrap());
    c.local_base = patcher::absolute_local_base(&fx.dir).replace("\\deermuda\\local\\", "\\tefmod\\local\\");
    patcher::apply(&fx.dir, &fx.targets, &c, &fx.originals, &mut |_| {}).unwrap();
    std::fs::rename(fx.dir.join("deermuda"), fx.dir.join("tefmod")).unwrap();
    // Old behaviour for text the player reads: the host replaced, no label.
    for (i, t) in fx.targets.iter().enumerate() {
        let mut f = CgrFile::parse(&read(&fx.dir, t.rel)).unwrap();
        let orig = CgrFile::parse(&fx.orig_bytes[i].1).unwrap().body;
        let (sites, _) = patch::find_sites(&orig);
        let cs = chunks(&f.body);
        let mut edits = Vec::new();
        for s in sites.iter().filter(|s| s.is_display()) {
            let mut v = rules::rewrite(&s.kind, &s.orig, &c);
            v.push(0);
            // same chunk position in the patched body (display chunks are not moved by earlier edits' order)
            let ord = s.ordinal as usize;
            let chunk = cs.iter().filter(|x| x.tag == s.tag && x.val.is_some()).nth(ord).unwrap();
            edits.push(Edit::Value { chunk_off: chunk.off, new: v });
        }
        f.body = edit::apply(&f.body, &cs, edits).unwrap();
        std::fs::write(join_rel(&fx.dir, t.rel), f.to_bytes()).unwrap();
    }
    let opts = body(&fx.dir, OPTIONS);
    assert!(!has(&opts, b"Deermuda") && !has(&opts, b"Tale-of-Tales"), "legacy fixture: display text rewritten, no label");
}

#[test]
fn legacy_install_is_recognised_updated_and_migrated() {
    let fx = fixture("legacy");
    make_legacy_install(&fx, "old.example.org");
    let st = patcher::status(&fx.dir, &fx.targets);
    assert!(st.summary.starts_with("Patched -> old.example.org by an older version"), "{st:?}");
    assert!(st.warnings.iter().any(|w| w.contains("tef-modder 0.2")), "{:?}", st.warnings);
    assert_eq!(st.ready_for, None);
    // Apply with the new version: new folder, display text back to the original, label added, old folder gone.
    let mut log = Vec::new();
    let rep = patcher::apply(&fx.dir, &fx.targets, &cfg("new.example.org"), &fx.originals, &mut |l| log.push(l)).unwrap();
    assert_eq!(rep.remaining, 0, "{log:#?}");
    assert!(!fx.dir.join("tefmod").exists(), "{log:#?}");
    let a = body(&fx.dir, "engine/sub/A.cgr");
    assert!(has(&a, b"\\deermuda\\local\\TheEndlessForest\\News.cgr") && !has(&a, b"\\tefmod\\"));
    assert!(has(&a, b"\xa9 Example Studio 2004\r\nhttp://Tale-of-Tales.com/TheEndlessForest\0"));
    let b = body(&fx.dir, OPTIONS);
    assert_eq!(stva_value(&b, 0), CREDITS);
    assert!(stva_value(&b, 33).ends_with(b"\r\n\r\nDeermuda patch active - server: new.example.org"));
    for (rel, orig) in &fx.orig_bytes {
        assert_eq!(&read(&fx.dir, &format!("deermuda/original/{rel}")), orig, "backup of {rel} carried over");
    }
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> new.example.org");
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
}

#[test]
fn legacy_install_restores_by_reverse_patch() {
    let fx = fixture("legacy-rev");
    make_legacy_install(&fx, "old.example.org");
    std::fs::remove_dir_all(fx.dir.join("tefmod/original")).unwrap();
    let rep = patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert!(rep.lines.iter().filter(|l| l.contains("reverse patch")).count() == 2, "{:?}", rep.lines);
    assert_original(&fx);
    assert!(!fx.dir.join("tefmod").exists());
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
}

#[test]
fn any_local_base_length_is_reversible() {
    let a = CgrFile::new_scrambled(graph_a()).to_bytes();
    let t = target_for("A.cgr", &a);
    let mut bad = Vec::new();
    for n in 1..200 {
        let mut c = cfg("mv.example.org");
        c.local_base = format!("C:\\{}\\deermuda\\local\\TheEndlessForest", "x".repeat(n));
        if let Err(e) = patch::patch_target(&t, &a, &c) {
            bad.push((n, e));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn non_ascii_game_folder_gets_an_ascii_path_or_a_clear_refusal() {
    let fx = fixture("forêt-ñ");
    let r = patcher::apply(&fx.dir, &fx.targets, &cfg("na.example.org"), &fx.originals, &mut |_| {});
    match deermuda_launcher::install::short_path(&fx.dir).filter(|p| p.to_string_lossy().is_ascii()) {
        Some(_) => {
            r.unwrap();
            let a = body(&fx.dir, "engine/sub/A.cgr");
            let refs = patch::local_refs(&a, fx.targets[0].sites);
            assert!(!refs.is_empty());
            for r in refs {
                // The engine reads paths in the ANSI code page: what we write must be ASCII and must exist.
                assert!(r.is_ascii(), "{r}");
                assert!(Path::new(&r).is_file(), "{r} does not resolve to the local copy");
            }
            assert!(patcher::status(&fx.dir, &fx.targets).warnings.is_empty());
        }
        None => assert!(r.unwrap_err().to_string().contains("plain English letters")),
    }
}

#[test]
fn moved_install_is_reported_and_reapply_fixes_it() {
    let mut fx = fixture("moved");
    patcher::apply(&fx.dir, &fx.targets, &cfg("mv.example.org"), &fx.originals, &mut |_| {}).unwrap();
    let moved = fx.dir.with_file_name(format!("{}-moved", fx.dir.file_name().unwrap().to_string_lossy()));
    let _ = std::fs::remove_dir_all(&moved);
    std::fs::rename(&fx.dir, &moved).unwrap();
    fx.dir = moved;
    let st = patcher::status(&fx.dir, &fx.targets);
    assert!(st.warnings.iter().any(|w| w.contains("moved")), "{st:?}");
    patcher::apply(&fx.dir, &fx.targets, &cfg("mv.example.org"), &fx.originals, &mut |_| {}).unwrap();
    let st = patcher::status(&fx.dir, &fx.targets);
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
}

#[test]
fn mixed_state_and_recovery() {
    let fx = fixture("mixed");
    patcher::apply(&fx.dir, &fx.targets, &cfg("m.example.org"), &fx.originals, &mut |_| {}).unwrap();
    // Put one file back by hand.
    std::fs::write(join_rel(&fx.dir, OPTIONS), &fx.orig_bytes[1].1).unwrap();
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Mixed (some files patched)");
    assert_eq!(st.files[1].1, FileState::Original);
    patcher::apply(&fx.dir, &fx.targets, &cfg("m.example.org"), &fx.originals, &mut |_| {}).unwrap();
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Patched -> m.example.org");
}

#[test]
fn refuses_unknown_version_and_missing_originals() {
    let fx = fixture("refuse");
    // Missing originals: refused before anything is written.
    let mut partial = fx.originals.clone();
    partial.files.remove("News.cgr");
    let e = patcher::apply(&fx.dir, &fx.targets, &cfg("x.example.org"), &partial, &mut |_| {}).unwrap_err();
    assert!(e.to_string().contains("News.cgr") && e.to_string().contains("start the game once"), "{e}");
    assert!(!fx.dir.join("deermuda").exists());
    assert_original(&fx);
    // A modified target (different version) with no usable backup is refused and nothing is written.
    let mut m = fx.orig_bytes[1].1.clone();
    let n = m.len();
    m[n - 1] ^= 0x55;
    std::fs::write(join_rel(&fx.dir, OPTIONS), &m).unwrap();
    let before = read(&fx.dir, "engine/sub/A.cgr");
    let e = patcher::apply(&fx.dir, &fx.targets, &cfg("x.example.org"), &fx.originals, &mut |_| {}).unwrap_err();
    assert!(matches!(e, patcher::Error::UnknownVersion { .. }), "{e}");
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), before);
    // Not an install.
    let e = patcher::apply(&fx.dir.join("data"), &fx.targets, &cfg("x.example.org"), &fx.originals, &mut |_| {}).unwrap_err();
    assert!(matches!(e, patcher::Error::NotInstall(_)));
}

#[test]
fn install_detection_rules() {
    let fx = fixture("detect");
    assert!(deermuda_launcher::install::is_valid_install(&fx.dir));
    assert!(!deermuda_launcher::install::is_valid_install(&fx.dir.join("engine")));
    std::fs::remove_dir_all(fx.dir.join("data")).unwrap();
    assert!(!deermuda_launcher::install::is_valid_install(&fx.dir));
    assert!(deermuda_launcher::install::explain_invalid(&fx.dir).contains("data"));
    // On this machine the registry / default folder lead to the real client, when installed.
    let real = Path::new(deermuda_launcher::install::DEFAULT_INSTALL);
    if deermuda_launcher::install::is_valid_install(real) {
        let (p, _) = deermuda_launcher::install::detect().expect("detect finds the real install");
        assert!(deermuda_launcher::install::is_valid_install(&p));
    }
}

#[test]
fn malformed_inputs_never_panic() {
    let mut x = 99u32;
    let mut rnd = || {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (x >> 16) as u8
    };
    let base = graph_a();
    for i in 0..400 {
        let mut b = base.clone();
        // Corrupt a few bytes / truncate.
        for _ in 0..(i % 7) {
            let p = (rnd() as usize * 131 + i * 17) % b.len();
            b[p] = rnd();
        }
        b.truncate(b.len() - (i % 50));
        let (sites, _) = patch::find_sites(&b);
        let _ = patch::patch_body(&b, &sites, &cfg("h.example.org"));
        let _ = patch::functional_hits(&b);
        let f = CgrFile::new_scrambled(b).to_bytes();
        let t = Target { rel: OPTIONS, size: 0, sha256: "", sites: leak_sites(&sites) };
        let _ = patch::patch_target(&t, &f, &cfg("h.example.org"));
        let _ = patch::unpatch_target(&t, &f, &cfg("h.example.org"));
        let _ = patch::patch_local_copy("x.cgr", &f[..f.len() / 2], &cfg("h.example.org"));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Read-only checks against the real files on this machine (skipped when absent). Patching happens in memory.

fn real_install() -> Option<PathBuf> {
    let p = PathBuf::from(deermuda_launcher::install::DEFAULT_INSTALL);
    deermuda_launcher::install::is_valid_install(&p).then_some(p)
}

/// The installed file, or - when the install is patched - its byte-exact backup (read only).
fn real_original(inst: &Path, t: &Target) -> Option<Vec<u8>> {
    [join_rel(inst, t.rel), join_rel(inst, &format!("deermuda/original/{}", t.rel)), join_rel(inst, &format!("tefmod/original/{}", t.rel))]
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .find(|d| sha256_hex(d) == t.sha256)
}

#[test]
fn real_targets_patch_and_unpatch_in_memory() {
    let Some(inst) = real_install() else { return };
    let configs = [cfg("127.0.0.1"), cfg("a-very-long-server-name.forest.example.org:65000"), eff(&inst, &cfg("127.0.0.1")), eff(&inst, &cfg("forest.example.org"))];
    for t in deermuda_launcher::TARGETS {
        let Some(d) = real_original(&inst, t) else {
            eprintln!("skipping {} (no original copy found)", t.rel);
            continue;
        };
        for c in &configs {
            let p = patch::patch_target(t, &d, c).unwrap_or_else(|e| panic!("{}: {e}", t.rel));
            let f = CgrFile::parse(&p).unwrap();
            assert!(patch::functional_hits(&f.body).is_empty() && patch::scan_hosts(&f.trailer).is_empty(), "{}", t.rel);
            edit::check_structure(&f.body, None).unwrap();
            assert_eq!(f.to_bytes(), p);
            assert_eq!(patch::unpatch_target(t, &p, c).unwrap(), d, "{} does not reverse to the original", t.rel);
            // Files whose only references are in text the player reads are not changed at all.
            if !patcher::changes(t) {
                assert_eq!(p, d, "{} should be left as the game ships it", t.rel);
            }
        }
    }
}

#[test]
fn real_menu_gets_exactly_the_deermuda_line() {
    let Some(inst) = real_install() else { return };
    let t = deermuda_launcher::TARGETS.iter().find(|t| t.rel == OPTIONS).unwrap();
    let Some(d) = real_original(&inst, t) else { return };
    let orig = CgrFile::parse(&d).unwrap().body;
    let p = CgrFile::parse(&patch::patch_target(t, &d, &cfg("forest.example.org")).unwrap()).unwrap().body;
    let count = |b: &[u8]| chunks(b).iter().filter(|c| &c.tag == b"STVA" && c.val.is_some()).count();
    assert_eq!(count(&orig), count(&p));
    let mut changed = Vec::new();
    for i in 0..count(&orig) {
        let (a, b) = (stva_value(&orig, i), stva_value(&p, i));
        if a != b {
            let mut want = a.clone();
            want.extend_from_slice(b"\r\n\r\nDeermuda patch active - server: forest.example.org");
            assert_eq!(b, want, "STVA #{i} changed in another way");
            changed.push(i as u32);
        }
    }
    let labels: Vec<u32> = deermuda_launcher::table::LABEL_SITES.iter().map(|(_, _, o)| *o).collect();
    assert_eq!(changed, labels, "only the Network page texts get the line");
}

#[test]
fn real_cached_originals_patch_cleanly() {
    let dirs = deermuda_launcher::sources::client_cache_dirs();
    let Some(dir) = dirs.first() else { return };
    for o in ORIGINALS {
        let Ok(d) = std::fs::read(join_rel(dir, o.rel)) else { continue };
        assert!(deermuda_launcher::sources::validate(o, &d).unwrap().is_none(), "{} in the cache is not the known original", o.rel);
        let p = patch::patch_local_copy(o.rel, &d, &cfg("127.0.0.1")).unwrap();
        if o.rel.ends_with(".cgr") {
            let f = CgrFile::parse(&p).unwrap();
            assert!(patch::functional_hits(&f.body).is_empty(), "{}", o.rel);
            edit::check_structure(&f.body, None).unwrap();
        } else {
            assert!(patch::scan_hosts(&p).is_empty());
        }
    }
}
