//! Deermuda-Client-Patcher GUI: one small fixed-size raw Win32 window. Contains no patching logic: every button runs
//! a function of the `deermuda_patcher` library on a worker thread and shows what it logs.

#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(not(windows))]
fn main() {
    eprintln!("Deermuda-Client-Patcher is a Windows program (it also runs under Wine). Use deermuda-client-patcher-cli on other systems.");
}

#[cfg(windows)]
fn main() {
    gui::run();
}

#[cfg(windows)]
mod gui {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use deermuda_patcher::patcher::{self, Error};
    use deermuda_patcher::rules::{Config, Server};
    use deermuda_patcher::settings::Settings;
    use deermuda_patcher::sources;
    use deermuda_patcher::symbol::{self, SymbolCheck};
    use deermuda_patcher::{install, TARGETS};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    // Control ids.
    const ID_INSTALL: u16 = 101;
    const ID_BROWSE: u16 = 102;
    const ID_SERVER: u16 = 103;
    const ID_APPLY: u16 = 104;
    const ID_RESTORE: u16 = 105;
    const ID_FOLDER: u16 = 107;
    const ID_SYMBOL: u16 = 109;
    const ID_VERIFY: u16 = 110;
    const ID_ACCOUNT: u16 = 111;
    const ID_PASSWORD: u16 = 112;
    const ID_SETSYM: u16 = 113;
    const ID_SYMRESULT: u16 = 114;

    // Plain Win32 values (kept local so the code does not depend on how a binding types them).
    const WM_APP_WORK: u32 = 0x8000 + 1; // WM_APP + 1
    const BN_CLICKED: u32 = 0;
    const EN_CHANGE: u32 = 0x0300;
    const EN_KILLFOCUS: u32 = 0x0200;
    const EM_SETLIMITTEXT: u32 = 0x00C5;
    const EM_SETSEL: u32 = 0x00B1;
    const EM_REPLACESEL: u32 = 0x00C2;
    const ES_AUTOHSCROLL: u32 = 0x0080;
    const ES_MULTILINE: u32 = 0x0004;
    const ES_AUTOVSCROLL: u32 = 0x0040;
    const ES_READONLY: u32 = 0x0800;
    const ES_PASSWORD: u32 = 0x0020;
    const BS_PUSHBUTTON: u32 = 0;
    const SS_LEFT: u32 = 0;
    const SS_ENDELLIPSIS: u32 = 0x4000;
    const SS_PATHELLIPSIS: u32 = 0x8000;
    const MB_OK: u32 = 0;
    const MB_YESNO: u32 = 4;
    const MB_ICONWARNING: u32 = 0x30;
    const IDYES: i32 = 6;
    const BIF_RETURNONLYFSDIRS: u32 = 0x1;
    const BIF_NEWDIALOGSTYLE: u32 = 0x40;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Messages from the worker thread to the window.
    enum Msg {
        Log(String),
        Status { summary: String, warnings: Vec<String> },
        Refs(usize),
        Originals(String),
        AccessDenied(PathBuf),
        /// The server's answer to "Set symbol" (Ok: set; Err: why not).
        SymbolResult(Result<String, String>),
        Done,
    }

    static QUEUE: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
    static mut MAIN_HWND: usize = 0;

    fn post(m: Msg) {
        if let Ok(mut q) = QUEUE.lock() {
            q.push(m);
        }
        unsafe {
            PostMessageW(MAIN_HWND as HWND, WM_APP_WORK, 0, 0);
        }
    }

    struct Ui {
        hwnd: HWND,
        install: HWND,
        server: HWND,
        originals: HWND,
        symbol: HWND,
        account: HWND,
        password: HWND,
        sym_result: HWND,
        status: HWND,
        refs: HWND,
        log: HWND,
        apply: HWND,
        buttons: Vec<HWND>,
        source_folder: Option<PathBuf>,
        busy: bool,
        scale: f32,
    }

