# Changelog

## 0.1.3
- Security (not compiled): `RIGHTKIT_SHELL_HOME` is read only with the new `host-env` feature. A shipped app ignores it, so that variable no longer moves its login entry; `HOME` (macOS and Linux) and `XDG_CONFIG_HOME` (Linux) still do. A QA or sandbox entry that redirects through the variable turns the feature on.

## 0.1.2
- Additive, moved from a host: `windows_run::RunStatus::permission_state`, the status as a settings permission row's word. Not compiled.
- Fix (Windows): a login entry disabled in Task Manager still read as on, and turning it off and on did not bring it back. It now reads as off, and turning it on clears Task Manager's flag. Not compiled.

- Add `add_missing_args`: an own login entry that an older version wrote without arguments gets the configured ones (`--background`). An absent entry stays absent, and an entry that starts another program is left alone. (bogusyogi/mailright#81)
- Fix (Windows): migrating a `tauri-plugin-autostart` entry whose name differs from the app id only in case no longer deletes the entry it has just written. (bogusyogi/mailright#81)

## 0.1.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.0 (unreleased)

- First release (rightkit#956): split out of `rightkit-tauri-shell` 0.7.3 with no behaviour change. The code is the shell's `autostart`, `login_item` modules moved unchanged, so apps without Tauri (an egui host, a C-ABI companion, a menu-bar helper, an overlay app) can use it. `rightkit-tauri-shell` depends on this crate and re-exports it at the old path. Source-level move only: not compiled in this pass.
