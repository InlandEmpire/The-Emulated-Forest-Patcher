//! Finding the client, and the platform checks around patching it.

use std::path::{Path, PathBuf};

pub const DEFAULT_INSTALL: &str = r"C:\Program Files (x86)\Tale of Tales\The Endless Forest 3";
/// The Inno Setup uninstall key (checked on this machine with `reg query`).
pub const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\The Endless Forest_is1";

/// A valid install has the viewer and the two graph trees.
pub fn is_valid_install(dir: &Path) -> bool {
    dir.join("ForestViewer.exe").is_file() && dir.join("engine").is_dir() && dir.join("data").is_dir()
}

pub fn explain_invalid(dir: &Path) -> String {
    let mut missing = Vec::new();
    for (n, ok) in [("ForestViewer.exe", dir.join("ForestViewer.exe").is_file()), ("engine\\", dir.join("engine").is_dir()), ("data\\", dir.join("data").is_dir())] {
        if !ok {
            missing.push(n);
        }
    }
    format!("{} is not a The Endless Forest 3 folder (missing {})", dir.display(), missing.join(", "))
}

/// Candidates in order: registry uninstall entry, the default folder. Returns the first valid one and where it
/// came from.
pub fn detect() -> Option<(PathBuf, &'static str)> {
    for p in registry_install_paths() {
        if is_valid_install(&p) {
            return Some((p, "registry uninstall entry"));
        }
    }
    let d = PathBuf::from(DEFAULT_INSTALL);
    if is_valid_install(&d) {
        return Some((d, "default folder"));
    }
    None
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn reg_string(root: windows_sys::Win32::System::Registry::HKEY, subkey: &str, value: &str, flags: u32) -> Option<String> {
    use windows_sys::Win32::System::Registry::*;
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let k = wide(subkey);
    let v = wide(value);
    // RegGetValueW: read-only lookup; nothing in this program writes the registry.
    let r = unsafe { RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ | flags, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut size) };
    if r != 0 {
        return None;
    }
    let n = (size as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]).trim_end_matches('\0').to_string())
}

#[cfg(windows)]
pub fn registry_install_paths() -> Vec<PathBuf> {
    use windows_sys::Win32::System::Registry::*;
    let mut out = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for flags in [RRF_SUBKEY_WOW6432KEY, RRF_SUBKEY_WOW6464KEY] {
            for val in ["InstallLocation", "Inno Setup: App Path"] {
                if let Some(s) = reg_string(root, UNINSTALL_KEY, val, flags) {
                    let p = PathBuf::from(s.trim_end_matches(['\\', '/']));
                    if !p.as_os_str().is_empty() && !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

#[cfg(not(windows))]
pub fn registry_install_paths() -> Vec<PathBuf> {
    Vec::new()
}

/// Executables that use the install's graphs. `Q3DSvr.scr` (the screensaver) runs the same `Q3DStart.q3d` ->
/// `TheEndlessForest.cgr` graph tree, so it is covered by the same patch.
pub const GAME_PROCESSES: &[&str] = &["ForestViewer.exe", "Q3DSvr.scr"];

#[cfg(windows)]
pub fn running_game_processes() -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]);
            if GAME_PROCESSES.iter().any(|g| g.eq_ignore_ascii_case(&name)) && !out.contains(&name) {
                out.push(name);
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(not(windows))]
pub fn running_game_processes() -> Vec<String> {
    Vec::new()
}

/// True when running under Wine (ntdll exports `wine_get_version`).
#[cfg(windows)]
pub fn is_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe {
        let m = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        !m.is_null() && GetProcAddress(m, b"wine_get_version\0".as_ptr()).is_some()
    }
}

#[cfg(not(windows))]
pub fn is_wine() -> bool {
    false
}

/// The 8.3 short form of an existing path (`C:\PROGRA~2\...`), which is plain ASCII. None if unavailable (8.3
/// names can be disabled per volume).
#[cfg(windows)]
pub fn short_path(p: &Path) -> Option<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let w = wide(&p.to_string_lossy());
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetShortPathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

#[cfg(not(windows))]
pub fn short_path(_p: &Path) -> Option<PathBuf> {
    None
}

/// ForestViewer.exe is a 32-bit exe without a manifest, so Windows applies UAC file virtualization to it: a copy of
/// a game file under `%LOCALAPPDATA%\VirtualStore\<install path>` would shadow the real one. Returns such copies of
/// the given relative paths (read-only check).
pub fn virtualstore_shadows(install: &Path, rels: &[&str]) -> Vec<PathBuf> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else { return Vec::new() };
    let s = install.to_string_lossy();
    let Some(rest) = s.get(2..).filter(|_| s.as_bytes().get(1) == Some(&b':')) else { return Vec::new() };
    let vs = PathBuf::from(local).join("VirtualStore").join(rest.trim_start_matches(['\\', '/']));
    rels.iter().map(|r| crate::util::join_rel(&vs, r)).filter(|p| p.is_file()).collect()
}
