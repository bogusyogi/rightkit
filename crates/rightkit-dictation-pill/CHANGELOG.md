# Changelog

## 0.4.4

- Requires `rightkit-overlay-win` 0.1.13 and asks it for the pointer, so a posted pointer keeps the pill open in an `offscreen-qa` binary. Installed apps are unchanged.

## 0.4.3

- Updated the Windows overlay dependency to 0.1.12 so hidden hint and recent-clip panels can idle while protected from screen capture.

## 0.4.2

- Built on `rightkit-overlay-win` 0.1.11.

## 0.4.1

- Requires `rightkit-overlay-win` 0.1.10: a long answer with unclosed marks no longer freezes the card.

## 0.4.0

- Tests for the gate order of `clip_flow::request_card` and for no scheduled reveal before the host has an app handle. Not run.
- Additive, moved from an app (bogusyogi/rightkit#2960): `bars::bar_height`, `bars::centered` and `fullscreen_win::Probe::DICTATION_PILL`. Not compiled.
- `capsule_hwnd` (Windows): the capsule's own window handle. Moved from a host app. Additive. Not compiled.
- Moved from a host, not compiled: `installed::InstalledPill` (Windows), `clip_flow::{request_card, dismiss_panel}`. A reveal after the splash is now dropped by `session_policy` while the host has no app handle (`Facts::app_ready`), and `reveal_after_splash_overlay` keeps its single-flight flag in `SessionFlags`: **breaking**, its `pending` argument is gone.
- Additive, moved from a host, not compiled: `controls::CardRoutes` (the hint and clip cards' region ids and action tags to their controls) and `hide_all_surfaces` (Windows).
- `ClipState::shows_alternate`: the single card shows its alternate payload. Moved from a host app. Additive.
- `controls::Control`: the hit region and click action of each dictation control; `hint_catalog::view_code`: the number a native view reads for a hint kind; `hint_catalog::SwiftHintCatalog`: the Swift hint text file a build script writes from the catalog; `hint_session::stand_in`: the tip kind a platform shows in place of one it has no card for. Moved from a host app. Additive. Not compiled.
- **Breaking:** requires `rightkit-dictation-core` 0.4; its `PillEvent` is in the public API.
- `session_policy::reveal_after_splash_overlay`: hide, wait for the splash to close, then the intro or preserving reveal, single flight. Moved from a host app. Additive. (bogusyogi/heardright#349)
- `swift_pill_entry!`: the `native_view::Entry` over a Swift library that exports the RightKit pill C ABI under the host's prefixes. Moved from a host app. Additive.

- `compose::compose_capsule` (the capsule's chrome, content cross-fade and whole-pill opacity from a `PillScene`), `widgets` (hover disc and glyph colours, copy-flash icon, two-icon cross-fade), `ClipView::{shows_single, copy_feedback}`, `look::{chip_amounts, row_entrance}`. Moved from HeardRight. (bogusyogi/heardright#349)
- Uses `rightkit-overlay-win` 0.1.9.
- `clip_report` (Windows): the shown clip card's mode, loaded row count and close-control rect on screen, for QA journeys. Additive.

## 0.3.3

- `painted_bars`, `hint_catalog`, `hover_button_count`, `splash_reveal`, `PayloadPolicy::trimmed_differ`. Moved from HeardRight. (bogusyogi/heardright#349)
- `appkit_window::main_thread_window`: the NSWindow only on the main thread. (bogusyogi/heardright#349)

## 0.3.2

- `clip_flow::{refresh_panel, dismissed_by_view, toggle_card}` and `host_glue::dispatch_route`, moved from HeardRight (heardright#349): resending a native panel its rows from one snapshot, the view's own dismissal, the open-or-close action of the recent card, and opening a route on the main thread with an answer that arrives exactly once. `ClipSource` converts from an `(id, primary, alternate)` row. Additive.
- Uses `rightkit-overlay-win` 0.1.8.

## 0.3.1

- Report-only mode (Prana SPK-1; additive). `session_policy::{PillMode, pill_mode, Reporter, dispatch_overlay_in_mode, dispatch_panel_in_mode, enforce_invariant_overlay_in_mode, enforce_invariant_panel_in_mode}`. `PillMode::Draw` reports then runs the existing `dispatch_*` / `enforce_*` unchanged; `PillMode::ReportOnly` reports and draws nothing and leaves `SessionFlags` alone. `pill_mode(notch_host_subscribed)` returns `ReportOnly` when a notch host that draws the session is subscribed. `Policy`, `Overlay`, `Panel` and `Facts` gain no field, so HeardRight's struct literals compile as before; HeardRight's pill keeps drawing until its host calls the new functions. `visibility_policy.rs` is not touched: the choice is made in `session_policy`. Not compiled here.

## 0.3.0

- Add `config::set_pointer_events(bool)` and `config::pointer_events()` (HeardRight #519; Windows). Off by default: the 50 ms outside-click and right-button polls and the 500 ms region refresh run exactly as before. On, the owner installs a low-level mouse hook (`WH_MOUSE_LL`, left and right button presses only) on a dedicated thread with a message loop that posts each press to the owner's queue; the clip card closes on a press outside the card and the pill, the secondary action runs on a right press over its region, and the recording dock re-lays out at each whole-second boundary instead of every `region_refresh_ms`. `click_watch_first_ms` still delays the first outside-click judgement. If the hook cannot be installed the polls stay and `pointer_events_unavailable` is reported. Read at `ensure_installed`. Additive. Whether the hook and the polls agree on a swapped-button setup is not verified. macOS has no driver polls in this crate and is unchanged.
- Add the `windows` feature `Win32_System_Threading` (Windows only; `GetCurrentThreadId` for the hook thread).

## 0.2.0

- The launch bloom is decided by the driver, not by a timer. Add `reveal_if_shown(intro)` (Windows) and `Overlay::reveal_if_shown`: the owner thread runs the entrance and bloom only if the pill window is shown when it handles the command, which is after the show queued by the reveal. `session_policy::reveal_with_intro_overlay` drops its `settle` and `thread_name` parameters and starts no thread (HeardRight #516). Breaking for a host that builds `Overlay` or calls `reveal_with_intro_overlay`: add the new field and drop the two arguments.

## 0.1.4

- Add `Accessibility` and `Config::with_accessibility` (Windows UI Automation): when the host supplies it, the pill, hint and clip windows answer `WM_GETOBJECT` with a UI Automation provider. The pill is a Pane named for its state (the host's idle, recording and processing words, or the status or error label) with `LiveSetting` Polite (Assertive for an error) and a live-region event on every change; each clickable region the host names becomes a Button child whose `Invoke` goes through the same path as a click. The provider never takes focus and nothing is focusable. Additive: a config without it behaves as before.
- Add the `windows` 0.62 dependency (Windows only; `Win32_UI_Accessibility`, `Win32_System_Com`, `Win32_System_Ole`, `Win32_System_Variant`, `Win32_Foundation`, `Win32_UI_WindowsAndMessaging`).
- The clip card no longer covers the capsule and then jumps up. While the card is open, `target_size()` returns the expanded idle size that `set_clip_visible(true)` snapped the capsule to, so the card's anchor (`settled_scene().cap_h`) matches the drawn capsule in every mode (Status, Processing and Error were 32 px against a 44 px capsule). HeardRight report, 2 Dec 2026.

## 0.1.2

- Add `session_policy::schedule_reveal_after_splash` (`RevealAfterSplash`): the reveal retry after the splash, over the host's poll, hide and reveal closures.
- Add `session_host`: the guardian batch (`FullscreenSample`, `GuardianBatch`, `apply_guardian_batch`) and the install and shutdown order of guardian, hints and native pill (`SessionHost`, `start_guardian`, `stop_guardian`, `install`, `shutdown`).
- Add `hint_session` (`HintSet`, `HintHost`, `NoticeLabels`) and `clip_flow` (`show_overlay`, `dismiss_overlay`, `release_holds`, `PanelWire`, `panel_payload`, `show_panel`): the composed hint, screenshot-notice and clipboard flows. Kinds, words, delays and wire names stay with the host.
- Add `fullscreen_win` (Windows): `Probe`, `frontmost_is_fullscreen`.
- Additive only: no existing item changes.

## 0.1.1 candidate

- Require `rightkit-overlay` 0.2.4 (titled message-only window), matching the workspace path crate.
- Add caller-required geometry, motion, hint/cadence, event pipeline & session infrastructure with host-supplied presentation inputs.
- Add host-configured native C bridge & generation-aware clipboard override lifecycle, including settled refresh identity.
- Carry splash generations through truthful show/dismiss acknowledgment, forced completion & close callback; buffer reentrant close & sample app readiness outside Rust mutex.
- Suppress duplicate initialize/shutdown & post-shutdown entry admission.

## 0.1.0 (unreleased)

- Add native bridge C-string bounds, callback panic guard & host-configured splash handoff/reveal retry.
- Add guardian start/stop slot, Windows restart supervision & host-title no-activate sweep; retain existing guardian panic containment & bounded drains.
- Add Windows pill, hint & clipboard overlay controllers with host-supplied painters, labels, geometry, motion & policy.
- Add generation-scoped startup, cancellation, retained-thread retirement & bounded command queues.
- Add completion tokens & deadlines for clipboard & host actions.
- Add platform-neutral event queues, hitbox storage, bridge validation & guardian coalescing, with native Windows & macOS event sources.
- Bound guardian drains to one queue capacity before servicing due work & rechecking stop.
- Contain host readiness panics & report callback-specific payload types; clear guardian generation slots & signal exit after unexpected worker panics.
- Import objc2 `DefinedClass` for macOS observer ivar access.
- Include MIT & Apache-2.0 licenses; pin version-compatible RightKit dependencies.
