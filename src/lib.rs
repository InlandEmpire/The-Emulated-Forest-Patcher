//! tef-modder core: makes an installed *The Endless Forest 3* (3.41) client talk to a server of your choice and
//! never contact Tale of Tales again. All patching logic lives here; the GUI and CLI are thin front ends.
//!
//! Copyright (C) 2026 tef-modder contributors. GPL-3.0-only. Contains code ported from tef-emulator (GPL-3.0).

pub mod cgr;
pub mod edit;
#[cfg(feature = "fetch")]
pub mod fetch;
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
