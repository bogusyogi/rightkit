# Changelog

## 0.2.7

- Security, not compiled: a release answers a popup or hover card only on the card and button the press went down on, and chooses the menu's Quit only after a press on the menu; before, a card replaced in between could be accepted or declined.
- Moved from a host, not compiled: `wheel::{ToolNeed::of, card_tools}`, which capability each built-in tool needs and which tools a card lists.
- Tests: `access::add_shown_card` adds a card only while its window shows, and only for its own notch. Not compiled or run.
- Additive, moved from a host, not compiled: `access` (Windows), the accessibility tree of the notch and its card; `cells`, the views and ring roles of the shown gauges from the host's readings; `layout::second_ring_radius`; `card::Panel::{fill_row, first_of, drawn_answer}`.
- Additive, moved from a host, not compiled: `gauges::Gauge::shows_usage` and `owner_dock::show`.
- Additive, moved from a host, not compiled: `placement::PlacementInputs`, the settings that move the docked windows.
- `CardHost::notice_clicked_on`: a notice click with the panel the press landed on, so a queued approval is answered from the card that was drawn; by default it calls `notice_clicked`. A release with no press on the notice, on another button than the press, or over a notice that changed or gave way to another card since the press, or after the pointer left the card, is ignored. Not compiled.
- Additive, moved from a host, not compiled: `tick` and `owner_dock` (Windows); `gauges::{Gauge, RingRole, usage_roles, processor_roles, disk_roles, pressure_band, Severity, ring_severity, TransferState, transfer_state, transfer_severity}`; `layout::minimised_warning`; `card::{device_state, popup_by_precedence}`; `wheel::{ToolNeed, ToolSwitches}`.
- `interaction` (Windows): the pointer on the docked windows (`PointerHost`, `panel_proc`, `controller_message`, `settings_changed`): hover grace, handle and caption, minimise preview and commit, presses, dragging to another edge, drops and paste-burst dots. `dock` gains `redraw_shown`, `badges_changed` and `message_loop`; `DockHost` extends `PointerHost`, gains `REFRESH_TIMER` and loses `pointer`, `folded`, `fold_holds` and `before_resize`; `Pointer` is private. Moved from a host. Not compiled.
- Additive, moved from a host. `host::WeeklyRing::{as_str, parse}`, the stored word of the choice. Not compiled.
- `card_window` (Windows): the one card window beside the docked windows (`CardHost`, `Cards`, `card_proc`): which card wins, placement, open, glide and close frames, hit test, pressed and hot state, drag-out and the menu. `interaction` holds the pointer's state. `Dock` takes the host's action type and holds both; `DockHost` extends `CardHost`, gains `HOST` and loses `sync_card`, `card_window`, `dismiss_card_for` and `Reading`. Moved from a host. Not compiled.
- `card_flow::place`: where a hover card goes beside its notch, and its tail. Moved from a host. Not compiled.
- `card::push_windows` and `Panel::session_actions`: grouping of usage windows with their detail rows, and the actions of session rows. Moved from a host. Not compiled.
- `gauges`: which readings go on a cell's rings, the text under them and the gauge past its limit. Moved from a host. Not compiled.
- Additive, moved from a host. `dock` (Windows): one docked window per display (`Dock`, `Panel`, `DockHost`, `DockSettings`): reconcile with retry, follow the active display, redock, fold, minimise in place. Also the refresh pass with full-screen hiding, self-heal and republish, drawing only what changed, motion and working-arc timers. Not compiled or run.
- `motion::Sweeps`: ring values glide to a new reading and a ring turns once per refresh. Moved from a host. Not compiled.
- Additive, moved from a host. `throttle::StallWatch` (slow pass, card frame and window message logging, hover-to-card timing) and `survey::Request::new`. Not compiled or run.
- `wheel_window::chosen_tools`: the chosen tools that are offered and shown, in order. Moved from a host. Not compiled.
- Compatible number kept on purpose: `CellView` and `Row::Session` gain fields. prana is the only host, pins an exact version and already sets them.
- Added `wheel_window` (Windows): the tool wheel's window, middle-button handling, hover and side ring, animation, Escape, accessibility tree and icon `Pen`. The application supplies tools, words, marks and actions through `WheelHost` and drives it through a static `Handle`. Depends on `rightkit-a11y-win`, `rightkit-automation`, `rightkit-hotkeys` and `rightkit-overlay`.

