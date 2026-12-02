//! The encrypted connection to a Deermuda server (Deermuda 0.6.0 and newer).
//!
//! TLS 1.3 only, on the server's login port. The server has no certificate: it proves it holds its own key (an
//! Ed25519 key sent as a raw public key, RFC 7250), and the launcher checks that key against the one it was told to
//! trust for that server ([`crate::trust`]). The first connection to a server only reads the key's fingerprint
//! ([`probe`]) and sends nothing; the player confirms it before anything is sent.
//!
//! Fingerprint: `SHA256:` + unpadded standard base64 of SHA-256 over the key's `SubjectPublicKeyInfo`, the same
//! text the server prints (`deermuda fingerprint`).

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use sha2::{Digest, Sha256};

use crate::rules::Server;

pub type Stream = StreamOwned<ClientConnection, TcpStream>;

/// Unpadded standard base64.
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..c.len() + 1 {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The fingerprint of a server key (its `SubjectPublicKeyInfo` DER).
pub fn fingerprint(spki: &[u8]) -> String {
    format!("SHA256:{}", base64(&Sha256::digest(spki)))
}

/// Accepts exactly the pinned key (or, for [`probe`], any key: nothing is sent then). Records the key it saw.
#[derive(Debug)]
struct PinVerifier {
    pin: Option<String>,
    seen: Mutex<Option<String>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _intermediates: &[CertificateDer<'_>], _name: &ServerName<'_>, _ocsp: &[u8], _now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity.as_ref());
        if let Ok(mut s) = self.seen.lock() {
            *s = Some(fp.clone());
        }
        match &self.pin {
            None => Ok(ServerCertVerified::assertion()),
            Some(p) if *p == fp => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure)),
        }
    }

    fn verify_tls12_signature(&self, _m: &[u8], _c: &CertificateDer<'_>, _d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        // only TLS 1.3 is offered
        Err(rustls::Error::General("TLS 1.2 is not used".into()))
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature_with_raw_key(message, &SubjectPublicKeyInfoDer::from(cert.as_ref()), dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// Why a connection failed, worded for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// No TCP connection (wrong address, server down, firewall).
    Unreachable(String),
    /// The server's key is not the trusted one.
    KeyChanged { trusted: String, seen: String },
    /// TCP worked, the encrypted connection didn't (an older Deermuda, or not Deermuda at all).
    NoTls(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Unreachable(s) | ConnectError::NoTls(s) => write!(f, "{s}"),
            ConnectError::KeyChanged { trusted, seen } => write!(
                f,
                "The server's key has changed: it is now {seen}, but this launcher trusts {trusted}. Someone may be pretending to be the server. Ask the server's operator whether they replaced the key before you trust the new one."
            ),
        }
    }
}

fn client_config(verifier: Arc<PinVerifier>, provider: Arc<CryptoProvider>) -> Result<Arc<ClientConfig>, String> {
    let c = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(c))
}

fn tcp(server: &Server, timeout: Duration) -> Result<TcpStream, ConnectError> {
    let (host, port) = (server.host.as_str(), server.tcp_port());
    let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|e| ConnectError::Unreachable(format!("Can't find the server {host}: {e}")))?.collect();
    let mut last = format!("Can't find the server {host}");
    for a in &addrs {
        match TcpStream::connect_timeout(a, timeout) {
            Ok(s) => {
                let _ = s.set_read_timeout(Some(timeout));
                let _ = s.set_write_timeout(Some(timeout));
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = format!("Can't reach {host} on TCP port {port}: {e}"),
        }
    }
    Err(ConnectError::Unreachable(last))
}

/// Connect and finish the handshake. `pin`: the trusted fingerprint (None only for [`probe`]). Returns the stream
/// and the fingerprint of the key the server proved it holds.
fn handshake(server: &Server, pin: Option<&str>, timeout: Duration) -> Result<(Stream, String), ConnectError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinVerifier { pin: pin.map(str::to_string), seen: Mutex::new(None), provider: provider.clone() });
    let config = client_config(verifier.clone(), provider).map_err(ConnectError::NoTls)?;
    let name = ServerName::try_from(server.host.clone()).map_err(|e| ConnectError::Unreachable(format!("{}: {e}", server.host)))?;
    let mut sock = tcp(server, timeout)?;
    let mut conn = ClientConnection::new(config, name).map_err(|e| ConnectError::NoTls(e.to_string()))?;
    while conn.is_handshaking() {
        if let Err(e) = conn.complete_io(&mut sock) {
            let seen = verifier.seen.lock().ok().and_then(|s| s.clone());
            return Err(match (pin, seen) {
                (Some(trusted), Some(seen)) if seen != trusted => ConnectError::KeyChanged { trusted: trusted.to_string(), seen },
                _ => ConnectError::NoTls(format!(
                    "{} answered, but not with Deermuda's encrypted connection ({e}). The server needs Deermuda 0.6.0 or newer; check the address and port.",
                    server.http_authority()
                )),
            });
        }
    }
    let fp = verifier.seen.lock().ok().and_then(|s| s.clone()).ok_or_else(|| ConnectError::NoTls("the server sent no key".into()))?;
    Ok((StreamOwned::new(conn, sock), fp))
}

