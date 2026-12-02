//! What gets rewritten into what.
//!
//! Every reference to an original host in a graph is one of four kinds:
//! - [`Kind::Static`]: URL of a static startup file -> the local copy inside the game folder;
//! - [`Kind::Dynamic`]: login / spell-saving PHP endpoints -> same path and query on [`Config::web`]: the
//!   launcher's bridge ([`BRIDGE_HOST`]), which carries them to the server over TLS;
//! - [`Kind::DpHost`]: a bare DirectPlay host -> the server's host (no port);
//! - [`Kind::Text`]: host names inside text. Only data buffers the game uses (`BUDA`, the festival ticket) are
//!   rewritten. Text the player reads (menus, credits, news) and comments are left exactly as the game ships them;
//!   the one exception is [`LABEL_PREFIX`], a line added to the Network page saying the game is patched for
//!   Deermuda and which server it uses.

/// Everything that counts as "an original host" for the Verify scan (matched ASCII case-insensitively).
/// `tale-of-tales.com` also covers `www.tale-of-tales.com`.
pub const ORIGINAL_HOSTS: &[&str] = &[
    "tale-of-tales.com",
    "users.telenet.be",
    "thalia.ion.lu",
    "tales2.demo.ibbt.be",
    "80.90.47.170",
    "193.191.148.78",
    "88.214.57.136",
];

/// Bare DirectPlay server addresses found in the graphs (and the original server_ip.txt).
pub const DP_HOSTS: &[&str] = &["thalia.ion.lu", "tales2.demo.ibbt.be", "80.90.47.170", "193.191.148.78", "88.214.57.136"];

/// The patcher's own folder inside the install: local copies, backups and the manifest.
pub const DATA_DIR: &str = "deermuda";
/// Where local copies live, relative to the install dir.
pub const LOCAL_DIR: &str = "deermuda/local/TheEndlessForest";
pub const BACKUP_DIR: &str = "deermuda/original";
/// The same folder as written by tef-modder 0.2 and older. Its backups are still used, its local copies are still
/// recognised, and Apply / Restore move what is needed into [`DATA_DIR`] and then remove it.
pub const LEGACY_DIR: &str = "tefmod";
pub const LEGACY_LOCAL_DIR: &str = "tefmod/local/TheEndlessForest";
pub const LEGACY_BACKUP_DIR: &str = "tefmod/original";

/// The one line the patch adds to what the player sees: appended to the Network page's info text (each language),
/// followed by the server's host. The game's own text before it is kept exactly.
pub const LABEL_PREFIX: &str = "\r\n\r\nDeermuda patch active - server: ";

/// Where the game sends its web requests (login, spell saving): the launcher's bridge on a loopback address of this
/// PC, port 80. The game can only speak plain HTTP; the bridge carries the requests to the server over TLS. A
/// loopback address of its own (not 127.0.0.1) so it never collides with a web server or a local Deermuda.
pub const BRIDGE_HOST: &str = "127.0.0.77";

/// The label line for `cfg`.
pub fn label(cfg: &Config) -> Vec<u8> {
    format!("{LABEL_PREFIX}{}", cfg.server.http_authority()).into_bytes()
}

/// `v` without a label appended by [`label`] (any host), or `v` itself.
pub fn strip_label(v: &[u8]) -> &[u8] {
    match find_ci(v, LABEL_PREFIX.as_bytes()) {
        Some(i) => &v[..i],
        None => v,
    }
}

/// The static startup files. (path under /TheEndlessForest/, canonical local file).
/// `WebBasedObjects3.3.cgr` is only a default that the client replaces with the 3.4 URL at run time; the file it
/// really loads is 3.4, so both point at the local 3.4 copy.
pub const STATIC_FILES: &[(&str, &str)] = &[
    ("patches/WebInterface3.4.cgr", "patches/WebInterface3.4.cgr"),
    ("patches/WebBasedObjects3.4.cgr", "patches/WebBasedObjects3.4.cgr"),
    ("patches/WebBasedObjects3.3.cgr", "patches/WebBasedObjects3.4.cgr"),
    ("patches/server_ip.txt", "patches/server_ip.txt"),
    ("News.cgr", "News.cgr"),
    ("register/ticket.txt", "register/ticket.txt"),
];

