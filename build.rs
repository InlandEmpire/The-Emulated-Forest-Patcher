// Embeds the application manifest into both executables (asInvoker: no UAC prompt at launch, and - because the
// exe has a manifest - no UAC file virtualization, so "access denied" is reported instead of silently writing
// into VirtualStore). Works with the MSVC linker; other toolchains just skip it.
fn main() {
    println!("cargo:rerun-if-changed=tef-modder.manifest");
    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") && target.contains("msvc") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("tef-modder.manifest");
        for bin in ["tef-modder", "tef-modder-cli"] {
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{}", manifest.display());
        }
        // The GUI has no console.
        println!("cargo:rustc-link-arg-bin=tef-modder=/SUBSYSTEM:WINDOWS");
        println!("cargo:rustc-link-arg-bin=tef-modder=/ENTRY:mainCRTStartup");
    }
}
