# Changelog

## 0.7.2

- Retire the service implementation. Existing callers temporarily resolve to QA host exports.

## 0.7.1

- Documentation: the owner pass is retired and nothing makes one. The owner door opens only for an app's `<app>-dev` entry.
- Changed: a refusal for want of an owner pass names the way that works, the app's `<app>-dev` entry with `right-ctl qa open`.

## 0.7.0

- Breaking: the default feature `service` needs tauri 2.13. Its Linux code uses `gtk` 0.19 and `webkit2gtk` 3, as tauri 2.13 does, and one app can hold only one version of `gtk-sys`. Cargo resolves every system at once, so this is true on Windows and macOS too. An app on tauri 2.12 stays on 0.6. This ends the `glib` advisory (RUSTSEC-2024-0429).

## 0.6.17

- Added: one optional read order restricted to the authenticated tester of a private dev session.

## 0.6.16

- Added: feature `multiwebview`, for an app that puts more than one page in a window (`tauri/unstable`, `Window::add_child`). The window's own page is found and takes orders once a second page is attached; before, every order answered `window_not_found`. Off by default, and nothing changes for an app that leaves it off.

## 0.6.15

- Fix: on macOS, reading the page no longer acts as a person's click. Before, a read right after `click` cancelled that click for the page, so a link or a copy that needs a click failed now and then; a read also gave the page a click nobody made.
## 0.6.14
- **Security, not compiled:** on macOS a key press waiting on a stalled main thread could fire after the caller had been told it failed, and be sent twice. Keys are now sent only if the main thread takes them within the order's time.
- Fix: the published crate did not compile with `live-window-test`; the file that feature reads is now in the package. Not compiled.

## 0.6.13
Added `isolated_engine`, the dev entry's precheck (its own suite folder, an engine that is a file), moved from a host app. Not compiled.

Added `Control::attach_in_owner_session`, moved from a host app. Not compiled.

Fixed answers a tester needs that a picture cannot give. No order takes a script.

