# Changelog

Versions follow [semantic versioning](https://semver.org/) (0.x: minor = behaviour or format change, patch = fix).
The version is set in `Cargo.toml` only; the window title, `deermuda-client-launcher-cli --version` and the exe
manifest take it from there.

## 0.5.0 - 2026-12-02
Now **Deermuda-Client-Launcher** (was Deermuda-Client-Patcher): `deermuda-client-launcher.exe` and
`deermuda-client-launcher-cli.exe`, settings in `%APPDATA%\Deermuda-Client-Launcher` (the old settings are read once).
Needs Deermuda 0.6.0 or newer.
- **Log in** in the launcher, over TLS 1.3 to the server. The server's key (Ed25519, raw public key) is shown the
  first time and pinned after that; a changed key is refused with a warning, and nothing is sent. The launcher keeps a
  login token, never the password, encrypted for your Windows user (DPAPI). **Log out** ends it on the server.
- **Play** replaces Apply: it sets up the game for the server if needed, sets the game's saved login (account name,
  a placeholder password, log in directly, connect automatically) so the game logs in by itself, starts the bridge
  and the game, and stops the bridge when the game has closed.
- The **bridge**: the game's web requests now go to `127.0.0.77` (loopback), where the launcher forwards them to the
  server over the pinned TLS connection, with the token in place of the password. Only the game's own requests are
  forwarded; requests that look like a web page's are refused. Its log shows paths only.
- Because of the bridge, the server may use any port (`host:port`); the Network page line shows it.
- **Set symbol** uses the login (no password field for it) over the encrypted connection. The old Set symbol, which
  sent the password in plain text, is gone.
- Games set up by 0.4 and older (requests straight to the server) show as "by an older version": Play updates them.
- CLI: `trust`, `login`, `logout`, `whoami`, `set-symbol`, `play`, `bridge`; developer `prefs`.

## 0.4.0 - 2026-12-02
- **Set symbol**: choose your own symbol (pictogram) on the server you entered, with your account name and password.
  The window shows the server's answer (changed, already yours, taken, not drawable, wrong login, or "this server
  doesn't let players choose their own symbol"). Needs Deermuda 0.5.0 or newer. CLI: `set-symbol` (password on
  standard input). This is the patcher's only network use, and only when you click it.
- The symbol field checks the format the game can draw: one character each from `A-O`, `P-Z`/`a-d`, `e-s`,
  `t-z`/`0-7`, optionally the glyph set `1`-`4` in front, and says which character is wrong.
- The account name is saved with the settings; the password never is.

## 0.3.0 - 2026-12-01
Now **Deermuda-Client-Patcher** (was tef-modder): `deermuda-client-patcher.exe` and
`deermuda-client-patcher-cli.exe`; its folder in the game is `deermuda\`, settings in
`%APPDATA%\Deermuda-Client-Patcher`.
- Text the player reads (menus, credits, the news) is no longer changed. The only addition is one line on the
  Network page in the game's menu: `Deermuda patch active - server: <host>`.
- Local copies are always used: the "Use local copies" switch and the "bootstrap from your server" mode are gone,
  and so is `export-serve`.
- No network code: "Fetch from web" is gone. On a fresh install, start the game once online so it caches its
  startup files, or pick a source folder.
- Verify counts only the original hosts the game uses (text the player reads is left alone and not counted).
- Installs patched by tef-modder 0.2 and older are recognised: Apply updates them (moving the old backups from
  `tefmod\` and removing that folder, and putting the changed texts back); Restore works on them directly.
- The zero-contact test script was removed.

## 0.2.0 - 2026-11-30
Fixes for "the server address changed but Connect does nothing" on other PCs.
- Server field: ports other than 80 are refused. The game names its download cache folder after the server, and
  Windows does not allow `:` in folder names, so `host:port` broke login.
- Game folders whose path has non-English characters: the graphs now refer to the local copies by the folder's 8.3
  short name (plain ASCII), because the 2012 engine reads paths in the old Windows code page. If the drive has no
  short names, Apply refuses with an explanation instead of writing a path the game cannot open.
- Missing originals (normal on a fresh install) now open a dialog pointing to Fetch from web / Source folder.
- Applying with "Use local copies" off asks for confirmation: the server must then provide the startup files.
- Patch table: login/save URLs are stored as `http://host` prefix + SHA-256 (no developer test credentials in the
  source). Patching results are byte-identical to 0.1.0; installs patched by 0.1.0 are recognised and restorable.
- Version shown in the window title and `tef-modder-cli --version`; manifest version generated from `Cargo.toml`.
- README: troubleshooting section for "Connect does nothing".

Re-apply after upgrading if the game folder path has non-English characters.

## 0.1.0 - 2026-11-29
First release: custom server, local copies of the startup files (offline bootstrap), Restore default, Verify,
symbol placeholder; GUI and CLI.
