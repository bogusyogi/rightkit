# Changelog

## Unreleased
- Added `display_off`: the `display.sleep` action. A clock-injected rule (all keys up, 300 ms settle, cancel on a new key or a pointer move over 8 px, repeats ignored, fire once), `turn_off` (Mac `pmset displaysleepnow`, Windows `SC_MONITORPOWER`, elsewhere unsupported) and the Windows global shortcut in `display_off::windows`. No keep-awake. The Windows shortcut follows the console display state (`rightkit-power`) and reports off, not observed or woke; `window_shortcuts` state JSON carries `displayOff` `{shortcut, display, error}`. Mac and Windows parts not compiled.

## 0.3.2
- Fixed, Windows: at the window-memory limit the oldest remembered window is dropped, not an arbitrary one. Not compiled.
- The shortcut log records only chords the layer matches (`keys_alt_v`, `keys_burst_paste`), never other key presses and never the window class. Not compiled.
- Moved from a host, not compiled: `auto_quit::Policy` gains `enabled` and reads `apps` only while it is true; `tasklist::{MIDDLE_BUTTON_PROGRAMS, MIDDLE_BUTTON}`.
- Changed, moved from a host, not compiled: `window_shortcuts::Host::allow_extra` is replaced by `extra_conflict_answer`, the stored answer.
- Additive, moved from a host, not compiled: `WindowShortcuts::clear_windows`.
- Additive, moved from a host, not compiled: `key_router` (Windows) and `tasklist::Contest::{of_setting, wanted, answer_setting}`.
- Windows `keys::alt_chord` for a host's own Alt shortcuts, and `keys::foreground_class` is public. Not compiled.
- Windows `tasklist::Contender`: finds a competing program once and applies the stand-down, ask-once or override rule. `keys::open_task_view` and `keys::lock_workstation`. Moved from a host. Not compiled.
- Windows `window_shortcuts`: the global shortcuts of every window action and one extra shortcut of the host (defaults, choices, registration, refusals, state JSON), and `window_layout::Action::group`. Moved from a host. Not compiled.

- Added `occupancy` (Windows): `monitor_has_fullscreen_occupancy` and `covering_window`, the live window walks behind a panel's full-screen and covered checks. Adds `rightkit-overlay`. Not compiled.
- Additive, moved from a host. `tasklist::first_listed`: the first known program in a `tasklist` CSV listing. Not compiled or run.
- New module `auto_quit`: asks a listed application to close once its last window has gone. The application supplies a `Policy` (list, own-process prefix, logging). Moved from Pulse's `windows/src/auto_quit.rs`. Not compiled.
- New `screen` module: `windows_overlap`, `is_fullscreen_geometry`, `is_borderless_style`, `is_tool_window_ex_style`, `is_shell_class_name`, `classify_window` and `Occupancy`. `keys` uses it for its full-screen guard.
- Mac-style editing: left Alt+Left and Alt+Right act as Ctrl+Left and Ctrl+Right (move by word; with Shift, select by word). The right Alt keeps Back and Forward. Written, not compiled.
- New module `window_layout`: the window snapping actions, their frame arithmetic, moving the foreground window on its monitor or to another display, and restore. The application names the actions, chooses shortcuts and registers them. Moved from Pulse's `windows/src/window_keys.rs`. Not compiled.
- **Fixed**, Windows: the window memory drops one entry when full, not every remembered window, so Restore keeps working for the rest. Not compiled.

## 0.3.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.3.0

- Breaking for dependents: dependency requirements `rightkit-automation` 0.6 -> 0.7. 0.2.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.3.0 instead of changing 0.2.0 in place (#1572).
- Fix: a held editing chord repeats again. Each auto-repeat of a handled Alt chord (Ctrl-key, Ctrl-keep-Shift and terminal copy/paste plans) injects the chord once more and is swallowed, as Pulse does and as a held Ctrl+V or Ctrl+Z does; 0.2.0 swallowed every repeat, so a held Alt+V pasted once. The `keys_alt_v` trace line stays once per press.

## 0.2.0

- Breaking: the crate is the Mac-style shortcut layer only, one handler on `rightkit_hotkeys::windows::hub` (`rightkit-hotkeys` 0.1.4). `keys::apply(Shortcuts { mac, save_find_tab_close, guards })` switches it (was `start`/`apply(mac_shortcuts, screenshot_keys)` plus the `altRemapSaveFindTabClose` and `altAsCtrlGuards` switches read through the services); `keys::current`, `keys::ORDER`. `send_input` and `paste` stay, tagged with the hub's tag.
- The hook hub (one keyboard and one mouse hook, modifier tracking, swallowed-key bookkeeping, `reinstall`, `physically_down`) moved to `rightkit-hotkeys` 0.1.4 as `windows::hub`, a generic ordered handler chain. The launcher's type-ahead capture (`capture_begin`, `capture_take`, `capture_release`) moved to `rightkit-launcher-win` 0.1.0 (`type_ahead`).
- Removed, as Pulse's wiring rather than a desktop tweak: the screenshot chords and session keys, snippet keyword and click forwarding, the tool wheel's mouse handler, the copy burst's paste counting, the strip's foreground check, the launcher hook keep-alive and the single extra Alt-chord handler (`set_extra_handler`, `Chord`, `ExtraHandler`, `ScreenshotRequest`, `Keys`, `screenshots_on`, `launcher_needs_hook`, `snippets_need_hook`, `wheel_needs_mouse`). An application registers such handlers on the hub itself (before `keys::ORDER` when it must see an Alt chord first). `services::Services` keeps only `log_info`.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

## 0.1.0 (unreleased)

- First RightKit release, moved from `pulse-windows` (Pulse): `keys`.
