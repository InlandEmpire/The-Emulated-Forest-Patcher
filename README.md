# Deermuda-Client-Launcher

Deermuda-Client-Launcher logs you in to a [Deermuda](#deermuda) server and starts your installed copy of **The
Endless Forest 3** (v3.41) by Tale of Tales already logged in there. Your password goes to the server once, over an
encrypted connection; the game itself never needs it. The launcher contains none of Tale of Tales' code or assets:
it is an independent work, written from scratch, that edits only your own installed copy, on your PC. **Restore
default** puts every game file it touched back to its exact original bytes.

> **Disclaimer: built primarily with Claude.** Most of this project, including the analysis of the client's files,
> the Rust code, the tests and the documentation, was written by Claude (Anthropic's AI assistant) working in
> Claude Code, directed and tested by a human. Treat it as you would any early-stage code: read it before you rely
> on it.

**Status: 0.5.0, early.** A small Windows program (one static exe, also meant for Wine) with a command-line twin.
It needs a server running **Deermuda 0.6.0 or newer**. The login, the encrypted connection and the bridge are tested
against a real Deermuda server on one PC, with a stand-in for the game; **Play has not yet been tried with the
running game** (see "Not verified"). This program was called Deermuda-Client-Patcher (0.3-0.4) and tef-modder
(0.1-0.2).

## Using it
1. Run `deermuda-client-launcher.exe`. It finds the game (its uninstall entry in the registry, then
   `C:\Program Files (x86)\Tale of Tales\The Endless Forest 3`, otherwise **Browse...**).
2. **Server**: the server's host name or IPv4 address. Add `:port` only if the server's operator gives you one
   (`forest.example.org:8443`); without it, port 80.
3. **Account** and **Password**, then **Log in**. The first time you use a server, the launcher shows the server's key
   fingerprint (`SHA256:...`) and asks whether to trust it: if the operator published one, check that it is exactly
   the same. The launcher remembers the key, and from then on refuses any other key for that server (see "The
   encrypted login").
4. **Play**. The first time for a server, the launcher sets up the game for it. The game folder is in Program Files,
   so Windows denies access: the launcher shows the exact path and offers to restart itself as administrator (once
   per server; real Windows only). Then it starts the game, which logs in by itself.
5. **Keep the launcher open while you play**: the game's login and spell saving go through it. When the game closes,
   the launcher says so and stops forwarding.

Always start the game with Play: a Deermuda server only takes logins that come through the launcher, so the game
started from its own shortcut can't log in. You stay logged in on this PC: next time, just press Play. **Log out** ends the login on the server and on this PC.
A login you don't use for 30 days ends by itself (log in again).

The status lines are read from the files themselves: `Game: Original`, `Patched -> <server>`, or `Patched -> <server>
by an older version` (Play updates it), plus `Original hosts the game still uses: N` (0 once set up; **Verify** lists
them). The **Originals** line says whether the game's four original startup files are on this PC: they are in the
game's own download cache once the game has run online. On a fresh install, start the game once with an internet
connection, close it, and press Play again; or use **Source folder...** to pick a folder on this PC that has them.

### Symbol (pictogram)
Your symbol is the pictogram other players see over your deer. A Deermuda server gives each account a random one;
once logged in, **Set symbol** asks the server for your own choice:

| Position | Characters |
|---|---|
| 1 | `A B C D E F G H I J K L M N O` |
| 2 | `P Q R S T U V W X Y Z a b c d` |
| 3 | `e f g h i j k l m n o p q r s` |
| 4 | `t u v w x y z 0 1 2 3 4 5 6 7` |

One character from each group, in this order, e.g. `AQet`. Upper and lower case are different. A digit `2`, `3` or
`4` in front picks another set of glyphs (`2AQet`); without one, set 1 is used. The field says which character is
wrong. The line under the button shows the server's answer: changed, already yours, taken by another player (every
symbol belongs to one account only), or that the server doesn't let players choose. The game shows the new symbol
from your next login.

## The encrypted login
The game can only send its login as plain HTTP, readable by anyone on the way. The launcher keeps it off the network:

- **Log in** sends your account name and password to the server over **TLS 1.3**. The server has no certificate; it
  proves it holds its own key (Ed25519, sent as a raw public key, RFC 7250), and the launcher checks that key against
  the one you trusted for that server (`host:port`). If the key ever changes, the launcher sends nothing and warns
  you: that is what someone pretending to be the server would look like. Trust the new key only if the operator told
  you they replaced it. The trusted keys are in `%APPDATA%\Deermuda-Client-Launcher\trusted-servers.txt`; delete a
  line to be asked again.
- The server answers with a **login token**. The launcher keeps the token, never the password, in
  `%APPDATA%\Deermuda-Client-Launcher\login.dat`, encrypted with Windows' data protection for your user (DPAPI). A
  token only works over the encrypted connection, ends when you log out, and ends after 30 days without use.
- **Play** points the game's web requests at the **bridge**, a small listener inside the launcher on `127.0.0.77`
  port 80. That is a loopback address: only programs on this PC can reach it, and nothing goes on the network in
  plain text. The bridge forwards each of the game's requests to the server over the pinned TLS connection, putting
  the token where the game's password would be. It forwards only the game's own requests (GET or HEAD under
  `/TheEndlessForest/`, no body) and refuses anything that looks like it comes from a web page (an `Origin`,
  `Referer` or `Sec-Fetch-*` header, or another `Host`), so a website you visit can't use it. Its log shows paths
  only, never names, passwords or tokens.
- The game's **saved login** (`userdata\Preferences.cgr`) is set to your account name and the placeholder password
  `launcher`, with "log in directly" and "connect automatically" on, so the game logs in without asking. No secret
  is written into the game's files. Every other preference is left as it is. When the game folder is
  write-protected, Windows gives the game its own copy of that file under `%LOCALAPPDATA%\VirtualStore\...`; the
  launcher changes the copy the game reads. If you type another account into the game, that login works too: its
  password goes through the bridge, encrypted, as you typed it. Without the launcher running, nothing logs in: the
  server refuses any login that doesn't come over its encrypted connection, without looking at the password.

What is not encrypted: the game's play traffic (UDP 25857, positions and actions) goes straight to the server as it
always did. It carries no password.

## What it changes in the game
| Where | What | Becomes |
|---|---|---|
| graphs that load the startup files (`WebBasedObjects.cgr`, `News.cgr`, `PreferencesInterface.cgr`, `UserDataManager.cgr`) | the startup files' web addresses | local copies in the game folder (`deermuda\local`) |
| login and spell saving (`LoginRequest.cgr`, `UserDataManager.cgr`) | the web host | the launcher's bridge, `127.0.0.77` (path and query kept) |
| DirectPlay defaults (`Session ID.cgr`, `player network control.cgr`, `WebBasedObjects3.4.cgr`) and the festival ticket default | game server hosts | your server |
| `Options.cgr` | the Network page text (each language) | the same text, plus `Deermuda patch active - server: <your server>` |
| local copies (`WebInterface3.4.cgr`, `WebBasedObjects3.4.cgr`, `ticket.txt`, `server_ip.txt`) | the addresses they load or connect to | the local copies / your server |
| `userdata\Preferences.cgr` (when you press Play) | the saved login | your account name, the placeholder password, log in directly, connect automatically |

Text the player reads (menus, credits, news) is left exactly as the game ships it, apart from the Network page line.
The launcher never downloads anything for the game: the local copies are made from the originals already on your
PC. Backups of every changed game file go to `deermuda\original` and are never overwritten; Restore puts the
originals back (SHA-256 checked) and removes the local copies. A file that isn't the known 3.41 original is refused,
not patched.

Every site is listed in `src/table_data.rs` (tag, position, original host text) with the target's size and SHA-256.
Only short host names and URL prefixes are stored, never game content. `deermuda-client-launcher-cli gen-table
<untouched install>` regenerates the table and fails if any original-host reference in an installed graph is not
covered. Edits are value rewrites with lengths and sizes fixed up; before anything is written, each patched file is
re-parsed, structure-checked, scanned, and **reverse-patched in memory back to the exact original**. Writes are temp
file + atomic rename + re-read, and any failure rolls back everything written in that run. Setting up always starts
from the original, so doing it twice or for another server never stacks.

## Third-party content
The launcher ships no game files, and the copies it makes stay in your own game folder. Don't share the game's files,
patched or not, with anyone, and don't put them on a server or in a fork of this repository: sharing them is up to
their owners. A Deermuda server doesn't need them.

## Upgrading
From **Deermuda-Client-Patcher 0.3-0.4** or **tef-modder 0.1-0.2**: log in and press Play. The launcher recognises the
old patch (its game requests went straight to the server, unencrypted), starts from the originals and sets the game
up for the bridge. Patches by tef-modder 0.2 and older are handled as before (old backups in `tefmod\original` are
moved to `deermuda\original`, the texts 0.2 had changed are put back, the old folder is removed). Settings are read
once from `%APPDATA%\Deermuda-Client-Patcher` or `%APPDATA%\tef-modder`. The Apply button is gone (Play sets the game
up), and so is the old Set symbol that sent your password in plain text.

## Troubleshooting
- **"answered, but not with Deermuda's encrypted connection"**: the server runs a Deermuda older than 0.6.0, or the
  address or port is wrong.
- **The game says "Log in with Deermuda-Client-Launcher."**: it was started from its own shortcut. A Deermuda server
  only takes logins through the launcher: start the game with Play.
- **"can't listen on 127.0.0.77:80"**: another program on this PC uses port 80 on that address (rare: most use
  127.0.0.1 or all addresses, which leaves 127.0.0.77 free). Close it and press Play again.
- **Connect does nothing**: the game only starts networking after it has loaded its startup files. The status line
  must say `Patched -> <server>` and `Original hosts the game still uses: 0`. In the server's log, no line at all
  from the player's address means the game's UDP packets don't arrive; Deermuda's `tools\check-server.ps1 -Server
  <address>` tests the ports from the player's PC.
- Game folder path with non-English characters: the game engine reads paths in the old Windows code page, so the
  launcher writes the 8.3 short form of such a path (or refuses if the drive has no short names).
- If the game folder was moved, Status warns: press Play to set it up again.

## Build
```powershell
cargo build --release
```
`x86_64-pc-windows-msvc`, static CRT (`.cargo/config.toml`), `opt-level="z"`, LTO, `panic="abort"`, stripped,
manifest embedded by `build.rs`. Outputs `target\release\deermuda-client-launcher.exe` (GUI) and
`deermuda-client-launcher-cli.exe`. TLS: rustls with the ring provider, no certificate store. Tests: `cargo test` (no
network beyond this PC, no game needed: a stand-in TLS server checks the key pinning, login, bridge and Play; with
the game installed they also patch and reverse every real target in memory, without writing to the install). GUI:
raw Win32 via `windows-sys`.

CLI (`SERVER` = host or IPv4, optionally `:port`): `deermuda-client-launcher-cli detect | status <dir> | verify
<dir> | apply <dir> --server SERVER | restore <dir> | trust --server SERVER [--fingerprint SHA256:...] | login
--server SERVER --name ACCOUNT | logout | whoami | set-symbol --server SERVER --symbol SYMBOL | play <dir> --server
SERVER [--no-auto-login] | bridge --server SERVER`. `login` reads the password from the first line of standard input.
Developer commands: `roundtrip`, `scan`, `gen-table`, `prefs`. Set `DEERMUDA_LAUNCHER_HOME` to keep the launcher's
files in another folder (tests).

## Wine
Wine was **not available on the development machine, so the Wine path is untested**. The program avoids anything
Wine lacks (no .NET, no WebView, no DWM) and detects Wine to skip the UAC elevation offer and the VirtualStore copy.
The saved login uses DPAPI, which Wine provides.

## Not verified / known limits
- **Play with the running game**: that the game logs in by itself from the saved login, and that every web request
  it makes (login, the download cache's checks, spell saving) goes through the bridge as the tests expect. Tested
  with a stand-in game program and with requests shaped like the game's, against a real Deermuda server.
- Running the game elevated (after the launcher restarted itself as administrator, the game runs elevated too and
  reads the real preferences file rather than the VirtualStore copy; the launcher sets both).
- Other Windows versions and other copies of 3.41 (a file that differs from the known original is refused).
- Wine.
- A DirectPlay host given as a **name** (only IPv4 addresses were tried).
- Whether every symbol in the ranges, and the glyph sets 2-4, draw in the game.

## Deermuda
The server this launcher logs you in to is Deermuda, a separate project. Its `deermuda fingerprint` command prints
the key fingerprint operators publish for their players.

## License
GPL-3.0 (see [LICENSE](LICENSE)).
