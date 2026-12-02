//! deermuda-client-launcher-cli: the same operations as the GUI, for scripting and tests, plus developer tools.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use deermuda_launcher::cgr::CgrFile;
use deermuda_launcher::client;
use deermuda_launcher::play::{self, PlayError};
use deermuda_launcher::rules::{Config, Kind, Server};
use deermuda_launcher::{bridge, patch, patcher, session, sources, trust, util, TARGETS};

const USAGE: &str = "deermuda-client-launcher-cli <command>        (SERVER = host or IPv4, optionally :port)
  --version                               print the version
  detect                                  find the installed client
  status   <install>                      state read from the files
  verify   <install>                      list original hosts the game still uses
  apply    <install> --server SERVER [--source DIR]
  restore  <install>
  trust    --server SERVER [--fingerprint SHA256:...]
                                          show the server's key; with --fingerprint (as the operator published
                                          it), trust it if it is the one the server has
  login    --server SERVER --name ACCOUNT reads the password from the first line of stdin; keeps only the token
  logout   --server SERVER
  whoami   --server SERVER                check the saved login with the server
  set-symbol --server SERVER --symbol SYMBOL
                                          ask the server to give the logged-in account this symbol
  play     <install> --server SERVER [--source DIR] [--no-auto-login]
                                          set up the game, start the bridge and the game; returns when it closes
  bridge   --server SERVER [--listen ADDR]
                                          only the bridge (default 127.0.0.77:80), until stdin closes (tests)
developer:
  roundtrip <dir|file>...                 decrypt + re-encrypt every .cgr, must be byte-identical
  scan <file.cgr>...                      list rewritable references and unrewritable hits
  gen-table <install>                     print src/table_data.rs from an untouched install
  prefs <Preferences.cgr>                 is the game's saved login the launcher's? (never shows a password)
  play ... --exe PROGRAM --listen ADDR    start PROGRAM instead of the game (nothing is patched), bridge on ADDR";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn print(s: String) {
    println!("{s}");
}

fn server_arg(args: &[String]) -> Result<Server, String> {
    Server::parse(&arg_value(args, "--server").ok_or("--server is required")?)
}

