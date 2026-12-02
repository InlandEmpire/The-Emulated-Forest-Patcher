//! The patch rules for the installed client (The Endless Forest 3.41), as data.
//!
//! Each target is identified by path, size and SHA-256 of the original; a file that does not match is refused.
//! Each site is "the `ordinal`-th value chunk with tag `tag`" in the decrypted body, with the original text it
//! must contain (the context check) - only short URLs / host names / the positions of host names inside text are
//! stored, never game content. The replacement is computed by [`crate::rules`] from the original text; sites in
//! text the player reads are listed (so Verify and Restore know them) but left unchanged, except [`LABEL_SITES`].
//!
//! The site list is produced by `deermuda-client-launcher-cli gen-table <install>` from an untouched install, which
//! also proves that every original-host occurrence in every installed graph is covered.

/// One rewritable reference.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    pub tag: [u8; 4],
    pub ordinal: u32,
    /// 0 = the whole chunk value; otherwise the offset of a fixed, zero-padded string field inside the value.
    pub field: u32,
    /// Original text (without NUL) for URL / host sites; empty for text sites. For dynamic URLs (login / save)
    /// only the `http://host` prefix is stored - the path and query stay in the file untouched - and `sha256`
    /// identifies the full original value.
    pub orig: &'static [u8],
    /// SHA-256 (hex) of the full original value when `orig` holds only a prefix; empty otherwise.
    pub sha256: &'static str,
    /// For text sites: (offset in the value, original host substring).
    pub text: &'static [(u32, &'static [u8])],
}

#[derive(Debug, Clone, Copy)]
pub struct Target {
    /// Relative to the install dir, forward slashes.
    pub rel: &'static str,
    pub size: u64,
    pub sha256: &'static str,
    pub sites: &'static [Site],
}

pub const SHA_WEBINTERFACE: &str = "75ffbd51b7fa605414a7c3e46d32d1b35ca139c1921fabf5006dc398472b127b";
pub const SHA_WEBBASEDOBJECTS: &str = "242d3a3f90fefae289b9e4e7d95b852140cb0926232085e1339f4a17f729efd3";
pub const SHA_NEWS: &str = "a8ad5eacde8eb34d3e557847fab642022c65bdb7c177a058594c0d6cd012ef81";
pub const SHA_TICKET: &str = "de2bead3a69008ddaef3adf8b5131b4321b093af05eaaae537eb95cd5287d68b";

/// The texts that get the Deermuda line ([`crate::rules::LABEL_PREFIX`]) appended: the Network page's info text,
/// one per language of the 3.41 client (English, Dutch, French, German, Hungarian, Polish). (file, tag, ordinal);
/// each is also a text site of that file in [`TARGETS`].
pub const LABEL_SITES: &[(&str, [u8; 4], u32)] = &[
    ("data/Assets/Text/Options.cgr", *b"STVA", 33),
    ("data/Assets/Text/Options.cgr", *b"STVA", 34),
    ("data/Assets/Text/Options.cgr", *b"STVA", 123),
    ("data/Assets/Text/Options.cgr", *b"STVA", 201),
    ("data/Assets/Text/Options.cgr", *b"STVA", 240),
    ("data/Assets/Text/Options.cgr", *b"STVA", 272),
];

/// Does site (`tag`, `ordinal`) of the file `rel` get the Deermuda line?
pub fn is_label_site(rel: &str, tag: &[u8; 4], ordinal: u32) -> bool {
    LABEL_SITES.iter().any(|(r, t, o)| *r == rel && t == tag && *o == ordinal)
}

include!("table_data.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_sites_are_text_sites_of_their_target() {
        for (rel, tag, ord) in LABEL_SITES {
            let t = TARGETS.iter().find(|t| t.rel == *rel).expect("label file is a target");
            let s = t.sites.iter().find(|s| s.tag == *tag && s.ordinal == *ord).expect("label site is in the table");
            assert!(!s.text.is_empty(), "{rel} #{ord} must be a text site");
        }
    }
}
