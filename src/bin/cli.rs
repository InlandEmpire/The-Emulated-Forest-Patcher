//! tef-modder-cli: the same operations as the GUI, for scripting and tests, plus developer tools.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tefmod::cgr::CgrFile;
use tefmod::rules::{Config, Kind, Server};
use tefmod::{patch, patcher, sources, util, TARGETS};

const USAGE: &str = "tef-modder-cli <command>
  --version                               print the version
  detect                                  find the installed client
  status   <install>                      state read from the files
  verify   <install>                      list remaining original-host references
  apply    <install> --server HOST [--online] [--source DIR]      (HOST = name or IPv4, no port)
  restore  <install>
  fetch    <install> [--yes]              download missing originals (the only network access)
  export-serve <outdir> --server HOST [--install DIR] [--source DIR]
                                          bootstrap files for a server in online mode
developer:
  roundtrip <dir|file>...                 decrypt + re-encrypt every .cgr, must be byte-identical
  scan <file.cgr>...                      list rewritable references and unrewritable hits
  gen-table <install>                     print src/table_data.rs from an untouched install";

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn print(s: String) {
    println!("{s}");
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
            println!("tef-modder-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "detect" => match tefmod::install::detect() {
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
            println!("References to original hosts: {}", patcher::verify(&inst).len());
        }),
        "verify" => pos(1).ok_or(USAGE.to_string()).and_then(|inst| {
            let hits = patcher::verify(&inst);
            for (f, h) in &hits {
                println!("{f} @{:#x} {} [{}]", h.offset, h.host, h.context);
            }
            println!("References to original hosts: {}", hits.len());
            if hits.is_empty() { Ok(()) } else { Err(format!("{} reference(s) remain", hits.len())) }
        }),
        "apply" => (|| {
            let inst = pos(1).ok_or(USAGE)?;
            let server = Server::parse_for_client(&arg_value(&args, "--server").ok_or("--server is required")?)?;
            let mut cfg = Config::new(server, !args.iter().any(|a| a == "--online"));
            if let Some(b) = arg_value(&args, "--local-base") {
                cfg.local_base = b;
            }
            let src = arg_value(&args, "--source").map(PathBuf::from);
            let originals = sources::gather(&inst, src.as_deref(), None, &mut print);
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
        "fetch" => fetch(&args, pos(1)),
        "export-serve" => (|| {
            let out = pos(1).ok_or(USAGE)?;
            let server = Server::parse_for_client(&arg_value(&args, "--server").ok_or("--server is required")?)?;
            let cfg = Config::new(server, false);
            let inst = arg_value(&args, "--install").map(PathBuf::from).or_else(|| tefmod::install::detect().map(|d| d.0)).unwrap_or_default();
            let src = arg_value(&args, "--source").map(PathBuf::from);
            let originals = sources::gather(&inst, src.as_deref(), None, &mut print);
            if !originals.complete() {
                return Err(format!("missing originals: {}", originals.missing().join(", ")));
            }
            for (rel, ob) in &originals.files {
                let data = patch::patch_local_copy(rel, &ob.data, &cfg)?;
                let p = util::join_rel(&out, &format!("TheEndlessForest/{rel}"));
                util::write_verified(&p, &data).map_err(|e| e.to_string())?;
                println!("wrote {} (from {})", p.display(), ob.source);
            }
            let p = util::join_rel(&out, "TheEndlessForest/patches/server_ip.txt");
            util::write_verified(&p, cfg.server.host.as_bytes()).map_err(|e| e.to_string())?;
            println!("wrote {}", p.display());
            Ok(())
        })(),
        "roundtrip" => roundtrip(&args[1..]),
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

#[cfg(feature = "fetch")]
fn fetch(args: &[String], inst: Option<PathBuf>) -> Result<(), String> {
    let inst = inst.ok_or(USAGE)?;
    let have = sources::gather(&inst, None, None, &mut |_| {});
    let missing = have.missing();
    if missing.is_empty() {
        println!("all originals are already available locally; nothing to fetch");
        return Ok(());
    }
    println!("This will download, once each:");
    for u in tefmod::fetch::urls(&missing) {
        println!("  {u}");
    }
    if !args.iter().any(|a| a == "--yes") {
        return Err("add --yes to confirm".into());
    }
    let got = tefmod::fetch::fetch(&missing, &mut print);
    for (rel, ob) in &got.files {
        let p = util::join_rel(&inst, &format!("{}/{rel}", sources::PRISTINE_DIR));
        util::write_new(&p, &ob.data).map_err(|e| e.to_string())?;
        println!("stored {}", p.display());
    }
    Ok(())
}

#[cfg(not(feature = "fetch"))]
fn fetch(_: &[String], _: Option<PathBuf>) -> Result<(), String> {
    Err("built without the fetch feature".into())
}

fn cgr_files(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            v.sort();
            for q in v {
                if q.file_name().map_or(false, |n| n == "tefmod") {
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
    let mut out = String::from("// Generated by `tef-modder-cli gen-table` from an untouched The Endless Forest 3.41 install. Do not edit.\n// Every original-host reference in every installed graph is listed here (the generator fails otherwise).\npub const TARGETS: &[Target] = &[\n");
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