/// The first line of stdin (never echoed or printed).
fn stdin_password(name: &str) -> Result<String, String> {
    eprintln!("password for {name} (first line of stdin):");
    let mut pass = String::new();
    std::io::stdin().read_line(&mut pass).map_err(|e| e.to_string())?;
    // PowerShell may pipe text with a UTF-8 byte order mark in front
    Ok(pass.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']).to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let pos = |i: usize| args.get(i).filter(|a| !a.starts_with("--")).map(PathBuf::from);
    let r: Result<(), String> = match cmd {
        "--version" | "-V" | "version" => {
            println!("deermuda-client-launcher-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "detect" => match deermuda_launcher::install::detect() {
            Some((p, how)) => {
                println!("{} ({how})", p.display());
                Ok(())
            }
            None => Err("no install found".into()),
        },
        "status" => pos(1).ok_or(USAGE.to_string()).map(|inst| {
            let s = patcher::status(&inst, TARGETS);
            println!("Status: {}", s.summary);
            for (f, st) in &s.files {
                println!("  {f}: {st:?}");
            }
            for w in &s.warnings {
                println!("warning: {w}");
            }
            println!("Original hosts the game still uses: {}", patcher::verify(&inst).len());
        }),
        "verify" => pos(1).ok_or(USAGE.to_string()).and_then(|inst| {
            let hits = patcher::verify(&inst);
            for (f, h) in &hits {
                println!("{f} @{:#x} {} [{}]", h.offset, h.host, h.context);
            }
            println!("Original hosts the game still uses: {}", hits.len());
            if hits.is_empty() { Ok(()) } else { Err(format!("{} reference(s) remain", hits.len())) }
        }),
        "apply" => (|| {
            let inst = pos(1).ok_or(USAGE)?;
            let server = server_arg(&args)?;

            let mut cfg = Config::new(server);
            if let Some(b) = arg_value(&args, "--local-base") {
                cfg.local_base = b;
            }
            let src = arg_value(&args, "--source").map(PathBuf::from);
            let originals = sources::gather(&inst, src.as_deref(), &mut print);
            for (k, v) in &originals.files {
                println!("original {k}: {}", v.source);
            }
            let rep = patcher::apply(&inst, TARGETS, &cfg, &originals, &mut print).map_err(|e| e.to_string())?;
            let st = patcher::status(&inst, TARGETS);
            println!("Status: {}", st.summary);
            if rep.remaining == 0 { Ok(()) } else { Err(format!("{} reference(s) remain", rep.remaining)) }
        })(),
        "restore" => pos(1).ok_or(USAGE.to_string()).and_then(|inst| {
            patcher::restore(&inst, TARGETS, &mut print).map_err(|e| e.to_string())?;
            println!("Status: {}", patcher::status(&inst, TARGETS).summary);
            Ok(())
        }),
        "trust" => (|| {
            let server = server_arg(&args)?;
            let seen = deermuda_launcher::tls::probe(&server, std::time::Duration::from_secs(15)).map_err(|e| e.to_string())?;
            println!("{} has the key {seen}", server.http_authority());
            match (trust::get(&server), arg_value(&args, "--fingerprint")) {
                (_, Some(want)) if want.trim() == seen => {
                    trust::set(&server, &seen).map_err(|e| e.to_string())?;
                    println!("trusted");
                    Ok(())
                }
                (_, Some(want)) => Err(format!("the server's key is not {}: not trusted", want.trim())),
                (Some(p), None) if p == seen => Ok(println!("already trusted")),
                (Some(p), None) => Err(format!("this launcher trusts a different key for it: {p}")),
                (None, None) => Ok(println!("not trusted yet: compare it with the one the operator published, then run trust again with --fingerprint")),
            }
        })(),
        "login" => (|| {
            let server = server_arg(&args)?;
            let name = arg_value(&args, "--name").ok_or("--name is required")?;
            let pass = stdin_password(&name)?;
            let l = client::login(&server, &name, &pass).map_err(|e| e.to_string())?;
            session::save(&l).map_err(|e| format!("logged in, but the login can't be saved: {e}"))?;
            println!("logged in as {} (symbol {})", l.name, l.symbol);
            Ok(())
        })(),
        "logout" => (|| {
            let server = server_arg(&args)?;
            if let Some(l) = session::load().filter(|l| l.is_for(&server)) {
                if let Err(e) = client::logout(&server, &l) {
                    eprintln!("the server wasn't told ({e}); the login is forgotten here anyway");
                }
            }
            session::clear().map_err(|e| e.to_string())?;
            println!("logged out");
            Ok(())
        })(),
        "whoami" => (|| {
            let server = server_arg(&args)?;
            let l = play::current_login(&server).map_err(|e| e.to_string())?;
            println!("logged in as {} (symbol {})", l.name, l.symbol);
            Ok(())
        })(),
        "set-symbol" => (|| {
            let server = server_arg(&args)?;
            let sym = arg_value(&args, "--symbol").ok_or("--symbol is required")?;
            let l = play::current_login(&server).map_err(|e| e.to_string())?;
            let msg = client::set_symbol(&server, &l, &sym).map_err(|e| e.to_string())?;
            println!("{msg}");
            if let Ok(now) = client::check(&server, &l) {
                let _ = session::save(&now);
            }
            Ok(())
        })(),
        "play" => (|| {
            let inst = pos(1).ok_or(USAGE)?;
            let mut o = play::Options::new(inst, server_arg(&args)?);
            o.source_folder = arg_value(&args, "--source").map(PathBuf::from);
            o.auto_login = !args.iter().any(|a| a == "--no-auto-login");
            // tests only: another program instead of the game, another bridge address
            o.exe = arg_value(&args, "--exe").map(PathBuf::from);
            o.bridge_addr = arg_value(&args, "--listen").map(|a| a.parse().map_err(|_| format!("bad --listen {a}"))).transpose()?;
            play::play(&o, Arc::new(|s| println!("{s}"))).map_err(|e| match e {
                PlayError::NeedTrust(fp) => format!("the server's key {fp} isn't trusted yet: see `trust`"),
                e => e.to_string(),
            })
        })(),
        "bridge" => (|| {
            let server = server_arg(&args)?;
            let pin = trust::get(&server).ok_or("the server's key isn't trusted yet: see `trust`")?;
            let login = session::load().filter(|l| l.is_for(&server));
            let addr = match arg_value(&args, "--listen") {
                Some(a) => a.parse().map_err(|_| format!("bad --listen {a}"))?,
                None => bridge::bridge_addr(),
            };
            let b = bridge::start(addr, bridge::Upstream { server: server.clone(), pin, login }, Arc::new(|s| println!("{s}"))).map_err(|e| e.to_string())?;
            println!("bridge on {} -> {} (until stdin closes)", b.addr, server.http_authority());
            let mut sink = String::new();
            while std::io::stdin().read_line(&mut sink).map(|n| n > 0).unwrap_or(false) {
                sink.clear();
            }
            b.stop();
            Ok(())
        })(),
        "roundtrip" => roundtrip(&args[1..]),
        "prefs" => (|| {
            let f = pos(1).ok_or(USAGE)?;
            let d = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            let (name, placeholder, direct, auto) = deermuda_launcher::prefs::read(&d)?;
            if placeholder && direct == 1.0 && auto == 1.0 {
                println!("the launcher's saved login for {name} (direct login on, auto-connect on)");
            } else {
                println!("not the launcher's saved login (password is the launcher's: {placeholder}, direct login: {direct}, auto-connect: {auto})");
            }
            Ok(())
        })(),
        "scan" => {
            for f in &args[1..] {
                match std::fs::read(f).map_err(|e| e.to_string()).and_then(|d| CgrFile::parse(&d).map_err(|e| e.to_string())) {
                    Ok(c) => {
                        let (sites, bad) = patch::find_sites(&c.body);
                        println!("{f}: {} site(s), {} unrewritable", sites.len(), bad.len());
                        for s in &sites {
                            println!("  {} #{} @{:#x} {:?} {:?}", String::from_utf8_lossy(&s.tag), s.ordinal, s.chunk_off, s.kind, String::from_utf8_lossy(&s.orig));
                        }
                        for h in &bad {
                            println!("  UNREWRITABLE @{:#x} {} [{}]", h.offset, h.host, h.context);
                        }
                    }
                    Err(e) => println!("{f}: {e}"),
                }
            }
            Ok(())
        }
        "gen-table" => pos(1).ok_or(USAGE.to_string()).and_then(|i| gen_table(&i)),
        _ => Err(USAGE.to_string()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cgr_files(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            v.sort();
            for q in v {
                if q.file_name().map_or(false, |n| n == "deermuda" || n == "tefmod") {
                    continue;
                }
                cgr_files(&q, out);
            }
        }
    } else if p.extension().map_or(false, |e| e.eq_ignore_ascii_case("cgr")) {
        out.push(p.to_path_buf());
    }
}

fn roundtrip(paths: &[String]) -> Result<(), String> {
    let mut files = Vec::new();
    for p in paths {
        cgr_files(Path::new(p), &mut files);
    }
    let (mut ok, mut bad) = (0, 0);
    for f in &files {
        let d = std::fs::read(f).map_err(|e| e.to_string())?;
        match CgrFile::parse(&d) {
            Ok(c) if c.to_bytes() == d => ok += 1,
            Ok(_) => {
                bad += 1;
                println!("MISMATCH {}", f.display());
            }
            Err(e) => {
                bad += 1;
                println!("ERROR {}: {e}", f.display());
            }
        }
    }
    println!("{ok} identical, {bad} failed, of {}", files.len());
    if bad == 0 { Ok(()) } else { Err("round trip failed".into()) }
}

fn rust_bytes(b: &[u8]) -> String {
    let mut s = String::from("b\"");
    for &c in b {
        match c {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7e => s.push(c as char),
            _ => s.push_str(&format!("\\x{c:02x}")),
        }
    }
    s.push('"');
    s
}

fn gen_table(inst: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    cgr_files(inst, &mut files);
    let mut out = String::from("// Generated by `deermuda-client-launcher-cli gen-table` from an untouched The Endless Forest 3.41 install. Do not edit.\n// Every original-host reference in every installed graph is listed here (the generator fails otherwise).\npub const TARGETS: &[Target] = &[\n");
    let mut problems = 0;
    for f in &files {
        let d = std::fs::read(f).map_err(|e| e.to_string())?;
        let c = CgrFile::parse(&d).map_err(|e| format!("{}: {e}", f.display()))?;
        let (sites, bad) = patch::find_sites(&c.body);
        let tbad = patch::scan_hosts(&c.trailer);
        for h in bad.iter().chain(&tbad) {
            eprintln!("UNREWRITABLE {} @{:#x} {} [{}]", f.display(), h.offset, h.host, h.context);
            problems += 1;
        }
        if sites.is_empty() {
            continue;
        }
        let rel = f.strip_prefix(inst).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        out.push_str(&format!("    Target {{\n        rel: {rel:?},\n        size: {},\n        sha256: {:?},\n        sites: &[\n", d.len(), util::sha256_hex(&d)));
        for s in &sites {
            let tag = String::from_utf8_lossy(&s.tag);
            let field = s.field.unwrap_or(0);
            match &s.kind {
                Kind::Text { subs } => {
                    let t: Vec<String> = subs.iter().map(|(a, b)| format!("({a}, {})", rust_bytes(b))).collect();
                    out.push_str(&format!("            Site {{ tag: *b\"{tag}\", ordinal: {}, field: {field}, orig: b\"\", sha256: \"\", text: &[{}] }},\n", s.ordinal, t.join(", ")));
                }
                Kind::Dynamic { prefix_len } => {
                    // Only the host prefix is stored; the path and query (which may contain leftover test
                    // credentials) are identified by hash and never copied into the source.
                    let p = &s.orig[..(*prefix_len).min(s.orig.len())];
                    out.push_str(&format!("            // Dynamic URL\n            Site {{ tag: *b\"{tag}\", ordinal: {}, field: {field}, orig: {}, sha256: {:?}, text: &[] }},\n", s.ordinal, rust_bytes(p), util::sha256_hex(&s.orig)));
                }
                k => {
                    out.push_str(&format!("            // {k:?}\n            Site {{ tag: *b\"{tag}\", ordinal: {}, field: {field}, orig: {}, sha256: \"\", text: &[] }},\n", s.ordinal, rust_bytes(&s.orig)));
                }
            }
        }
        out.push_str("        ],\n    },\n");
    }
    out.push_str("];\n");
    print!("{out}");
    if problems > 0 { Err(format!("{problems} unrewritable reference(s)")) } else { Ok(()) }
}
