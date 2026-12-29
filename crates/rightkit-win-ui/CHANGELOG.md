# Changelog

## 0.1.5

- Fixed (`clock::local_offset_secs`): compute the local-vs-UTC offset by converting a single UTC instant through `SystemTimeToTzSpecificLocalTime` and subtracting full calendar dates instead of folding time-of-day into ±12 hours, so UTC+12, UTC+13, and UTC+14 remain exact across local midnight.

## 0.1.4
- Continuous corners are painted with `rightkit_overlay::squircle` (needs 0.2.5). A NaN radius now draws a plain rectangle; it drew the largest corner. Not compiled.
- Additive, moved from a host, not compiled: `accent::AppliedAccent`.
- Additive, moved from a host: `canvas::Canvas::draw_mask_in_room`, a text mask centred on a line and cut off at a width. Not compiled.
- Additive, moved from a host. `question::yes_no`, a topmost yes or no system question. Not compiled or run.
- Additive, moved from a host. `accent::system_accent_or`, the accent colour with a fallback and a first-time report. Not compiled.
- Additive, moved from a host, written, not compiled: `event::post_message_or_report` and `screen::display_number`.
- Additive: `event::try_post_message`, which returns the post's error. Not compiled or run.
- Additive, moved from a host. `timer` (one-shot arm and kill, `Interval` re-armed only on change, the paired 1 ms `FinePeriod`) and `session` (`SessionNotices`: resume, unlock and taskbar messages). Not compiled or run.
- Additive, moved from a host. `menu`: popup menu entries, built and tracked for one choice. Not compiled or run.

- Additive, moved from a host. `locale::user_locale_name`. Not compiled or run.
- `accent::system_accent`: the Windows accent colour as `0xRRGGBB`. Moved from Pulse's `windows/src/settings.rs`. Not compiled here.
- `thumbnails` (a cached thumbnail worker and `round_corners`) and `wic::bmp_to_png`. Moved from a host. Not compiled.
- `event` (named auto-reset events, `post_message`, `double_click_ms`), `dropped` (files dropped on a window), `screen` (monitor rectangles, the window under a point, a GDI screen copy, the pointer drawn onto it) and `fileicon::thumbnail` (the shell's picture for a file). Moved from Pulse's `windows/src/send_sys.rs` and `shot.rs`. Not compiled.
- `process::process_alive`: whether a process id still runs, with a start-time check against id reuse. Moved from Pulse's `windows/src/alerts.rs`. Not compiled.

- Added `surface::TextPainter::held_bytes`, for a host's memory diagnostics.
- Additive, moved from a host. `event::wait_paced`, `event::Listener` and `event::post_hotkey`; `thumbnails::tile`. Depends on `rightkit-wait`. Not compiled or run.

## 0.1.3

- Added `text_layout::wrap_preserving(text, lines, char_budget, fits)`: a wrap that keeps the layout the text has (line breaks, indentation, tabs as four spaces, runs of spaces), takes the host's own `fits` measure for a candidate line, breaks a word that does not fit alone, looks only at the first `lines * char_budget` characters, and ends a cut text in an ellipsis. `TextPainter::wrap` (which collapses whitespace) is unchanged.
- Added `Canvas::composite_clipped(ink, origin, shown)`: lays a premultiplied canvas over another at an opacity, clipped to what the destination already covers (the loop Pulse kept for card contents and clipboard previews). Buffers are taken as rectangles; opacity is clamped to 0..=1 and a non-finite value draws nothing.

## 0.1.2

- Added `surface::Surface::present(hwnd, position, alpha)` and `surface::present_with_alpha(hwnd, canvas, position, alpha)`: publish a premultiplied BGRA surface to a layered window with a constant opacity over its per-pixel alpha, optionally moving the window in the same call. `surface::present` keeps its behaviour (alpha 255, cached surface) and now goes through `Surface::present`.
- Added the `wic` feature (off by default, Windows only): `wic::reencode_png(source, target, on_error)` writes the first frame of an image file to a new PNG. The target appears only after the encoder closes, and an existing file is preserved. Needs `rightkit-fs` 0.5 for the owned temp.

## 0.1.1

- `glyphs::rounded_rect` is now `pub` (hosts drawing their own glyphs no longer copy it).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `pulse-windows` (Pulse): raii, surface, canvas, glyphs, fileicon, text_layout.