    thread_local! {
        static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
        static LOG_HWND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Run `f` on the UI state. Controls notify the window synchronously while a handler is still running (e.g.
    /// EN_CHANGE from the log while text is appended); such nested calls are skipped instead of double-borrowing.
    fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        UI.with(|u| match u.try_borrow_mut() {
            Ok(mut g) => g.as_mut().map(f),
            Err(_) => None,
        })
    }

    fn get_text(h: HWND) -> String {
        unsafe {
            let n = GetWindowTextLengthW(h);
            let mut buf = vec![0u16; n as usize + 1];
            let got = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
            String::from_utf16_lossy(&buf[..got.max(0) as usize])
        }
    }

    fn set_text(h: HWND, s: &str) {
        unsafe {
            SetWindowTextW(h, w(s).as_ptr());
        }
    }

    fn append_log(log: HWND, s: &str) {
        unsafe {
            let mut len = GetWindowTextLengthW(log);
            if len > 200_000 {
                SetWindowTextW(log, w("").as_ptr());
                len = 0;
            }
            SendMessageW(log, EM_SETSEL, len as WPARAM, len as LPARAM);
            let line = format!("{}\r\n", s.replace("\r\n", "\n").replace('\n', "\r\n"));
            SendMessageW(log, EM_REPLACESEL, 0, w(&line).as_ptr() as LPARAM);
        }
    }

    fn message_box(hwnd: HWND, text: &str, flags: u32) -> i32 {
        unsafe { MessageBoxW(hwnd, w(text).as_ptr(), w("Deermuda-Client-Patcher").as_ptr(), flags) }
    }

    fn install_path(ui: &Ui) -> PathBuf {
        PathBuf::from(get_text(ui.install).trim())
    }

    fn save_settings(ui: &Ui) {
        let s = Settings {
            install: get_text(ui.install).trim().to_string(),
            server: get_text(ui.server).trim().to_string(),
            source_folder: ui.source_folder.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            symbol: get_text(ui.symbol).trim().to_string(),
            account: get_text(ui.account).trim().to_string(),
        };
        let _ = s.save();
    }

    fn set_busy(ui: &mut Ui, busy: bool) {
        ui.busy = busy;
        unsafe {
            for b in &ui.buttons {
                EnableWindow(*b, if busy { 0 } else { 1 });
            }
            let can_apply = !busy && !get_text(ui.server).trim().is_empty();
            EnableWindow(ui.apply, if can_apply { 1 } else { 0 });
        }
    }

    /// Run `job` on a worker thread; the UI is disabled until it posts Done.
    fn start_job(ui: &mut Ui, job: impl FnOnce() + Send + 'static) {
        if ui.busy {
            return;
        }
        set_busy(ui, true);
        std::thread::spawn(move || {
            job();
            post(Msg::Done);
        });
    }

    fn worker_log(s: String) {
        post(Msg::Log(s));
    }

    fn originals_label(install: &Path, folder: Option<&Path>) -> String {
        let o = sources::gather(install, folder, &mut |_| {});
        let missing = o.missing();
        if missing.is_empty() {
            let mut kinds: Vec<&str> = o
                .files
                .values()
                .map(|v| {
                    if v.source.starts_with("kept") {
                        "kept copies"
                    } else if v.source.starts_with("client") {
                        "client web cache"
                    } else {
                        "chosen folder"
                    }
                })
                .collect();
            kinds.sort();
            kinds.dedup();
            format!("Originals: all 4 available ({})", kinds.join(", "))
        } else {
            format!("Originals: missing {}", missing.join(", "))
        }
    }

    /// Status + verify + originals, read from the files.
    fn refresh_job(install: PathBuf, folder: Option<PathBuf>) -> impl FnOnce() + Send + 'static {
        move || {
            if !install::is_valid_install(&install) {
                post(Msg::Status { summary: "no game folder selected".into(), warnings: vec![install::explain_invalid(&install)] });
                post(Msg::Refs(usize::MAX));
                return;
            }
            let st = patcher::status(&install, TARGETS);
            post(Msg::Status { summary: st.summary, warnings: st.warnings });
            post(Msg::Originals(originals_label(&install, folder.as_deref())));
            post(Msg::Refs(patcher::verify(&install).len()));
        }
    }

    fn report_error(e: &Error) {
        match e {
            Error::AccessDenied(p) => post(Msg::AccessDenied(p.clone())),
            _ => worker_log(format!("ERROR: {e}")),
        }
    }

