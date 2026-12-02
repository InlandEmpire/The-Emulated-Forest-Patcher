//! Deermuda-Client-Launcher core: logs a player in to a Deermuda server over an encrypted connection and starts their
//! installed *The Endless Forest 3* (3.41) client already logged in. The client is pointed at the server with local
//! copies of its startup files (Restore puts every file back byte for byte), and its web requests go through a bridge
//! in the launcher that carries them to the server over TLS. All logic lives here; the GUI and CLI are thin front
//! ends.
//!
//! Copyright (C) 2026 Deermuda-Client-Launcher contributors. GPL-3.0-only. Contains code ported from Deermuda
//! (GPL-3.0).

pub mod bridge;
pub mod cgr;
pub mod client;
pub mod edit;
pub mod install;
pub mod patch;
pub mod patcher;
pub mod play;
pub mod prefs;
pub mod rules;
pub mod session;
pub mod settings;
pub mod sources;
pub mod symbol;
pub mod table;
pub mod tls;
pub mod trust;
pub mod util;

pub use patcher::{apply, restore, status, verify};
pub use rules::{Config, Server};
pub use table::TARGETS;