/// The originals this app needs a copy of (server_ip.txt is written, not fetched).
pub struct Original {
    pub rel: &'static str,
    pub size: u64,
    pub magic: Option<&'static [u8]>,
    /// SHA-256 of the copy found in this machine's client cache (byte-identical to the real site, 2026-11).
    pub sha256: &'static str,
}

pub const ORIGINALS: &[Original] = &[
    Original { rel: "patches/WebInterface3.4.cgr", size: 1_298, magic: Some(b"QVRS"), sha256: crate::table::SHA_WEBINTERFACE },
    Original { rel: "patches/WebBasedObjects3.4.cgr", size: 3_087_769, magic: Some(b"QVRS"), sha256: crate::table::SHA_WEBBASEDOBJECTS },
    // All three downloaded graphs are plain (QVRS, not scrambled).
    Original { rel: "News.cgr", size: 18_338, magic: Some(b"QVRS"), sha256: crate::table::SHA_NEWS },
    Original { rel: "register/ticket.txt", size: 94, magic: None, sha256: crate::table::SHA_TICKET },
];

/// The user's server: `host`, `host:port`, IPv4, optionally with `http://` and a trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: Option<u16>,
}

impl Server {
    pub fn parse(input: &str) -> Result<Server, String> {
        let mut s = input.trim();
        if s.len() >= 7 && s[..7].eq_ignore_ascii_case("http://") {
            s = &s[7..];
        } else if s.len() >= 8 && s[..8].eq_ignore_ascii_case("https://") {
            return Err("the client only speaks HTTP: use http:// or just the host name".into());
        }
        let s = s.trim_end_matches('/');
        if s.is_empty() {
            return Err("server address is empty".into());
        }
        if s.contains('/') || s.contains('?') || s.contains('#') || s.contains('@') {
            return Err("give only a host name or IP, optionally with :port (no path)".into());
        }
        let (host, port) = match s.rsplit_once(':') {
            Some((h, p)) => {
                let port: u16 = p.parse().map_err(|_| format!("bad port '{p}'"))?;
                if port == 0 {
                    return Err("port 0 is not valid".into());
                }
                (h, Some(port))
            }
            None => (s, None),
        };
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host.len() > 200 {
            return Err("host name is empty or too long".into());
        }
        let is_ipv4_shape = host.split('.').count() == 4 && host.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        if is_ipv4_shape {
            if host.split('.').any(|p| p.len() > 3 || p.parse::<u16>().map_or(true, |v| v > 255)) {
                return Err(format!("'{host}' is not a valid IPv4 address"));
            }
        } else {
            for label in host.split('.') {
                if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return Err(format!("'{host}' is not a valid host name"));
                }
            }
        }
        if ORIGINAL_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) {
            return Err(format!("'{host}' is one of the game's original hosts, not a Deermuda server"));
        }
        Ok(Server { host, port: port.filter(|&p| p != 80) })
    }

    /// The TCP port of the server's login (and of its encrypted connection).
    pub fn tcp_port(&self) -> u16 {
        self.port.unwrap_or(80)
    }

    /// `host` or `host:port` for HTTP URLs.
    pub fn http_authority(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }
}

/// How a patch is configured. Static startup files always come from local copies inside the game folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The Deermuda server: the DirectPlay host, and the server named on the Network page.
    pub server: Server,
    /// The `host[:port]` of the game's web requests: [`BRIDGE_HOST`] (the launcher), or the server itself in
    /// patches by Deermuda-Client-Patcher 0.4.0 and older (plain HTTP, read back for Restore and status).
    pub web: String,
    /// How graphs refer to the local copies folder: [`LOCAL_DIR`] (relative) or an absolute path.
    pub local_base: String,
}

impl Config {
    /// The launcher's patch: web requests go to the bridge, the game itself to `server`.
    pub fn new(server: Server) -> Config {
        Config { server, web: BRIDGE_HOST.to_string(), local_base: LOCAL_DIR.to_string() }
    }

