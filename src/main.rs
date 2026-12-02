//! Deermuda-Client-Launcher GUI: one small fixed-size raw Win32 window. Contains no launcher logic: every button runs
//! a function of the `deermuda_launcher` library on a worker thread and shows what it logs.

#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(not(windows))]
fn main() {
    eprintln!("Deermuda-Client-Launcher is a Windows program (it also runs under Wine). Use deermuda-client-launcher-cli on other systems.");
}

#[cfg(windows)]
fn main() {
    gui::run();
}

#[cfg(windows)]
mod gui {
    use deermuda_launcher::client::{self, Problem};
    use deermuda_launcher::patcher::{self, Error};
    use deermuda_launcher::play::{self, PlayError};
    use deermuda_launcher::rules::Server;
    use deermuda_launcher::session::{self, Login};
    use deermuda_launcher::settings::Settings;
    use deermuda_launcher::symbol::{self, SymbolCheck};
    use deermuda_launcher::tls::ConnectError;
    use deermuda_launcher::{install, sources, trust, TARGETS};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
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
    const ID_PLAY: u16 = 104;
    const ID_RESTORE: u16 = 105;
    const ID_FOLDER: u16 = 107;
    const ID_SYMBOL: u16 = 109;
    const ID_VERIFY: u16 = 110;
    const ID_ACCOUNT: u16 = 111;
    const ID_PASSWORD: u16 = 112;
    const ID_SETSYM: u16 = 113;
    const ID_SYMRESULT: u16 = 114;
    const ID_LOGIN: u16 = 115;
    const ID_LOGOUT: u16 = 116;
    const ID_LOGINSTATE: u16 = 117;
    const ID_LOG: u16 = 118;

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
    const BS_DEFPUSHBUTTON: u32 = 1;
    const SS_LEFT: u32 = 0;
    const SS_ENDELLIPSIS: u32 = 0x4000;
    const SS_PATHELLIPSIS: u32 = 0x8000;
    const MB_OK: u32 = 0;
    const MB_YESNO: u32 = 4;
    const MB_ICONWARNING: u32 = 0x30;
    const MB_ICONQUESTION: u32 = 0x20;
    const MB_DEFBUTTON2: u32 = 0x100;
    const IDYES: i32 = 6;
    const BIF_RETURNONLYFSDIRS: u32 = 0x1;
    const BIF_NEWDIALOGSTYLE: u32 = 0x40;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Something to do again once the player has answered a question (trust this key?).
    #[derive(Clone)]
    enum Retry {
        Login { name: String, pass: String },
        Play,
        SetSymbol(String),
    }

    /// Messages from the worker thread to the window.
    enum Msg {
        Log(String),
        Status { summary: String, warnings: Vec<String> },
        Refs(usize),
        Originals(String),
        AccessDenied(PathBuf),
        /// The current login (None: logged out).
        LoginState(Option<Login>),
        /// Logged in: forget the typed password.
        ClearPassword,
        /// The server's key isn't trusted yet: ask, then `retry`.
        TrustAsk { server: Server, fingerprint: String, retry: Retry },
        /// The server's key is not the trusted one.
        KeyChanged { server: Server, trusted: String, seen: String, retry: Retry },
        /// The server's answer to "Set symbol" (Ok: set; Err: why not).
        SymbolResult(Result<String, String>),
        Playing(bool),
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
        login_state: HWND,
        sym_result: HWND,
        status: HWND,
        refs: HWND,
        log: HWND,
        play: HWND,
        logout: HWND,
        buttons: Vec<HWND>,
        source_folder: Option<PathBuf>,
        busy: bool,
        playing: bool,
        logged_in: bool,
        /// Started when the current job has finished (after the player answered a question).
        queued: Option<Retry>,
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
        unsafe { MessageBoxW(hwnd, w(text).as_ptr(), w("Deermuda-Client-Launcher").as_ptr(), flags) }
    }

