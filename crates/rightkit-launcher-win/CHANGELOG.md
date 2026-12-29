# Changelog

## 0.3.0

- **Breaking:** `Action` has a new variant, `System`, and `View` a new public field, `related`.
- Additive: `ListHost::related_rows`, `View::related` and `results::related_rows`, the "Related" rows under name results while `launcherMeaningSearch` is on. Concealed clips are never read for it, a query with a name hit reads and sends nothing, and only a row for the same item is left out. Type-checked only, not run.
- Additive: `results::SystemAction`, `ResultHost::system_actions` and `run_system_action`, the application's own system actions as launcher rows (`Action::System`). Not compiled.

## 0.2.2
- Additive, moved from a host, not compiled: `results::row_glyph`, the mark of a row without a file icon, from its section and action rather than its title.
- `results` and `clip_strip::tree` take an item's words from `Item::spoken`; what they say is unchanged. Not compiled or run.
- Additive, moved from a host: `clip_strip::{StripMetrics, place, geometry, preview_pose}` (where the strip and its preview go) and `clip_strip::{StripNames, tree}` (its accessibility tree, with concealed items masked). Not compiled.
- Additive, moved from a host, not compiled: `results::AskTarget::of_setting`, `panel::HotkeyStatus::is_problem`, `apps::alt_space_holder`, `chat::snip_post`.
- Added `clip_strip`, moved from a host: the strip window over clipboard history (`start`, `StripSpec`, `StripHost`, `StripState`). Not compiled or run.
- Added, moved from a host: `results`, which rows a query gets and what choosing one does (`Action`, `ResultHost`, `rows`, `background_rows`, `file_rows`, `conflict_rows`, `activate`, `enter`, `snippet_text`). Not compiled or run.
- Added, moved from a host: `apps::{program_name, running_named, today}`. Not compiled or run.
- Added `apps::quit_all`.
- Added `panel`: the launcher panel (window, hot key with its Alt+Space question, result list, pins and use counts, file and background searches, command output, answer and note views, accessibility tree). The application supplies `Theme`, `Words`, the result list and its actions through `ListHost`, and drives it through a static `Handle`. Moved from a launcher panel.
- Windows now also depends on `rightkit-a11y-win`, `rightkit-notch-ui`, `rightkit-overlay` and `rightkit-overlay-win`.
- Added `app_keys::sync` (per-program global shortcuts) and `apps::{Running, running, focus, toggle, open}`, moved from a launcher panel.
- Windows now also depends on `rightkit-child-process` and `rightkit-win-ui`.
- Requires `rightkit-clipboard-history` 0.5.0. Not compiled.

## 0.2.1

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.2.0

- Breaking: the launcher panel and the handover overlay (`panel`, `spot_takeover`, the `qa-views` feature) move out of the package, with the dependencies they needed (`rightkit-overlay`, `rightkit-overlay-win`, `rightkit-win-ui`, `rightkit-child-process`). Store discovery (`store`), snippet expansion (`snippets`), launcher chat (`chat`) and type-ahead (`type_ahead`) stay; the application draws its own launcher layout, theme and copy.
- Snippet expansion uses the clipboard crate's guarded write sequence for its restore (no separate sample after write-back); requires `rightkit-clipboard-history` 0.4.0 (was `>=0.3.2, <0.5`) so capture, paste and the store resolve to one instance.

## 0.1.0

- First release of Windows launcher services and the original launcher panel.