    /// A patch of Deermuda-Client-Patcher 0.4.0 and older: everything straight to `server`.
    pub fn direct(server: Server) -> Config {
        Config { web: server.http_authority(), server, local_base: LOCAL_DIR.to_string() }
    }

    /// Web requests go through the launcher's bridge.
    pub fn bridged(&self) -> bool {
        self.web == BRIDGE_HOST
    }
}

/// True when `value` is a reference to the local copy `local_rel` (relative or absolute form; the current folder
/// or the one tef-modder 0.2 and older used).
pub fn is_local_ref(value: &str, local_rel: &str) -> bool {
    let v = value.replace('\\', "/").to_ascii_lowercase();
    [LOCAL_DIR, LEGACY_LOCAL_DIR].iter().any(|d| v.ends_with(&format!("{}/{}", d.to_ascii_lowercase(), local_rel.to_ascii_lowercase())))
}

/// Text the player reads or a comment (left as the game ships it), as opposed to a data buffer the game uses.
pub fn is_display(tag: &[u8; 4], kind: &Kind) -> bool {
    matches!(kind, Kind::Text { .. }) && tag != b"BUDA"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `online_rel` = original path under /TheEndlessForest/, `local_rel` = canonical local copy.
    Static { online_rel: String, local_rel: &'static str },
    /// Length of the `http://host` prefix to replace (the rest - path and query - is kept).
    Dynamic { prefix_len: usize },
    DpHost,
    /// (offset in the value, original substring) pairs, ascending.
    Text { subs: Vec<(usize, Vec<u8>)> },
}

pub fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle))
}

pub fn contains_original_host(v: &[u8]) -> bool {
    ORIGINAL_HOSTS.iter().any(|h| find_ci(v, h.as_bytes()).is_some())
}

fn strip_prefix_ci<'a>(s: &'a [u8], p: &str) -> Option<&'a [u8]> {
    if s.len() >= p.len() && s[..p.len()].eq_ignore_ascii_case(p.as_bytes()) {
        Some(&s[p.len()..])
    } else {
        None
    }
}

/// The text substitutions inside display text: longest match first at each position.
const TEXT_PATTERNS: &[&str] = &[
    "http://www.tale-of-tales.com",
    "http://tale-of-tales.com",
    "www.tale-of-tales.com",
    "tale-of-tales.com",
    "http://users.telenet.be",
    "users.telenet.be",
    "thalia.ion.lu",
    "tales2.demo.ibbt.be",
    "80.90.47.170",
    "193.191.148.78",
    "88.214.57.136",
];

/// Replacement for one text pattern: web addresses become [`Config::web`], DirectPlay hosts the server's host.
fn text_replacement(orig: &[u8], cfg: &Config) -> Vec<u8> {
    let o = orig.to_ascii_lowercase();
    if o.starts_with(b"http://") {
        format!("http://{}", cfg.web).into_bytes()
    } else if DP_HOSTS.iter().any(|h| o == h.as_bytes()) {
        cfg.server.host.clone().into_bytes()
    } else {
        cfg.web.clone().into_bytes()
    }
}

pub fn text_subs(v: &[u8]) -> Vec<(usize, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut hit = None;
        for p in TEXT_PATTERNS {
            if v.len() - i >= p.len() && v[i..i + p.len()].eq_ignore_ascii_case(p.as_bytes()) {
                hit = Some(p.len());
                break;
            }
        }
        match hit {
            Some(n) => {
                out.push((i, v[i..i + n].to_vec()));
                i += n;
            }
            None => i += 1,
        }
    }
    out
}

