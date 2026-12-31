# Changelog

## 0.1.13

- `offscreen-qa`: a window that is never shown now answers a posted pointer, so its hover and buttons work, and the newest frame of each overlay is written to the folder in `RIGHTKIT_OFFSCREEN_FRAMES`. Installed apps are unchanged.
- New `pointer_position()` on Windows: the pointer in screen pixels, or in an `offscreen-qa` binary the last one posted to an overlay.
- An answer with thousands of unfinished links is read once instead of up to 4096 characters per link.

## 0.1.12

- Fixed a Windows idle CPU loop when a hidden layered overlay was excluded from capture before its first frame. Capture protection stays enabled.

## 0.1.11

- Added opt-in `offscreen-qa` for dedicated test binaries. Layered windows still render without showing, taking focus or reasserting topmost placement.

## 0.1.10

- Fixed: an answer with many unclosed `*`, `_` or `[` marks took time that grew with the square of its length (2.4 s for 128 KiB); each mark is now looked for once. A link address over 4096 characters stays as typed.
- Fixed: a `*` in a code span that opens an emphasised stretch no longer ends the emphasis.
- Tests for `response_layout` (`tests/response_layout.rs`).

## 0.1.9
- Continuous corners are painted with `rightkit_overlay::squircle` (needs 0.2.5). Not compiled.
- Changed, moved from a host, not compiled: `lease_runner::LeaseHost` and `takeover_runner::TakeoverHost` replace `current` and `end` with `ask` and `tell`; the runners build the requests. rightkit-automation is no longer optional.
- Moved from a host, not compiled. Additive: `splash_card::{CardActions, CardHooks, CardPress, NoteWork}` and `splash_progress::local_taskbar_clock` (Windows; adds the `Win32_System_SystemInformation` feature of `windows-sys`).