    fn install_path(ui: &Ui) -> PathBuf {
        PathBuf::from(get_text(ui.install).trim())
    }

    fn server_of(ui: &Ui) -> Result<Server, String> {
        Server::parse(&get_text(ui.server))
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
            let has_server = !get_text(ui.server).trim().is_empty();
            EnableWindow(ui.play, if !busy && has_server { 1 } else { 0 });
            EnableWindow(ui.logout, if !busy && ui.logged_in { 1 } else { 0 });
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

    /// Status + verify + originals, read from the files; and the saved login for `server`.
    fn refresh_job(install: PathBuf, folder: Option<PathBuf>, server: Option<Server>) -> impl FnOnce() + Send + 'static {
        move || {
            if let Some(s) = &server {
                post(Msg::LoginState(session::load().filter(|l| l.is_for(s))));
            }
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

    fn refresh(ui: &mut Ui) {
        let server = server_of(ui).ok();
        if server.is_none() {
            show_login(ui, None);
        }
        let job = refresh_job(install_path(ui), ui.source_folder.clone(), server);
        start_job(ui, job);
    }

    /// A failed call to the server, turned into what the window shows or asks.
    fn report_problem(server: &Server, p: Problem, retry: Retry) {
        match p {
            Problem::Untrusted => match deermuda_launcher::tls::probe(server, std::time::Duration::from_secs(15)) {
                Ok(fp) => post(Msg::TrustAsk { server: server.clone(), fingerprint: fp, retry }),
                Err(e) => worker_log(format!("ERROR: {e}")),
            },
            Problem::Connect(ConnectError::KeyChanged { trusted, seen }) => post(Msg::KeyChanged { server: server.clone(), trusted, seen, retry }),
            Problem::Ended(why) => {
                let _ = session::clear();
                post(Msg::LoginState(None));
                worker_log(why);
            }
            p => worker_log(format!("ERROR: {p}")),
        }
    }

    fn login_job(server: Server, name: String, pass: String) -> impl FnOnce() + Send + 'static {
        move || match client::login(&server, &name, &pass) {
            Ok(l) => {
                post(Msg::ClearPassword);
                match session::save(&l) {
                    Ok(()) => worker_log(format!("Logged in as {} on {} (symbol {}). The launcher keeps a login token, never your password.", l.name, server.http_authority(), l.symbol)),
                    Err(e) => worker_log(format!("Logged in, but the login can't be saved on this PC ({e}): you will have to log in again next time.")),
                }
                post(Msg::LoginState(Some(l)));
            }
            Err(p) => report_problem(&server, p, Retry::Login { name, pass }),
        }
    }

    fn play_job(o: play::Options) -> impl FnOnce() + Send + 'static {
        move || {
            let server = o.server.clone();
            post(Msg::Playing(true));
            let r = play::play(&o, Arc::new(worker_log));
            post(Msg::Playing(false));
            match r {
                Ok(()) => {}
                Err(PlayError::NeedTrust(fp)) => post(Msg::TrustAsk { server: server.clone(), fingerprint: fp, retry: Retry::Play }),
                Err(PlayError::NeedLogin(why)) => {
                    post(Msg::LoginState(None));
                    worker_log(format!("{why} Enter your account name and password, then press Log in."));
                }
                Err(PlayError::KeyChanged { trusted, seen }) => post(Msg::KeyChanged { server: server.clone(), trusted, seen, retry: Retry::Play }),
                Err(PlayError::AccessDenied(p)) => post(Msg::AccessDenied(p)),
                Err(PlayError::Failed(e)) => worker_log(format!("ERROR: {e}")),
            }
            refresh_job(o.install.clone(), o.source_folder.clone(), Some(server))();
        }
    }