- Added `wheel_face` (Windows): paints a `wheel` tool wheel from the host's `Style`, text masks and icons; and `wheel::circle`.
- `card::Panel<A>`: a card and the host action behind each button. Moved from a host. Not compiled.

- Additive, moved from a host. `readings`: elapsed and reset buckets, percentage, rate, size and temperature text for cards. Not compiled or run.

Additive.

- Added `survey` (Windows): the worker that surveys each panel's monitor, cloaking and cover behind a `Host` trait, with the host's sample beside it.
- Added `monitors` (Windows): monitor enumeration, work area, DPI, primary and foreground monitor, the DPI awareness setup and moving windows to the foreground virtual desktop.
- Added `throttle`: `within_budget` and `RepeatGate` for repeated diagnostics. Not compiled.
- Added `panels`: `Bounds` (converts to and from `RECT` on Windows), `MonitorSpec`, `PanelAction`, `plan_panels`, `sampling_interval_ms` with `VISIBLE_INTERVAL_MS` and `HIDDEN_INTERVAL_MS`, and `ReconcileGate`, for a host that keeps one panel per monitor.
- `panels` also has `Slot`, `notch_bounds`, `Placed`, `Placement`, `plan_placements`, `Retry`, `RetryReport`, `desired_hidden` and `interval_ms` (the caller clamps the cadence).
- Added `wheel`: the radial tool wheel's `Geometry` (segments, side ring, hit testing), `wedge`, `strand`, `petal`, the easing and timing curves and the lengths they use.
- Added `card_flow::CardFlow::hit_at`: hit testing on the card on show, through a glide in flight.
- Additive, moved from a host. `status_line` (Windows): `StatusLine` polls a `StatusSource`, shows a line when it changes and gives way to another card. Depends on `rightkit-wait`. Not compiled or run.

## 0.2.6

- `layout::CellView` gains `turn` and `pressed_in`, so a host can press a ring in and turn it once while its source refreshes. A host that builds a cell adds both (`0` and `false` at rest).
- `card::Row::Session` gains `waiting`: a session waiting on the person draws the Mac's half ring and its status in the watch colour. A host that builds the row adds the field, and one that names every field in a match adds it or `..`.

## 0.2.5

Additive.

- Added `liquid` (Windows): the liquid form drawn on `rightkit_win_ui::canvas::Canvas`. `LiquidState` (`Resting`, `Working`, `NeedsYou(count)`, `Listening`, `Done`), `FORM_SIZE` and `paint(canvas, center, size, state, palette, elapsed, reduce_motion)`. Reduced motion draws a steady form at time zero. Colours come from `rightkit_theme::porcelain::Palette`, so the crate now depends on `rightkit-theme` 0.1.2 (Windows targets only). Moved from Pulse's `windows/src/card.rs`.

## 0.2.4

- Added `card::Row::Session { name, status, busy }`: an agent session row with the Mac's `StatusRing` (a ring that turns while `busy`, a closed ring otherwise), the name and a quieter status at the right. A card with a busy session counts as animated. Additive: a host that matches `Row` exhaustively adds an arm. (bogusyogi/pulse#707)

## 0.2.3

