//! End-to-end tests on a synthetic install (no game files needed, no network), plus read-only checks against the
//! real installed client when it is present on this machine (patching happens in memory only).

use std::path::{Path, PathBuf};
use tefmod::cgr::CgrFile;
use tefmod::patch;
use tefmod::patcher::{self, FileState};
use tefmod::rules::{Config, Kind, Server, ORIGINALS};
use tefmod::sources::{Obtained, Originals};
use tefmod::table::{Site, Target};
use tefmod::util::{join_rel, sha256_hex};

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

/// Graph B: text only (like Options.cgr), stored with a __METADATA__ trailer.
fn graph_b() -> Vec<u8> {
    graph(vec![stva("Some txt", b"See http://Tale-of-Tales.com/TheEndlessForest or www.Tale-of-Tales.com."), stva("Other", b"nothing here")])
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
    let dir = std::env::temp_dir().join(format!("tefmod-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("engine/sub")).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("ForestViewer.exe"), b"MZ").unwrap();
    let a = CgrFile::new_scrambled(graph_a()).to_bytes();
    let mut fb = CgrFile::new_scrambled(graph_b());
    fb.trailer = b"__METADATA__\x007E93C628-1E42-44C7-B242-3565000C61D5\x00abcdefghijklmnop".to_vec();
    let b = fb.to_bytes();
    std::fs::write(dir.join("engine/sub/A.cgr"), &a).unwrap();
    std::fs::write(dir.join("data/B.cgr"), &b).unwrap();
    // An untouched graph that must never be written.
    std::fs::write(dir.join("data/C.cgr"), CgrFile::new_scrambled(graph(vec![stva("x", b"y")])).to_bytes()).unwrap();
    let targets = vec![target_for("engine/sub/A.cgr", &a), target_for("data/B.cgr", &b)];
    // Synthetic bootstrap originals.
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
    Fixture { orig_bytes: vec![("engine/sub/A.cgr", a), ("data/B.cgr", b)], dir, targets, originals }
}

fn cfg(s: &str, offline: bool) -> Config {
    Config::new(Server::parse(s).unwrap(), offline)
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

fn assert_original(fx: &Fixture) {
    for (rel, b) in &fx.orig_bytes {
        assert_eq!(&read(&fx.dir, rel), b, "{rel} not byte-identical to the original");
    }
}

#[test]
fn apply_offline_then_restore_from_backup() {
    let fx = fixture("offline");
    let mut log = Vec::new();
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
    let rep = patcher::apply(&fx.dir, &fx.targets, &cfg("forest.example.org:8080", true), &fx.originals, &mut |l| log.push(l)).unwrap();
    assert_eq!(rep.remaining, 0, "{log:#?}");
    assert_eq!(patcher::verify(&fx.dir).len(), 0);
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> forest.example.org:8080, offline bootstrap", "{st:?}");
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    // Static -> local path; dynamic -> custom host with path+query kept; DirectPlay host -> host only.
    let a = CgrFile::parse(&read(&fx.dir, "engine/sub/A.cgr")).unwrap().body;
    let has = |needle: &[u8]| a.windows(needle.len()).any(|w| w == needle);
    // Local references are absolute paths into this install (Phase 0: the loader does not find relative ones).
    let base = patcher::absolute_local_base(&fx.dir);
    assert!(Path::new(&base).is_absolute());
    assert!(has(format!("{base}\\patches\\WebInterface3.4.cgr\0").as_bytes()));
    assert!(has(format!("{base}\\patches\\WebBasedObjects3.4.cgr\0").as_bytes()));
    assert!(has(format!("{base}\\News.cgr").as_bytes())); // also inside the CHES group link
    assert!(has(b"http://forest.example.org:8080/TheEndlessForest/register/logingetdataDEV.php?name=someone&pass=secret\0"));
    assert!(has(b"STVA\x13\x00\x00\x00forest.example.org\0"));
    assert!(has(b"\xa9 Example Studio 2004")); // copyright text kept
    assert!(has(b"0000\nforest.example.org\nSome Event\n"));
    tefmod::edit::check_structure(&a, None).unwrap();
    // Local copies, server_ip.txt in the original format.
    let local = |r: &str| read(&fx.dir, &format!("tefmod/local/TheEndlessForest/{r}"));
    assert_eq!(local("patches/server_ip.txt"), b"forest.example.org");
    assert_eq!(local("register/ticket.txt"), b"code0000\r\nforest.example.org\r\nAn Event\r\n----\r\nforest.example.org");
    let wi = CgrFile::parse(&local("patches/WebInterface3.4.cgr")).unwrap().body;
    let want = format!("{base}\\patches\\WebBasedObjects3.4.cgr\0");
    assert!(wi.windows(want.len()).any(|w| w == want.as_bytes()));
    // Backups are byte-exact; the untouched graph was not written.
    for (rel, b) in &fx.orig_bytes {
        assert_eq!(&read(&fx.dir, &format!("tefmod/original/{rel}")), b);
    }
    assert!(!fx.dir.join("tefmod/original/data/C.cgr").exists());
    // Restore.
    let rep = patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert!(rep.lines.iter().any(|l| l.contains("byte-exact backup")), "{:?}", rep.lines);
    assert_original(&fx);
    assert!(!fx.dir.join("tefmod/local").exists());
    assert!(fx.dir.join("tefmod/original/engine/sub/A.cgr").exists()); // backups kept
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
}

#[test]
fn idempotent_and_mode_switching_never_stacks() {
    let fx = fixture("idem");
    let o = &fx.originals;
    let c1 = cfg("a.example.org", true);
    patcher::apply(&fx.dir, &fx.targets, &c1, o, &mut |_| {}).unwrap();
    let first = read(&fx.dir, "engine/sub/A.cgr");
    patcher::apply(&fx.dir, &fx.targets, &c1, o, &mut |_| {}).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), first, "apply twice changed the file");
    // Different host (longer) and online mode: must equal a fresh patch of the original.
    let c2 = cfg("a-much-longer-host-name.example.org:8081", false);
    patcher::apply(&fx.dir, &fx.targets, &c2, o, &mut |_| {}).unwrap();
    let direct = patch::patch_target(&fx.targets[0], &fx.orig_bytes[0].1, &eff(&fx.dir, &c2)).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), direct);
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Patched -> a-much-longer-host-name.example.org:8081, bootstrap from a-much-longer-host-name.example.org:8081");
    assert!(!fx.dir.join("tefmod/local").exists(), "online mode keeps no local copies");
    assert_eq!(patcher::verify(&fx.dir).len(), 0);
    // Shorter host, offline again.
    let c3 = cfg("10.0.0.2", true);
    patcher::apply(&fx.dir, &fx.targets, &c3, o, &mut |_| {}).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), patch::patch_target(&fx.targets[0], &fx.orig_bytes[0].1, &eff(&fx.dir, &c3)).unwrap());
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Patched -> 10.0.0.2, offline bootstrap");
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
}

