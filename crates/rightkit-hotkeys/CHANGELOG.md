# Changelog


## 0.1.11

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- Additive (Windows): `windows::ptt_hook::KeyboardState::try_ptt_send` reports `false` when the event was not queued (no live session, the slot busy with a begin or end, or the lane full). Not compiled.

## 0.1.10

- Fixed (macOS): holding fn+Space no longer switches dictation on and off again and again; key repeats are swallowed and do nothing. Additive: `TapEvent::autorepeat`. Not compiled.
- Fixed (Windows): after the lock screen the keyboard hub no longer believes the Windows key is still held, which left Alt chords dead until it was tapped. Not compiled.
- `conflict_ask` (one question at a time about a held shortcut) and Windows `windows::hook_host` (refusing hook changes from inside a hook, handlers installed while needed, a shared mouse handler, the reinstall report, a group of global shortcuts with what another program holds). Moved from a host. Not compiled.
- `single` (`SingleHotkey`, `SingleRegistrar`, Windows `GlobalSingle`): one global shortcut kept in step with what a host wants, from Prana. Not compiled here.
- New modules `slots` (`ChordSlots`: a list of global shortcuts kept in step with what a host wants) and `portable` (the stored `ctrl+opt+key` spelling and the `id=shortcut` list of changed ones), from Prana. Not compiled here.
- `windows::HeldChord`: one global shortcut a host registers only while it wants it. Moved from a host. Not compiled.
- `windows::hub::check_alive`: finds a low-level hook that stopped receiving events and reinstalls it, for a host to call on a slow timer. Not compiled here.

## 0.1.9
- Accept owned chord text for configurable tap and hold shortcuts. A host with its own cancel shortcut can release Ctrl+Escape without disabling push-to-talk.

## 0.1.8
- Add `ConflictState` (`new`, `snapshot`, `publish`): the process-wide current registration conflict with a store, emit and show-on-conflict sequence. Additive.

## 0.1.7 - 2026-11-20

- Carry the native push-to-talk release clock sample through asynchronous Windows and macOS dispatch. Existing callback registration remains available.

## 0.1.6

- Added Windows `input_hooks`, `ptt_hook` & `mouse_hook`: configurable PTT/cancel handling, bounded worker lanes, generation fencing, tri-state link lookup & tagged middle-click replay through published automation 0.7.1.
- Integrated donor revision 5.3.2, including rev57's rebound-key release correction; strengthened tap/hold & macOS holder lifecycle with bounded jobs, diagnostic lanes & explicit stop methods.
- Preserved 0.1.5's Carbon main-thread registration, queued-timeout cancellation, scheduling-failure ownership & non-panicking action-thread creation.
- Removed key identities from PTT diagnostic text; documented host-provided replay tags & injected-input policy.

## 0.1.5 (unpublished; partial extraction)

- Added configurable `tap_hold` chord registration & `macos::holders` for existing Fn/middle-mouse tap primitives.
- Carbon registration/release stays on main thread; timed-out queued registration cannot install later. Failed chord-action thread creation does not panic inside OS dispatch.
- Windows low-level input bundle withheld pending safe UIA mouse-worker shutdown. Builds & installed shortcut behavior require qualification.

## 0.1.4 (unpublished)

- Added (Windows): `windows::hub`, the one process-wide keyboard and mouse hook shared by several features, with an ordered handler chain (`add_key_handler`, `add_mouse_handler`, `remove`). The hub tracks the modifiers (`KeyContext`: Ctrl, Shift, Windows, which Alt and Shift side, repeat) and `physically_down`, never hands modifier keys to handlers, swallows the repeats and release of a key a handler swallowed (`release_swallowed` ends that early), passes injected keys and anything tagged with `own_tag` untouched, installs each hook only while it has handlers and puts them in again on `reinstall`. It is Pulse's key-layer hub, moved here from `rightkit-desktop-tweaks` 0.1.0 (`keys.rs`), where it was wired to Pulse's screenshots, snippets, tool wheel, copy burst and strip; those features now register their own handlers. Additive. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

