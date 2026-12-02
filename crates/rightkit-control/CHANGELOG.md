# Changelog

## 0.6.0

- The owner door on macOS: `control-<app>-owner` is hosted on a Mac under the same rule as on Windows (owner pass verified, then the run's token file, the pass checked again on every order). Page orders, real input, viewport, screenshot and focus drive the WKWebView; `focus` never brings the app forward or shows a hidden window. Native-window orders answer `no_such_target` on macOS.
- `pass::pass_path` and `pass::machine_facts` on macOS: the pass lives in `~/Library/Application Support/RightKit/owner-pass`, the machine id is the SHA-256 of the hardware UUID text, the account id is the decimal user id.
- `OWNER_KEYS` gains the Mac owner key (P-256, Secure Enclave).

## 0.5.1

- Add `Control::native_window_in(label, find)`: `find` returns the `(pid, hwnd)` of a window in another process of the same app (a separate Win32 process such as a notch). The owner door's `ax` and `screenshot` for that label look the window up under the given pid. Read-only and owner door only, exactly like `native_window`, which is unchanged; no input order reaches a native window.

## 0.5.0

- The control service (ADR-0005 revision 6): `builder`, `Control::product_command`, `Control::allow_signed_app` (another app on the public door, by code signature checked on every call), `Control::native_window`, `Control::build` (a Tauri plugin), `owner_session`, `OwnerSession`, `CommandError`.
- Two endpoints: the public door `control-<app>` (`health`, `command`) and, on Windows only, the owner door `control-<app>-owner`, hosted only after the owner pass verifies and the run's token file is read. The pass is verified again on every owner order; the pass is checked before the token file is opened.
- No `eval` order: `dom` and `wait` send their request to the page as data. No fixtures, seed, mock or data-root override.
- Features: `service` (default) holds the service and its Tauri dependency, so `default-features = false` gives the pass module alone; `wv2-0_39` (default) and `wv2-0_38` select the WebView2 binding on Windows.
- macOS and Linux build the public door only.

## 0.4.0

- A new crate under an old name. Versions 0.1.1 to 0.3.0 were the desktop input crate, since moved to `rightkit-qa-driver` and `rightkit-automation`; none of that code is here.
- The owner pass (ADR-0005 revision 6): `pass::PassRecord` (schema `rightkit.owner-pass/1`), `pass::verify` and `pass::verify_with_keys` (ECDSA P-256 with `ring`, signature checked before the record is parsed), `pass::OWNER_KEYS` (the Dell's security-chip key), `pass::machine_facts` and `pass::pass_path` (Windows; `Missing` and `None` elsewhere).
- The control service and its two doors are not in this version.