/// Connect to `server`, which must hold the key with fingerprint `pin`.
pub fn connect(server: &Server, pin: &str, timeout: Duration) -> Result<Stream, ConnectError> {
    handshake(server, Some(pin), timeout).map(|(s, _)| s)
}

/// The fingerprint of the key `server` holds (it proves it holds it; nothing else is sent), for the player to
/// confirm before the first real connection.
pub fn probe(server: &Server, timeout: Duration) -> Result<String, ConnectError> {
    let (mut s, fp) = handshake(server, None, timeout)?;
    s.conn.send_close_notify();
    let _ = s.flush();
    Ok(fp)
}

/// One HTTP response, raw (head and body). Reads the head, then exactly the body `Content-Length` announces (none
/// for `HEAD`). At most `max` bytes.
pub fn read_response<R: Read>(r: &mut R, head_request: bool, max: usize) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if raw.len() > max {
            return Err(std::io::Error::other("answer too large"));
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed before the answer"));
        }
        raw.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let len = if head_request || head.starts_with("HTTP/1.1 304") || head.starts_with("HTTP/1.1 204") {
        0
    } else {
        head.split("\r\n")
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().to_string()))
            .ok_or_else(|| std::io::Error::other("answer without a length"))?
            .parse::<usize>()
            .map_err(|_| std::io::Error::other("bad answer length"))?
    };
    if end + len > max {
        return Err(std::io::Error::other("answer too large"));
    }
    while raw.len() < end + len {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "connection closed in the middle of the answer"));
        }
        raw.extend_from_slice(&buf[..n]);
    }
    raw.truncate(end + len);
    Ok(raw)
}

/// POST a form over a new pinned connection and read the answer.
pub fn post_form(server: &Server, pin: &str, path: &str, body: &str, timeout: Duration) -> Result<crate::symbol::Reply, ConnectError> {
    let mut s = connect(server, pin, timeout)?;
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Deermuda-Client-Launcher/{}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        server.http_authority(),
        env!("CARGO_PKG_VERSION"),
        body.len()
    );
    let host = server.http_authority();
    s.write_all(req.as_bytes()).and_then(|_| s.flush()).map_err(|e| ConnectError::Unreachable(format!("Sending to {host} failed: {e}")))?;
    let raw = read_response(&mut s, false, 64 * 1024).map_err(|e| ConnectError::Unreachable(format!("No answer from {host}: {e}")))?;
    s.conn.send_close_notify();
    let _ = s.flush();
    crate::symbol::parse_reply(&raw).map_err(ConnectError::NoTls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_matches_the_server() {
        // the same test vector as Deermuda's tls::tests
        assert_eq!(fingerprint(b"deermuda"), "SHA256:6SNiKc+beAwrfYPbzbBCGXZO9yF3ADMO6JwhFy4yTPo");
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg");
        assert_eq!(base64(b"fo"), "Zm8");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg");
    }

    #[test]
    fn responses_are_read_by_length() {
        let mut r: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcEXTRA";
        assert_eq!(read_response(&mut r, false, 1000).unwrap(), b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc");
        let mut r: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n";
        assert_eq!(read_response(&mut r, true, 1000).unwrap(), b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n", "HEAD has no body");
        let mut r: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\n\r\nabc";
        assert!(read_response(&mut r, false, 1000).is_err(), "cut off");
        let mut r: &[u8] = b"HTTP/1.1 200 OK\r\n\r\nabc";
        assert!(read_response(&mut r, false, 1000).is_err(), "no length");
        let mut r: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n";
        assert!(read_response(&mut r, false, 1000).is_err(), "too large");
    }
}
