//! Apply / Restore / Status / Verify on an install folder. Everything is planned and checked in memory first; only
//! then are files written (backup first, atomic replace, re-read, roll back everything on any failure).

use crate::cgr::CgrFile;
use crate::patch::{self, Hit};
use crate::rules::{Config, Server, BACKUP_DIR, BRIDGE_HOST, DATA_DIR, LEGACY_BACKUP_DIR, LEGACY_DIR, LEGACY_LOCAL_DIR, LOCAL_DIR, ORIGINALS};
use crate::sources::{Originals, PRISTINE_DIR};
use crate::table::Target;
use crate::util::{join_rel, sha256_hex, write_new, write_verified};
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "deermuda/manifest.txt";
/// The manifest tef-modder 0.2 and older wrote (read for the server it recorded).
const LEGACY_MANIFEST: &str = "tefmod/manifest.txt";

#[derive(Debug)]
pub enum Error {
    NotInstall(String),
    GameRunning(Vec<String>),
    AccessDenied(PathBuf),
    MissingOriginals(Vec<&'static str>),
    UnknownVersion { rel: String, sha256: String },
    Io(PathBuf, std::io::Error),
    Check(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotInstall(s) => write!(f, "{s}"),
            Error::GameRunning(p) => write!(f, "close the game first ({} is running)", p.join(", ")),
            Error::AccessDenied(p) => write!(f, "access denied: {}", p.display()),
            Error::MissingOriginals(m) => write!(
                f,
                "the game's original startup files are not on this PC (missing {}): start the game once with an internet connection so it downloads them, or pick a source folder",
                m.join(", ")
            ),
            Error::UnknownVersion { rel, sha256 } => write!(f, "{rel} is not the file this tool knows (sha256 {sha256}); refusing to patch it"),
            Error::Io(p, e) => write!(f, "{}: {e}", p.display()),
            Error::Check(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for Error {}

fn io_err(p: &Path, e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        Error::AccessDenied(p.to_path_buf())
    } else {
        Error::Io(p.to_path_buf(), e)
    }
}

fn read(p: &Path) -> Result<Vec<u8>, Error> {
    std::fs::read(p).map_err(|e| io_err(p, e))
}

pub fn preflight(install: &Path) -> Result<(), Error> {
    if !crate::install::is_valid_install(install) {
        return Err(Error::NotInstall(crate::install::explain_invalid(install)));
    }
    let running = crate::install::running_game_processes();
    if !running.is_empty() {
        return Err(Error::GameRunning(running));
    }
    Ok(())
}

/// Does the patch change this target at all? Targets whose only references are in text the player reads (the
/// credits, the "new version" note) are left exactly as the game ships them.
pub fn changes(t: &Target) -> bool {
    t.sites.iter().any(|s| {
        let display = !s.text.is_empty() && &s.tag != b"BUDA";
        !display || crate::table::is_label_site(t.rel, &s.tag, s.ordinal)
    })
}

/// The server recorded in the manifest (`host[:port]`), if any.
fn manifest_server(install: &Path) -> Option<String> {
    [MANIFEST, LEGACY_MANIFEST]
        .iter()
        .filter_map(|mf| std::fs::read_to_string(join_rel(install, mf)).ok())
        .find_map(|m| m.lines().find_map(|l| l.strip_prefix("server\t").map(|a| a.trim().to_string())))
}

/// Hosts recorded in the manifests and in the patched files themselves: the candidates for reverse patching, each
/// as the launcher's patch (web requests to the bridge) and as the older direct one.
fn candidate_configs(install: &Path, targets: &[Target]) -> Vec<Config> {
    let mut auths: Vec<String> = Vec::new();
    for mf in [MANIFEST, LEGACY_MANIFEST] {
        if let Ok(m) = std::fs::read_to_string(join_rel(install, mf)) {
            for l in m.lines() {
                if let Some(a) = l.strip_prefix("server\t") {
                    auths.push(a.trim().to_string());
                }
            }
        }
    }
    for t in targets {
        if let Ok(d) = std::fs::read(join_rel(install, t.rel)) {
            if let Ok(f) = CgrFile::parse(&d) {
                let (a, _, dp) = patch::infer_config(&f.body, t.sites);
                auths.extend(a);
                auths.extend(dp);
            }
        }
    }
    let mut out: Vec<Config> = Vec::new();
    for a in auths.iter().filter(|a| a.as_str() != BRIDGE_HOST) {
        if let Ok(server) = Server::parse(a) {
            for c in [Config::new(server.clone()), Config::direct(server)] {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    }
    // Files without rewritten text sites unpatch with any config.
    out.push(Config::new(Server { host: "unknown.invalid".into(), port: None }));
    out
}

/// How we got a target's original bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrigFrom {
    Current,
    Backup,
    ReversePatch,
}

impl OrigFrom {
    pub fn describe(&self) -> &'static str {
        match self {
            OrigFrom::Current => "current file is the original",
            OrigFrom::Backup => "byte-exact backup",
            OrigFrom::ReversePatch => "reverse patch (no usable backup)",
        }
    }
}

fn original_of(install: &Path, t: &Target, current: Option<&[u8]>, cands: &[Config]) -> Result<(Vec<u8>, OrigFrom), Error> {
    if let Some(cur) = current {
        if sha256_hex(cur) == t.sha256 {
            return Ok((cur.to_vec(), OrigFrom::Current));
        }
    }
    for dir in [BACKUP_DIR, LEGACY_BACKUP_DIR] {
        if let Ok(b) = std::fs::read(join_rel(install, &format!("{dir}/{}", t.rel))) {
            if sha256_hex(&b) == t.sha256 {
                return Ok((b, OrigFrom::Backup));
            }
        }
    }
    if let Some(cur) = current {
        for c in cands {
            if let Ok(back) = patch::unpatch_target(t, cur, c) {
                if sha256_hex(&back) == t.sha256 {
                    return Ok((back, OrigFrom::ReversePatch));
                }
            }
        }
        return Err(Error::UnknownVersion { rel: t.rel.to_string(), sha256: sha256_hex(cur) });
    }
    Err(Error::Check(format!("{} is missing and has no backup", t.rel)))
}

#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub remaining: usize,
}

struct Rollback {
    done: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Rollback {
    fn undo(&self, log: &mut dyn FnMut(String)) {
        for (p, prev) in self.done.iter().rev() {
            match prev {
                Some(d) => {
                    let _ = write_verified(p, d);
                }
                None => {
                    let _ = std::fs::remove_file(p);
                }
            }
            log(format!("rolled back {}", p.display()));
        }
    }
}

fn rel_display(install: &Path, p: &Path) -> String {
    p.strip_prefix(install).map(|r| r.display().to_string()).unwrap_or_else(|_| p.display().to_string())
}

/// The absolute path graphs use for the local copies: the game's file loader does not find a relative one.
/// Backslashes, no `\\?\` prefix.
pub fn absolute_local_base(install: &Path) -> String {
    let abs = if install.is_absolute() { install.to_path_buf() } else { std::env::current_dir().map(|d| d.join(install)).unwrap_or_else(|_| install.to_path_buf()) };
    let s = abs.to_string_lossy().replace('/', "\\");
    format!("{}\\{}", s.trim_end_matches('\\'), LOCAL_DIR.replace('/', "\\"))
}

/// Longest local-copy reference: it must fit the 260-byte `CHES` group-file field (with its NUL).
const LONGEST_LOCAL_REL: &str = "\\patches\\WebBasedObjects3.4.cgr";

/// The local-copies path in a form the 2012 engine can open. It reads paths as "ANSI" (the system code page),
/// while this program would write UTF-8, so the path must be plain ASCII: a path with other characters (an
/// accented user name, a non-English folder name) is replaced by its 8.3 short form, which is ASCII; if that is
/// not available the Apply is refused rather than writing a path the game cannot open.
pub fn engine_local_base(install: &Path) -> Result<String, String> {
    let mut base = absolute_local_base(install);
    if !base.is_ascii() {
        let short = crate::install::short_path(install).map(|p| absolute_local_base(&p)).filter(|b| b.is_ascii());
        match short {
            Some(b) => base = b,
            None => {
                return Err(format!(
                    "the game folder path contains characters the game engine cannot read ({}), and Windows has no short (8.3) name for it. Move or reinstall the game to a folder whose path uses only plain English letters, e.g. C:\\Games\\The Endless Forest 3",
                    install.display()
                ))
            }
        }
    }
    if base.len() + LONGEST_LOCAL_REL.len() + 1 > crate::patch::CHES_FILE_WIDTH {
        return Err(format!("the game folder path is too long for the game's file references ({} characters); move the game to a shorter path", base.len()));
    }
    Ok(base)
}

/// All files under `dir`, with their path relative to `dir` (forward slashes).
fn files_under(dir: &Path) -> Vec<(PathBuf, String)> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<(PathBuf, String)>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            v.sort();
            for p in v {
                if p.is_dir() {
                    walk(root, &p, out);
                } else if let Ok(r) = p.strip_prefix(root) {
                    out.push((p.clone(), r.to_string_lossy().replace('\\', "/")));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

/// After a successful Apply or Restore: move the backups tef-modder 0.2 and older kept in `tefmod\original` into
/// `deermuda\original` (where none exists yet) and remove the old folder, whose local copies no graph refers to
/// any more. If a backup cannot be copied, the old folder is kept.
fn retire_legacy_folder(install: &Path, lines: &mut Vec<String>) {
    let legacy = join_rel(install, LEGACY_DIR);
    if !legacy.is_dir() {
        return;
    }
    for (p, rel) in files_under(&join_rel(install, LEGACY_BACKUP_DIR)) {
        let dst = join_rel(install, &format!("{BACKUP_DIR}/{rel}"));
        if dst.exists() {
            continue;
        }
        let copied = std::fs::read(&p).and_then(|d| write_new(&dst, &d));
        if let Err(e) = copied {
            lines.push(format!("warning: could not move the backup {} ({e}); keeping {}", rel_display(install, &p), LEGACY_DIR));
            return;
        }
    }
    match std::fs::remove_dir_all(&legacy) {
        Ok(()) => lines.push(format!("removed {LEGACY_DIR}\\ (the folder of tef-modder 0.2 and older; its backups are now in {})", BACKUP_DIR.replace('/', "\\"))),
        Err(e) => lines.push(format!("warning: could not remove {LEGACY_DIR}\\ ({e})")),
    }
}

/// Apply: point the install at `cfg.server`, with the static startup files coming from local copies in the game
/// folder. `cfg.local_base` is replaced by the install's absolute local-copies path unless the caller set another.
pub fn apply(install: &Path, targets: &[Target], cfg: &Config, originals: &Originals, log: &mut dyn FnMut(String)) -> Result<Report, Error> {
    preflight(install)?;
    let mut cfg = cfg.clone();
    if cfg.local_base == LOCAL_DIR {
        cfg.local_base = engine_local_base(install).map_err(Error::Check)?;
        if cfg.local_base != absolute_local_base(install) {
            log(format!("note: the game folder path has non-ASCII characters; the game files refer to it by its short name {}", cfg.local_base));
        }
    }
    let cfg = &cfg;
    let cands = candidate_configs(install, targets);
    // ---- plan (nothing is written) ----
    struct Planned {
        path: PathBuf,
        rel: &'static str,
        current: Vec<u8>,
        original: Vec<u8>,
        from: OrigFrom,
        patched: Vec<u8>,
    }
    let mut plan = Vec::new();
    for t in targets {
        let path = join_rel(install, t.rel);
        let current = read(&path)?;
        let (original, from) = original_of(install, t, Some(&current), &cands)?;
        let patched = patch::patch_target(t, &original, cfg).map_err(|e| Error::Check(format!("{}: {e}", t.rel)))?;
        plan.push(Planned { path, rel: t.rel, current, original, from, patched });
    }
    if !originals.complete() {
        return Err(Error::MissingOriginals(originals.missing()));
    }
    let mut locals: Vec<(String, Vec<u8>, String, String)> = Vec::new(); // rel, patched, source, original sha
    for o in ORIGINALS {
        let ob = &originals.files[o.rel];
        let p = patch::patch_local_copy(o.rel, &ob.data, cfg).map_err(Error::Check)?;
        locals.push((o.rel.to_string(), p, ob.source.clone(), ob.sha256.clone()));
    }
    // server_ip.txt: how the client learns the DirectPlay host. Same format as the original (no newline).
    locals.push(("patches/server_ip.txt".into(), cfg.server.host.clone().into_bytes(), "written by Deermuda-Client-Launcher".into(), String::new()));
    // ---- write ----
    let mut rb = Rollback { done: Vec::new() };
    let result = (|| -> Result<Vec<String>, Error> {
        let mut lines = Vec::new();
        for p in &plan {
            if p.patched == p.original {
                continue; // left as the game ships it: no backup needed
            }
            let bp = join_rel(install, &format!("{BACKUP_DIR}/{}", p.rel));
            match std::fs::read(&bp) {
                Ok(b) if sha256_hex(&b) != sha256_hex(&p.original) => lines.push(format!("note: existing backup of {} is not the original; leaving it untouched", p.rel)),
                Ok(_) => {}
                Err(_) => {
                    write_new(&bp, &p.original).map_err(|e| io_err(&bp, e))?;
                    rb.done.push((bp.clone(), None));
                    lines.push(format!("backup  {}", rel_display(install, &bp)));
                }
            }
        }
        for o in ORIGINALS {
            let pp = join_rel(install, &format!("{PRISTINE_DIR}/{}", o.rel));
            if !pp.exists() {
                write_new(&pp, &originals.files[o.rel].data).map_err(|e| io_err(&pp, e))?;
                rb.done.push((pp.clone(), None));
                lines.push(format!("kept    {} (pristine copy, {})", rel_display(install, &pp), originals.files[o.rel].source));
            }
        }
        for p in &plan {
            if p.current == p.patched {
                let what = if p.patched == p.original { "left as the game ships it" } else { "already patched like this" };
                lines.push(format!("same    {} ({what})", p.rel));
                continue;
            }
            write_verified(&p.path, &p.patched).map_err(|e| io_err(&p.path, e))?;
            rb.done.push((p.path.clone(), Some(p.current.clone())));
            // Re-read and re-decrypt.
            let back = read(&p.path)?;
            let ok = CgrFile::parse(&back).ok().map(|f| f.to_bytes()) == Some(p.patched.clone());
            if !ok {
                return Err(Error::Check(format!("{}: re-read after writing does not decrypt to the patched content", p.rel)));
            }
            if p.patched == p.original {
                lines.push(format!("restored {} to the original (an older version had changed its text)", p.rel));
            } else {
                lines.push(format!("patched {} (original via {})", p.rel, p.from.describe()));
            }
        }
        // Local copies: the folder only ever holds files this tool wrote.
        let local_root = join_rel(install, LOCAL_DIR);
        let mut wanted: Vec<PathBuf> = Vec::new();
        for (rel, data, source, _) in &locals {
            let lp = join_rel(&local_root, rel);
            let prev = std::fs::read(&lp).ok();
            if prev.as_deref() != Some(&data[..]) {
                write_verified(&lp, data).map_err(|e| io_err(&lp, e))?;
                rb.done.push((lp.clone(), prev));
                lines.push(format!("local   {} (from {source})", rel_display(install, &lp)));
            } else {
                lines.push(format!("same    {}", rel_display(install, &lp)));
            }
            wanted.push(lp);
        }
        remove_tree_except(&join_rel(install, &format!("{DATA_DIR}/local")), &wanted, &mut lines, install)?;
        Ok(lines)
    })();
    let mut lines = match result {
        Ok(l) => l,
        Err(e) => {
            log(format!("error: {e}"));
            rb.undo(log);
            return Err(e);
        }
    };
    retire_legacy_folder(install, &mut lines);
    // Manifest (best effort; status never depends on it).
    let mut m = String::from("deermuda-client-launcher manifest 1\nstate\tpatched\n");
    m.push_str(&format!("server\t{}\n", cfg.server.http_authority()));
    m.push_str(&format!("web\t{}\n", cfg.web));
    for p in &plan {
        m.push_str(&format!("target\t{}\torig={}\tpatched={}\toriginal-from={}\n", p.rel, sha256_hex(&p.original), sha256_hex(&p.patched), p.from.describe()));
    }
    for (rel, data, source, osha) in &locals {
        m.push_str(&format!("local\t{rel}\tsha256={}\toriginal-sha256={osha}\tsource={source}\n", sha256_hex(data)));
    }
    let mp = join_rel(install, MANIFEST);
    if let Err(e) = write_verified(&mp, m.as_bytes()) {
        lines.push(format!("warning: could not write manifest: {e}"));
    }
    for l in &lines {
        log(l.clone());
    }
    let hits = verify(install);
    for (f, h) in hits.iter().take(50) {
        log(format!("remaining: {f} @{:#x} {} [{}]", h.offset, h.host, h.context));
    }
    log(format!("Original hosts the game still uses: {}", hits.len()));
    Ok(Report { lines, remaining: hits.len() })
}

/// Delete files under `root` that are not in `keep` (and then empty folders). Only used on the local-copies folders.
fn remove_tree_except(root: &Path, keep: &[PathBuf], lines: &mut Vec<String>, install: &Path) -> Result<(), Error> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                    out.push(p);
                } else {
                    out.push(p);
                }
            }
        }
    }
    let mut all = Vec::new();
    walk(root, &mut all);
    for p in all {
        if p.is_dir() {
            let _ = std::fs::remove_dir(&p); // only if empty
        } else if !keep.contains(&p) {
            std::fs::remove_file(&p).map_err(|e| io_err(&p, e))?;
            lines.push(format!("removed {}", rel_display(install, &p)));
        }
    }
    if keep.is_empty() {
        let _ = std::fs::remove_dir(root);
    }
    Ok(())
}

