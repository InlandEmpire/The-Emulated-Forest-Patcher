# tef-modder

A tiny Windows GUI (≈1.45 MB, one static exe, also meant for Wine) that patches an installed **The Endless Forest 3**
(3.41, Tale of Tales, 2012) so that

1. it talks to **a server of your choosing** (e.g. [tef-emulator](../tef-emulator)), and
2. it **never contacts Tale of Tales or their fallback hosts again**: the static bootstrap files are read from local
   copies inside the game folder, everything dynamic (login, spell saving) goes to your server.

**Restore default** puts every touched file back to its exact original bytes (SHA-256 checked) and removes the
local copies. GPL-3.0-only (contains code ported from tef-emulator's `tef-cgr`). No game file or asset is in this
repository or in the exe: the local copies are created at run time, in your game folder, from your own client's
cache (or a folder you pick, or one explicit download).

**Version:** shown in the window title (`tef-modder 0.2.0`) and by `tef-modder-cli --version`. When reporting a
problem, include it. Changes per version: [CHANGELOG.md](CHANGELOG.md). Older versions should be replaced, and the
game re-patched with **Apply** (it always starts from the original files, so re-applying is safe).

## Using it

1. Run `tef-modder.exe`. It finds the game (registry uninstall entry `The Endless Forest_is1`, then
   `C:\Program Files (x86)\Tale of Tales\The Endless Forest 3`, otherwise **Browse...**).
2. **Server**: host name or IPv4 address, **no port** (`http://` and a trailing `/` are accepted). The game logs in
   on TCP **80** and plays on UDP **25857** (fixed in the graphs). Other HTTP ports are refused: the game names its
   download cache folder after the server, Windows does not allow `:` in folder names, and the login then fails
   ("Something went wrong").
3. **Use local copies; never contact Tale of Tales** (on by default). Needs the four originals; the line under it
   says where they come from. A fresh install usually has none (the game never downloaded them): Apply then says
   so and points to **Fetch from web...** (asks first; see below) or **Source folder...** (e.g. `tef-emulator\serve`).
   Don't untick the box to get around it (see "Local copies off").
4. **Apply**. The game folder is in Program Files, so Windows will deny access: tef-modder shows the exact path and
   offers to restart itself as administrator (real Windows only). The game must be closed.
5. The status line is read from the files themselves: `Original`, `Patched -> <host>, offline bootstrap`,
   `Patched -> <host>, bootstrap from <host>` (local copies off) or `Mixed (some files patched)`, plus
   `References to original hosts: N` (the Verify scan, run after every Apply; **Verify** lists them).

With the patch applied the emulator no longer needs its hosts-file entry (`tef-emulator\tools\hosts.ps1 off`).

**Symbol (pictogram)**: placeholder only. Validated as 4 ASCII letters (warns, does not block), saved in
`%APPDATA%\tef-modder\settings.ini`, passed to `tefmod::symbol::set_symbol`, which documents that the server hookup
does not exist yet. Nothing is sent.

### Local copies off ("bootstrap from your server")
Then the graphs fetch the bootstrap files from `http://<your host>/TheEndlessForest/...`. Your server must then serve
copies that point at itself: the originals contain `tale-of-tales.com`. Create them with
`tef-modder-cli export-serve <serve dir> --server <host>` (tested with `tef-server --serve <dir>`). A standard
tef-server container does not have them; the GUI asks for confirmation before applying this mode.

## Troubleshooting: Connect does nothing
The server address shown in the game changes as soon as the patch is applied, but the game only starts networking
after it has loaded its startup files (`WebBasedObjects3.4.cgr` -> `server_ip.txt`). If that fails, or the server's
game port is unreachable, Connect silently does nothing.
1. tef-modder's status line on that PC must say `Patched -> <address>, offline bootstrap` with **no port**, and
   `References to original hosts: 0`. `bootstrap from <address>` means "Use local copies" was off: re-apply with it
   on (use **Fetch from web** if the originals are missing).
2. The server log while the player clicks Connect: no line at all from their address means the packets don't
   arrive (or step 1); `GET /TheEndlessForest/patches/...` answered 404 means local copies were off.
3. From the player's PC: `powershell -ExecutionPolicy Bypass -File tools\check-server.ps1 -Server <address>` (in
   tef-emulator) tests TCP 80 and UDP 25857 with the game's own packets.
4. Game folder path with non-English characters: the engine reads paths in the old Windows code page, so tef-modder
   writes the 8.3 short form of such a path (or refuses if the drive has no short names). Re-apply with the current
   version if an older one patched that install.

### Where the local copies came from during development
The client's own web cache, `%APPDATA%\Quest3D\The Endless Forest 3_<id>\Cache\Web\Tale-of-Tales.com\TheEndlessForest\`
(byte-identical to the known originals: 1,298 / 3,087,769 / 18,338 / 94 bytes, SHA-256 in `src/table.rs`). No
download was made. The "Fetch from web" code was compiled but **never run** (see "not verified").