/// Classify a value (without its trailing NUL) that contains an original host.
pub fn classify(s: &[u8]) -> Kind {
    let whole_url = !s.iter().any(|b| b.is_ascii_whitespace() || *b < 0x20 || *b >= 0x7f);
    if whole_url {
        for host_prefix in ["http://www.tale-of-tales.com", "http://tale-of-tales.com"] {
            if let Some(rest) = strip_prefix_ci(s, host_prefix) {
                if let Some(path) = strip_prefix_ci(rest, "/TheEndlessForest/") {
                    if let Some((online, local)) = STATIC_FILES.iter().find(|(p, _)| path.eq_ignore_ascii_case(p.as_bytes())) {
                        let _ = online;
                        return Kind::Static { online_rel: String::from_utf8_lossy(path).into_owned(), local_rel: local };
                    }
                }
                if rest.is_empty() || rest[0] == b'/' {
                    return Kind::Dynamic { prefix_len: host_prefix.len() };
                }
            }
        }
        if let Some(rest) = strip_prefix_ci(s, "http://users.telenet.be/Tale-of-Tales/") {
            if rest.eq_ignore_ascii_case(b"WebBasedObjects3.4.cgr") {
                return Kind::Static { online_rel: "patches/WebBasedObjects3.4.cgr".into(), local_rel: "patches/WebBasedObjects3.4.cgr" };
            }
        }
        if DP_HOSTS.iter().any(|h| s.eq_ignore_ascii_case(h.as_bytes())) {
            return Kind::DpHost;
        }
    }
    Kind::Text { subs: text_subs(s) }
}

/// The new value (without NUL) for an original value of the given kind.
pub fn rewrite(kind: &Kind, orig: &[u8], cfg: &Config) -> Vec<u8> {
    let auth = &cfg.web;
    match kind {
        Kind::Static { local_rel, .. } => {
            let sep = if cfg.local_base.contains('\\') { "\\" } else { "/" };
            format!("{}{sep}{}", cfg.local_base, local_rel.replace('/', sep)).into_bytes()
        }
        Kind::Dynamic { prefix_len } => {
            let mut v = format!("http://{auth}").into_bytes();
            v.extend_from_slice(&orig[(*prefix_len).min(orig.len())..]);
            v
        }
        Kind::DpHost => cfg.server.host.clone().into_bytes(),
        Kind::Text { subs } => {
            let mut v = Vec::with_capacity(orig.len() + 32);
            let mut i = 0;
            for (at, sub) in subs {
                v.extend_from_slice(&orig[i..*at]);
                v.extend_from_slice(&text_replacement(sub, cfg));
                i = at + sub.len();
            }
            v.extend_from_slice(&orig[i.min(orig.len())..]);
            v
        }
    }
}