    fn on_apply(ui: &mut Ui) {
        let server = match Server::parse_for_client(&get_text(ui.server)) {
            Ok(s) => s,
            Err(e) => {
                append_log(ui.log, &format!("Server: {e}"));
                return;
            }
        };
        let inst = install_path(ui);
        if !install::is_valid_install(&inst) {
            append_log(ui.log, &install::explain_invalid(&inst));
            return;
        }
        save_settings(ui);
        let cfg = Config::new(server);
        let folder = ui.source_folder.clone();
        // A fresh install has never downloaded the startup files. Say what to do instead of a log line.
        let missing = sources::gather(&inst, folder.as_deref(), &mut |_| {}).missing();
        if !missing.is_empty() {
            append_log(ui.log, &format!("Missing originals: {}", missing.join(", ")));
            message_box(
                ui.hwnd,
                &format!(
                    "The game's original startup files are not on this PC yet (missing: {}).\n\nThis is normal on a fresh install: start the game once with an internet connection so it downloads them, then close it and Apply again. Or press \"Source folder...\" to pick a folder on this PC that has them.",
                    missing.join(", ")
                ),
                MB_OK | MB_ICONWARNING,
            );
            return;
        }
        append_log(ui.log, &format!("--- Apply: server {}, game UDP port 25857", cfg.server.http_authority()));
        start_job(ui, move || {
            let originals = sources::gather(&inst, folder.as_deref(), &mut worker_log);
            for (k, v) in &originals.files {
                worker_log(format!("original {k}: {}", v.source));
            }
            match patcher::apply(&inst, TARGETS, &cfg, &originals, &mut worker_log) {
                Ok(r) if r.remaining == 0 => worker_log(format!("Apply finished: the game now uses {}. The Network page in the game's menu shows it.", cfg.server.host)),
                Ok(r) => worker_log(format!("Apply finished, but the game still uses {} original host reference(s) (see above).", r.remaining)),
                Err(e) => report_error(&e),
            }
            refresh_job(inst, folder)();
        });
    }

    fn on_restore(ui: &mut Ui) {
        let inst = install_path(ui);
        if !install::is_valid_install(&inst) {
            append_log(ui.log, &install::explain_invalid(&inst));
            return;
        }
        append_log(ui.log, "--- Restore default");
        let folder = ui.source_folder.clone();
        start_job(ui, move || {
            match patcher::restore(&inst, TARGETS, &mut worker_log) {
                Ok(_) => worker_log("Restore finished: every patched file is byte-identical to the original (SHA-256 checked).".into()),
                Err(e) => report_error(&e),
            }
            refresh_job(inst, folder)();
        });
    }

    fn on_verify(ui: &mut Ui) {
        let inst = install_path(ui);
        append_log(ui.log, "--- Verify: scanning every graph and local copy for original hosts the game uses (text the player reads is left as the game ships it and not counted)");
        start_job(ui, move || {
            let hits = patcher::verify(&inst);
            for (f, h) in hits.iter().take(300) {
                worker_log(format!("{f} @{:#x}: {} [{}]", h.offset, h.host, h.context));
            }
            if hits.len() > 300 {
                worker_log(format!("... and {} more", hits.len() - 300));
            }
            post(Msg::Refs(hits.len()));
        });
    }

