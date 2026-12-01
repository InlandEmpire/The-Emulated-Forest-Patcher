# Changelog

Versions follow [semantic versioning](https://semver.org/) (0.x: minor = behaviour or format change, patch = fix).
The version is set in `Cargo.toml` only; the window title, `tef-modder-cli --version`, the exe manifest and the
fetch User-Agent all take it from there.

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
