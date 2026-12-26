# Changelog

## 0.1.4

- Windows: `hello_key` no longer replaces a Windows Hello key. A failed or unreadable `remote.owner.key.status`, or a key Windows cannot open, is now an error (it read as "no key", and `proof` then created a new key over the enrolled one). `proof` creates a key only when Windows says there is none, and enrols the key this computer already holds when the engine does not list it. `bind_key` returns the status error instead of `no_key`. Written, not compiled.
- Verification now goes through `rightkit-credentials` `os_auth`. macOS offers the account password and Apple Watch as well as Touch ID; only a person's own cancel is `Ok(false)` (a failed, locked-out or timed-out check is now an error); a second call while a prompt is open is refused; nothing is prompted while `RIGHTKIT_NO_KEYCHAIN` is set; on Windows a given owner window no longer falls back to a prompt with no owner.

## 0.1.3

- Windows: a second Windows Hello question or prompt no longer ends the process with an access violation. The multithreaded apartment now stays open once used, so the cached class factories stay valid.

## 0.1.2

- Additive (pulse#774 UL-01): `pin_window::pin_dialog_reporting`, which reports a failed `RegisterClassW` or `CreateWindowExW` (operation name and the Windows error) to a caller-supplied function, so a PIN prompt that never appears leaves a trace. `pin_dialog` is unchanged and reports nothing.

## 0.1.1

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (src-tauri app_lock modules).
- Added `pin_window` (Windows): a modal masked PIN entry window moved from `pulse-windows` (Pulse) `unlock_auth.rs`.
- Added Windows `hello_key`: Hello owner-key enrolment, binding and signing over an `OwnerEngine` trait, moved from the Pulse hub (`hello.rs`).