Source order: (0) pristine copies kept by an earlier Apply in `tefmod\original\bootstrap\`, (1) client web cache,
(2) the folder you picked, (3) Fetch. Fetch = one HTTPS GET per missing file to `https://tale-of-tales.com/TheEndlessForest/...`
(redirects followed, User-Agent `tef-modder/<version> (one-time fetch ...)`, one retry, 8 MB limit, magic/size/SHA-256
checked), only after a Yes in a confirmation listing the URLs. It is the only network code in the program
(`src/fetch.rs`, ureq + rustls with bundled roots - no OS TLS, so it does not depend on Wine's TLS).

## What it changes (all string edits; no graph rewiring, no binary patch)

| File | References | Becomes |
|---|---|---|
| `data\Objects\WebBasedObjects.cgr` | URL of `WebInterface3.4.cgr`; default URL `WebBasedObjects3.3.cgr` | local copy; local copy of **3.4** (3.3 is only a default that WebInterface overwrites with the 3.4 URL at run time) |
| `engine\FileManagement\UserDataManager.cgr` | `register/`, `saveplayerdata.php`, dev login URL, `register/ticket.txt`, default ticket buffer (`thalia.ion.lu`, `tales2.demo.ibbt.be`) | custom host (path + query kept); local `ticket.txt`; host names -> your host |
| `engine\network\Player\LoginRequest.cgr` | 3 login URLs | custom host |
| `engine\UserInterfaces\News.cgr` | `News.cgr` URL + the same URL in a `CHES` record + "download it from www.Tale-of-Tales.com" text | local copy (both); your host |
| `engine\UserInterfaces\PreferencesInterface.cgr` | `News.cgr` in a `CHES` record | local copy |
| `engine\network\Player\player network control.cgr`, `engine\network\Common\Session ID.cgr`, `data\Assets\Objects\WebBasedObjects3.4.cgr` | DirectPlay server defaults `thalia.ion.lu`, `tales2.demo.ibbt.be`, `80.90.47.170`, `193.191.148.78` | your host |
| `data\Assets\Text\Options.cgr` (15 texts), `data\Powers\Title.cgr` | `http://Tale-of-Tales.com/TheEndlessForest` in display text | `http://<your host>/TheEndlessForest` (the "© Tale of Tales BVBA" copyright lines are kept) |
| local `WebInterface3.4.cgr` | 3.4 URL, `users.telenet.be` fallback | local copy (both) |
| local `WebBasedObjects3.4.cgr` | `server_ip.txt` URL, 4 DirectPlay hosts, a comment | local copy; your host |
| local `News.cgr` | 6 "www.Tale-of-Tales.com" texts | your host |
| local `ticket.txt` | `tales2.demo.ibbt.be`, `thalia.ion.lu` (the **festival server** the client switches to with a matching ticket) | your host |
| local `server_ip.txt` | written by tef-modder | your host, no newline (like the 13-byte original) |

Every site is listed as data in `src/table_data.rs` (tag, ordinal, original text) together with the target's size and
SHA-256; a file that does not match is refused. Only short host names / public URLs are stored: display texts are
recorded as "position of the host name", and the login/save URLs (whose queries hold leftover developer test
credentials) as their `http://host` prefix plus a SHA-256 of the full value - the path and query are never copied. `tef-modder-cli gen-table <untouched install>` regenerates the table
and fails if any original-host occurrence in any installed graph is not covered.

Mechanics: decrypt -> rewrite the `STVA` (or `CHCC`/`BUDA`) value -> fix its length, the enclosing `CHSS` (channel
size, verified: all 42,005 `CHSS` in the install land exactly on the next channel), `BUDZ` (buffer size) and `NPDS`
-> re-scramble with the new length's permutation. `CHES` records are fixed-width, zero-padded fields, rewritten in
place. Before anything is written each patched file is re-parsed, structure-checked, scanned (0 hosts) and
**reverse-patched in memory back to the exact original**. Backups go to `<game>\tefmod\original\<path>` (never
overwritten), writes are temp file + atomic rename + re-read, and any failure rolls back everything written in that
Apply. Apply always starts from the original (current file if original, else backup, else reverse patch), so Apply
twice or with another host / mode never stacks. Restore uses the byte-exact backup, or, if the backup folder is
gone, reverse-patches (both checked by SHA-256, and the log says which), then deletes `tefmod\local` and nothing else.

## Phase 0 results (verified on Windows 11 against a scratch copy of the install, then on a real install)

- **Round trip**: all 387 installed graphs + the 3 cached patches decrypt and re-encrypt byte for byte. Correction to
  the notes: 11 graphs carry a plaintext trailer after the `NPDS`-sized body (`__METADATA__\0<GUID>\0<16 bytes>`, the
  16 bytes are a random v4 GUID, not a checksum); the key is `srand(NPDS)`, not the file remainder. No `CRC2`/`CRCS`
  integrity chunks exist in any graph. The three downloaded files (incl. `News.cgr`) are plain `QVRS`.
- **Who consumes the URLs**: every static file, `server_ip.txt` and `ticket.txt` included, is loaded by a **Group
  Loader** channel (`0E43F737…`), which calls HighPoly's `A3dFileLoader::LoadFile`: `http://` paths go to the engine's
  unique `Internet Acces` channel (`Internet.dll`, WinINet), everything else is read from disk. No graph uses
  HttpControl, Internet Acces directly, OpenURL, Win32 StartProgram, sockets, MySQL or RSS channels.
- **Relative vs absolute**: a relative `tefmod/local/...` path was **not** found by the loader (no local file read,
  no DirectPlay connect). The **absolute** path works, so graphs reference
  `<game folder>\tefmod\local\TheEndlessForest\...`. Consequence: if you move the game folder, Status warns and you
  Apply again.
- **Offline run** (patched scratch copy, tef-server, a test account): last-access times show `WebInterface3.4.cgr`,
  `WebBasedObjects3.4.cgr`, `server_ip.txt` and `News.cgr` read from `tefmod\local`; tef-server saw **no** bootstrap
  request, a DirectPlay connect, login on `Host: 127.0.0.1` (`logingetdataDEV.php`), symbol published; the client's
  only TCP connection was 127.0.0.1:80, its web cache only got a `127.0.0.1` folder. The hosts entries of tef-emulator
  were still active, so any lookup of tale-of-tales.com would have shown up in tef-server's log with that Host: none.
- **Online run** (local copies off, tef-server serving `export-serve` output): all bootstrap requests, login and
  News with `Host: 127.0.0.1`.
- **Display texts** (`Options.cgr`, `Title.cgr`): display-only. They are values of Text channels; no OpenURL /
  ShellExecute-capable channel is used by any graph. Rewritten anyway so the Verify count is 0.
- **Second `News.cgr` string**: not an `STVA`; it is the group-file field (offset 0xA0, 260 bytes) of a ChannelCaller's
  `CHES` record ("Store News cc" -> channel "News text" inside the loaded `News.cgr` group), in News.cgr and
  PreferencesInterface.cgr. It names the dynamically loaded group, so it is rewritten to the same local path.
- **`server_ip.txt` host names**: the graphs' own defaults are names (`thalia.ion.lu`), so the DirectPlay channel takes
  names; tested with `127.0.0.1` only. The field accepts a host name or IPv4.
- **Screensaver** `Q3DSvr.scr` runs the same `Q3DStart.q3d` -> `TheEndlessForest.cgr` tree (it is covered by the same
  edits). Its `screensaver.cfg` points at `C:\Program Files\...` (no "(x86)"), a pre-existing issue.
- **Full scan for third parties** (all graphs, channel DLLs, exes): besides the table above only vendor strings in
  binaries (quest3d.com in HighPoly error text, Lua/Inno/Collada/W3C URLs, Authenticode CRL URLs, the HttpControl
  User-Agent), uninitialised-memory fragments `e-of-Tales.com/TheEndlessFores` in `data\Textures\Text.cgr` name
  buffers (not a reference; left alone), `readme.txt` (documentation the client never reads; left alone), and
  `\\10.0.1.1\...` source-asset paths in sound graphs (editor metadata). WinINet is imported only by `Internet.dll` and
  HttpControl; `3rd\Bird.dll`, `isense.dll`, `libmySQL.dll` have socket imports but their channels are not used.
- **UAC virtualization**: `ForestViewer.exe` is a 32-bit exe without manifest, so Windows redirects its writes to
  `%LOCALAPPDATA%\VirtualStore\...`. A VirtualStore copy of a patched graph would silently shadow the patch; Status
  warns if one exists (today only `userdata\Preferences.cgr` and screenshots are there). tef-modder itself has an
  asInvoker manifest (no virtualization, so "access denied" is real and reported).
- **Viewer quirks found while testing**: started with an absolute path to `Q3DStart.q3d` (or from a deep folder) the
  viewer crashes after ~20-40 s - unpatched too. The Start-menu shortcut uses `ForestViewer.exe Q3DStart.q3d` from
  the game folder, which works. Without an argument it shows an "Open Quest3D file" dialog. A crash on Escape in
  full screen was also seen with the unpatched client (the client's own behaviour; windowed mode avoids it).

## Zero-contact acceptance test (needs admin)

```powershell
# admin PowerShell, in this folder; tef-server running in another window
powershell -ExecutionPolicy Bypass -File ..\tef-emulator\tools\hosts.ps1 off
powershell -ExecutionPolicy Bypass -File tools\zero-contact-test.ps1 -Seconds 120
```

It points `tale-of-tales.com`, `www.tale-of-tales.com`, `users.telenet.be`, `thalia.ion.lu`, `tales2.demo.ibbt.be`
at a canary on 127.0.0.2 (TCP 80/443, UDP 25857 listeners log every hit), enables and clears the DNS-Client
operational log, captures with pktmon everything to/from 85.93.212.50, 88.214.57.136, 80.90.47.170, 193.191.148.78
and the canary, starts the game for 120 s (connect and log in), then reports PASS/FAIL. **Undo is automatic** (a
`finally` block): the hosts file is restored from a copy saved in `zero-contact\hosts-backup-*`, DNS cache flushed,
pktmon filters removed, the DNS log's previous on/off state restored. Manual undo if the window was killed:
`Copy-Item zero-contact\hosts-backup-<stamp> $env:SystemRoot\System32\drivers\etc\hosts -Force; ipconfig /flushdns;
pktmon stop; pktmon filter remove; wevtutil sl Microsoft-Windows-DNS-Client/Operational /e:false`.
Re-enable the emulator's hosts entries afterwards only if you still run unpatched clients.

## Server-side notes (not done by this app)
- tef-server's HTTP binds `127.0.0.1:80`; for remote players it must bind a reachable address and `allow_lan` / the
  firewall must allow UDP 25857.
- Festival tickets: the client switches DirectPlay to the host in `ticket.txt` when the login reply carries a
  matching ticket; the local copy points that at your host too.

## Build

```powershell
cargo build --release
```

`x86_64-pc-windows-msvc`, static CRT (`.cargo/config.toml`), `opt-level="z"`, LTO, `panic="abort"`, stripped, manifest
embedded by `build.rs`. Outputs `target\release\tef-modder.exe` (GUI) and `tef-modder-cli.exe`. Tests:
`cargo test` (no network, no game needed; with the game installed they also patch and reverse every real target
in memory). GUI: raw Win32 via `windows-sys`, no framework.

CLI (`H` = host or IPv4, no port): `tef-modder-cli detect | status <dir> | verify <dir> | apply <dir> --server H [--online] [--source DIR] |
restore <dir> | fetch <dir> [--yes] | export-serve <out> --server H` plus developer commands `roundtrip`, `scan`,
`gen-table`.

## Wine

Wine was **not available on the development machine, so the Wine path is untested**. The program avoids anything Wine lacks
(no .NET, no WebView, no DWM, no OS TLS) and detects Wine (`ntdll!wine_get_version`) to skip the UAC elevation
offer. Imports: kernel32 (file I/O, `CreateToolhelp32Snapshot`/`Process32*W`, `GetModuleHandleW`/`GetProcAddress`),
advapi32 (`RegGetValueW`, read only), user32 (`RegisterClassExW`, `CreateWindowExW`, `GetMessageW`,
`IsDialogMessageW`, `SendMessageW`/`PostMessageW`, `SetWindowTextW`/`GetWindowTextW`, `EnableWindow`, `MessageBoxW`,
`SystemParametersInfoW`, `AdjustWindowRectEx`, `GetSysColor(Brush)`), gdi32 (`GetDeviceCaps`,
`CreateFontIndirectW`, `SetBkColor`), shell32 (`SHBrowseForFolderW`, `SHGetPathFromIDListW`, `ShellExecuteW` runas),
ole32/combase (`CoInitializeEx`, `CoTaskMemFree`), ntdll, `api-ms-win-core-synch-l1-2-0` (WaitOnAddress),
bcryptprimitives (`ProcessPrng`, used by Rust's std) and bcrypt (`BCryptGenRandom`), ws2_32 (Fetch only). An old Wine
without `bcryptprimitives.ProcessPrng` would fail at start-up; current releases have it.

## Not verified / known limits
- Tested on one real Windows 11 install (patched with the GUI, played against tef-server). Other Windows versions
  and other copies of 3.41 are untested (a file that differs from the known original is refused, not patched).
- Wine.
- The local `ticket.txt` path: it is only read when the login reply carries a festival ticket; the test account had
  none, so that load never ran. It uses the same Group Loader and path form as the four that were verified.
- Whether the news text appears in the in-game News panel: the local `News.cgr` is read (verified), the `CHES` group
  link was not checked visually.
- A DirectPlay host given as a **name** in `server_ip.txt` (only `127.0.0.1` was tested; the original defaults are names).
- The web Fetch (never run, by design); the zero-contact test script (needs admin; it was syntax-checked, not run).
- DNS evidence from the runs here is weak (the emulator's hosts entries were active and the DNS cache also held
  entries from unpatched control runs); the acceptance script above is the real proof.