- `ax`: a masked field has the name of its label, as other fields do; before, only `aria-label` and `placeholder` counted. Its value, its `title` and secret text inside a label stay out.
- `caret {selector | role | text}`: whether the caret is inside the element, its offset in characters, whether the selection is empty and whether the element has the focus.
- `errors`: uncaught page errors and rejected promises since the first `errors` order.
- `script_policy`: whether the page's policy refuses `eval`, `new Function` and a script from another address. Only in a dev entry session.
- `dom` also gives `scroll` (nearest scrolling box) and, for a picture, `image` (complete, natural size). `styles` also takes `font-size`, `line-height` and `transition-duration`.
- `dom`, `wait` and `caret` take `frame`, the selector of a frame to search. A frame the page cannot read fails with `frame_unreadable`.
- `storage_clear`: empties the page's local storage, only in a dev entry session.
- Owner order `set_position {x, y, window?}` (coderight#810): moves a window in logical pixels, keeps its title bar on a monitor, replies with the settled position and refuses a maximised, fullscreen or minimised window.
- Owner order `drop_file {path, x, y | selector, role, text}` (coderight#807), Windows only: drops a regular file of at most 16 MiB on a window declared with `dragDropEnabled: false`; folders, links and larger files are refused.
- macOS: `key` with arrows, Home, End, PageUp, PageDown, forward delete and F1-F12 sends AppKit function characters; before, the page read `Unidentified`.
- macOS: `move`, `pointer`, `click` and `drag` without `paceMs` reply only once the page has counted the events (bounded). Their reply adds `effect`: `confirmed` (a read right after sees the new page) or `unconfirmed` (sent, but not counted in time; do not repeat it).
- macOS: `move`, `pointer`, `click`, `drag` and `wheel` have a 10 s deadline and are not sent after it; they fail with `click or pointer input was not dispatched`. A locator's page read counts against it. With `paceMs` the pauses are added to it; an error after something was sent says `partly dispatched, do not retry`, and a release of a pressed button is tried once, waiting at most 2 s.

## 0.6.12

- `Control::text_commands`: registers a list of text commands with one handler. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.6.11

- Windows: `click`, `pointer`, `drag`, `wheel`, `key` and `type` wait for the page's first paint before sending input (rightkit#2472). WebView2 discards a press sent before that, although the order answered `ok`; mouse moves still arrived, so a control looked hovered but was never pressed. The wait ends at once on a painted page or one older than 1.5 s, and an order that finds no paint within 3 s fails with `control_error` and sends nothing.

## 0.6.10

- `admit_dev_entry()` opens the owner door for an app's private dev entry point started by `right-ctl qa open`, without an owner pass (rightkit#2472). Each order must carry the per-run token and come from the program that opened the session, checked with `CallContext::verify_peer_executable`. It links the text `RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT`, which `@rightkit/release` 0.6.120-rc.15 refuses at notarization, Windows signing and every upload. The owner pass is still required everywhere else.

## 0.6.9

- Windows: `native_window_in_with_hidden_png` (#2496, optional, additive) registers a native window like `native_window_in` and also takes a hidden-owner PNG reader. The owner door's `screenshot` answers pixels of that panel only in a hidden owner session, where the service verifies them; a visible session is refused, and no fallback to a desktop capture is added. `native_window_in` and every other registration behave as in 0.6.8.
- The optional `rightkit-automation` dependency now requires 0.7.11 (was 0.7.10).
- macOS and Linux are unchanged.

## 0.6.8

- macOS only: `Control::native_child_window(label, find, read_ax, read_png)` registers a window of a child process of the same signed app that renders a hidden, offscreen, read-only panel of its own, for authenticated owner QA (RightKit#1978, Prana#791, Prana#888). The owner door's `ax` and `screenshot` ask the child's callbacks for the evidence instead of reading the desktop, so the host needs no Accessibility or Screen Recording grant for it, and nothing falls back to those grants when a callback answers nothing, panics or is refused.
- `find` is `fn() -> Option<(u32, isize)>`, as for `native_window_in`. `read_ax: fn(u32, u32) -> Option<serde_json::Value>` returns the root of the live native node tree of the child's own AppKit view in the `ax` node schema; `read_png: fn(u32, u32) -> Option<Vec<u8>>` returns a PNG of that same view. Both get the pinned process id and `CGWindowID`.
- A callback runs only in a hidden owner session (a visible one is refused), only for an authenticated owner `ax` or `screenshot` request, and only after the same proof as `native_window_in`: positive ids, a bundled application with a bundle identity, path and start time, and exactly one window with that id owned by that process. After the read the service asks `find` again and proves the same process, window, bundle identity, start time and path; otherwise it returns an error and no evidence. `visible` and `frame` still come from the window list.
- Refused with a fixed message that repeats nothing the child sent: a tree with a secure node, an editable node (`set_value` or `insert_text`), a field outside the node schema (such as `truncated`), a wrong type, more than 6000 nodes, more than 40 levels, a text over 4096 bytes or more than 4 MiB of text in all; an image over 8 MiB, or without the PNG signature, the `IHDR` first chunk or the `IEND` last chunk.
- The child is trusted for what it returns: its view must show only non-sensitive, read-only controls, with no editable or secure field and no data of the user, and both callbacks must read that one view. The service neither masks nor redacts it. `native_input` is still refused, and no command, entitlement, input or access to another window is added.
- `native_window_in` and every other registration behave as in 0.6.7. Windows and Linux are unchanged; the method does not exist there.

## 0.6.7

- `native_window_in(label, find)` now registers a window on macOS (RightKit#1978, Prana#791); before, the finder was discarded and every native label answered `no_such_target`. The owner door's `ax` and `screenshot` read it, with the same redaction as on Windows: secure fields are withheld from `ax`, and `screenshot` masks them and fails closed when it cannot.
- `find` returns `(pid, CGWindowID)`. Both must be positive and fit (`i32`, `u32`); anything else is refused. Before reading, the service looks the application up by that pid (`Platform::app`, so an accessory application, activation policy 1, which the application list leaves out, is found) and proves that it has a bundle path, a bundle identity and a start time, and that exactly one window has that id and is owned by that pid. After the reads it asks `find` again and proves the same pid, window, bundle identity, start time and path; a swapped window, a reused pid or a restarted application returns an error and no evidence (a screenshot is deleted unread).
- macOS reads change nothing: `ax` and `screenshot` use `rightkit-automation` 0.7.10's `snapshot_passive` and `screenshot_report_passive`, which do not wake the target, set `AXManualAccessibility` or write any attribute. `native_input` on a native window answers `bad_request`. Nothing is posted and no window is focused or raised. A Chromium, Electron or WebKit application that builds its tree only when asked may therefore show a sparser tree. A node's `description` keeps `AXDescription` and appends each distinct non-empty `AXHelp` line as a new line (the help alone when there is no `AXDescription`); `AXHelp` is never read on a secure node. The window's application may be a regular or an accessory application and must be on the Accessibility and Screen Recording grants of the host; otherwise the read fails closed.
- Requires `rightkit-automation` 0.7.10.
- Windows behaviour is unchanged. Linux still answers `no_such_target` for every native label.

## 0.6.6

- Replaced the owner's macOS Secure Enclave public key in `OWNER_KEYS`: the previous QA key handle is missing on the owner's Mac. The Dell TPM key, the Linux development keys and all verification code are unchanged.
- A pass signed by the previous macOS key no longer verifies. The owner must issue a fresh pass with the new key, and an app must be rebuilt with rightkit-control 0.6.6 or later to accept it; builds on 0.6.5 or earlier refuse the new pass.

## 0.6.5

- A `storage` order on the owner door reads one page `localStorage` key: `{"key": "<name>"}` answers `{"ok": true, "key", "value"}`, with `value` null when the key is unset. It reads only keys the app names with `Control::readable_storage_keys(&[...])`, which are to be keys whose values are not secret (a settings flag, never a token). Every other key, and every key on an app that names none, is refused with `not_allowed`. It is a read: no effect gate, no input lease (proposal 26, orthic#36).

## 0.6.4

- The owner door on Linux (ruling K9, orthic#36): `control-<app>-owner` is hosted under the same rule as on Windows and macOS (owner pass verified, then the run's token file, the pass checked again on every order). Page orders, input, wheel, viewport, screenshot and focus drive the WebKitGTK view: input is GDK events delivered to the view (button, motion, key, smooth scroll); JavaScript runs through `webkit_web_view_run_javascript`, and a wait's promise is read back without needing WebKitGTK 2.40; screenshots come from the view's own snapshot. Native-window orders answer `no_such_target` on Linux, as on macOS.
- A hidden run's window is mapped off every screen (transparent, skip-taskbar, no window-manager focus), because WebKitGTK takes input only in a mapped view; see "Hidden windows on Linux" in the README.
- `pass::pass_path` and `pass::machine_facts` on Linux: `~/.config/RightKit/owner-pass` (home from the account database), SHA-256 of `/etc/machine-id`, the decimal user id.
- On Linux, `pass::verify` also accepts a pass signed by one of `pass::LINUX_DEVELOPMENT_KEYS` (ruling K12, bogusyogi/orthic#48), one development key per cloud lane that runs Linux journeys, each lane holding its own private half. They are compiled in on Linux only, so Windows and macOS builds neither carry nor trust them; `OWNER_KEYS` holds only the owner's keys everywhere. `@rightkit/release` refuses any Linux release that carries one of them or lacks the owner's real Linux key; that key replaces them before the first Linux release.
- Linux dependencies of the `service` feature: `webkit2gtk`, `webkit2gtk-sys` (`v2_22`), `gtk`, `gtk-sys`, `gdk-sys`, `cairo-rs` (`png`) and `javascriptcore-rs-sys`, the versions Tauri 2 already links; and `libc`. JavaScript runs through the C call `webkit_web_view_run_javascript`, present in every WebKitGTK 2.x, so the crate builds the same whether or not the 2.40 binding is enabled in the graph.

## 0.6.3

- Release code reads no QA option variable (rightkit#2003). Gate 0.6.97 Tier 1 t8 refused pulse-hub.exe because the binary held the deny-listed selector name `RIGHTKIT_QA_HIDDEN`. The owner session now takes hidden, mute and the window label from the per-run control token file it already reads: the first line is the token, then optional `hidden=0|1`, `mute=0|1` and `label=<window>` lines. Any other line refuses the door. `RIGHTKIT_QA_HIDDEN`, `RIGHTKIT_QA_MUTE` and `RIGHTKIT_QA_WINDOW_LABEL` are gone; `RIGHTKIT_QA_CONTROL_TOKEN_FILE` alone names the file. `token::parse` and `token::Launch` are public, and `token::load` returns `Option<Launch>`.
- `PROTOCOL` is 2: a runner older than rightkit-qa 0.10.22 (env options) is refused on `health`, instead of launching a visible, unmuted app.

## 0.6.2

- `rightkit_control::PROTOCOL` (1): the control protocol number, exported for the gate's control-service pin and reported as `protocol` in both doors' `health` reply. The first release that exports it.
- Owner-door order `timing` (read-only): the page's navigation entry and paint entries (`first-paint`, `first-contentful-paint`) from `performance.getEntriesByType`, computed in `page_probe.js`.
- `dom` takes `styles`, a list of CSS properties from `outline-style`, `outline-width`, `outline-color`, `color`, `background-color`, `box-shadow`, `opacity`, `visibility`, `display`; each match returns their computed values in `style`. Any other name is `bad_request`.

## 0.6.1

- Add the owner-door order `native_input` for a window registered with `native_window_in`: `{label, action: "click"|"move"|"key"|"type", target: "<automation id>" | {x, y}, text?, key?}`. Windows only, owner door only, behind the owner pass and the run token like every owner order; the public door never offers it, and it is refused for a `native_window` (own-process) label.
- It posts window messages to the registered HWND and never uses `SendInput`, so a background run does not move the user's cursor or take focus: `click` posts `WM_MOUSEMOVE`, `WM_LBUTTONDOWN`, `WM_LBUTTONUP`; `move` posts `WM_MOUSEMOVE`; `key` posts `WM_KEYDOWN` then `WM_KEYUP`; `type` posts one `WM_CHAR` per UTF-16 unit. The reply names the mechanism.
- An automation-id target resolves to the centre of the element's UI Automation frame, the frame `ax` reports. A `{x, y}` target is in screen pixels, the same space as `ax` frames. A point outside the window is refused.
- Refused when the window's process is not the registered one, or the window is hidden, minimised or off screen.
- `action: "chord"` with `key: "alt+space"` (modifiers `ctrl`, `alt`, `shift`, `win`; then one key) and `requires_idle: true`, for an app's global hotkeys, which a posted message never triggers. It is the one `native_input` action that sends real system input (`SendInput`, modifiers down, key down and up, modifiers up, in one call). Checked right before sending: the user has been idle at least 30 s (`GetLastInputInfo` against `GetTickCount`), and no full-screen app is in front (`SHQueryUserNotificationState` busy, Direct3D full screen or presentation mode, or a caption-less foreground window covering its monitor). Otherwise nothing is sent and the reply is `{ok: false, code: "user_active", idle_ms, reason: "idle" | "fullscreen", required_idle_ms}`. The foreground window and the cursor position are recorded first and restored after `settle_ms` (default 250, at most 2000) for the chord's effect; the reply's `restored` says what was put back. A chord without `requires_idle: true` is refused. The same window gates, owner pass, run token and input lease as the other actions apply.
- `action: "click"` takes `button: "left" | "middle" | "right"` (default left). Posted, it sends `WM_MBUTTONDOWN`/`WM_MBUTTONUP` with `MK_MBUTTON` for middle and `WM_RBUTTONDOWN`/`WM_RBUTTONUP` with `MK_RBUTTON` for right, after the `WM_MOUSEMOVE`, as left does; the reply names the `button`. A posted message never reaches a low-level mouse hook (`WH_MOUSE_LL`), so a click that must be seen by one adds `requires_idle: true`: it then goes through system input (`SetCursorPos`, then `SendInput` of the button down and up at the point), under the same guards as `chord` (idle at least 30 s, no full-screen app in front, otherwise `user_active` and nothing is sent), and the foreground window and the cursor are restored after 250 ms; the reply's `mechanism` and `restored` say so. A system-input click lands on whatever window is on top at that point.
- No chords on `key`: a posted message cannot set modifier state, so `key` takes one key (a letter, digit, `enter`, `escape`, `tab`, `space`, `backspace`, `delete`, `insert`, an arrow, `home`, `end`, `pageup`, `pagedown`, `f1` to `f12`).
- The Windows dependency gains the `Win32_Graphics_Gdi`, `Win32_System_SystemInformation`, `Win32_UI_Input_KeyboardAndMouse` and `Win32_UI_WindowsAndMessaging` features.
- macOS builds again: `native_input` is a Windows module, and the owner door (macOS since 0.6.0) named it on every platform; on macOS it is now an empty stub over the uninhabited `NativeTarget`, like `native_window` (found by publish 46965596624, xcode verify).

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
