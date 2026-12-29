# Changelog

## 0.2.0

- Re-export settings from rightkit-remote-gateway 0.4. Callers passing settings directly must use that line.

## 0.1.1

- Built on `rightkit-remote-gateway` 0.3: `PROTECTED_KEYS` holds the transcript archive setting.

## 0.1.0

- Moved from a host, not compiled: `PillSettings::{write_published, apply_change, placement_inputs}` with `PublishedContext`, `gauge_roster`, and `ClipboardSettings::{at_bottom, copies_only}`.
- Tests: every word of every offered list is one its setting takes. Not compiled or run.
- Moved from a host, not compiled: `PillSettings::apply_set` with `SetHost` (what each command key changes), `write_options` (the offered words), `PillSettings::{observe_system, primary_edge, permission_rows, restore_minimised}` with `PermissionWords`, `Keeping` and `Pending` (load, login entry and baseline over the settings file), and the word lists `SCREENSHOT_TIMERS`, `WHEEL_CONFLICT_ANSWERS`, `WEB_SEARCH_ENGINES`, `ASK_TARGETS`, `FOLLOW_ACTIVE_WINDOW`, `CLIPBOARD_CARD_SIZES`, `CLIPBOARD_PLACEMENTS`, `CLIPBOARD_PASTE_MODES`.
- Moved from a host: the notch app's settings (`PillSettings`, `RemoteSettings`, `HubSettings`, `ClipboardSettings`), the file's schema (`PillSettings::DOCUMENT`, `FILE`, `paths`), the persisted words, limits and rules, and the live copy (`Live`, `live_functions!`). The host gives its defaults and names through `Host`. `PillSettings` implements `rightkit_notch_ui::dock::DockSettings`. File format unchanged. Not compiled or run.
- Requires `rightkit-clipboard-history` 0.5.0. Not compiled.