#[test]
fn restore_by_reverse_patch_without_backup() {
    let fx = fixture("reverse");
    patcher::apply(&fx.dir, &fx.targets, &cfg("rev.example.net:9000", true), &fx.originals, &mut |_| {}).unwrap();
    std::fs::remove_dir_all(fx.dir.join("tefmod/original")).unwrap();
    std::fs::remove_file(fx.dir.join("tefmod/manifest.txt")).unwrap();
    let rep = patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert!(rep.lines.iter().filter(|l| l.contains("reverse patch")).count() == 2, "{:?}", rep.lines);
    assert_original(&fx);
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Original");
}

#[test]
fn reapply_without_backup_starts_from_original() {
    let fx = fixture("reapply");
    patcher::apply(&fx.dir, &fx.targets, &cfg("one.example.org", false), &fx.originals, &mut |_| {}).unwrap();
    std::fs::remove_dir_all(fx.dir.join("tefmod")).unwrap();
    let c = cfg("two.example.org", true);
    patcher::apply(&fx.dir, &fx.targets, &c, &fx.originals, &mut |_| {}).unwrap();
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), patch::patch_target(&fx.targets[0], &fx.orig_bytes[0].1, &eff(&fx.dir, &c)).unwrap());
    // The backup written now is the reconstructed, byte-exact original.
    assert_eq!(read(&fx.dir, "tefmod/original/engine/sub/A.cgr"), fx.orig_bytes[0].1);
}

