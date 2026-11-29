//! "Fetch originals from the web": **the only network code in this program**, run only from an explicit,
//! confirmed button press / CLI command, never automatically and never in tests.
//!
//! One HTTPS GET per file (the site answers HTTP with 301 -> HTTPS anyway; redirects are followed), an honest
//! User-Agent, at most one retry, a hard size limit, and the result is validated before use.

use crate::rules::ORIGINALS;
use crate::sources::{validate, Obtained, Originals};
use crate::util::sha256_hex;
use std::time::Duration;

pub const BASE: &str = "https://tale-of-tales.com/TheEndlessForest/";
pub const USER_AGENT: &str = concat!("tef-modder/", env!("CARGO_PKG_VERSION"), " (one-time fetch of The Endless Forest 3 bootstrap files for a local install)");
/// Hard limit per file (the largest original is 3,087,769 bytes).
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The URLs that would be fetched (shown in the confirmation).
pub fn urls(only_missing: &[&str]) -> Vec<String> {
    ORIGINALS.iter().filter(|o| only_missing.contains(&o.rel)).map(|o| format!("{BASE}{}", o.rel)).collect()
}

fn get_once(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut resp = agent.get(url).call().map_err(|e| e.to_string())?;
    resp.body_mut().with_config().limit(MAX_BYTES).read_to_vec().map_err(|e| e.to_string())
}

/// Fetch `rels` (relative to /TheEndlessForest/). Returns what validated; errors are logged.
pub fn fetch(rels: &[&str], log: &mut dyn FnMut(String)) -> Originals {
    let config = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(60)))
        .max_redirects(5)
        .http_status_as_error(true)
        .build();
    let agent: ureq::Agent = config.into();
    let mut out = Originals::default();
    for o in ORIGINALS.iter().filter(|o| rels.contains(&o.rel)) {
        let url = format!("{BASE}{}", o.rel);
        log(format!("GET {url}"));
        let got = match get_once(&agent, &url) {
            Ok(d) => Ok(d),
            Err(e) => {
                log(format!("  failed ({e}); retrying once"));
                get_once(&agent, &url)
            }
        };
        match got {
            Ok(data) => match validate(o, &data) {
                Ok(warning) => {
                    let sha256 = sha256_hex(&data);
                    log(format!("  ok, {} bytes, sha256 {sha256}{}", data.len(), if warning.is_none() { " (known original)" } else { "" }));
                    if let Some(w) = &warning {
                        log(format!("  warning: {w}"));
                    }
                    out.files.insert(o.rel, Obtained { data, source: format!("web ({url})"), sha256, warning });
                }
                Err(e) => log(format!("  rejected: {e}")),
            },
            Err(e) => log(format!("  failed: {e}")),
        }
    }
    out
}