    fn browse_folder(owner: HWND, title: &str) -> Option<PathBuf> {
        unsafe {
            let mut name = vec![0u16; 260];
            let t = w(title);
            let bi = BROWSEINFOW {
                hwndOwner: owner,
                pidlRoot: std::ptr::null_mut(),
                pszDisplayName: name.as_mut_ptr(),
                lpszTitle: t.as_ptr(),
                ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
                lpfn: None,
                lParam: 0,
                iImage: 0,
            };
            let pidl = SHBrowseForFolderW(&bi);
            if pidl.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr());
            CoTaskMemFree(pidl as *const c_void);
            if ok == 0 {
                return None;
            }
            let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
        }
    }

    fn on_browse(ui: &mut Ui) {
        if let Some(p) = browse_folder(ui.hwnd, "Select the The Endless Forest 3 folder (it contains ForestViewer.exe)") {
            set_text(ui.install, &p.display().to_string());
            if !install::is_valid_install(&p) {
                append_log(ui.log, &install::explain_invalid(&p));
            }
            save_settings(ui);
            let job = refresh_job(p, ui.source_folder.clone());
            start_job(ui, job);
        }
    }

    fn on_folder(ui: &mut Ui) {
        if let Some(p) = browse_folder(ui.hwnd, "Folder on this PC with the game's original startup files") {
            append_log(ui.log, &format!("Source folder: {}", p.display()));
            ui.source_folder = Some(p);
            save_settings(ui);
            let job = refresh_job(install_path(ui), ui.source_folder.clone());
            start_job(ui, job);
        }
    }

    fn on_symbol_changed(ui: &mut Ui) {
        if let SymbolCheck::Warning(wn) = symbol::check(&get_text(ui.symbol)) {
            set_text(ui.sym_result, &wn);
        }
        save_settings(ui);
    }

    /// "Set symbol": ask the server entered above to give the account the symbol. The server's answer (also "not
    /// allowed on this server") appears under the button and in the log.
    fn on_set_symbol(ui: &mut Ui) {
        if ui.busy {
            return;
        }
        let say = |ui: &Ui, s: &str| {
            set_text(ui.sym_result, s);
            append_log(ui.log, &format!("Set symbol: {s}"));
        };
        let server = match Server::parse_for_client(&get_text(ui.server)) {
            Ok(s) => s,
            Err(e) => return say(ui, &format!("Server: {e}")),
        };
        let sym = get_text(ui.symbol).trim().to_string();
        match symbol::check(&sym) {
            SymbolCheck::Empty => return say(ui, "Enter the symbol first."),
            SymbolCheck::Warning(wn) => return say(ui, &wn),
            SymbolCheck::Ok => {}
        }
        let (name, pass) = (get_text(ui.account).trim().to_string(), get_text(ui.password));
        if name.is_empty() || pass.is_empty() {
            return say(ui, "Enter your account name and password.");
        }
        save_settings(ui);
        set_text(ui.sym_result, &format!("Asking {}...", server.host));
        append_log(ui.log, &format!("--- Set symbol {sym} for {name} on {} (TCP port 80)", server.host));
        start_job(ui, move || post(Msg::SymbolResult(symbol::set_symbol(&server, &name, &pass, &sym))));
    }

    fn on_access_denied(ui: &mut Ui, p: &Path) {
        append_log(ui.log, &format!("ERROR: access denied writing {}", p.display()));
        if install::is_wine() {
            append_log(ui.log, "Under Wine: make the game folder writable for your user (no elevation exists there).");
            return;
        }
        let text = format!("Windows denied access to:\n{}\n\nChanging the game folder needs administrator rights. Restart Deermuda-Client-Patcher as administrator?", p.display());
        if message_box(ui.hwnd, &text, MB_YESNO | MB_ICONWARNING) == IDYES {
            save_settings(ui);
            if let Ok(exe) = std::env::current_exe() {
                let r = unsafe { ShellExecuteW(ui.hwnd, w("runas").as_ptr(), w(&exe.display().to_string()).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
                if r as usize > 32 {
                    unsafe {
                        DestroyWindow(ui.hwnd);
                    }
                } else {
                    append_log(ui.log, "Elevation was cancelled or failed.");
                }
            }
        }
    }

    fn drain_queue() {
        // While a handler holds the UI state (e.g. a message box's modal loop), leave the messages queued; the
        // window procedure re-posts WM_APP_WORK when the handler returns.
        if !UI.with(|u| u.try_borrow_mut().is_ok()) {
            return;
        }
        let msgs: Vec<Msg> = QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        for m in msgs {
            with_ui(|ui| match m {
                Msg::Log(s) => append_log(ui.log, &s),
                Msg::Status { summary, warnings } => {
                    set_text(ui.status, &format!("Status: {summary}"));
                    for wn in warnings {
                        append_log(ui.log, &format!("warning: {wn}"));
                    }
                }
                Msg::Refs(n) => set_text(ui.refs, &if n == usize::MAX { String::new() } else { format!("Original hosts the game still uses: {n}") }),
                Msg::Originals(s) => set_text(ui.originals, &s),
                Msg::AccessDenied(p) => on_access_denied(ui, &p),
                Msg::SymbolResult(r) => {
                    let (shown, logged) = match &r {
                        Ok(m) => (m.clone(), format!("Set symbol: server says: {m}")),
                        Err(e) => (format!("Not set: {e}"), format!("Set symbol: not set: {e}")),
                    };
                    set_text(ui.sym_result, &shown);
                    append_log(ui.log, &logged);
                }
                Msg::Done => set_busy(ui, false),
            });
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xffff) as u16;
                let code = ((wp >> 16) & 0xffff) as u32;
                with_ui(|ui| match (id, code) {
                    (ID_APPLY, BN_CLICKED) => on_apply(ui),
                    (ID_RESTORE, BN_CLICKED) => on_restore(ui),
                    (ID_VERIFY, BN_CLICKED) => on_verify(ui),
                    (ID_BROWSE, BN_CLICKED) => on_browse(ui),
                    (ID_FOLDER, BN_CLICKED) => on_folder(ui),
                    (ID_SERVER, EN_CHANGE) => {
                        let busy = ui.busy;
                        set_busy(ui, busy);
                    }
                    (ID_SYMBOL, EN_KILLFOCUS) => on_symbol_changed(ui),
                    (ID_ACCOUNT, EN_KILLFOCUS) => save_settings(ui),
                    (ID_SETSYM, BN_CLICKED) => on_set_symbol(ui),
                    (ID_INSTALL, EN_KILLFOCUS) => {
                        let p = install_path(ui);
                        if !ui.busy && install::is_valid_install(&p) {
                            save_settings(ui);
                            let job = refresh_job(p, ui.source_folder.clone());
                            start_job(ui, job);
                        }
                    }
                    _ => {}
                });
                if QUEUE.lock().map(|q| !q.is_empty()).unwrap_or(false) {
                    PostMessageW(hwnd, WM_APP_WORK, 0, 0);
                }
                0
            }
            WM_APP_WORK => {
                drain_queue();
                0
            }
            WM_CTLCOLORSTATIC => {
                // The read-only log gets a normal (white) edit background.
                let is_log = LOG_HWND.with(|c| c.get()) == lp as usize;
                if is_log {
                    SetBkColor(wp as HDC, GetSysColor(COLOR_WINDOW));
                    return GetSysColorBrush(COLOR_WINDOW) as LRESULT;
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => {
                let busy = with_ui(|ui| {
                    if ui.busy {
                        append_log(ui.log, "Busy - please wait until the current operation finishes.");
                    } else {
                        save_settings(ui);
                    }
                    ui.busy
                })
                .unwrap_or(false);
                if !busy {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    unsafe fn child(parent: HWND, class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, cx: i32, cy: i32, id: u16, font: HFONT, scale: f32) -> HWND {
        let s = |v: i32| (v as f32 * scale).round() as i32;
        let h = CreateWindowExW(ex, w(class).as_ptr(), w(text).as_ptr(), WS_CHILD | WS_VISIBLE | style, s(x), s(y), s(cx), s(cy), parent, id as usize as HMENU, GetModuleHandleW(std::ptr::null()), std::ptr::null());
        SendMessageW(h, WM_SETFONT, font as WPARAM, 1);
        h
    }

    pub fn run() {
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let hinst = GetModuleHandleW(std::ptr::null());
            let class = w("deermuda-client-patcher-main");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE as usize + 1) as HBRUSH,
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);

            // System DPI (the manifest declares dpiAware) and the system message font.
            let dc = GetDC(std::ptr::null_mut());
            let dpi = GetDeviceCaps(dc, LOGPIXELSY as i32);
            ReleaseDC(std::ptr::null_mut(), dc);
            let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
            let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
            ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
            let font = if SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, ncm.cbSize, &mut ncm as *mut _ as *mut c_void, 0) != 0 {
                CreateFontIndirectW(&ncm.lfMessageFont)
            } else {
                GetStockObject(DEFAULT_GUI_FONT) as HFONT
            };

            let (cw, ch) = (560, 566);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT { left: 0, top: 0, right: (cw as f32 * scale) as i32, bottom: (ch as f32 * scale) as i32 };
            AdjustWindowRectEx(&mut r, style, 0, 0);
            let title = format!("Deermuda-Client-Patcher {}", env!("CARGO_PKG_VERSION"));
            let hwnd = CreateWindowExW(0, class.as_ptr(), w(&title).as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, r.right - r.left, r.bottom - r.top, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
            MAIN_HWND = hwnd as usize;

            let st = SS_LEFT;
            let ed = WS_TABSTOP | ES_AUTOHSCROLL;
            let bt = WS_TABSTOP | BS_PUSHBUTTON;
            let edge = WS_EX_CLIENTEDGE;
            let c = |class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, cx: i32, cy: i32, id: u16| child(hwnd, class, text, style, ex, x, y, cx, cy, id, font, scale);

            c("STATIC", "Game folder:", st, 0, 12, 15, 90, 18, 0);
            let install_e = c("EDIT", "", ed, edge, 105, 12, 350, 23, ID_INSTALL);
            let browse = c("BUTTON", "Browse...", bt, 0, 462, 11, 86, 25, ID_BROWSE);

            c("STATIC", "Server:", st, 0, 12, 50, 90, 18, 0);
            let server_e = c("EDIT", "", ed, edge, 105, 47, 230, 23, ID_SERVER);
            let apply = c("BUTTON", "Apply", bt, 0, 342, 46, 98, 25, ID_APPLY);
            let restore = c("BUTTON", "Restore default", bt, 0, 446, 46, 102, 25, ID_RESTORE);
            c("STATIC", "Host name or IPv4 address, no port (http:// is optional). The game always logs in on TCP port 80 and plays on UDP port 25857.", st, 0, 105, 74, 443, 32, 0);

            let originals = c("STATIC", "Originals: ...", st | SS_ENDELLIPSIS, 0, 105, 114, 336, 18, 0);
            let folder = c("BUTTON", "Source folder...", bt, 0, 446, 110, 102, 24, ID_FOLDER);

            c("STATIC", "Symbol (pictogram):", st, 0, 12, 147, 110, 18, 0);
            let symbol_e = c("EDIT", "", ed, edge, 125, 144, 60, 23, ID_SYMBOL);
            c("STATIC", "4 characters, e.g. AQet (2AQet: glyph set 2). Sent to the server above with Set symbol.", st, 0, 193, 141, 355, 32, 0);

            c("STATIC", "Account name:", st, 0, 12, 182, 110, 18, 0);
            let account_e = c("EDIT", "", ed, edge, 125, 179, 140, 23, ID_ACCOUNT);
            c("STATIC", "Password:", st, 0, 275, 182, 60, 18, 0);
            let password_e = c("EDIT", "", ed | ES_PASSWORD, edge, 338, 179, 108, 23, ID_PASSWORD);
            let setsym = c("BUTTON", "Set symbol", bt, 0, 452, 178, 96, 25, ID_SETSYM);
            let sym_result = c("STATIC", "", st, 0, 125, 208, 423, 32, ID_SYMRESULT);

            let status = c("STATIC", "Status: reading the game files...", st | SS_PATHELLIPSIS, 0, 12, 248, 536, 18, 0);
            let refs = c("STATIC", "", st, 0, 12, 270, 420, 18, 0);
            let verify = c("BUTTON", "Verify", bt, 0, 462, 265, 86, 24, ID_VERIFY);

            let log = c("EDIT", "", WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY, edge, 12, 297, 536, 257, 0);

            SendMessageW(symbol_e, EM_SETLIMITTEXT, 5, 0);
            SendMessageW(account_e, EM_SETLIMITTEXT, 64, 0);
            SendMessageW(password_e, EM_SETLIMITTEXT, 128, 0);
            LOG_HWND.with(|c| c.set(log as usize));

            // Pre-fill: settings first, then detection.
            let s = Settings::load();
            let (inst, how) = if !s.install.is_empty() && install::is_valid_install(Path::new(&s.install)) {
                (PathBuf::from(&s.install), "last used")
            } else if let Some((p, how)) = install::detect() {
                (p, how)
            } else {
                (PathBuf::from(install::DEFAULT_INSTALL), "not found - use Browse")
            };
            set_text(install_e, &inst.display().to_string());
            set_text(server_e, &s.server);
            set_text(symbol_e, &s.symbol);
            set_text(account_e, &s.account);
            let source_folder = (!s.source_folder.is_empty()).then(|| PathBuf::from(&s.source_folder));

            let mut ui = Ui {
                hwnd,
                install: install_e,
                server: server_e,
                originals,
                symbol: symbol_e,
                account: account_e,
                password: password_e,
                sym_result,
                status,
                refs,
                log,
                apply,
                buttons: vec![browse, restore, folder, verify, setsym],
                source_folder,
                busy: false,
                scale,
            };
            let _ = ui.scale;
            append_log(log, &format!("Deermuda-Client-Patcher {} - game folder: {} ({how})", env!("CARGO_PKG_VERSION"), inst.display()));
            if install::is_wine() {
                append_log(log, "Running under Wine.");
            }
            let job = refresh_job(inst, ui.source_folder.clone());
            start_job(&mut ui, job);
            UI.with(|u| *u.borrow_mut() = Some(ui));

            ShowWindow(hwnd, SW_SHOWNORMAL);
            UpdateWindow(hwnd);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if IsDialogMessageW(hwnd, &msg) == 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let _ = MB_OK;
        }
    }
}