#[test]
fn any_local_base_length_is_reversible() {
    let a = CgrFile::new_scrambled(graph_a()).to_bytes();
    let t = target_for("A.cgr", &a);
    let mut bad = Vec::new();
    for n in 1..200 {
        let mut c = cfg("mv.example.org", true);
        c.local_base = format!("C:\\{}\\tefmod\\local\\TheEndlessForest", "x".repeat(n));
        if let Err(e) = patch::patch_target(&t, &a, &c) {
            bad.push((n, e));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn non_ascii_game_folder_gets_an_ascii_path_or_a_clear_refusal() {
    let fx = fixture("forêt-ñ");
    let r = patcher::apply(&fx.dir, &fx.targets, &cfg("na.example.org", true), &fx.originals, &mut |_| {});
    match tefmod::install::short_path(&fx.dir).filter(|p| p.to_string_lossy().is_ascii()) {
        Some(_) => {
            r.unwrap();
            let a = CgrFile::parse(&read(&fx.dir, "engine/sub/A.cgr")).unwrap().body;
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
    patcher::apply(&fx.dir, &fx.targets, &cfg("mv.example.org", true), &fx.originals, &mut |_| {}).unwrap();
    let moved = fx.dir.with_file_name(format!("{}-moved", fx.dir.file_name().unwrap().to_string_lossy()));
    let _ = std::fs::remove_dir_all(&moved);
    std::fs::rename(&fx.dir, &moved).unwrap();
    fx.dir = moved;
    let st = patcher::status(&fx.dir, &fx.targets);
    assert!(st.warnings.iter().any(|w| w.contains("moved")), "{st:?}");
    patcher::apply(&fx.dir, &fx.targets, &cfg("mv.example.org", true), &fx.originals, &mut |_| {}).unwrap();
    let st = patcher::status(&fx.dir, &fx.targets);
    assert!(st.warnings.is_empty(), "{:?}", st.warnings);
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    assert_original(&fx);
}

#[test]
fn mixed_state_and_recovery() {
    let fx = fixture("mixed");
    patcher::apply(&fx.dir, &fx.targets, &cfg("m.example.org", true), &fx.originals, &mut |_| {}).unwrap();
    // Put one file back by hand.
    std::fs::write(join_rel(&fx.dir, "data/B.cgr"), &fx.orig_bytes[1].1).unwrap();
    let st = patcher::status(&fx.dir, &fx.targets);
    assert_eq!(st.summary, "Mixed (some files patched)");
    assert_eq!(st.files[1].1, FileState::Original);
    patcher::apply(&fx.dir, &fx.targets, &cfg("m.example.org", true), &fx.originals, &mut |_| {}).unwrap();
    assert_eq!(patcher::status(&fx.dir, &fx.targets).summary, "Patched -> m.example.org, offline bootstrap");
}

#[test]
fn refuses_unknown_version_and_missing_originals() {
    let fx = fixture("refuse");
    // Missing originals with offline on: refused before anything is written.
    let mut partial = fx.originals.clone();
    partial.files.remove("News.cgr");
    let e = patcher::apply(&fx.dir, &fx.targets, &cfg("x.example.org", true), &partial, &mut |_| {}).unwrap_err();
    assert!(e.to_string().contains("News.cgr"), "{e}");
    assert!(!fx.dir.join("tefmod").exists());
    assert_original(&fx);
    // Online mode needs no originals.
    patcher::apply(&fx.dir, &fx.targets, &cfg("x.example.org", false), &partial, &mut |_| {}).unwrap();
    patcher::restore(&fx.dir, &fx.targets, &mut |_| {}).unwrap();
    // A modified target (different version) with no usable backup is refused and nothing is written.
    std::fs::remove_dir_all(fx.dir.join("tefmod")).unwrap();
    let mut m = fx.orig_bytes[1].1.clone();
    let n = m.len();
    m[n - 1] ^= 0x55;
    std::fs::write(join_rel(&fx.dir, "data/B.cgr"), &m).unwrap();
    let before = read(&fx.dir, "engine/sub/A.cgr");
    let e = patcher::apply(&fx.dir, &fx.targets, &cfg("x.example.org", true), &fx.originals, &mut |_| {}).unwrap_err();
    assert!(matches!(e, patcher::Error::UnknownVersion { .. }), "{e}");
    assert_eq!(read(&fx.dir, "engine/sub/A.cgr"), before);
    // Not an install.
    let e = patcher::apply(&fx.dir.join("data"), &fx.targets, &cfg("x.example.org", true), &fx.originals, &mut |_| {}).unwrap_err();
    assert!(matches!(e, patcher::Error::NotInstall(_)));
}

#[test]
fn install_detection_rules() {
    let fx = fixture("detect");
    assert!(tefmod::install::is_valid_install(&fx.dir));
    assert!(!tefmod::install::is_valid_install(&fx.dir.join("engine")));
    std::fs::remove_dir_all(fx.dir.join("data")).unwrap();
    assert!(!tefmod::install::is_valid_install(&fx.dir));
    assert!(tefmod::install::explain_invalid(&fx.dir).contains("data"));
    // On this machine the registry / default folder lead to the real client, when installed.
    let real = Path::new(tefmod::install::DEFAULT_INSTALL);
    if tefmod::install::is_valid_install(real) {
        let (p, _) = tefmod::install::detect().expect("detect finds the real install");
        assert!(tefmod::install::is_valid_install(&p));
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
        let _ = patch::patch_body(&b, &sites, &cfg("h.example.org", true));
        let f = CgrFile::new_scrambled(b).to_bytes();
        let t = Target { rel: "x.cgr", size: 0, sha256: "", sites: leak_sites(&sites) };
        let _ = patch::patch_target(&t, &f, &cfg("h.example.org", true));
        let _ = patch::unpatch_target(&t, &f, &cfg("h.example.org", true));
        let _ = patch::patch_local_copy("x.cgr", &f[..f.len() / 2], &cfg("h.example.org", true));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Read-only checks against the real files on this machine (skipped when absent). Patching happens in memory.

fn real_install() -> Option<PathBuf> {
    let p = PathBuf::from(tefmod::install::DEFAULT_INSTALL);
    tefmod::install::is_valid_install(&p).then_some(p)
}

#[test]
fn real_targets_patch_and_unpatch_in_memory() {
    let Some(inst) = real_install() else { return };
    let configs = [cfg("127.0.0.1", true), cfg("127.0.0.1", false), cfg("a-very-long-server-name.forest.example.org:65000", true), cfg("x.io:8080", false), eff(&inst, &cfg("127.0.0.1", true)), eff(&inst, &cfg("forest.example.org:8080", true))];
    for t in tefmod::TARGETS {
        // The installed file, or - when the install is patched - its byte-exact backup (read only).
        let d = [join_rel(&inst, t.rel), join_rel(&inst, &format!("tefmod/original/{}", t.rel))]
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .find(|d| sha256_hex(d) == t.sha256);
        let Some(d) = d else {
            eprintln!("skipping {} (no original copy found)", t.rel);
            continue;
        };
        for c in &configs {
            let p = patch::patch_target(t, &d, c).unwrap_or_else(|e| panic!("{}: {e}", t.rel));
            let f = CgrFile::parse(&p).unwrap();
            assert!(patch::scan_hosts(&f.body).is_empty() && patch::scan_hosts(&f.trailer).is_empty(), "{}", t.rel);
            tefmod::edit::check_structure(&f.body, None).unwrap();
            assert_eq!(f.to_bytes(), p);
            assert_eq!(patch::unpatch_target(t, &p, c).unwrap(), d, "{} does not reverse to the original", t.rel);
        }
    }
}

#[test]
fn real_cached_originals_patch_cleanly() {
    let dirs = tefmod::sources::client_cache_dirs();
    let Some(dir) = dirs.first() else { return };
    for o in ORIGINALS {
        let Ok(d) = std::fs::read(join_rel(dir, o.rel)) else { continue };
        assert!(tefmod::sources::validate(o, &d).unwrap().is_none(), "{} in the cache is not the known original", o.rel);
        for c in [cfg("127.0.0.1", true), cfg("forest.example.org:8080", false)] {
            let p = patch::patch_local_copy(o.rel, &d, &c).unwrap();
            assert!(patch::scan_hosts(&p).is_empty() || o.rel.ends_with(".cgr"));
            if o.rel.ends_with(".cgr") {
                let f = CgrFile::parse(&p).unwrap();
                assert!(patch::scan_hosts(&f.body).is_empty(), "{}", o.rel);
                tefmod::edit::check_structure(&f.body, None).unwrap();
            }
        }
    }
}
