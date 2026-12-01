# Deermuda-Client-Patcher

Deermuda-Client-Patcher points an installed copy of **The Endless Forest 3** (v3.41) by Tale of Tales at a
[Deermuda](#deermuda) server of your choice. It contains none of their code or assets: it is an independent work,
written from scratch, that edits only your own installed copy, on your PC. **Restore default** puts every file it
touched back to its exact original bytes.

> **Disclaimer: built primarily with Claude.** Most of this project, including the analysis of the client's files,
> the Rust code, the tests and the documentation, was written by Claude (Anthropic's AI assistant) working in
> Claude Code, directed and tested by a human. Treat it as you would any early-stage code: read it before you rely
> on it.

**Status: 0.3.0, early.** A small Windows program (one static exe, also meant for Wine) with a command-line twin.
Version 0.2 (as tef-modder) was played against a Deermuda server on one real Windows 11 install. The 0.3 changes
are tested on synthetic installs and, in memory, against the real 3.41 files, but **not yet in the running game**
(see "Not verified").

## What it does
- The game logs in and plays on the server you enter, instead of the addresses it shipped with.
- The game's startup files come from local copies in the game folder (`deermuda\local`), made from the originals
  already on your PC. The patcher has no network code: it never downloads anything.
- Text the player reads (menus, credits, news) is left exactly as the game ships it, with one addition: the
  Network page in the game's menu gets a last line, `Deermuda patch active - server: <your server>`, so you can see
  the game is patched and where it connects.
- Backups of every changed file go to `deermuda\original` and are never overwritten. Restore puts the originals back
  (SHA-256 checked) and removes the local copies.
- A file that isn't the known 3.41 original is refused, not patched.

## Third-party content
The patcher ships no game files, and the copies it makes stay in your own game folder. Don't share the game's
files, patched or not, with anyone, and don't put them on a server or in a fork of this repository: sharing them is
up to their owners. A Deermuda server doesn't need them.

## Using it
1. Run `deermuda-client-patcher.exe`. It finds the game (its uninstall entry in the registry, then
   `C:\Program Files (x86)\Tale of Tales\The Endless Forest 3`, otherwise **Browse...**).
2. **Server**: the Deermuda server's host name or IPv4 address, **no port** (`http://` and a trailing `/` are
   accepted). The game logs in on TCP **80** and plays on UDP **25857**. Other HTTP ports are refused: the game names
   its download cache folder after the server, Windows does not allow `:` in folder names, and the login then fails
   ("Something went wrong").
3. **Originals**: the line under the server says whether the game's four original startup files are on this PC.
   They are in the game's own download cache once the game has run online. On a fresh install, start the game once
   with an internet connection, close it, and try again; or use **Source folder...** to pick a folder on this PC
   that has them.
4. **Apply**. The game folder is in Program Files, so Windows will deny access: the patcher shows the exact path and
   offers to restart itself as administrator (real Windows only). The game must be closed.
5. The status line is read from the files themselves: `Original`, `Patched -> <server>` or `Mixed (some files
   patched)`, plus `Original hosts the game still uses: N` (0 after a successful Apply; **Verify** lists them).

**Symbol (pictogram)**: placeholder only. Validated as 4 ASCII letters (warns, does not block), saved in
`%APPDATA%\Deermuda-Client-Patcher\settings.ini`. Nothing is sent.

## Upgrading from tef-modder 0.2
Run Apply again. The new version recognises the old patch, starts from the originals (the old backups in
`tefmod\original` are used and moved to `deermuda\original`), puts back the menu, credits and news texts 0.2 had
changed, adds the Network page line, and removes the old `tefmod` folder. Restore also works directly on an install
patched by 0.2. Old settings are read once from `%APPDATA%\tef-modder`. The "Use local copies" switch, "Fetch from
web" and `export-serve` are gone: local copies are always used.

## Troubleshooting: Connect does nothing
The game only starts networking after it has loaded its startup files. If that fails, or the server's game port is
unreachable, Connect silently does nothing.
1. The patcher's status line on that PC must say `Patched -> <address>` with **no port**, and `Original hosts the
   game still uses: 0`.
2. The server log while the player clicks Connect: no line at all from their address means the packets don't
   arrive.
3. From the player's PC, Deermuda's `tools\check-server.ps1 -Server <address>` tests TCP 80 and UDP 25857 with the
   game's own packets.
4. Game folder path with non-English characters: the game engine reads paths in the old Windows code page, so the
   patcher writes the 8.3 short form of such a path (or refuses if the drive has no short names).
5. If the game folder was moved, Status warns: Apply again.

## What it changes
| Where | What | Becomes |
|---|---|---|
| graphs that load the startup files (`WebBasedObjects.cgr`, `News.cgr`, `PreferencesInterface.cgr`, `UserDataManager.cgr`) | the startup files' web addresses | the local copies |
| login and spell saving (`LoginRequest.cgr`, `UserDataManager.cgr`) | the web host | your server (path and query kept) |
| DirectPlay defaults (`Session ID.cgr`, `player network control.cgr`, `WebBasedObjects3.4.cgr`) and the festival ticket default | game server hosts | your server |
| `Options.cgr` | the Network page text (each language) | the same text, plus the Deermuda line |
| local copies (`WebInterface3.4.cgr`, `WebBasedObjects3.4.cgr`, `ticket.txt`, `server_ip.txt`) | the addresses they load or connect to | the local copies / your server |

Every site is listed in `src/table_data.rs` (tag, position, original host text) with the target's size and
SHA-256. Only short host names and URL prefixes are stored, never game content. `deermuda-client-patcher-cli
gen-table <untouched install>` regenerates the table and fails if any original-host reference in an installed graph
is not covered. Edits are value rewrites with lengths and sizes fixed up; before anything is written, each patched
file is re-parsed, structure-checked, scanned, and **reverse-patched in memory back to the exact original**. Writes
are temp file + atomic rename + re-read, and any failure rolls back everything written in that Apply. Apply always
starts from the original, so Apply twice or with another host never stacks.

## Build
```powershell
cargo build --release
```
`x86_64-pc-windows-msvc`, static CRT (`.cargo/config.toml`), `opt-level="z"`, LTO, `panic="abort"`, stripped,
manifest embedded by `build.rs`. Outputs `target\release\deermuda-client-patcher.exe` (GUI) and
`deermuda-client-patcher-cli.exe`. Tests: `cargo test` (no network, no game needed; with the game installed they also
patch and reverse every real target in memory, without writing to the install). GUI: raw Win32 via `windows-sys`.

CLI (`H` = host or IPv4, no port): `deermuda-client-patcher-cli detect | status <dir> | verify <dir> | apply <dir>
--server H [--source DIR] | restore <dir>` plus developer commands `roundtrip`, `scan`, `gen-table`.

## Wine
Wine was **not available on the development machine, so the Wine path is untested**. The program avoids anything Wine
lacks (no .NET, no WebView, no DWM, no network) and detects Wine to skip the UAC elevation offer.

## Not verified / known limits
- The 0.3 changes in the running game: the Network page line (does it fit the panel in every language?), and the
  upgrade of a real install patched by 0.2 (tested on synthetic installs; the new version reads a real 0.2 install
  correctly).
- Other Windows versions and other copies of 3.41 (a file that differs from the known original is refused).
- Wine.
- The local `ticket.txt` is only read when the login reply carries a festival ticket.
- A DirectPlay host given as a **name** (only IPv4 addresses were tried).

## Deermuda
The server this patcher points the game at is Deermuda, a separate project.

## License
GPL-3.0 (see [LICENSE](LICENSE)).
