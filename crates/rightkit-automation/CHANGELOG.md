# Changelog

## 0.7.15
- Security, Windows quick fill: a focus move between reading the field and starting to watch it was not seen, so a username or password could be typed into another field. The field is now read again after watching starts, also after Tab, and a difference stops the fill. Not compiled.
- macOS: a focus recheck still in progress was answered as "the editor changed", so a dictation was refused although focus had not moved. It now reads as pending and the caller waits. Not compiled.
- Additive, moved from a host, written, not compiled: `owner_view`, the introduction, replies, last-frame pictures and off-screen check of a window shown only to the program that started the host.
- Security, not compiled: on Windows a Document with neither a ValuePattern nor a TextEditPattern does not get the cap `editable`.
- Security, not compiled: a node that text can be written into has the cap `editable`, and `classify_risk` reads "bin" and "empty" as deleting.
- Additive, not compiled: `Automation::set_key_gate` looks at the focused control just before keys or text are posted and can stop them.
- Windows `win::console_helper` (feature `console-helper`): the helper process that runs `console_tab::focus`, its launch, time limit, outcome log and argument parsing. Moved from a host. Not compiled.
- Additive, moved from an app, written, not compiled: `macos::bundle_window::BundleWindows`, a window proven to belong to one application bundle. Written, not compiled.
- Windows `desktop::windows::read_clipboard_text` no longer reads past the clipboard allocation when another app's text has no terminating NUL. Not compiled.
- `offscreen::end_active` off the main thread keeps the session, so it can still be ended and the window restored. Not compiled.
- macOS `offscreen::active_report` returns `None` off the main thread instead of messaging the window. Not compiled.
- macOS `background` releases the Accessibility references leaked by `ax_find` and `ax_make_key`. Not compiled.
- macOS `desktop` and `background`: an Accessibility value that is not an array is no longer read as one (`AXChildren` in the focus harvest and focus context, `AXWindows` in `background`). Not compiled.
- Windows `input_watch`: a hook thread that does not report within two seconds is no longer joined, which could block for good. It keeps the one-hook permit until it ends, so a second watch cannot start beside it. A stop message that is not accepted no longer leads to a join that could block; the thread keeps the permit. The thread creates its message queue before it reports. Not compiled.
- Security: a launch spec that is a network or device path (two leading slashes in any mix) is refused from its text, before the disk is asked. On Windows `is_file()` contacted that server before the allowlist, and the allowlist compares only the file name.

- Compatible number kept on purpose: the trait `Platform` gains the required method `activate_window`. Only this crate implements the trait.
- Windows `win::shown_chat`: `TypingRequest`, `TypingOutcome` and `type_request`, moved from a host. Not compiled.

- Windows `win::spot_target`: the frontmost window of a named app and its focused control. Moved from Pulse's `windows/src/spot_takeover.rs`. Not compiled.
- Windows `win::console_tab::focus`: bring forward the console window or terminal tab that runs a process. Moved from Pulse's `windows/src/terminal_focus.rs`. Not compiled.
- Windows `win::shown_chat::send_into_shown_chat`: show one conversation of a desktop chat app while its owner is idle, run the send step and give the foreground back. Moved from Pulse's `windows/src/phone_typing.rs`. Not compiled.
- Additive, moved from a host. `win::shown_chat::serve_typing` with `TypingQueue` and `TypingPlan`: takes typing requests, types them and reports each outcome, trying the report once more after 500 ms. Depends on `rightkit-wait` on Windows. Not compiled or run.

## 0.7.14

- Additive. `desktop::quick_fill::{Menu, MenuWords}` turn an `Offer` into picker entries in the app's words and read the choice back as a `Pick`. Moved from an app.
- Additive. `desktop::quick_fill` makes its own `vault.matches` and `vault.reveal` calls and reads their refusals, over a connection the app supplies.

