//! Deermuda-Client-Patcher core: points an installed *The Endless Forest 3* (3.41) client at a Deermuda server of
//! your choice, using local copies of its startup files, and puts every file back byte for byte on Restore. All
//! patching logic lives here; the GUI and CLI are thin front ends.
//!
//! Copyright (C) 2026 Deermuda-Client-Patcher contributors. GPL-3.0-only. Contains code ported from Deermuda
//! (GPL-3.0).

pub mod cgr;
pub mod edit;
pub mod install;
pub mod patch;
pub mod patcher;
pub mod rules;
pub mod settings;
pub mod sources;
pub mod symbol;
pub mod table;
pub mod util;

pub use patcher::{apply, restore, status, verify};
pub use rules::{Config, Server};
pub use table::TARGETS;
