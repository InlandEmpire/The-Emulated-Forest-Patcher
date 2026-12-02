// Embeds the application manifest into both executables (asInvoker: no UAC prompt at launch, and - because the
// exe has a manifest - no UAC file virtualization, so "access denied" is reported instead of silently writing
// into VirtualStore). The manifest's version is generated from Cargo.toml, the single source of the version.
// Works with the MSVC linker; other toolchains just skip it.
fn main() {
    println!("cargo:rerun-if-changed=deermuda-client-launcher.manifest");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") && target.contains("msvc") {
        let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let template = std::fs::read_to_string(dir.join("deermuda-client-launcher.manifest")).expect("deermuda-client-launcher.manifest");
        // Windows wants four numeric parts.
        let v = std::env::var("CARGO_PKG_VERSION").unwrap();
        let core = v.split(['-', '+']).next().unwrap_or("0.0.0");
        let manifest = template.replace("@VERSION@", &format!("{core}.0"));
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("deermuda-client-launcher.manifest");
        std::fs::write(&out, manifest).expect("write manifest");
        for bin in ["deermuda-client-launcher", "deermuda-client-launcher-cli"] {
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{}", out.display());
        }
        // The GUI has no console.
        println!("cargo:rustc-link-arg-bin=deermuda-client-launcher=/SUBSYSTEM:WINDOWS");
        println!("cargo:rustc-link-arg-bin=deermuda-client-launcher=/ENTRY:mainCRTStartup");
    }
}