/// Restore default: every target back to its exact original bytes (backup preferred, reverse patch otherwise),
/// then remove the local copies (and nothing else).
pub fn restore(install: &Path, targets: &[Target], log: &mut dyn FnMut(String)) -> Result<Report, Error> {
    preflight(install)?;
    let cands = candidate_configs(install, targets);
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    for t in targets {
        let path = join_rel(install, t.rel);
        let current = std::fs::read(&path).ok();
        match original_of(install, t, current.as_deref(), &cands) {
            Ok((_, OrigFrom::Current)) => lines.push(format!("ok      {} (already original)", t.rel)),
            Ok((orig, from)) => match write_verified(&path, &orig) {
                Ok(()) => {
                    let check = std::fs::read(&path).map(|d| sha256_hex(&d)).unwrap_or_default();
                    if check == t.sha256 {
                        lines.push(format!("restored {} from {} (sha256 verified)", t.rel, from.describe()));
                    } else {
                        failures.push(format!("{}: hash after restore does not match", t.rel));
                    }
                }
                Err(e) => {
                    let e = io_err(&path, e);
                    if let Error::AccessDenied(_) = e {
                        for l in &lines {
                            log(l.clone());
                        }
                        return Err(e);
                    }
                    failures.push(e.to_string());
                }
            },
            Err(e) => failures.push(e.to_string()),
        }
    }
    for local in [format!("{DATA_DIR}/local"), format!("{LEGACY_DIR}/local")] {
        let local = join_rel(install, &local);
        if local.exists() {
            remove_tree_except(&local, &[], &mut lines, install)?;
            let _ = std::fs::remove_dir_all(&local);
            lines.push(format!("removed local copies ({})", rel_display(install, &local)));
        }
    }
    if failures.is_empty() {
        retire_legacy_folder(install, &mut lines);
    }
    let mp = join_rel(install, MANIFEST);
    if mp.exists() || join_rel(install, BACKUP_DIR).exists() {
        let _ = write_verified(&mp, b"deermuda-client-launcher manifest 1\nstate\trestored\n");
    }
    for l in &lines {
        log(l.clone());
    }
    for f in &failures {
        log(format!("error: {f}"));
    }
    if !failures.is_empty() {
        return Err(Error::Check(format!("{} file(s) could not be restored", failures.len())));
    }
    Ok(Report { lines, remaining: 0 })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileState {
    Original,
    /// `web`: where the game's web requests go (the bridge, or a server); `dp`: the game server's host.
    /// `offline: Some(false)` = an older version's "startup files from the server" mode.
    Patched { web: Option<String>, dp: Option<String>, offline: Option<bool> },
    Unknown,
    Missing,
}

#[derive(Debug, Clone)]
pub struct Status {
    pub summary: String,
    pub files: Vec<(String, FileState)>,
    pub warnings: Vec<String>,
    /// Fully patched by this version for this server (`host[:port]`): the game logs in through the launcher's
    /// bridge. None when not patched, mixed, or patched by an older version.
    pub ready_for: Option<String>,
}

/// The state read from the files themselves.
pub fn status(install: &Path, targets: &[Target]) -> Status {
    let cands = candidate_configs(install, targets);
    let mut files = Vec::new();
    for t in targets {
        let p = join_rel(install, t.rel);
        let st = match std::fs::read(&p) {
            Err(_) => FileState::Missing,
            Ok(d) if sha256_hex(&d) == t.sha256 => FileState::Original,
            Ok(d) => {
                let reversible = cands.iter().any(|c| patch::unpatch_target(t, &d, c).map(|b| sha256_hex(&b) == t.sha256).unwrap_or(false));
                if reversible {
                    let (web, offline, dp) = CgrFile::parse(&d).map(|f| patch::infer_config(&f.body, t.sites)).unwrap_or((None, None, None));
                    FileState::Patched { web, dp, offline }
                } else {
                    FileState::Unknown
                }
            }
        };
        files.push((t.rel.to_string(), st));
    }
    let mut warnings = Vec::new();
    let all_orig = files.iter().all(|(_, s)| *s == FileState::Original);
    // Targets the patch leaves unchanged count as patched while they are original.
    let all_patched = files.iter().zip(targets).all(|((_, s), t)| matches!(s, FileState::Patched { .. }) || (!changes(t) && *s == FileState::Original));
    let mut ready_for = None;
    let summary = if all_orig {
        "Original".to_string()
    } else if all_patched {
        let webs: Vec<&String> = files.iter().filter_map(|(_, s)| if let FileState::Patched { web: Some(a), .. } = s { Some(a) } else { None }).collect();
        let dps: Vec<&String> = files.iter().filter_map(|(_, s)| if let FileState::Patched { dp: Some(a), .. } = s { Some(a) } else { None }).collect();
        let host_of = |a: &str| a.split(':').next().unwrap_or("").to_ascii_lowercase();
        let bridged = !webs.is_empty() && webs.iter().all(|w| w.as_str() == BRIDGE_HOST);
        // The server: the game server's host, with the port the manifest recorded for it. In an older (direct)
        // patch the web authority is the server itself, with its port.
        let dp_host = dps.first().map(|d| host_of(d));
        let best = if bridged {
            let m = manifest_server(install).filter(|m| Some(host_of(m)) == dp_host);
            m.or_else(|| dps.first().map(|d| d.to_string())).unwrap_or_else(|| "?".into())
        } else {
            webs.iter().find(|a| a.contains(':')).or(webs.first()).or(dps.first()).map(|s| s.to_string()).unwrap_or_else(|| "?".into())
        };
        let consistent = dps.iter().all(|d| Some(host_of(d)) == Some(host_of(&best))) && (bridged || webs.iter().all(|a| host_of(a) == host_of(&best)));
        let from_server = files.iter().any(|(_, s)| matches!(s, FileState::Patched { offline: Some(false), .. }));
        if !consistent {
            "Mixed (some files patched)".to_string()
        } else if from_server {
            format!("Patched -> {best} by an older version (startup files from the server): press Play to update it")
        } else if !bridged {
            format!("Patched -> {best} by an older version (login not encrypted): press Play to update it")
        } else {
            let root = if join_rel(install, LOCAL_DIR).is_dir() || !join_rel(install, LEGACY_LOCAL_DIR).is_dir() { LOCAL_DIR } else { LEGACY_LOCAL_DIR };
            let missing: Vec<&str> = ORIGINALS.iter().map(|o| o.rel).chain(["patches/server_ip.txt"]).filter(|r| !join_rel(&join_rel(install, root), r).is_file()).collect();
            if missing.is_empty() {
                ready_for = Some(best.clone());
            } else {
                warnings.push(format!("local copies missing: {}", missing.join(", ")));
            }
            format!("Patched -> {best}")
        }
    } else {
        "Mixed (some files patched)".to_string()
    };
    if join_rel(install, LEGACY_DIR).is_dir() && summary != "Original" {
        warnings.push("patched by tef-modder 0.2 or older: press Play to update it (it also puts back the game texts that version changed)".into());
        ready_for = None;
    }
    // Absolute local references must point into this install (it may have been moved or copied).
    let mut stale = None;
    for t in targets {
        if let Ok(d) = std::fs::read(join_rel(install, t.rel)) {
            if let Ok(f) = CgrFile::parse(&d) {
                for r in patch::local_refs(&f.body, t.sites) {
                    let p = PathBuf::from(&r);
                    if p.is_absolute() && !p.is_file() && stale.is_none() {
                        stale = Some(r);
                    }
                }
            }
        }
    }
    if let Some(r) = stale {
        warnings.push(format!("graphs point at a local copy that does not exist ({r}); was the game folder moved? Press Play to update it"));
        ready_for = None;
    }
    for (_, s) in &files {
        if *s == FileState::Unknown {
            warnings.push("a target file has unknown content (not the original, not a patch by this tool)".into());
            break;
        }
    }
    let rels: Vec<&str> = targets.iter().map(|t| t.rel).collect();
    for p in crate::install::virtualstore_shadows(install, &rels) {
        warnings.push(format!("Windows VirtualStore shadows a game file and the game will read it instead: {}", p.display()));
    }
    Status { summary, files, warnings, ready_for }
}

/// Every original-host reference the game still uses, in the graphs and the local copies (backups excluded).
/// Mentions inside text the player reads (credits, menus, news) are left as the game ships them and not counted.
pub fn verify(install: &Path) -> Vec<(String, Hit)> {
    let mut out = Vec::new();
    let skip = [join_rel(install, BACKUP_DIR), join_rel(install, LEGACY_BACKUP_DIR)];
    let locals = [join_rel(install, &format!("{DATA_DIR}/local")), join_rel(install, &format!("{LEGACY_DIR}/local"))];
    fn walk(d: &Path, skip: &[PathBuf], out: &mut Vec<PathBuf>) {
        if skip.iter().any(|s| s == d) {
            return;
        }
        if let Ok(rd) = std::fs::read_dir(d) {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            v.sort();
            for p in v {
                if p.is_dir() {
                    walk(&p, skip, out);
                } else {
                    out.push(p);
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(install, &skip, &mut files);
    for p in files {
        let is_cgr = p.extension().map_or(false, |e| e.eq_ignore_ascii_case("cgr"));
        if !is_cgr && !locals.iter().any(|l| p.starts_with(l)) {
            continue;
        }
        let Ok(d) = std::fs::read(&p) else { continue };
        let hits = match (is_cgr, CgrFile::parse(&d)) {
            (true, Ok(f)) => {
                let mut h = patch::functional_hits(&f.body);
                h.extend(patch::scan_hosts(&f.trailer));
                h
            }
            _ => patch::scan_hosts(&d),
        };
        let rel = rel_display(install, &p);
        out.extend(hits.into_iter().map(|h| (rel.clone(), h)));
    }
    out
}