- Added `Platform::activate_window`: brings an app forward with one named window of it on top (bogusyogi/pulse#355).
- Added `window_at` to `WinPlatform` and `MacPlatform`: the window that would receive a click at a screen point, tool and untitled windows included (bogusyogi/pulse#355).
- Windows `win::chat_send::send_message` (#2463): type one message into a desktop chat app's composer and press Send through `Automation::act` at the semantic tier, without raising the app. It refuses on an ambiguous composer or an existing draft, and reports a send it cannot confirm as unknown.
- A Windows snapshot node whose `ValuePattern` value cannot be read now carries the `value_unreadable` capability, so it is not taken for empty.
- Added `png::crop_packed`: cuts a part out of a PNG, scales it down to a longest edge and writes it compressed, so a region picture is small enough to send to a phone (bogusyogi/pulse#355).

## 0.7.13

- `log_window_queries_to`: a host-given sink for window query logs. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.7.12

- New `desktop::quick_fill` (Windows, feature `desktop-context`): the one-at-a-time fill flow over ports that the app supplies: pin the target, match, pick, prove the target again, reveal, type.
- `FillRefusal` texts for the app's own window and an elevated target no longer name a product.

## 0.7.11

- macOS `bundle_app` (#2495): when a direct child of the host process has no `launchDate` from `NSRunningApplication`, the start time is read from the kernel's process record for that PID (its birth time) instead of being left empty. A direct child therefore still yields a bundle identity, path and start time, and the checks that compare the start time before and after a read can prove the same process. A PID the kernel does not report keeps the previous behaviour (no start time). Windows and Linux are unchanged.

## 0.7.10

- Add `Automation::snapshot_passive` and `Automation::screenshot_report_passive` (additive): the same reads as `snapshot` and `screenshot_report`, with the same kill switch, allowlist, admission, secure-field handling, redaction and fail-closed behaviour, but they never call `Platform::wake`, so on macOS they do not set `AXManualAccessibility` or change anything else in the target. A Chromium, Electron or WebKit app may return a sparser tree than `snapshot` would. `snapshot`, `screenshot` and `screenshot_report` are unchanged and still wake the target.
- A passive snapshot is marked `truncated` also when a node at the depth limit still has children, and when a child cannot be read, so `screenshot_report_passive` refuses to capture a tree it could not verify in full. Non-passive snapshots are unchanged.
- macOS, passive reads only (additive `Platform::read_passive`, default `read`): a node's `description` keeps `AXDescription` and appends each distinct non-empty `AXHelp` line as a new line (with no `AXDescription` it is the help), so a SwiftUI label and its `accessibilityHint` `key=value` lines both reach the reader. `AXHelp` is never read on a secure node. `read_node`, interactive `snapshot`/`screenshot`, Windows and Linux output are unchanged.

## 0.7.9

- Add `desktop::verified_fill` (Windows, feature `desktop-context`; additive): fill a credential into the app the user was working in, and only into it. `capture_foreground` pins the foreground process instance (pid, creation time, image path, package family), window and focused field (UIA runtime id, password flag, web origin or native) before any picker is shown, and refuses the host's own process, a frame-hosted UWP app, an elevated target (no UIPI bypass), a non-text field and an unreadable origin. `ForegroundSnapshot::arm` brings the same window back after the picker closed, requires identity, field, origin and password flag to equal the snapshot, and anchors the focus-continuity observer. `ArmedTarget::{type_text, type_secret, tab_to_password_field}` type in 8-unit `SendInput` chunks and, before each chunk, check that the physical modifiers are up and that the WinEvent history holds no foreground or same-process focus event since the anchor; a secret is typed only into a password field, and the field after a Tab is read back (same page, password) before the anchor is renewed. Every doubt is a typed `FillRefusal`; there is no clipboard or other-window fallback. `pick_native(&[PickerEntry])` is a plain Win32 popup menu (no text entry, no webview). Windows features added to the `windows-sys` dependency: `Win32_Security`, `Win32_Storage_Packaging_Appx`. Written, not compiled or run; macOS has no counterpart yet (team-id extraction from a running pid is not in RightKit).

## 0.7.8

- Implement the hands interface (HND-2; additive, nothing is wired into `act`, no switch is turned on here): module `hands`. `MachineForegroundLease` is the in-memory `ForegroundLease`: one holder for the whole machine, epoch-fenced, optional ttl; the owner's input parks it as `TakenBack` and no agent can acquire it then (`UserInControl`, even with `takeover`); `resolve` re-holds it under the same epoch (`Resume`), leaves it parked (`Ask`) or frees it (`Abandon`); a rung that does not take the foreground is refused. `HeldStep` ties one grant to an `OwnerInput` reading (`check` before each event parks the lease and answers `UserInControl`; `resolve` re-reads the count on resume; dropping releases only a lease still held). `Hands::run` climbs the ladder from the cheapest rung the `LadderPlan` allows, moves up only on `Unsupported` or `NoTier`, takes the foreground only for the screen rung, and returns every attempt in a `Climb` (`Done`, `Exhausted`, `Interrupted { epoch }`, `Failed`). The step chooser is still only the seam and is not called.
- Add the action-ledger method (HND-2, reuse map): `ActionLedger` (bounded per app, content-free `LedgerEntry`; `LedgerState` keeps delivered apart from verified, from `verify::Verdict`), `CaptureTickets` (the one-use id a pixel click carries from its capture) and `resolve_unique` with `ResolveError` (not found, ambiguous, stale; `From<ResolveError> for Error`). Written, not compiled.

## 0.7.7

- Add the hands interface in `lease` (HND-1; additive, types only, nothing is wired into `act`): `Rung` and `LADDER` (api, browser, accessibility, screen, cheapest first) with `LadderPlan` (how far up a task may go); the machine-wide `ForegroundLease` trait with `ForegroundState` (free, held, taken back), `ForegroundGrant` and `OnTakeback` (resume, ask, abandon), so the owner's own input parks the lease and the step resumes or asks; and the `StepChooser` seam (`StepContext`, `Candidate`, `StepVerdict`: pick from a closed list, done, stuck, destructive, needs text) with `StepVerdict::checked` closing the list. No chooser is installed by default. The per-pid `Lease` fence is unchanged. Written, not compiled.

## 0.7.6

- Add `win::clipboard_text::eager_text_formats(text)` (Windows): the Unicode, ANSI, OEM and locale clipboard formats of a text, built before the clipboard is opened so publishing all four under one open prevents the automatic format synthesis on close. The desktop clipboard write (`desktop::windows`) uses it instead of its own encoder; behaviour of that write is unchanged. `rightkit-clipboard-history` writes its text through it as well.
- `eager_text_formats` derives the ANSI and OEM code pages from the thread locale (`GetLocaleInfoW` default ANSI and OEM code page) instead of the system defaults, so the ANSI, OEM and `CF_LOCALE` entries agree on non-default locales.
- Add `desktop::windows::try_restore_general_clipboard_if_unchanged(&snapshot, expected_sequence) -> ClipboardReplaceOutcome` (`Written`, `Changed`, `Unavailable`, `LossySnapshot`, `Partial`): restores a Win32 clipboard snapshot without consuming it, so a caller keeps the original through contention or a partial write; all native handles are prepared before the clipboard is cleared, and the sequence is read under the guard. `restore_general_clipboard_if_unchanged` keeps its signature and its partial recovery of a lossy snapshot.

## 0.7.5

- Detection of the owner's own input (AG-12, RK-13; additive): module `input_watch` with the `InputWatch` trait (a count of the owner's own keyboard and mouse events, `None` when unknown), `OwnerInput` and `SystemInputWatch`. macOS reads the HID system state counters (the agent's HID-posted foreground events raise them too, so the count is re-based after each of its own events); Windows runs a low-level keyboard and mouse hook on one dedicated thread and counts an event only when its injected flag is clear (it reads that flags word only, never a key code, position or character; one live watch per process); elsewhere the count is unknown, never "no input". `Automation::set_input_watch(Option<Arc<dyn InputWatch>>)` turns it on (off by default): `act` then stops before any tier, and before each foreground event, once the owner has used the keyboard or mouse since the act began, restores the previous window and returns the new `Error::UserInControl`. A new `Error` variant, so an exhaustive match over `Error` in another crate needs an arm. Design decision for Adrian: whether an agent may watch the owner's input at all, and whether a low-level hook on Windows is acceptable (it observes every key and click system-wide to count them). Unverified: that `SetCursorPos` and the crate's own `SendInput` events carry the injected flag so they are not counted, and that macOS HID-tap posts raise the counters as assumed. Written, not compiled or run.
- Windows, per-event foreground check (AG-12, RK-13): `WinPlatform::foreground` confirms the target process is still the foreground process before every event and returns `FocusMoved` instead of sending into another window. Written, not compiled.

- Truthful restore (AG-12, RK-13; behaviour fix): the foreground tier of `act` now brings the previously frontmost app back after a failed event too, not only after the last one succeeded, and reports the result: the success detail reads `focus restored` or `focus NOT restored` (it said `focus restored` whatever `restore_front` returned), and a failed event whose restore also failed returns a `Platform` error saying the previous window could not be brought back. Written, not compiled;.

## 0.7.4

- Add `verify` (AG-11, RK-13; additive): `observe_compare(observe, act, delta)` and `compare` take an observation before and after an action and answer `Verdict::Effect`, `NoEffect` or `Unmeasured` (an observation that could not be taken, or a truncated one with no other change, is never a no-effect). `Automation::act_verified` wraps `act` with a before and after snapshot of the window (`WindowState`: node id, role, name, value, enabled, focused node; frames ignored) and returns `VerifiedOutcome`, whose `done()` is false when the verdict is `NoEffect`. `act` itself is unchanged.
- `act` with `strict_focus` now runs a `FocusWatch` over the whole ladder, so a foreground steal that is undone before the final read sets `focus_moved` and fails with `FocusMoved`. An unmeasured watch never claims a move. Without `strict_focus` nothing changes. `FocusWatch` now stops its thread when dropped without `finish`. Written, not compiled.

## 0.7.3

- Add macOS focus reads with host-supplied timing and diagnostics, reusing the existing AX identity and focused-window rules. No Accessibility attributes are written.
- Add `NativeTextTarget` for bounded, verified UTF-16 selection on Windows & macOS. Selection requires an exact full-field match in the retained focused control and reports whether a failed readback could safely restore the original selection. Callers must verify the full field and selection again immediately before editing.

## 0.7.2 (unpublished)

- Add Windows UI Automation editor probes & retained focus restoration behind `desktop-context`. A replaced worker keeps its own COM instance until teardown. Restore requires current membership in the captured window, with an explicit outcome for an issued call that could not be confirmed.
- Add bounded, pane-specific WezTerm verification. Saturated or timed-out pane probes return unknown. Existing macOS paste event evidence is retained.

## 0.7.1 (2026-11-19)

- Added read-only macOS `desktop::macos::physical_modifier_state`: both sides of Shift, Control, Option & Command plus Fn from Quartz HID state. Denied monitoring, Secure Input, unavailable console/session/source & inconsistent reads return typed unknown errors. No prompts, observers, input posting or content logging; native qualification pending.
- Added single-use prepared keyboard batches on Windows & macOS: paste, Return, Unicode text & Backspace. Preparation injects nothing; dispatch posts prebuilt input without modifier waits, lookups or allocation. Existing APIs remain available; native qualification is pending.
- Added Windows `win::uia::{point_link_state, PointLinkState}`. Only complete, readable walks to desktop root prove `NotLink`; errors & ancestor limits return `Unknown`. Existing boolean helper behavior stays unchanged.
- Added `desktop::paste_event_probe`: bounded, target-PID, listen-only evidence for host-tagged Cmd+V transitions on macOS, behind `desktop-context`.
- Probe rejects zero tags, caps event count/lifetime & honors user-disabled tap state; Drop stops & joins its run loop.
- Windows UIA worker & WezTerm extraction withheld pending safe provider cancellation. macOS build & installed behavior require qualification.

## 0.7.0

- The `paths` feature depends on `rightkit-roots` (for `Suite`) instead of `rightkit-daemon`. No behaviour change.

- Breaking for dependents: dependency requirements `rightkit-daemon` 0.5 -> 0.8. 0.6.8 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.7.0 instead of changing 0.6.8 in place (#1572). No source change in this crate since 0.6.8.

## 0.6.8

- Docs: the `secret` module links `Action::FillSecret` by its crate path; the doc build (`-D warnings`) failed on the unresolved link.

## 0.6.7 (unpublished)

Removed (breaking): `mock::MockPlatform`, `MockState` and `MockEl`, the simulated desktop, and `PlatformKind::Mock` (Adrian, 2026-11-03: "no dummy data, no fucking made up shit. real data."). Only the real `macos` and `windows` platforms remain.

Code-only: nothing here was compiled or run when written (no compile in this pass); the gate and the Windows build are the verification. Adds enum variants (`Action::Drag`, `Action::FillSecret`, `InputEvent::Drag`): code that matches `Action` or `InputEvent` exhaustively outside this crate needs new arms; constructing and calling code is unaffected. `Platform` gains two methods with defaults.

- **New (all OSes): `Action::Drag { from, to, steps }` (#856).** A left-button drag through `Automation::act`, with the same gates as every effect (kill switch, allowlist, lease fence, freshness guard, risk label of the element at the start, admission). Pointer tiers only (targeted, foreground); `from: None` starts at the element or window centre; `steps` is clamped to `1..=MAX_DRAG_STEPS` (200). macOS posts mouse moved, down, dragged and up `CGEvent`s (pid-addressed or HID, pointer restored after a HID drag); Windows posts `WM_MOUSEMOVE`/`WM_LBUTTONDOWN`/`WM_LBUTTONUP` to the child under the start point (targeted) or moves the cursor with `SendInput` button events (foreground, cursor restored). The button is always released, also when a step fails.
- **New (all OSes): `Action::FillSecret { secret, origin }` and `Automation::fill_secret` (#857).** The owned route to write a secret into a password or card field, which the engine otherwise refuses. Needs an element, the freshness guard on, a text-like target and an origin: the page URL or origin for a web field (macOS: the nearest `AXWebArea`'s `AXURL`; Windows: the nearest `Document`'s URL value), the app id for a native field. The engine reads where the field lives (`Platform::field_origin`) and refuses on a mismatch or when it cannot tell. Tier 1 only (`Platform::secret_write`: `AXValue` on macOS, `ValuePattern.SetValue` on Windows), never keystrokes or the clipboard. The value lives in `Secret` (redacted `Debug`, zeroed on drop, 1..=4096 bytes); `Action::payload` is `None`, so receipts, journal events and the admission request never carry it (the admission target names the origin only); it is not read back. New `secret` module (`Secret`, `FieldOrigin`, `origin_of_url`).
- **New (macOS): `macos::ax::El::parameterized_raw(attr, &Cf)` and `El::text_marker_string(TextMarkerRange, max_utf16_units)` (#1030).** `parameterized_raw` wraps `AXUIElementCopyParameterizedAttributeValue` and returns the single retained CF result (released on drop) or the raw `AXError`; read-only, not gated, honours the element's messaging timeout. `text_marker_string` reads `AXTextMarkerRangeForUIElement` or `AXSelectedTextMarkerRange` then `AXStringForTextMarkerRange`, walking up to 16 `AXParent` ancestors and cutting to a UTF-16 budget. The private reader behind `field_text` now shares the same path.
- **New (Windows): `win::ime` (#434).** `compose(hwnd, text)`, `commit(hwnd)`, `cancel(hwnd)` (IMM32 `ImmSetCompositionStringW`, `ImmNotifyIME`) and `candidate_rect(hwnd)` (the visible IME candidate window's rectangle). IMM32 contexts belong to the window's process, so the three composition calls work on windows of this process and return `Unsupported` for a foreign window; `candidate_rect` only reads geometry and works for any. IMM32 has no cursor setter, so `compose` returns the cursor the IME holds instead of taking one. The `TaskDialog` click and MSAA default action parts of #434 were already in 0.6.x.
- **New (all OSes): `screen::capture_region` and `capture_region_strict` (#412).** A PNG of a screen rectangle (macOS `CGWindowListCreateImage`, Windows `BitBlt` with `CAPTUREBLT`). Refuses under the kill switch, for an unbounded rectangle, and when the capture-safety probe of the frontmost app finds a secure surface (`_strict` also when it could not decide). Not redacted; see the module docs. A failed capture removes any partial file.
- **New (all OSes): `foreign` (#412).** `foreground_window()` and `place_window(window_id, frame)` move and resize the user's own window outside the allowlist, refusing the always-denied apps (`policy::always_denied`, new), non-normal windows, bad sizes and the kill switch. macOS through AX position and size; Windows through `SetWindowPos`, restoring a maximized window first.
- **New (all OSes): `clipboard` (#412).** `sequence()`, `read_raw(&RawLimits)` (every format's bytes by name; handle-only formats and anything over the limits listed under `skipped`) and `watch(callback)` (Windows `AddClipboardFormatListener` on a message-only window; macOS 100 ms `changeCount` poll). Content the copying app marked private (Windows `ExcludeClipboardContentFromMonitorProcessing`, zero `CanIncludeInClipboardHistory` or `CanUploadToCloudClipboard`; macOS `org.nspasteboard.ConcealedType` and 1Password's marker) is withheld: `concealed: true`, names only. Dropping the watcher stops and joins its thread.
- **New (Windows): `win::dropfiles` (#412).** `accept_drops(hwnd, accept)` (`DragAcceptFiles`) and `unsafe take_drop(wparam) -> Dropped { paths, point, non_client }`, decoding one `WM_DROPFILES` and releasing it. Receiving side only. macOS has no equivalent primitive (AppKit drops go through a window's `NSDraggingDestination`, owned by the host's UI layer).
- **Already in 0.6.x (#412):** the PII checksum detectors and wider label word lists are `sensitive::sensitive_value` and `sensitive_label` (0.5.x), and foreign window placement primitives are `win::set_window_frame` and `macos::ax::El::set_frame` (0.4.2); `foreign` adds the foreground lookup and the safety boundary on top.
- Cargo: `windows` features `Win32_System_LibraryLoader`, `Win32_UI_Input_Ime` and `Win32_UI_Shell` added.

## 0.6.6 (unpublished)

- `RawInput::key_down` and `key_up` fill the hardware scan code from the virtual key when sent, so scan-code-mapped windows (WezTerm) receive the key (#689).

## 0.6.5 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.6.4 (unreleased)

- New `desktop-context` feature and `desktop` module, moved from HeardRight `heardright_platform`: stop-time focus continuity capture and validation, clipboard staging with exact generation tracking and full-format restore, frontmost-window identity through an isolated helper, window text harvest and native text writes (macOS, Windows). `macos::set_own_window_owner_prefix` names the host's own windows. Existing API unchanged.

## 0.6.1 — 2026-10-23

- **Fix (Windows, #930): `win::bounded` lanes refuse while busy.** `with_deadline` and `with_deadline_security` documented that a caller arriving while an earlier call is stuck returns `None` at once, but the one-slot queue accepted it and it waited out its whole timeout. Each lane now carries a busy flag, set when a call is accepted and cleared when its job finishes, panics or is dropped. A caller arriving while any earlier call on the same lane is still running (stuck or not) now gets `None` at once instead of a late `Some` (or a full-timeout wait); for the security lane `None` means "not proven safe". Cleared before the reply is sent, so a caller that calls again right after a reply is never refused. Found by HeardRight's `windows_uia_probe_timeout_saturates_lane_and_recovers`.

## 0.6.0

- BREAKING: the `paths` feature's `per_run_evidence_dir(label) -> Result<(rightkit_daemon::Suite, PathBuf)>` (`src/paths.rs:7`, `:20`) returns a daemon `Suite`. The daemon dependency is 0.4.0 (`Cargo.toml:31`); published 0.5.0 pins `rightkit-daemon ^0.3.0`, so the `Suite` identity changes. Gated behind feature `paths` (`src/lib.rs:54-55`, `Cargo.toml:23`).

## 0.5.0 — unpublished staging

- Raises the rightkit-daemon dependency floor to 0.3.0 for the current dependency API.

## 0.4.4 (2026-10-17)

Breaking only for code that reached into `win::uia::El`'s public field; otherwise additive. Code-only: nothing in this section was compiled or run when written (the Windows items need a Windows build and run), so the Windows CI run is the verification. Requested in rightkit#360 (HeardRight full UIA cutover).

- **New (all OSes): `sensitive` module (#412, first part).** `sensitive_value` refuses text that holds a card number (Luhn), an IBAN (mod-97), a US Social Security number, a US routing number (ABA), an Aadhaar number, a Canadian SIN, a UK National Insurance number or an Indian PAN. `sensitive_label` names credential, card, bank and government-ID fields; `submit_label` names controls that send, buy, pay, publish or confirm. Ported from Pulse's `core/src/remote/sensitive.rs`, with inline tests.
- **Changed (all OSes): `policy::credential_label` and `policy::classify_risk` follow Pulse's word lists (#529).** `credential_label` also refuses PIN, IBAN, SWIFT/BIC, routing, passport, NINO, cardholder, bank account, sort code, national ID, tax ID, identity number, driver licence, expiry date and the other Pulse labels. `classify_risk` adds share, tweet, signup, register, apply and confirm to `Send`, and payment, book, reserve, donate and transfer to `Purchase`. Stricter: more labels now need `ActOptions::confirm`.
- **New (Windows): `win::dialog::task_dialog_click(hwnd, button_id)` (#434, TaskDialog part).** Posts `TDM_CLICK_BUTTON` to a task dialog window, so the named button is pressed without focus or `SendInput`. Code-only; the Windows build verifies it.
- **New (Windows): `win::msaa::default_action(hwnd, child)` (#434, MSAA part).** Runs `IAccessible::accDoDefaultAction` on one child of a window's client object. Window-targeted. Code-only; the Windows build verifies it.
- **Not done (#434, IME part):** `ime::compose`, `ime::commit`, `ime::cancel` and `ime::candidate_rect` need the `Win32_UI_Input_Ime` windows feature, which `Cargo.toml` does not enable. Blocked until that feature is added.
- **Not done (#412, remaining parts):** screen-region capture, clipboard format listener with raw per-format bytes, and `WM_DROPFILES` drop target are new Win32 subsystems. Not written in this change; each needs its own design and a Windows build.
- **Breaking: `win::uia::El` is opaque.** Its field is now `pub(crate)`, so no `windows::Win32::UI::Accessibility::IUIAutomationElement` appears in the public surface. `El` stays `Clone + Send + Sync`. `win::uia` is now a public module. Migrate as follows:
  - Tuple construction `El(raw)` no longer compiles outside the crate. Obtain elements from owners: `uia::element_from_hwnd(hwnd)`, `uia::focused_element()`, `uia::find_by_native_window_handle(hwnd)`, `uia::element_at_point(x, y)`, or walk from one with `El::parent()`, `El::children()`, `El::find_descendant_by_native_window_handle(hwnd)`.
  - Native-field access `el.0.CurrentX()` has no equivalent; use the owner method: `pid()`, `rect()`, `native_hwnd()`, `top_hwnd()`, `has_focus()`, `runtime_id()`, `password_state()` / `is_password()`, `is_keyboard_focusable()`, `is_editable()`, `value_is_empty()`, `value_text()` (unbounded; prefer `read_value_checked(limit)`), `read_document_text_checked(limit)`, `terminal_rows(...)`. For name, role, help text, automation id, enabled and value together, use `uia::read_node(&el) -> Option<RawNode>`.
  - Identity: `uia::same(&a, &b)` replaces `CompareElements` on `el.0`.
  - Consumer audit: no `El(` tuple construction or `.0` field access exists in `genright`, `mailright`, `postright`, `scraperight`, `viewright` or `voiceright` (`src-tauri`) or in the other Legion repositories grepped under `/Volumes/D/claude`. No change is needed there today.
- **Fixed (Windows): editability and bounded fallback reads.** `El::is_editable()` now treats an Edit or Document control as editable only when it is keyboard focusable (#360), and an explicit `ValuePattern` read-only flag always makes the element not editable. `focused_field_context(max_chars)` and `focused_field_raw_text(Some(n))` truncate the `ValuePattern` fallback to `n` UTF-16 units at a character boundary, matching the `TextPattern` path. Breaking only for callers who relied on a non-focusable Document or a read-only Edit counting as editable.
- **New (all OSes): `uia_text::truncate_utf16(text, max_units)`** returns a prefix of at most `max_units` UTF-16 units without splitting a surrogate pair. Unit-tested on every OS.
- **New (Windows): deadline-bounded UIA.** `win::with_deadline(timeout, |deadline| ..) -> Option<T>` runs read-only UIA work on a RightKit-owned MTA worker and returns `None` at the deadline, when the worker is still busy with an earlier stuck call, or for a zero timeout; a job that waited behind a stuck call is dropped instead of run late. `win::with_deadline_security` is the same on a separate worker so a hung content probe cannot starve a password check. `win::with_deadline_mutation` runs a mutating closure on a fresh thread, one at a time; a timeout opens a circuit (`win::mutation_circuit_open()`, `win::reset_mutation_circuit()`) because the detached call may still land.
- **New (Windows): focus and element probes.** `uia::focused_element()` (raw `GetFocusedElement`, not pid-scoped), `uia::find_by_native_window_handle(hwnd)`, `uia::element_at_point(x, y)`, `uia::point_is_hyperlink(x, y, max_ancestors)`, `uia::focused_element_is_password()`, `uia::focused_element_editable()`, `uia::focused_field_context(max_chars) -> Option<FocusedFieldText>`, `uia::focused_field_raw_text(max_chars: Option<usize>)`.
- **New (Windows): `El` methods.** `runtime_id()`, `find_descendant_by_native_window_handle(hwnd)`, `is_keyboard_focusable()`, `is_editable()` (Edit or Document control, writable ValuePattern, or TextEditPattern), `value_is_empty()`, `read_value(limit_utf16)`, `read_value_checked(limit_utf16)`, `read_document_text(limit_utf16)`, `read_document_text_checked(limit_utf16)` (`None` over the limit; the `_checked` forms return `TextRead::{Absent, TooLarge, Text}`; both fail closed unless UIA positively says the element is not a password field), `terminal_rows(expected_pid, expected_window, &TerminalLimits, deadline)` (VS Code terminal `ListItem` rows under the focused Edit's grandparent, single-`List` scope), `set_value_if_empty(text)` and `set_value_if_empty_until(text, deadline)` (refuse unless not-password, writable and empty).
- **New (all OSes): `uia_text`.** `TextRead`, `TerminalLimits`, `TerminalRows`, `TerminalRowCollector`, `FocusedFieldText` and the pure limit and label rules behind the Windows reads, unit-tested on every OS.
- **New (macOS): `macos::ax::El::copy_attribute_raw(name) -> Result<Cf, i32>`** returns the retained CF object and the raw `AXError` code with no grant pre-check and no error mapping. `macos::Cf` is now exported.
- Already published and unchanged: `El::attribute` (0.4.3) and `send_media_key` (0.4.4).

Additive; no existing API changed. Code-only: nothing in this section was compiled or run when written, so the CI run is the verification. Requested in Orthic-Labs/rightkit#290 (HeardRight, heardright#275).

- **New: media and system keys.** `send_media_key(MediaKey)` and `MediaKey::{PlayPause, NextTrack, PreviousTrack, VolumeUp, VolumeDown, Mute}` (module `media_keys`, re-exported at the crate root). One press and release, system-wide, on macOS and Windows; other OS returns `Error::Unsupported`. macOS posts an `NSSystemDefined` subtype-8 event (`NX_KEYTYPE_PLAY` 16, `NEXT` 17, `PREVIOUS` 18, `SOUND_UP` 0, `SOUND_DOWN` 1, `MUTE` 7) built with `+[NSEvent otherEventWithType:...]` and posted with `CGEventPost` to the HID tap; Windows sends `VK_MEDIA_PLAY_PAUSE`, `VK_MEDIA_NEXT_TRACK`, `VK_MEDIA_PREV_TRACK`, `VK_VOLUME_UP`, `VK_VOLUME_DOWN`, `VK_VOLUME_MUTE` in one `SendInput` call. Like the raw Windows input path it checks no focus and writes no receipt; it refuses with `Error::Blocked` while the kill switch (`policy::kill`) is set, and the caller's event marker rides on the posted event. `MediaKey::mac_key_type()`, `windows_vk()` and `parse(name)` are public. The code tables, the `data1` layout and the name parser are pure and unit-tested on every OS; the posting itself needs a Mac and a Windows run (play-pause, volume) and is not tested yet. No Stop key: macOS has no aux key for it.

## 0.4.3

Additive; no existing API changed. Code-only: nothing in this section was compiled or run when written, so the CI run is the verification. Requested in Orthic-Labs/rightkit#177 (CutRight, bogusyogi/CutRight#5).

- **New: capture-safety probe.** `probe_capture_safety(&Target) -> CaptureSafetyReport` (module `capture_safety`) says whether a target app or window is showing a secure or sensitive surface, so a recorder can refuse or mask. The verdict is tri-state: `CaptureSafety::Safe`, `Unsafe(Vec<SafetyReason>)` or `Unknown(Vec<SafetyGap>)`. `Safe` is returned only when every check this OS defines ran and found nothing; a missing permission, a window that is gone, an unreadable or opaque focus, or an OS without a probe gives `Unknown`, never `Safe`. A finding gives `Unsafe` even when other checks failed. `report.evidence` lists each check and its result. Treat `Unknown` like `Unsafe` when you must not capture. `Safe` is not a guarantee: secrets rendered in ordinary views are invisible to these checks.
  - macOS evidence: `IsSecureEventInputEnabled` (system-wide, so it counts against every target); the target app's AX focused element, descended to the deepest focused element, with role or subrole `AXSecureTextField` (needs Accessibility; a web area or group whose inner focus is not exposed is `FocusOpaque`, a gap); `kCGWindowSharingState == 0` from `CGWindowListCopyWindowInfo` (a named window is checked wherever it is, an app target checks its on-screen windows).
  - Windows evidence: `GetWindowDisplayAffinity` of the named window, or of the app's visible top-level windows, `WDA_MONITOR` (0x1) or `WDA_EXCLUDEFROMCAPTURE` (0x11); the focused control is a password field by `ES_PASSWORD` on a focused `Edit`/`RichEdit` control, or by UI Automation `IsPassword`.
  - Other OS: always `Unknown(UnsupportedPlatform)`.
  - The classification (`classify`) and the per-OS value rules are pure and unit-tested on every OS (`src/capture_safety.rs`). The OS reads are not exercised by any test yet.
- **New: AX attribute query path that bypasses the interaction switches (macOS, Orthic-Labs/rightkit#244).** `macos::ax::El::attribute(name) -> Result<AttrValue>`, `attribute_names()` and `attributes(&[..])` read an attribute with its full type and its own error. `AttrValue` (`#[non_exhaustive]`) is `NoValue`, `Str`, `Bool`, `Int`, `Float`, `Point`, `Size`, `Rect`, `Range`, `Element`, `List` or `Other(cf_type_id)`; a missing attribute is `Err(Unsupported)`, no Accessibility grant is `Err(PermissionDenied)`, a hung app is `Err(Platform(-25204, ..))`. Why this is allowed while interaction is disabled: the kill switch (`policy::kill`), `Policy`, the allowlist, admission and leases guard effects (input, writes, actions, focus changes). The query is `AXUIElementCopyAttributeValue` or `...CopyAttributeNames` only: it changes nothing in the target and posts no event. It still needs the Accessibility grant and the element's messaging timeout applies. The older `str_attr`, `bool_attr`, `f64_attr`, `el_attr`, `list`, `frame` and `pid` are also ungated but return `None` for every failure. Pure parts (`AXValue` type codes, `kAXErrorNoValue` against other errors) are unit-tested in `ax.rs`; they and the conversion need a Mac run.
- Confirmed from #188 (names unchanged): `El::set_point(x, y)`, `El::set_size(w, h)`, `El::set_frame(Rect)`, and the caller marker `marker::set_event_marker`, `event_marker`, `is_own_event`, `EVENT_SOURCE_USER_DATA_FIELD` (42).
- Internal: FFI adds `AXUIElementCopyAttributeNames`, `AXUIElementGetTypeID`, `AXValueGetTypeID`, `AXValueGetType` and `CFNumberIsFloatType`.
- Internal: `win::sys::all_top_level` is `pub(crate)`; `win::uia::El::password_state` returns `Option<bool>`; `IsSecureEventInputEnabled` is declared in `macos::ffi` (links Carbon).

## 0.4.2

Code-only change; nothing in this section was compiled or run when written.

Added (Orthic-Labs/rightkit#188):

- **AX write of point and size (macOS).** `macos::ax::El::set_point(x, y)` writes `AXPosition`, `El::set_size(w, h)` writes `AXSize`, and `El::set_frame(Rect)` writes position then size (window move, maximise, restore). They build the `AXValue` with `AXValueCreate`, need the Accessibility grant (`PermissionDenied` otherwise) and map an unsupported attribute to `Unsupported`. The app may clamp the result; read `El::frame` back to confirm.
- **Window frame write (Windows).** `win::set_window_frame(window_id, Rect)` moves and resizes a top-level window (`SetWindowPos`, no activation, no z-order change), in physical pixels.
- **Caller marker on posted events.** New `marker` module: `set_event_marker(i64)`, `event_marker()`, `is_own_event(i64)` and `EVENT_SOURCE_USER_DATA_FIELD` (42). A non-zero marker is stamped on every event the crate posts: macOS `kCGEventSourceUserData` on the engine's tier 3 and tier 4 events (key chords, text, clicks, scroll) and on every `macos::background` event; Windows `dwExtraInfo` of the engine's tier 4 `SendInput` events. A caller's own `CGEventTap` reads field 42 and compares with `is_own_event`. The default is `0` (no marker), which posts exactly as before.

## 0.4.1

Added `macos::ax::El::retain_raw`, `retain_raw_with` and `from_raw` (unsafe), and `El::as_raw`, to wrap an `AXUIElementRef` the caller already holds (for example a pinned focus element) so `set_str` and the other `El` methods work on it. `retain_raw` retains (caller keeps its reference); `from_raw` takes ownership of a +1 reference; `retain_raw_with` also applies an `AxOptions` timeout. Each returns `None` for null. macOS only; not compiled locally.

Added `Policy::deny(app_id)`. A denied id is refused by `Policy::check` before the allow list, so it is refused even when it is also allowed. Deny is case-insensitive and returns `Error::Blocked` (`DeniedBy::Policy`).

## 0.4.0

Breaking (pre-1.0 minor). The generic input code that lived in `rightkit-qa-driver` moved here, so production no longer reaches QA code. Tier 2 is now a trait only.

Removed:

- **`in_app::ServiceBridge`, the `in-app` feature and the `serde_json` dependency.** The client of the QA control server is gone. `in_app::InApp` stays and is now documented as the whole tier-2 contract (what `handles` and `perform` must do, which `Error` kinds mean what, and that policy is the engine's job, not the channel's). The channel that used to be `ServiceBridge` is implemented outside this crate (planned: `rightkit-qa`, behind its `control` feature). Migrate: implement `InApp` and call `Automation::add_in_app`.
- **`in-app` feature renamed `paths`.** It now gates only the `paths` module and pulls only `rightkit-daemon`.

Added (moved from `rightkit-qa-driver` 0.4.0, behaviour kept except where listed under "Stricter"):

- **`control`**: `control::admission` (EFF-001 `EffectGate`, `AdmissionHook`, `EffectRequest`, `Settlement`, `CancelToken`), `control::lease` (PTY-002 `InputLease`, `ControlSession`), `control::lease_store` (`LeaseStore`, `MemoryLeaseStore`, atomic `FileLeaseStore`, execution identity and state) and `control::events` (`ControlEvent`, `EventSink`). These are separate from the engine's typed `admission`, `lease` and `events` modules on purpose: different model (a single lease object with durable state and an unacknowledged range, against the engine's per-pid in-memory registry).
- **`control::policy_hook::PolicyAdmission`**: a `Policy` as an `AdmissionHook`. Deny by default; the target must be `pid:<n>` resolving (through the caller's resolver) to an allowed app; launches are checked by executable name; the built-in deny list and host-process protection apply.
- **`macos::background`** (macOS): per-pid CGEvent input, AX reads (`ax_dump`, `ax_find`, `ax_text`), window listing, the frontmost-app reader, hidden launch and window capture. Effects go through `Gated` (EFF-001) or the named `unsafe_ungated` opt-out.
- **`offscreen`**: `launch_offscreen`, `launch_offscreen_gated`, `start_native`, qualification and the session report. The Tauri window helpers (`start_for_window`, `start_from_env`) stay in `rightkit-qa-driver` because they need `tauri`. Cargo feature `offscreen-private-spi` moved with it.
- **`keys::appkit`**: raw AppKit keycodes and `CGEvent` flag bits (`named`, `chord`, `function_char`, `named_char`, `ansi_char`, `FLAG_*`). Every keycode is derived from `keys::mac_keycode`, so there is one table. Its name grammar differs from `parse_chord` by design: `delete` is the macOS Delete key (backspace), punctuation has names, `cmd++` is cmd+shift+`=`.
- **`json`**: `str_field`, `num_field`, `base64_encode` (flat extraction for the WebDriver wire and screenshot replies). `esc` was identical in both crates.

Stricter than either crate before (the kill switch and allowlist now reach everything that moved in):

- `policy::kill()` denies every effect admitted through an `EffectGate` (stage `Policy`, reason `kill switch engaged`, checked before the hook and again before execute), makes `launch_offscreen` return the new `OffscreenError::KillSwitch`, and turns every `macos::background::unsafe_ungated` function into a no-op that reports failure.
- `Gated` has no `Default`. Building one means passing a gate or calling `Gated::allow_all()`, a named opt-out of the allowlist.

Tests moved with the code: admission, lease and event tests (`tests/control_plane.rs`), the durable lease store (`tests/durable_lease.rs`), the macOS frontmost reader (`tests/frontmost_macos.rs`), and the unit tests of `json`, `keys::appkit`, `offscreen` geometry and `control`. New: `PolicyAdmission`, key-table equivalence against the retired `rightkit-qa-driver` table, the kill switch across the control plane, and `InApp` through a fake channel in `tests/engine.rs`. All use temp directories and fake targets.

## 0.3.0

First published release (0.1.x and 0.2.x were internal to the repository).

Additive. No existing signature or default changes. Gap ledger #63 (macOS AX) and #64 (Windows raw input).

- **macOS: public `macos::ax` surface.** `ax::system_wide()` (`AXUIElementCreateSystemWide`) and `ax::element_at_position(x, y)` (`AXUIElementCopyElementAtPosition`, global top-left display points, `Result<Option<El>>`: `None` when nothing accessible is there, an error for a hung app, missing permission or any other AX failure). `ax::system_wide_with(&AxOptions)`, `ax::element_at_position_with(x, y, &AxOptions)`, `El::app_with(pid, &AxOptions)` and `El::set_timeout(Duration)` take a per-call `AxOptions { timeout: Duration }` (`AXUIElementSetMessagingTimeout`). The default stays 1.5 s (`ax::AX_TIMEOUT`, `ax::DEFAULT_TIMEOUT`); `El::app(pid)` is unchanged. The module was private; only the new entry points and `El` are public, the other `ax` helpers stay crate-internal.
  - Behaviour to know: Apple makes a timeout set on the system-wide element the process-wide default for AX elements without their own timeout, and AX has no getter to restore the old value. Every system-wide entry point therefore sets that default (to 1.5 s, or to the value passed). Documented on `AxOptions`.
- **Windows: raw input** (`win::input`, re-exported from `win`). `send_input_batch(&[RawInput])` builds one `SendInput` call from typed items: `RawInput::Key` (any virtual key including the unassigned `0xE8`, `wScan`, the extended-key bit, `KEYEVENTF_SCANCODE`), `Unicode` units and `Mouse` events (relative and absolute move, five buttons, both wheels). `SendOptions { extra_info }` with `send_input_batch_with` stamps `dwExtraInfo` on every event so a host's own low-level hook can recognise its injection. The extended bit is set automatically for the E0 keys (`is_extended_vk`: right Ctrl and Alt, Windows and Apps keys, navigation cluster, PrintScreen, NumLock, numpad divide) and can be overridden with `RawInput::with_extended`. `RawInput::menu_mask()` is the `0xE8` press/release pair that keeps a following Alt or Win release from opening the menu bar or Start menu.
- **Windows: `ModifierSnapshot`.** `capture()` (or `capture_with` a caller's key-state probe, `from_held`) records the specific left and right Shift, Ctrl, Alt and Win keys that are down; `restore()` / `restore_with(&SendOptions)` re-press them, and `release_inputs()` / `restore_inputs()` return the events for splicing into the same atomic batch. The existing engine `foreground` path still releases held modifiers without restoring them; this crate does not change that.
- **Windows: `WinPlatform::new_minimal()`.** Performs no DPI-awareness call and no COM initialisation. `WinPlatform::new()` keeps both, and its doc now says exactly what they are (process-wide per-monitor-v2 DPI awareness, MTA on the calling thread). UIA methods still join the MTA lazily on their calling thread; input injection, window listing, capture and clipboard never do.
- Tests: Windows unit tests build the `INPUT` array and check type, `wVk`, `wScan`, `dwFlags`, `mouseData` and `dwExtraInfo` without injecting. macOS tests cover the timeout conversion and default, the hit-test error mapping, the untrusted-process refusal, and a live system-wide and hit-test case that skips when Accessibility is not granted.

## 0.2.0

- **`in-app` feature (off by default).** `rightkit-daemon` and `serde_json` are now optional behind `in-app`. It gates `in_app::ServiceBridge` and the `paths` module (`evidence_dir`, `per_run_evidence_dir`). The `in_app::InApp` trait and `Automation::add_in_app` stay available without it, so a caller can supply its own channel. Consumers of `ServiceBridge` or `paths` add `features = ["in-app"]`; no workspace crate used either (`rightkit-agent-tools` uses neither).
- Fix the stale "zero third-party dependencies" manifest comment.