- Additive, moved from a host, not compiled: `uia::{lease_tree, takeover_tree, TakeoverNames}` behind the new feature `uia`, which adds `rightkit-a11y-win`.
- `splash::SplashEvent::log_line`: the event name and detail line a host logs. Moved from a host app. Additive. (bogusyogi/heardright#349)

- New Windows modules `takeover_window` and `lease_window`: the popups, system controls and message loops of a takeover and of a lease banner, with class names, titles, words and colours from the host; `show` takes where it sits as a `TakeoverPlace`. Moved from Pulse's `spot_takeover.rs` and `lease_overlay.rs`. Adds `rightkit-wait`. Not compiled.

- New module `takeover_request` (portable), moved from a host: reads the engine's takeover request and settles the lit rectangle. Adds `serde_json`. Not compiled.
- New module `splash_card` (moved from HeardRight, bogusyogi/heardright#349): `CardState`, the `SplashModel` of a stalled-aware card (loader, stall flag, status note, hover, wallpaper), `run_note` for a background action and `WallpaperOnce`. The app gives its buttons, image type, clock, button rectangles, stages and labels (`SplashCard`). Additive.
- New module `takeover_layout` (portable): `Px`, the four shades around a lit hole and the card's place beside it. Moved from Pulse's `windows/src/spot_takeover.rs`. Not compiled.
- Additive, moved from a host: `lease_runner` (the thread of a lease banner), `takeover_runner` (the thread of a takeover; new feature `takeover-loop`, which adds `rightkit-automation`), `LeaseStage::from_reply`, `response_layout::{one_line, phase_line}`. Not compiled or run.

## 0.1.8

- `arrange`, `layer_cache`, `splash_progress`, `SplashHandle::spawn_change`. Moved from HeardRight. (bogusyogi/heardright#349)
- New module `splash` (moved from HeardRight, heardright#349): `SplashHost` opens one native splash card centred on the primary monitor and owns its window, loader clock, polling, hover and click regions, the shrink into a target rectangle and the order of retirement. The app gives its state (`SplashModel`), drawing (`SplashLook`) and actions (`SplashActions`).
- New module `raster` (moved from HeardRight): a float raster for cached artwork, with CSS-style linear and radial gradients, a cover-fitted image, a frosted backdrop, a blurred glow, a disc and rounded corners.
- New module `display_color` (moved from HeardRight): `DisplayTransform` maps sRGB pixels to a monitor's ICC profile, for layered windows that Windows does not colour manage.
- `PaintCtx::stroke_svg_arc`: the short clockwise arc of an SVG path between two points.
- `present_to(hwnd, &PaintCtx, x, y)` publishes a canvas into a layered window the caller created, so Pulse can drop its own `UpdateLayeredWindow` code (closes #914).
- Additive: nothing existing changed.

## 0.1.7

- Adds the public module `lease_banner` (the lease banner's layout and copy templates, moved from Pulse; source in the same change). Version bump. Not compiled.

## 0.1.6 (unpublished)

- `OverlayWindow::close_into_join_handle` requests closure & returns the owner thread handle so callers can verify retirement before restart.

## 0.1.5

- New module `response_layout` (portable, no Win32): the AI answer's display model (parse answer text into blocks, wrap it into visual lines, the one-line excerpt for a card), moved unchanged from `rightkit-launcher` 0.1.0, where it did not belong; the launcher panel (`rightkit-launcher-win`) and the notch's answer card use it from here, as the plan maps Pulse's `response_layout.rs` to this crate. Additive. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

## 0.1.4 (unpublished)

- New feature `interactive-desktop` (no library code): `tests/windows_smoke.rs` and `tests/windows_gdi_handles.rs` build only with it (`[[test]] required-features`), as rightkit-sync gates its live proofs. A default test build no longer consists solely of tests that must be skipped, which the gate refuses (rightkit#1560). Run them with `--features interactive-desktop -- --ignored`.

## 0.1.3

- #914: `OverlayHandle::present(&PaintCtx)` publishes a frame the caller drew with `UpdateLayeredWindow` (premultiplied BGRA, the format `PaintCtx` already uses) at the window's current position and device size. The pixels are copied at call time and sent to the owner thread through the command queue; the painter does not run for that frame, and the next repaint replaces it. The frame must be exactly the window's device size, and nothing is presented while the window is hidden.
- #1318: opt-in edit mode, `OverlayHandle::set_focusable(bool)`. On: the window clears `WS_EX_NOACTIVATE` (via `rightkit_overlay::windows::apply_style`), is activated and given keyboard focus with `SetForegroundWindow` and `SetFocus` when visible (or on the next `show`), and reports the new `OverlayEvent::Char(char)`, `OverlayEvent::Key(OverlayKey)` (`Enter`, `Escape`, `Backspace`, from `WM_KEYDOWN`) and `OverlayEvent::Focus(bool)` (from `WM_SETFOCUS` / `WM_KILLFOCUS`). Off, the default: the configured no-activate style is restored and nothing of the above is reported. Surrogate pairs are joined into one `char`; other control characters are not reported as `Char`.
- Not compiled in this pass: source-level only; the integration owner runs the gate. The crate uses only Win32 items in features already enabled in `Cargo.toml`, so no feature was added.

## 0.1.2 (unpublished)

- #914: `PaintCtx::from_pixels(width_px, height_px, dpi, pixels) -> Option<PaintCtx>` takes an existing premultiplied BGRA buffer (`None` unless its length is the clamped surface), `PaintCtx::pixels_mut()` writes the canvas in place, and `PaintCtx: Clone` copies the pixels, scale and clip (text and glass caches rebuild in the copy). The present call for UpdateLayeredWindow, which #914 lists as ideal, is not included.
- Source-level only: not compiled in this pass; the integration owner runs the gate.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

Verified on the Dell (Windows): the crate builds, the 83 unit tests, the doc test and the ignored desktop smoke test (`tests/windows_smoke.rs`) pass. The changes listed under "Review fixes" below were made after that run and are source-level until the integration owner reruns it, together with the new ignored `tests/windows_gdi_handles.rs` and a manual demo pass on a mixed-DPI host.

- New crate. `OverlayWindow` / `OverlayHandle`: a layered, topmost, never-activating Win32 window on its own owner thread, driven by queued commands (`set_frame`, `show`, `hide`, `set_painter`, `invalidate`, `animate`, `stop_animation`, `set_hit_regions`, `reassert_topmost`, `close`) and an event stream (`HoverEnter`, `HoverMove`, `HoverLeave`, `Click`, `DpiChanged`, `MonitorChanged`, `Closed`).
- Policy reused from `rightkit-overlay` 0.2.0: `OverlayStyle`, `HoverGate` (enter and leave debounce), `WorkArea::clamp`, `windows::create_overlay_window`, `apply_style`, `show_noactivate`, `hide`, `reassert_if_needed` and `monitor_at`.
- `PaintCtx`: premultiplied-BGRA software canvas in logical pixels with per-monitor DPI scaling. Rounded rectangles, strokes, discs, arcs, paths (non-zero and even-odd fill, round-joined strokes), GDI text with a string cache, level bars and a cached glass layer. `PaintCtx::offscreen` renders without a window.
- `PathCmd`, `parse_svg_path` and an `icons` set (line icons on a 24-unit grid).
- Animation: `Animation { duration_ms, easing, repeat }`, five easings, frames paced by `DwmFlush` only while an animation is active.
- Idle invariant: with no animation and the pointer away the owner thread blocks in `GetMessage` with no timer; the 40 ms hover leave-debounce timer exists only between the pointer leaving a region and the gate settling.
- Multi-monitor and per-monitor-v2 DPI: the owner thread is made per-monitor-v2 aware; the frame position is physical, its size logical and scaled by the monitor under it; `DpiChanged` and `MonitorChanged` are reported.
- Optional DWM backdrop (`Backdrop::Blur`, `Backdrop::Acrylic`), best effort and reported by `backdrop_applied`.
- Held-resource runtime class declared in `Cargo.toml`: one thread, one window, one DIB and one canvas per `OverlayWindow`, released on drop.

### Review fixes (after the adversarial review of the first import)

- Glass is bounded: the blur is clamped to 64 device pixels, a layer is at most 4096 pixels on a side and 2,000,000 pixels of padded area, 32 MB of build memory (16 bytes per pixel while built), a body that does not fit with its full shadow gets a narrower shadow, and a body too large even without one is not drawn. The size arithmetic is 64-bit, so no request can overflow `i32` or abort on allocation. Non-finite blur, radius and rectangles draw nothing or read as zero; nothing panics.
- Resizing is cheap: the DIB behind a window is grow-only with hysteresis (a quarter of headroom, given back only below half), the canvas is resized in place, and both are kept across size changes, so animating a window size no longer rebuilds the surface and drops the text and glass caches every frame. `Surface` publishes only the window part of a larger DIB.
- `PaintCtx::fill_squircle` and `stroke_squircle` (the Pulse continuous-curvature corner) and `blit_rgba` / `blit_premultiplied` (bilinear, source-over, clipped, edge-faded) were carried over from Pulse, with bounds tests. `NOTICE` no longer says they were left out.
- The glass look is parameterised: `GlassStyle { blur_px, tint, border: GlassBorder, highlight: GlassHighlight }` with `PaintCtx::glass_layer_styled`. `glass_layer(rect, radius, blur_px, tint)` keeps its signature and draws `GlassStyle::new(blur_px, tint)`, the look it always had. One visible difference: the rim width is now 1 logical pixel (it was 1 device pixel), so it is thicker at scales above 100%.
- Hit testing is edge-inclusive, matching `rightkit_overlay::Rect::contains` (it was half-open). `OverlayEvent` stays a separate type from `rightkit_overlay::OverlayEvent` (the pill state feed); the reason is documented on the type and in the README, along with the `Rect` convention (physical position, logical size) on `set_frame` and in the README.
- New ignored test `tests/windows_gdi_handles.rs` asserts that the process GDI object count and thread count return to baseline after creating, showing, animating, hiding and closing many overlays, that resizing a window 400 times does not accumulate GDI objects, and that the window class goes away with the last window.
- The owner thread always ends cleanly: a panic in the message loop is caught so `finish` still sends `Closed` and clears the handle. The published `HWND` is reset to 0 at `WM_DESTROY`, not at thread end. `tracking_leave` is reset when the window is hidden. The window class is reference-counted and unregistered when the last window of that name closes.
- `OverlayHandle` no longer drops a replaced painter (user code) while holding the command-queue lock, and `Shared::finish` drops the queued commands outside it.
- Event channels are bounded (`EVENT_CHANNEL_CAPACITY`, 256 per receiver): a reader that stops reading misses new events instead of growing memory without bound, and the receiver still disconnects when the window closes. The GDI font list is a bounded least-recently-used list (32), font sizes and text length are clamped, and a DIB whose bitmap cannot be selected is released rather than leaked.
- Close ordering: `Shared::finish` marks the window closed while holding the subscriber lock and `events()` checks closed and registers under the same lock, so a subscriber racing the close receives exactly one `Closed` (test `racing_subscriptions_receive_exactly_one_closed`). Delivery uses `try_send` on the bounded channels, so a full receiver never blocks the owner thread. The GDI font eviction test `lru_eviction_deletes_only_the_cold_font` checks that only the cold `HFONT` is deleted.
- Animation frames pause while the session is locked or disconnected (`WM_WTSSESSION_CHANGE`) and resume with one repaint when it is back. Occlusion by other windows is not detected.
- The comment on `SetThreadDpiAwarenessContext` now says it is a static import (Windows 10 1607+), not a run-time lookup that is ignored on older builds.
- `README.md` has an "API contract and deviations" section listing what the HeardRight native pill coded against and the shipped deviations. Non-Windows hosts allow dead code in the crate (`#![cfg_attr(not(windows), allow(dead_code))]`).