/// Undo a `Text` rewrite: `patched` was produced from an original with these `subs` and this config.
pub fn unrewrite_text(subs: &[(usize, Vec<u8>)], patched: &[u8], cfg: &Config) -> Option<Vec<u8>> {
    let mut v = Vec::with_capacity(patched.len());
    let mut i = 0; // position in patched
    let mut last_orig = 0; // position in original
    for (at, sub) in subs {
        let gap = at.checked_sub(last_orig)?;
        v.extend_from_slice(patched.get(i..i + gap)?);
        i += gap;
        let r = text_replacement(sub, cfg);
        if patched.get(i..i + r.len())? != &r[..] {
            return None;
        }
        v.extend_from_slice(sub);
        i += r.len();
        last_orig = at + sub.len();
    }
    v.extend_from_slice(patched.get(i..)?);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(s: &str) -> Config {
        Config::new(Server::parse(s).unwrap())
    }

    #[test]
    fn server_parsing() {
        assert_eq!(Server::parse(" http://Forest.Example.org:8080/ ").unwrap(), Server { host: "forest.example.org".into(), port: Some(8080) });
        assert_eq!(Server::parse("127.0.0.1").unwrap(), Server { host: "127.0.0.1".into(), port: None });
        assert_eq!(Server::parse("10.0.0.2:80").unwrap().http_authority(), "10.0.0.2");
        // the game's requests go to the bridge, so the server may have any TCP port
        assert_eq!(Server::parse("forest.example.org:8857").unwrap().tcp_port(), 8857);
        assert_eq!(Server::parse("http://Forest.Example.org:80/").unwrap().http_authority(), "forest.example.org");
        assert_eq!(Server::parse("203.0.113.1").unwrap().tcp_port(), 80);
        for bad in ["", "   ", "http://", "https://x.org", "a/b", "300.1.1.1", "host:0", "host:99999", "-a.org", "a..b", "tale-of-tales.com", "www.Tale-of-Tales.com", "x@y", "1.2.3.4.5:"] {
            assert!(Server::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn classification() {
        let k = classify(b"http://Tale-of-Tales.com/TheEndlessForest/patches/WebInterface3.4.cgr");
        assert_eq!(k, Kind::Static { online_rel: "patches/WebInterface3.4.cgr".into(), local_rel: "patches/WebInterface3.4.cgr" });
        let k = classify(b"http://Tale-of-Tales.com/TheEndlessForest/patches/WebBasedObjects3.3.cgr");
        assert_eq!(k, Kind::Static { online_rel: "patches/WebBasedObjects3.3.cgr".into(), local_rel: "patches/WebBasedObjects3.4.cgr" });
        assert_eq!(classify(b"http://tale-of-tales.com/TheEndlessForest/register/"), Kind::Dynamic { prefix_len: 24 });
        assert_eq!(classify(b"thalia.ion.lu"), Kind::DpHost);
        assert!(matches!(classify(b"http://users.telenet.be/Tale-of-Tales/WebBasedObjects3.4.cgr"), Kind::Static { .. }));
        match classify(b"Visit http://Tale-of-Tales.com/TheEndlessForest or www.tale-of-tales.com") {
            Kind::Text { subs } => assert_eq!(subs.len(), 2),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn rewrites() {
        let c = cfg("example.org:8080");
        assert!(c.bridged());
        let k = classify(b"http://Tale-of-Tales.com/TheEndlessForest/News.cgr");
        assert_eq!(rewrite(&k, b"", &c), b"deermuda/local/TheEndlessForest/News.cgr");
        // web requests: the bridge; the game server: the server's host (no port: DirectPlay has its own)
        let o = b"http://tale-of-tales.com/TheEndlessForest/register/logingetdataDEV.php?name=";
        assert_eq!(rewrite(&classify(o), o, &c), b"http://127.0.0.77/TheEndlessForest/register/logingetdataDEV.php?name=");
        assert_eq!(rewrite(&Kind::DpHost, b"thalia.ion.lu", &c), b"example.org");
        let t = b"1234\nthalia.ion.lu\nfest\nhttp://Tale-of-Tales.com/x";
        let k = classify(t);
        let p = rewrite(&k, t, &c);
        assert_eq!(p, b"1234\nexample.org\nfest\nhttp://127.0.0.77/x");
        assert!(!contains_original_host(&p));
        if let Kind::Text { subs } = &k {
            assert_eq!(unrewrite_text(subs, &p, &c).unwrap(), t);
            assert!(unrewrite_text(subs, &p, &cfg("other.org")).is_none());
        }
        // the older, direct form (Deermuda-Client-Patcher 0.4.0): everything to the server
        let d = Config::direct(Server::parse("example.org:8080").unwrap());
        assert!(!d.bridged());
        assert_eq!(rewrite(&classify(o), o, &d), b"http://example.org:8080/TheEndlessForest/register/logingetdataDEV.php?name=");
        assert_eq!(rewrite(&classify(t), t, &d), b"1234\nexample.org\nfest\nhttp://example.org:8080/x");
        // Only data buffers are rewritten; text the player reads is not.
        assert!(is_display(b"STVA", &k) && is_display(b"CHCC", &k) && !is_display(b"BUDA", &k));
        assert!(!is_display(b"STVA", &Kind::DpHost));
    }

    #[test]
    fn label_and_local_refs() {
        let mut v = b"Some menu text\r\n".to_vec();
        v.extend(label(&cfg("forest.example.org")));
        assert_eq!(&v[16..], b"\r\n\r\nDeermuda patch active - server: forest.example.org");
        assert!(label(&cfg("forest.example.org:8857")).ends_with(b"server: forest.example.org:8857"));
        assert_eq!(strip_label(&v), b"Some menu text\r\n");
        assert_eq!(strip_label(b"no label"), b"no label");
        assert!(is_local_ref(r"C:\Games\TEF\deermuda\local\TheEndlessForest\News.cgr", "News.cgr"));
        assert!(is_local_ref(r"C:\Games\TEF\tefmod\local\TheEndlessForest\News.cgr", "News.cgr"));
        assert!(!is_local_ref(r"C:\Games\TEF\other\TheEndlessForest\News.cgr", "News.cgr"));
    }
}
