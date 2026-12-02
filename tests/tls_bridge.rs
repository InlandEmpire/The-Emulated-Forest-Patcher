//! The launcher against a stand-in Deermuda TLS server (an Ed25519 raw public key, like Deermuda 0.6.0): the key
//! check, login, the bridge, and Play with a stand-in game.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use deermuda_launcher::bridge::{self, Upstream};
use deermuda_launcher::client::{self, Problem};
use deermuda_launcher::play::{self, PlayError};
use deermuda_launcher::rules::Server;
use deermuda_launcher::session::{self, Login};
use deermuda_launcher::tls::{self, ConnectError};
use deermuda_launcher::trust;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

const TOKEN: &str = "dmt_0123456789abcdef0123456789abcdef0123456789abcdef";
const PASSWORD: &str = "a-test-password";
const T: Duration = Duration::from_secs(10);

/// All tests keep the launcher's files in one scratch folder (never the real settings).
fn home() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let d = std::env::temp_dir().join(format!("deermuda-launcher-tls-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::env::set_var("DEERMUDA_LAUNCHER_HOME", &d);
    });
}

struct StandIn {
    server: Server,
    fingerprint: String,
    /// "request line | body" of every request it got.
    seen: Arc<Mutex<Vec<String>>>,
}

fn form(body: &str, key: &str) -> Option<String> {
    body.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.replace('+', " ")))
}

fn route(first: &str, body: &str) -> (&'static str, String) {
    let login = format!("token={TOKEN}\nname=Deer\nsymbol=AQet\n");
    match first.split(' ').take(2).collect::<Vec<_>>()[..] {
        ["POST", "/deermuda/session"] => match (form(body, "name").as_deref(), form(body, "pass"), form(body, "token")) {
            (Some("Deer"), Some(p), _) if p == PASSWORD => ("200 OK", login),
            (Some("Deer"), _, Some(t)) if t == TOKEN => ("200 OK", login),
            (_, _, Some(_)) => ("403 Forbidden", "Your launcher login has ended. Log in again.".into()),
            _ => ("403 Forbidden", "Wrong password.".into()),
        },
        ["POST", "/deermuda/logout"] => ("200 OK", "Logged out.".into()),
        ["POST", "/deermuda/symbol"] if form(body, "pass").as_deref() == Some(TOKEN) => ("200 OK", "Your symbol is now 2AQet.".into()),
        ["POST", "/deermuda/symbol"] => ("403 Forbidden", "Wrong password.".into()),
        [_, target] if target.starts_with("/TheEndlessForest/") => ("200 OK", format!("echo {target}")),
        _ => ("404 Not Found", "no".into()),
    }
}

fn serve(cfg: Arc<rustls::ServerConfig>, sock: TcpStream, seen: Arc<Mutex<Vec<String>>>) {
    let _ = sock.set_read_timeout(Some(T));
    let mut s = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg).unwrap(), sock);
    let mut buf = Vec::new();
    let fill = |s:&mut rustls::StreamOwned<rustls::ServerConnection, TcpStream>, buf: &mut Vec<u8>| {
        let mut t = [0u8; 4096];
        match s.read(&mut t) {
            Ok(n) if n > 0 => {
                buf.extend_from_slice(&t[..n]);
                true
            }
            _ => false,
        }
    };
    loop {
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            if !fill(&mut s, &mut buf) {
                return;
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap())).unwrap_or(0);
        while buf.len() < end + 4 + len {
            if !fill(&mut s, &mut buf) {
                return;
            }
        }
        let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).to_string();
        buf.drain(..end + 4 + len);
        let first = head.lines().next().unwrap_or("").to_string();
        seen.lock().unwrap().push(format!("{first} | {body}"));
        let (status, text) = route(&first, &body);
        let mut out = format!("HTTP/1.1 {status}\r\nX-Deermuda: 0.6.0\r\nContent-Length: {}\r\n\r\n", text.len()).into_bytes();
        if !first.starts_with("HEAD ") {
            out.extend_from_slice(text.as_bytes());
        }
        if s.write_all(&out).and_then(|_| s.flush()).is_err() {
            return;
        }
    }
}