## 0.1.2

Code-only change; nothing in this section was compiled or run when written. The macOS parts need a Mac run of this crate's unit tests and the `macos_e2e` gate.

- Added (Windows, Orthic-Labs/rightkit#244): the raw detail of a low-level keyboard event, and a mouse hook and thread messages on the same hook thread. Code-only: nothing here was compiled or run when written; the CI run is the verification.
  - `KeyEvent` is unchanged (public fields, not `#[non_exhaustive]`, so a new field would break callers that build or destructure it). The new `KeyEventDetail` (`#[non_exhaustive]`, pure module `hook_detail`, re-exported from the crate root and `windows`) carries `vk`, `down`, `injected` and also `scan_code` (`KBDLLHOOKSTRUCT.scanCode`), `extra_info` (`dwExtraInfo`), `alt_down` (`LLKHF_ALTDOWN`) and `extended` (`LLKHF_EXTENDED`). `LowLevelKeyboardHook::install_detailed` takes a handler of `&KeyEventDetail`; `install` is unchanged and now wraps it.
  - `LowLevelHooks::install(HookConfig)`: one hook thread with any of a `WH_KEYBOARD_LL` handler (`HookConfig::keyboard`, detailed event), a second low-level hook, `WH_MOUSE_LL` (`HookConfig::mouse`, `MouseEvent` with `MouseKind`, position, signed wheel delta, `extra_info`, `injected`; `Swallow` stops the event), and a handler for custom thread messages (`HookConfig::thread_message`) that runs on the hook thread for each message in `WM_APP..=0xBFFF` sent with `LowLevelHooks::post_message`. Other message numbers are refused. The keyboard slot is shared with `LowLevelKeyboardHook` and the mouse slot is one per process; a taken slot gives `HookError::AlreadyInstalled`. Dropping removes the hooks and ends the thread.
  - The hook thread loop now ends on a `GetMessageW` error (-1) as well as on `WM_QUIT` (it could spin on -1 before).
  - Tests (`hook_detail`, every host): key flag decoding, mouse message classification including X buttons, signed wheel delta, thread-message range. The Windows hooks themselves have no test yet.
- Fixed (macOS, Orthic-Labs/rightkit#181): `MiddleMouseTap` no longer runs the link lookup inside the `CGEventTap` callback, where a blocking Accessibility call got the tap disabled by the OS. A middle press is now swallowed at once and one worker thread runs the `is_link` lookup. Not a link: the toggle runs as before. A link: the click is replayed as a synthetic press and release marked with `middle_mouse::REPLAY_USER_DATA`, which the tap passes through, so the browser still opens the link in a new tab. The tap now also watches `OtherMouseUp` (new `TapKind::OtherMouseUp`) so it can swallow or replay the release that belongs to a swallowed press. While a lookup is outstanding a second middle press passes through, and a lookup that has not answered after 1.5 s is abandoned for the next press. If the lookup worker is gone the click passes through. `is_link` may now block. The state machine is the pure `middle_click` module (`MiddleClickGate`, `handle_other_mouse`, `run_job`), tested on every host.
- Added (macOS, #181): tap-disable recovery. `EventTap::spawn_with_recovery` runs a hook each time the OS disabled the tap and it was re-enabled, and `EventTap::reenable_count` / `MiddleMouseTap::reenable_count` report how often. The middle-mouse tap drops any click in flight on recovery. New `synth::post_other_mouse_marked` posts a mouse event with a caller marker (`post_other_mouse` is unchanged).
- Fixed (macOS, #180, L-09): push-to-talk timers are bounded and cancelled. The arm delay used one sleeping thread per press, only invalidated by a generation check; it is now one `ptt_timer::ArmTimer` thread per `FnHotkeyTap` with a single pending deadline. Release, an aborting key or modifier, `set_ptt_key`, `set_ptt_enabled(false)` and the end of dictation cancel it. Dropping `FnHotkeyTap` cancels the timer, blocks any later start, and ends a recording the tap started (through `ptt_cancel`). `spawn_with_arm_delay` clamps the delay to `ptt_timer::MAX_ARM_DELAY` (1 s).
- Added (#180, L-18): `F21` to `F24` parse as chord keys (Windows `VK_F21` to `VK_F24`, 0x84 to 0x87). macOS has no virtual keycode for them: `Key::mac_keycode_checked()` returns `None`, `Key::mac_keycode()` returns the sentinel `chord::NO_MAC_KEYCODE` (0xFFFF), and macOS `GlobalHotkeys::register` returns `RegisterError::Unsupported` for such a chord instead of registering a wrong key.

## 0.1.3 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
Additive; nothing in this section was compiled or run when written.

- Fixed (macOS, 0.1.1): app telemetry dropped by the taps (Orthic-Labs/rightkit#101). `MiddleMouseTap` passes non-middle buttons through as before and now reports each one on the new `MiddleMouseTap::spawn_with_diag` hook as `middle_mouse_other_button` with `button=<n>`; `spawn` is unchanged and reports nothing. The fn tap's `fn_input_candidate` rejection adds `source=<fn_space|fn_escape>` (the rejected chord key) and `dictation_active=<bool>` (the handle's own dictation state, set by `set_dictation_active`) after the existing fields. Unit tests cover both.
- Fixed (Windows): a `GlobalHotkeys` call made right after `new` or `with_state` could wait for ever. The loop thread handed out its id before Windows had created its message queue (that happens on the first message call), so a wake posted in that gap was lost while the command sat unread. The `GlobalHotkeys` loop and the `LowLevelKeyboardHook` thread now create their queue before handing out the id, so a wake or `WM_QUIT` posted at once is queued. The test `windows_loop_start` sends a command at once after start, 300 times.
- `hook_chord::HookChords`: a pure chord matcher over raw key events (exact modifier match, one `Pressed` and one `Released` per hold, matched key swallowed, injected events ignored), with tests that drive it without real input. Windows `HookHotkeys` binds chords through the `WH_KEYBOARD_LL` hook with it: the opt-in fallback for a chord `RegisterHotKey` refuses with `Conflict` (Alt+Space held by another program).
- Windows `GlobalHotkeys::register_repeating`: a registration without `MOD_NOREPEAT`, for step actions that repeat while held. `register` is unchanged (no repeat).
- Windows `GlobalHotkeys::with_state` delivers `Pressed` and `Released` for hold-to-talk. Release is detected by a short thread timer polling `GetAsyncKeyState`, running only while a chord is held (no global hook). Exactly one `Released` per `Pressed`, including on unregister and drop. `GlobalHotkeys::new` stays press-only.
- Windows `GlobalHotkeys::unregister(&Chord)` and `UnregisterError`.
- `PttAlias`: one per-platform push-to-talk alias table (Windows `lalt`, `ralt`, `rctrl`; macOS `ctrl`, `lalt`, `ralt`) used by `parse_ptt_key_name` and the macOS `PttKey::parse`. `parse_ptt_key_name` now follows the current platform's table (macOS also accepts `ctrl`, `lctrl`; Windows unchanged).
- `RegisterFailure` classifies Win32 and OSStatus registration failures. Windows `RegisterError` gains `Unsupported`, `PermissionDenied`, `ResourceExhausted`; macOS gains `ResourceExhausted`. Both enums are now `#[non_exhaustive]`.
- macOS `GlobalHotkeys::register` also treats a zero status with a null reference as an error.
- New pure `hold` module (`HoldTracker`, `KeyStateSource`); `HotkeyState` now lives there and is re-exported from `macos` and `windows`.

## 0.1.0

- First release. One hotkey foundation for Right Suite apps: chord and key-name parsing and formatting, conflict reporting (`HotkeyConflict`, `ChordRegistry`), pure push-to-talk policy and handoff state machine, plus native primitives (macOS Carbon hotkeys, CGEventTap fn chord and middle-mouse taps, Windows low-level keyboard hook).
- Unit tests cover chord parsing, formatting and conflict detection.
