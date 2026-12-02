//! Play: everything between pressing the button and the game running, logged in.
//!
//! 1. The server's key must be trusted ([`crate::trust`]) and the saved login still good ([`crate::client::check`]).
//! 2. The game is patched for this server if it isn't yet ([`crate::patcher::apply`]).
//! 3. The game's saved login is set to the account, so it logs in by itself ([`crate::prefs`]).
//! 4. The bridge starts ([`crate::bridge`]), then the game. The bridge runs until the game has closed.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::bridge::{self, Log, Upstream};
use crate::client::{self, Problem};
use crate::patcher::{self, Error};
use crate::rules::{Config, Server};
use crate::session::{self, Login};
use crate::tls::ConnectError;
use crate::{install, prefs, sources, trust, TARGETS};

pub struct Options {
    pub install: PathBuf,
    pub server: Server,
    /// Folder with the game's original startup files, if they aren't found on their own.
    pub source_folder: Option<PathBuf>,
    /// Set the game's saved login (default on).
    pub auto_login: bool,
    /// The program to start (tests); default the install's ForestViewer.exe.
    pub exe: Option<PathBuf>,
    /// Where the bridge listens (tests); default [`bridge::bridge_addr`].
    pub bridge_addr: Option<SocketAddr>,
}

impl Options {
    pub fn new(install: PathBuf, server: Server) -> Options {
        Options { install, server, source_folder: None, auto_login: true, exe: None, bridge_addr: None }
    }
}

#[derive(Debug)]
pub enum PlayError {
    /// The server's key isn't trusted yet: show this fingerprint and ask.
    NeedTrust(String),
    /// Log in first (no login for this server, or it ended).
    NeedLogin(String),
    /// The server's key is not the trusted one: nothing was sent.
    KeyChanged { trusted: String, seen: String },
    /// Patching the game folder needs administrator rights.
    AccessDenied(PathBuf),
    Failed(String),
}

impl std::fmt::Display for PlayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlayError::NeedTrust(fp) => write!(f, "the server's key ({fp}) isn't trusted yet"),
            PlayError::NeedLogin(s) | PlayError::Failed(s) => write!(f, "{s}"),
            PlayError::AccessDenied(p) => write!(f, "access denied: {}", p.display()),
            PlayError::KeyChanged { trusted, seen } => write!(f, "{}", ConnectError::KeyChanged { trusted: trusted.clone(), seen: seen.clone() }),
        }
    }
}

/// The trusted key of `server`, or [`PlayError::NeedTrust`] with the key it has now.
pub fn trusted_key(server: &Server) -> Result<String, PlayError> {
    if let Some(p) = trust::get(server) {
        return Ok(p);
    }
    match crate::tls::probe(server, Duration::from_secs(15)) {
        Ok(fp) => Err(PlayError::NeedTrust(fp)),
        Err(e) => Err(PlayError::Failed(e.to_string())),
    }
}

/// The saved login for `server`, checked with the server (and saved again with the server's spelling).
pub fn current_login(server: &Server) -> Result<Login, PlayError> {
    let Some(saved) = session::load().filter(|l| l.is_for(server)) else {
        return Err(PlayError::NeedLogin(format!("Log in to {} first.", server.http_authority())));
    };
    match client::check(server, &saved) {
        Ok(l) => {
            if l != saved {
                let _ = session::save(&l);
            }
            Ok(l)
        }
        Err(Problem::Ended(why)) => {
            let _ = session::clear();
            Err(PlayError::NeedLogin(why))
        }
        Err(Problem::Untrusted) => Err(trusted_key(server).err().unwrap_or(PlayError::Failed("the server's key isn't trusted".into()))),
        Err(Problem::Connect(ConnectError::KeyChanged { trusted, seen })) => Err(PlayError::KeyChanged { trusted, seen }),
        Err(e) => Err(PlayError::Failed(e.to_string())),
    }
}

/// Patch the game for `server` unless it already is.
pub fn ensure_patched(o: &Options, log: &mut dyn FnMut(String)) -> Result<(), PlayError> {
    let st = patcher::status(&o.install, TARGETS);
    if st.ready_for.as_deref() == Some(o.server.http_authority().as_str()) {
        log(format!("The game is set up for {}.", o.server.http_authority()));
        return Ok(());
    }
    log(format!("Setting up the game for {} (it was: {}).", o.server.http_authority(), st.summary));
    let originals = sources::gather(&o.install, o.source_folder.as_deref(), &mut *log);
    if !originals.complete() {
        return Err(PlayError::Failed(format!(
            "The game's original startup files are not on this PC yet (missing: {}). Start the game once from its own shortcut with an internet connection so it downloads them, close it, and press Play again. Or choose a source folder that has them.",
            originals.missing().join(", ")
        )));
    }
    match patcher::apply(&o.install, TARGETS, &Config::new(o.server.clone()), &originals, log) {
        Ok(r) if r.remaining == 0 => Ok(()),
        Ok(r) => Err(PlayError::Failed(format!("the game still uses {} original host reference(s) after setting it up", r.remaining))),
        Err(Error::AccessDenied(p)) => Err(PlayError::AccessDenied(p)),
        Err(e) => Err(PlayError::Failed(e.to_string())),
    }
}

fn exe_of(o: &Options) -> PathBuf {
    o.exe.clone().unwrap_or_else(|| o.install.join("ForestViewer.exe"))
}

/// Everything up to the game running; then waits until it has closed. `log` gets progress lines (also from the
/// bridge, from its own threads).
pub fn play(o: &Options, log: Log) -> Result<(), PlayError> {
    if o.exe.is_none() {
        if !install::is_valid_install(&o.install) {
            return Err(PlayError::Failed(install::explain_invalid(&o.install)));
        }
        let running = install::running_game_processes();
        if !running.is_empty() {
            return Err(PlayError::Failed(format!("The game is already running ({}). Close it first.", running.join(", "))));
        }
    }
    let pin = trusted_key(&o.server)?;
    let login = current_login(&o.server)?;
    log(format!("Logged in as {} on {}.", login.name, o.server.http_authority()));
    if o.exe.is_none() {
        ensure_patched(o, &mut |s| log(s))?;
    }
    if o.auto_login {
        match prefs::set_auto_login(&o.install, &login.name) {
            Ok(files) => log(format!("The game will log in as {} by itself ({} preferences file(s) set).", login.name, files.len())),
            Err(e) => log(format!("Automatic login not set ({e}). Log in inside the game with your account name; any password works there.")),
        }
    }
    let addr = o.bridge_addr.unwrap_or_else(bridge::bridge_addr);
    let b = bridge::start(addr, Upstream { server: o.server.clone(), pin, login: Some(login) }, log.clone()).map_err(|e| PlayError::Failed(e.to_string()))?;
    log(format!("Bridge ready on {} (encrypted to {}).", b.addr, o.server.http_authority()));
    let exe = exe_of(o);
    let dir = o.exe.as_ref().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| o.install.clone());
    let mut child = std::process::Command::new(&exe).current_dir(&dir).spawn().map_err(|e| PlayError::Failed(format!("can't start {}: {e}", exe.display())))?;
    log("The game is starting. Keep the launcher open while you play.".into());
    let _ = child.wait();
    // the game may hand over to another of its processes: keep the bridge while any runs
    if o.exe.is_none() {
        while !install::running_game_processes().is_empty() {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    let n = b.forwarded.load(std::sync::atomic::Ordering::SeqCst);
    b.stop();
    log(format!("The game has closed; the bridge forwarded {n} request(s) and has stopped."));
    Ok(())
}