fn stand_in() -> StandIn {
    let rng = ring::rand::SystemRandom::new();
    let doc = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let key = rustls::crypto::ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(doc.as_ref().to_vec())).unwrap();
    let spki = key.public_key().unwrap().as_ref().to_vec();
    let fingerprint = tls::fingerprint(&spki);
    let ck = rustls::sign::CertifiedKey::new(vec![CertificateDer::from(spki)], key);
    let cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(rustls::server::AlwaysResolvesServerRawPublicKeys::new(Arc::new(ck)))),
    );
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for sock in l.incoming().flatten() {
            let (cfg, seen) = (cfg.clone(), s2.clone());
            std::thread::spawn(move || serve(cfg, sock, seen));
        }
    });
    StandIn { server: Server::parse(&format!("127.0.0.1:{port}")).unwrap(), fingerprint, seen }
}

fn seen(s: &StandIn) -> Vec<String> {
    s.seen.lock().unwrap().clone()
}

/// A free port on the bridge's address.
fn bridge_test_addr() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.77:0").unwrap();
    l.local_addr().unwrap()
}

fn game_request(addr: SocketAddr, req: &str) -> Vec<u8> {
    let mut g = TcpStream::connect(addr).unwrap();
    g.set_read_timeout(Some(T)).unwrap();
    g.write_all(req.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = g.read_to_end(&mut out);
    out
}

fn body_of(raw: &[u8]) -> String {
    let i = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("an HTTP answer");
    String::from_utf8_lossy(&raw[i + 4..]).into_owned()
}

#[test]
fn trust_then_login_check_and_logout() {
    home();
    let s = stand_in();
    // nothing goes to a server whose key isn't trusted
    assert_eq!(client::login(&s.server, "Deer", PASSWORD), Err(Problem::Untrusted));
    assert_eq!(tls::probe(&s.server, T).unwrap(), s.fingerprint);
    assert!(seen(&s).is_empty(), "the probe sends no request");
    trust::set(&s.server, &s.fingerprint).unwrap();
    assert_eq!(trust::get(&s.server).as_deref(), Some(s.fingerprint.as_str()));
    // wrong password, then the right one
    assert_eq!(client::login(&s.server, "Deer", "wrong"), Err(Problem::Refused("Wrong password.".into())));
    let l = client::login(&s.server, "Deer", PASSWORD).unwrap();
    assert_eq!((l.name.as_str(), l.symbol.as_str(), l.token.as_str()), ("Deer", "AQet", TOKEN));
    assert_eq!(l.server, trust::key_of(&s.server));
    assert!(!format!("{l:?}").contains(TOKEN), "Debug hides the token");
    assert_eq!(client::check(&s.server, &l).unwrap(), l);
    let ended = Login { token: "dmt_00".into(), ..l.clone() };
    assert!(matches!(client::check(&s.server, &ended), Err(Problem::Ended(_))));
    assert_eq!(client::set_symbol(&s.server, &l, "2AQet").unwrap(), "Your symbol is now 2AQet.");
    assert!(matches!(client::set_symbol(&s.server, &ended, "2AQet"), Err(Problem::Ended(_))));
    client::logout(&s.server, &l).unwrap();
    // what went over the wire (encrypted): the password once, then only the token
    let reqs = seen(&s);
    assert_eq!(reqs.iter().filter(|r| r.contains(PASSWORD)).count(), 1, "{reqs:#?}");
    assert!(reqs.iter().all(|r| r.starts_with("POST /deermuda/")), "{reqs:#?}");
}

#[test]
fn a_different_key_is_refused_before_anything_is_sent() {
    home();
    let real = stand_in();
    let imposter = stand_in();
    // the player trusted the real server's key; the imposter answers on the address
    trust::set(&imposter.server, &real.fingerprint).unwrap();
    match client::login(&imposter.server, "Deer", PASSWORD) {
        Err(Problem::Connect(ConnectError::KeyChanged { trusted, seen })) => {
            assert_eq!(trusted, real.fingerprint);
            assert_eq!(seen, imposter.fingerprint);
        }
        other => panic!("{other:?}"),
    }
    assert!(seen(&imposter).is_empty(), "the password never reached the imposter");
    // the bridge refuses it too
    let up = Upstream { server: imposter.server.clone(), pin: real.fingerprint.clone(), login: None };
    let b = bridge::start(bridge_test_addr(), up, Arc::new(|_| {})).unwrap();
    let r = game_request(b.addr, "GET /TheEndlessForest/News.cgr HTTP/1.0\r\nHost: 127.0.0.77\r\n\r\n");
    assert!(r.starts_with(b"HTTP/1.1 502"), "{}", String::from_utf8_lossy(&r));
    b.stop();
    assert!(seen(&imposter).is_empty());
}

#[test]
fn servers_without_deermudas_tls_are_explained() {
    home();
    // plain HTTP on the port (an older Deermuda or another web server)
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let mut b = [0u8; 1024];
            let _ = s.read(&mut b);
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let plain = Server::parse(&format!("127.0.0.1:{port}")).unwrap();
    assert!(matches!(tls::probe(&plain, T), Err(ConnectError::NoTls(m)) if m.contains("0.6.0")));
    // nothing listening
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let gone = Server::parse(&format!("127.0.0.1:{closed}")).unwrap();
    assert!(matches!(tls::probe(&gone, Duration::from_secs(3)), Err(ConnectError::Unreachable(_))));
}

#[test]
fn bridge_carries_the_games_requests() {
    home();
    let s = stand_in();
    let login = Login { server: trust::key_of(&s.server), name: "Deer".into(), symbol: "AQet".into(), token: TOKEN.into() };
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let l2 = lines.clone();
    let up = Upstream { server: s.server.clone(), pin: s.fingerprint.clone(), login: Some(login) };
    let b = bridge::start(bridge_test_addr(), up, Arc::new(move |m| l2.lock().unwrap().push(m))).unwrap();

    // HTTP/1.1, two requests on one connection (keep-alive), the second a HEAD
    let mut g = TcpStream::connect(b.addr).unwrap();
    g.set_read_timeout(Some(T)).unwrap();
    g.write_all(b"GET /TheEndlessForest/register/logingetdataDEV.php?name=deer&pass=launcher HTTP/1.1\r\nHost: 127.0.0.77\r\nUser-Agent: Quest3D\r\n\r\n").unwrap();
    let r = tls::read_response(&mut g, false, 1 << 20).unwrap();
    assert_eq!(body_of(&r), format!("echo /TheEndlessForest/register/logingetdataDEV.php?name=deer&pass={TOKEN}"));
    g.write_all(b"HEAD /TheEndlessForest/register/logingetdataDEV.php_name=Deer&pass=launcher HTTP/1.1\r\nHost: 127.0.0.77\r\n\r\n").unwrap();
    let r = tls::read_response(&mut g, true, 1 << 20).unwrap();
    assert!(r.starts_with(b"HTTP/1.1 200 OK\r\n") && r.ends_with(b"\r\n\r\n"), "{}", String::from_utf8_lossy(&r));
    drop(g);

    // HTTP/1.0: one request, then the bridge closes
    let r = game_request(b.addr, "GET /TheEndlessForest/register/saveplayerdata.php?name=Deer&pass=launcher&spellData=1,2 HTTP/1.0\r\n\r\n");
    assert_eq!(body_of(&r), format!("echo /TheEndlessForest/register/saveplayerdata.php?name=Deer&pass={TOKEN}&spellData=1,2"));
    // another account typed into the game keeps its own password
    let r = game_request(b.addr, "GET /TheEndlessForest/register/logingetdataDEV.php?name=Other&pass=theirs HTTP/1.0\r\n\r\n");
    assert_eq!(body_of(&r), "echo /TheEndlessForest/register/logingetdataDEV.php?name=Other&pass=theirs");

    // what a web page could send: refused, never forwarded
    let before = seen(&s).len();
    for req in [
        "GET /TheEndlessForest/register/logingetdataDEV.php?name=Deer&pass=x HTTP/1.1\r\nHost: 127.0.0.77\r\nOrigin: http://evil.example.org\r\n\r\n",
        "GET /TheEndlessForest/x HTTP/1.1\r\nHost: evil.example.org\r\n\r\n",
        "POST /deermuda/symbol HTTP/1.1\r\nHost: 127.0.0.77\r\nContent-Length: 0\r\n\r\n",
        "GET /deermuda/session HTTP/1.1\r\nHost: 127.0.0.77\r\n\r\n",
    ] {
        let r = game_request(b.addr, req);
        assert!(r.starts_with(b"HTTP/1.1 40"), "{req}: {}", String::from_utf8_lossy(&r));
    }
    assert_eq!(seen(&s).len(), before, "refused requests reached the server");
    assert_eq!(b.forwarded.load(std::sync::atomic::Ordering::SeqCst), 4);
    b.stop();
    // the log shows paths only
    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("bridge: GET /TheEndlessForest/register/logingetdataDEV.php -> 200 OK"), "{log}");
    assert!(!log.contains("Deer") && !log.contains("launcher") && !log.contains(TOKEN) && !log.contains("theirs"), "{log}");
}