- Added `text::{visible_chars, visible_prefix, visible_suffix}`: how much of a string can be on screen at a font size and room, taken from the start (a left-aligned run) or the end (a right-aligned one), without an ellipsis, so drawn pixels inside the room are unchanged. The card renderer's one text path (`Pen::put`, `Pen::width`, `draw_text`, `text_width` and the pill widths of `button_spans`) shapes only that much, so a card whose title, subtitle, label or row text is never fitted (a message of 20,000 characters on a card without header buttons) costs what the canvas can show, not what the string holds (bogusyogi/pulse#558). Text that fits is drawn exactly as before. The 4096-pixel cap is `TextPainter`'s scratch width; the wrap, fit and measure owner stays `rightkit-win-ui`'s `TextPainter` and `text_layout`.

## 0.2.2

- The card renderer's two premultiplied pixel loops (a strip picture laid over a body, card contents laid over a body) are `rightkit_win_ui::canvas::Canvas::composite_clipped`; the loops in `render` are gone and the output is unchanged. Requires `rightkit-win-ui` 0.1.3.
- Added `glide::Glide<P>` and `glide::union_window`: a hover card moving to another ring as one body. The body (centre, length, extent) glides on `motion::GLIDE`, the neck anchor follows on `motion::NECK_TRAIL` after `NECK_TRAIL_DELAY`, the old contents fade out as the new fade in over `CROSSFADE_SECONDS`, and `retarget` turns a glide in flight round with the speed it has (each number is a spring of its own, the fade restarts from the opacities it had). `P` is the host's card content and is only carried; the host draws the layers (`render::render_emerging`) at `pose()`, `olds()` and `new_level()`. Moved from Pulse's `windows/src/main.rs`.
- Added `swell::SwellPair` (`slide` and `open`): the two values every popped-out card has, with `rise` (slide out now, open a beat later), `fall` (close now, slide in a beat later), `hold_out` (a card already out is replaced: both retarget to fully out now), `step`, `moving`, `values` and `reset`. The clipboard strip's preview shares the two springs with the hover card, so a preview that replaces an existing one retargets both at once and a fresh one rises with the beat.
- Added `card_flow::CardFlow<P>` (with `Closing`, `ShownStep`, `ClosingStep`): the sequencing of a hover card on its one window. `put_away` sends a card out of the notch back in (or clears it), `prior` and `move_to` start a `Glide`, retarget it, or carry on one already going to the same place and hand a glide from the card closing to the card wanted again before it was in, `emerge` brings a card up from nothing (and drops a closing one), `step_shown` and `step_closing` advance the swell and the glide and say when a glide has arrived, when the strip has slid in and settled (`ClosingStep::done`) and when nothing is left to draw (`ShownStep::settled`), `animating` says whether the host's frame timer must run, and `accepts_hits` holds clicks until the card's contents are past half opacity. The host keeps the window, the drawing and the card it shows. Moved from Pulse's `windows/src/main.rs`.

## 0.2.1

- `layout::headline_outside()`: whether `draw_headline_outside` was called (the headline window drawn outside whatever the switches say). Default `false` until it is called, as before; the flag was private, so a host building its own `CellView`s could not read it. Pulse's `views` reads it where `weeklyHeadline` would swap the rings.

## 0.2.0

- Breaking: the cells are the host's. `layout::Cell` is a host-defined value (`Cell::new(id, glyph, section)`: the host's id, the ring's glyph key and what a click opens) instead of Pulse's fixed set (`Cpu`, `Disk`, `Claude`, `Codex`, `Profile`, `Account`, `Send`, `Tools`); `Cell::ALL` and `CELL_COUNT` are gone, `set_shown` gives the cells (nothing is shown until it is called; `count()` is at least 1). The cell kept when the notch is minimised is the host's too: `set_anchor(Some(cell))` (Pulse: its Send cell), and `send_cell()` is `anchor_cell()`.
- Breaking: `card::Mark` is `None` or `Glyph(Glyph)`, the host's glyph, instead of the provider list; the Claude card's header layout (round button centred on the title row) is `CardContent::inline_head`, for any card.
- Product wording removed from the view model's documentation (accounts, providers, Send). The notch mechanics (geometry, motion, hit-testing, the renderer, cards) are unchanged.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `pulse-windows` (Pulse): layout, motion, card model, render, swell.