    fn symbol_job(server: Server, sym: String) -> impl FnOnce() + Send + 'static {
        move || {
            let Some(l) = session::load().filter(|l| l.is_for(&server)) else {
                return post(Msg::SymbolResult(Err("Log in first.".into())));
            };
            match client::set_symbol(&server, &l, &sym) {
                Ok(m) => {
                    post(Msg::SymbolResult(Ok(m)));
                    // the login as the server now has it (with the new symbol)
                    if let Ok(now) = client::check(&server, &l) {
                        let _ = session::save(&now);
                        post(Msg::LoginState(Some(now)));
                    }
                }
                Err(p @ (Problem::Untrusted | Problem::Ended(_) | Problem::Connect(ConnectError::KeyChanged { .. }))) => {
                    post(Msg::SymbolResult(Err(p.to_string())));
                    report_problem(&server, p, Retry::SetSymbol(sym));
                }
                Err(p) => post(Msg::SymbolResult(Err(p.to_string()))),
            }
        }
    }

    fn run_retry(ui: &mut Ui, r: Retry) {
        match r {
            Retry::Login { name, pass } => match server_of(ui) {
                Ok(s) => start_job(ui, login_job(s, name, pass)),
                Err(e) => append_log(ui.log, &format!("Server: {e}")),
            },
            Retry::Play => on_play(ui),
            Retry::SetSymbol(sym) => match server_of(ui) {
                Ok(s) => start_job(ui, symbol_job(s, sym)),
                Err(e) => append_log(ui.log, &format!("Server: {e}")),
            },
        }
    }

    fn on_login(ui: &mut Ui) {
        let server = match server_of(ui) {
            Ok(s) => s,
            Err(e) => return append_log(ui.log, &format!("Server: {e}")),
        };
        let (name, pass) = (get_text(ui.account).trim().to_string(), get_text(ui.password));
        if name.is_empty() || pass.is_empty() {
            return append_log(ui.log, "Enter your account name and password, then press Log in.");
        }
        save_settings(ui);
        append_log(ui.log, &format!("--- Log in to {} as {name} (encrypted)", server.http_authority()));
        start_job(ui, login_job(server, name, pass));
    }

    fn on_logout(ui: &mut Ui) {
        let server = server_of(ui).ok();
        append_log(ui.log, "--- Log out");
        start_job(ui, move || {
            if let Some(l) = session::load() {
                if let Some(s) = server.filter(|s| l.is_for(s)) {
                    if let Err(e) = client::logout(&s, &l) {
                        worker_log(format!("The server wasn't told ({e}); the login is forgotten on this PC anyway."));
                    }
                }
            }
            match session::clear() {
                Ok(()) => worker_log("Logged out.".into()),
                Err(e) => worker_log(format!("ERROR: {e}")),
            }
            post(Msg::LoginState(None));
        });
    }

    fn on_play(ui: &mut Ui) {
        let server = match server_of(ui) {
            Ok(s) => s,
            Err(e) => return append_log(ui.log, &format!("Server: {e}")),
        };
        let inst = install_path(ui);
        if !install::is_valid_install(&inst) {
            return append_log(ui.log, &install::explain_invalid(&inst));
        }
        save_settings(ui);
        let mut o = play::Options::new(inst, server);
        o.source_folder = ui.source_folder.clone();
        append_log(ui.log, &format!("--- Play on {}", o.server.http_authority()));
        start_job(ui, play_job(o));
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
                Err(Error::AccessDenied(p)) => post(Msg::AccessDenied(p)),
                Err(e) => worker_log(format!("ERROR: {e}")),
            }
            refresh_job(inst, folder, None)();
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
            refresh(ui);
        }
    }

    fn on_folder(ui: &mut Ui) {
        if let Some(p) = browse_folder(ui.hwnd, "Folder on this PC with the game's original startup files") {
            append_log(ui.log, &format!("Source folder: {}", p.display()));
            ui.source_folder = Some(p);
            save_settings(ui);
            refresh(ui);
        }
    }

    fn on_symbol_changed(ui: &mut Ui) {
        if let SymbolCheck::Warning(wn) = symbol::check(&get_text(ui.symbol)) {
            set_text(ui.sym_result, &wn);
        }
        save_settings(ui);
    }

    /// "Set symbol": ask the server, as the logged-in account, for the symbol. The server's answer (also "not
    /// allowed on this server") appears under the button and in the log.
    fn on_set_symbol(ui: &mut Ui) {
        if ui.busy {
            return;
        }
        let say = |ui: &Ui, s: &str| {
            set_text(ui.sym_result, s);
            append_log(ui.log, &format!("Set symbol: {s}"));
        };
        let server = match server_of(ui) {
            Ok(s) => s,
            Err(e) => return say(ui, &format!("Server: {e}")),
        };
        let sym = get_text(ui.symbol).trim().to_string();
        match symbol::check(&sym) {
            SymbolCheck::Empty => return say(ui, "Enter the symbol first."),
            SymbolCheck::Warning(wn) => return say(ui, &wn),
            SymbolCheck::Ok => {}
        }
        if !ui.logged_in {
            return say(ui, "Log in first.");
        }
        save_settings(ui);
        set_text(ui.sym_result, &format!("Asking {}...", server.http_authority()));
        append_log(ui.log, &format!("--- Set symbol {sym} on {}", server.http_authority()));
        start_job(ui, symbol_job(server, sym));
    }

    fn on_access_denied(ui: &mut Ui, p: &Path) {
        append_log(ui.log, &format!("ERROR: access denied writing {}", p.display()));
        if install::is_wine() {
            append_log(ui.log, "Under Wine: make the game folder writable for your user (no elevation exists there).");
            return;
        }
        let text = format!(
            "Windows denied access to:\n{}\n\nSetting up the game folder needs administrator rights (once per server). Restart Deermuda-Client-Launcher as administrator?",
            p.display()
        );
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

    fn show_login(ui: &mut Ui, l: Option<&Login>) {
        ui.logged_in = l.is_some();
        match l {
            Some(l) => set_text(ui.login_state, &format!("Logged in as {} (symbol {}). Press Play.", l.name, if l.symbol.is_empty() { "?" } else { &l.symbol })),
            None => set_text(ui.login_state, "Not logged in."),
        }
        let busy = ui.busy;
        set_busy(ui, busy);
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
                    set_text(ui.status, &format!("Game: {summary}"));
                    for wn in warnings {
                        append_log(ui.log, &format!("warning: {wn}"));
                    }
                }
                Msg::Refs(n) => set_text(ui.refs, &if n == usize::MAX { String::new() } else { format!("Original hosts the game still uses: {n}") }),
                Msg::Originals(s) => set_text(ui.originals, &s),
                Msg::AccessDenied(p) => on_access_denied(ui, &p),
                Msg::LoginState(l) => show_login(ui, l.as_ref()),
                Msg::ClearPassword => set_text(ui.password, ""),
                Msg::TrustAsk { server, fingerprint, retry } => {
                    let text = format!(
                        "This is the first time this launcher connects to {}. The server identifies itself with this key:\n\n{fingerprint}\n\nIf the server's operator published a fingerprint (on their website or Discord, for example), check that it is exactly the same. Trust this server?\n\nThe launcher remembers the key and refuses any other one for this server, so nobody can pretend to be it later.",
                        server.http_authority()
                    );
                    if message_box(ui.hwnd, &text, MB_YESNO | MB_ICONQUESTION) == IDYES {
                        match trust::set(&server, &fingerprint) {
                            Ok(()) => {
                                append_log(ui.log, &format!("Trusted {} ({fingerprint}).", server.http_authority()));
                                ui.queued = Some(retry);
                            }
                            Err(e) => append_log(ui.log, &format!("ERROR: can't save the trusted key: {e}")),
                        }
                    } else {
                        append_log(ui.log, "Not trusted: nothing was sent to the server.");
                    }
                }
                Msg::KeyChanged { server, trusted, seen, retry } => {
                    append_log(ui.log, &format!("WARNING: the key of {} has changed (trusted {trusted}, now {seen}). Nothing was sent.", server.http_authority()));
                    let text = format!(
                        "WARNING: the server {} now identifies itself with a different key.\n\nTrusted: {trusted}\nNow:     {seen}\n\nThis happens when the operator made a new key (for example after moving the server), but it is also what it looks like when someone pretends to be the server to catch your password. Nothing was sent.\n\nOnly trust the new key if the server's operator told you they changed it and published this fingerprint. Trust the new key?",
                        server.http_authority()
                    );
                    if message_box(ui.hwnd, &text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES {
                        match trust::set(&server, &seen) {
                            Ok(()) => {
                                append_log(ui.log, &format!("Trusted the new key of {} ({seen}).", server.http_authority()));
                                ui.queued = Some(retry);
                            }
                            Err(e) => append_log(ui.log, &format!("ERROR: can't save the trusted key: {e}")),
                        }
                    }
                }
                Msg::SymbolResult(r) => {
                    let (shown, logged) = match &r {
                        Ok(m) => (m.clone(), format!("Set symbol: server says: {m}")),
                        Err(e) => (format!("Not set: {e}"), format!("Set symbol: not set: {e}")),
                    };
                    set_text(ui.sym_result, &shown);
                    append_log(ui.log, &logged);
                }
                Msg::Playing(p) => {
                    ui.playing = p;
                    set_text(ui.play, if p { "Playing..." } else { "Play" });
                }
                Msg::Done => {
                    set_busy(ui, false);
                    if let Some(r) = ui.queued.take() {
                        run_retry(ui, r);
                    }
                }
            });
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND => {
                let id = (wp & 0xffff) as u16;
                let code = ((wp >> 16) & 0xffff) as u32;
                with_ui(|ui| match (id, code) {
                    (ID_PLAY, BN_CLICKED) => on_play(ui),
                    (ID_LOGIN, BN_CLICKED) => on_login(ui),
                    (ID_LOGOUT, BN_CLICKED) => on_logout(ui),
                    (ID_RESTORE, BN_CLICKED) => on_restore(ui),
                    (ID_VERIFY, BN_CLICKED) => on_verify(ui),
                    (ID_BROWSE, BN_CLICKED) => on_browse(ui),
                    (ID_FOLDER, BN_CLICKED) => on_folder(ui),
                    (ID_SERVER, EN_CHANGE) => {
                        let busy = ui.busy;
                        set_busy(ui, busy);
                    }
                    (ID_SERVER, EN_KILLFOCUS) => {
                        if !ui.busy {
                            save_settings(ui);
                            refresh(ui);
                        }
                    }
                    (ID_SYMBOL, EN_KILLFOCUS) => on_symbol_changed(ui),
                    (ID_ACCOUNT, EN_KILLFOCUS) => save_settings(ui),
                    (ID_SETSYM, BN_CLICKED) => on_set_symbol(ui),
                    (ID_INSTALL, EN_KILLFOCUS) => {
                        let p = install_path(ui);
                        if !ui.busy && install::is_valid_install(&p) {
                            save_settings(ui);
                            refresh(ui);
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
                let close = with_ui(|ui| {
                    if ui.playing {
                        let q = "The game is running. It logs in and saves your spells through this launcher: closing it now cuts the game off from the server.\n\nClose the launcher anyway?";
                        message_box(ui.hwnd, q, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
                    } else if ui.busy {
                        append_log(ui.log, "Busy - please wait until the current operation finishes.");
                        false
                    } else {
                        save_settings(ui);
                        true
                    }
                })
                .unwrap_or(false);
                if close {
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
            let class = w("deermuda-client-launcher-main");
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

            let (cw, ch) = (560, 600);
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let mut r = RECT { left: 0, top: 0, right: (cw as f32 * scale) as i32, bottom: (ch as f32 * scale) as i32 };
            AdjustWindowRectEx(&mut r, style, 0, 0);
            let title = format!("Deermuda-Client-Launcher {}", env!("CARGO_PKG_VERSION"));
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
            c("STATIC", "Host name or IP address. Add :port only if the server's operator gives one.", st, 0, 342, 44, 206, 32, 0);

            c("STATIC", "Account:", st, 0, 12, 87, 90, 18, 0);
            let account_e = c("EDIT", "", ed, edge, 105, 84, 140, 23, ID_ACCOUNT);
            c("STATIC", "Password:", st, 0, 255, 87, 62, 18, 0);
            let password_e = c("EDIT", "", ed | ES_PASSWORD, edge, 318, 84, 128, 23, ID_PASSWORD);
            let login_b = c("BUTTON", "Log in", bt, 0, 452, 83, 96, 25, ID_LOGIN);
            let login_state = c("STATIC", "Not logged in.", st | SS_ENDELLIPSIS, 0, 105, 114, 340, 18, ID_LOGINSTATE);
            let logout_b = c("BUTTON", "Log out", bt, 0, 452, 111, 96, 24, ID_LOGOUT);
            c("STATIC", "The password goes to the server encrypted, once. The launcher keeps a login token, never the password.", st, 0, 105, 136, 443, 32, 0);

            let play_b = c("BUTTON", "Play", WS_TABSTOP | BS_DEFPUSHBUTTON, 0, 105, 172, 180, 34, ID_PLAY);
            c("STATIC", "Sets up the game for the server (once), then starts it logged in.", st, 0, 295, 172, 253, 34, 0);

            c("STATIC", "Symbol:", st, 0, 12, 222, 90, 18, 0);
            let symbol_e = c("EDIT", "", ed, edge, 105, 219, 60, 23, ID_SYMBOL);
            let setsym = c("BUTTON", "Set symbol", bt, 0, 172, 218, 96, 25, ID_SETSYM);
            c("STATIC", "4 characters, e.g. AQet (2AQet: glyph set 2).", st, 0, 276, 222, 272, 18, 0);
            let sym_result = c("STATIC", "", st, 0, 105, 247, 443, 32, ID_SYMRESULT);

            let status = c("STATIC", "Game: reading the game files...", st | SS_PATHELLIPSIS, 0, 12, 287, 430, 18, 0);
            let restore = c("BUTTON", "Restore default", bt, 0, 446, 283, 102, 25, ID_RESTORE);
            let refs = c("STATIC", "", st, 0, 12, 309, 330, 18, 0);
            let folder = c("BUTTON", "Source folder...", bt, 0, 342, 312, 98, 24, ID_FOLDER);
            let verify = c("BUTTON", "Verify", bt, 0, 446, 312, 102, 24, ID_VERIFY);
            let originals = c("STATIC", "Originals: ...", st | SS_ENDELLIPSIS, 0, 12, 331, 330, 18, 0);

            let log = c("EDIT", "", WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY, edge, 12, 356, 536, 232, ID_LOG);

            SendMessageW(symbol_e, EM_SETLIMITTEXT, 5, 0);
            SendMessageW(account_e, EM_SETLIMITTEXT, 64, 0);
            SendMessageW(password_e, EM_SETLIMITTEXT, 128, 0);
            SendMessageW(server_e, EM_SETLIMITTEXT, 200, 0);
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
                login_state,
                sym_result,
                status,
                refs,
                log,
                play: play_b,
                logout: logout_b,
                buttons: vec![browse, restore, folder, verify, setsym, login_b],
                source_folder,
                busy: false,
                playing: false,
                logged_in: false,
                queued: None,
            };
            append_log(log, &format!("Deermuda-Client-Launcher {} - game folder: {} ({how})", env!("CARGO_PKG_VERSION"), inst.display()));
            if install::is_wine() {
                append_log(log, "Running under Wine.");
            }
            refresh(&mut ui);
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