#[test]
fn play_starts_the_game_logged_in_with_the_bridge() {
    home();
    let s = stand_in();
    let dir: PathBuf = std::env::temp_dir().join(format!("deermuda-launcher-play-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut o = play::Options::new(dir.clone(), s.server.clone());
    o.bridge_addr = Some(bridge_test_addr());
    o.exe = Some(dir.join("game.cmd"));
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let l2 = log.clone();
    let logger: bridge::Log = Arc::new(move |m| l2.lock().unwrap().push(m));

    // not trusted yet: Play asks, with the key
    let _ = session::clear();
    match play::play(&o, logger.clone()) {
        Err(PlayError::NeedTrust(fp)) => assert_eq!(fp, s.fingerprint),
        other => panic!("{other:?}"),
    }
    trust::set(&s.server, &s.fingerprint).unwrap();
    // trusted, not logged in
    assert!(matches!(play::play(&o, logger.clone()), Err(PlayError::NeedLogin(_))));
    // a login that has ended on the server is forgotten
    session::save(&Login { server: trust::key_of(&s.server), name: "Deer".into(), symbol: String::new(), token: "dmt_00".into() }).unwrap();
    assert!(matches!(play::play(&o, logger.clone()), Err(PlayError::NeedLogin(_))));
    assert!(session::load().is_none());

    // logged in: the game starts and its login request goes through the bridge with the token
    session::save(&client::login(&s.server, "Deer", PASSWORD).unwrap()).unwrap();
    let curl = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_default()).join("System32\\curl.exe");
    let script = if curl.is_file() {
        let port = o.bridge_addr.unwrap().port();
        format!(
            "@\"{}\" -s -H \"Host: 127.0.0.77\" -o \"%~dp0answer.txt\" \"http://127.0.0.77:{port}/TheEndlessForest/register/logingetdataDEV.php?name=Deer&pass=launcher\"\r\n",
            curl.display()
        )
    } else {
        "@exit /b 0\r\n".to_string()
    };
    std::fs::write(dir.join("game.cmd"), script).unwrap();
    play::play(&o, logger.clone()).unwrap();
    let text = log.lock().unwrap().join("\n");
    assert!(text.contains("Automatic login not set"), "no preferences file in the test folder: {text}");
    assert!(text.contains("The game has closed"), "{text}");
    if curl.is_file() {
        assert_eq!(std::fs::read_to_string(dir.join("answer.txt")).unwrap(), format!("echo /TheEndlessForest/register/logingetdataDEV.php?name=Deer&pass={TOKEN}"));
    }
    // the bridge is gone after the game
    assert!(TcpStream::connect_timeout(&o.bridge_addr.unwrap(), Duration::from_secs(1)).is_err());
    let _ = session::clear();
    let _ = std::fs::remove_dir_all(&dir);
}
