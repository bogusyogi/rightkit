# Changelog

## 0.2.3

- Fix, Windows: a popup whose page calls `window.close()` (a sign-in popup that has finished) now closes its window. The engine wrapper destroyed only the web view inside it, leaving an empty window open. macOS is not covered and keeps the window.

## 0.2.2

- Additive: `ContentViews::popups_hidden(true)` builds popup windows hidden and unfocused, so a hidden test run does not put a sign-in popup in front of the person using the machine. Off by default.

## 0.2.1

- Fix, Windows: pass a non-empty no-op script (`";"`) to `AddScriptToExecuteOnDocumentCreated` when stripping host scripts on popups (empty string returned `E_INVALIDARG` / `0x80070057`), and set explicit white `background_color` on popup windows so WebView2 does not paint a black surface before the sign-in page renders.

## 0.2.0

- Breaking: needs tauri 2.13. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.1.1

- Fix, Windows: a parked view is not frozen while another view of the same `ProfileSlot` is visible, and one already frozen is woken (still hidden, muted and paused) before such a view opens or shows: freezing it stalled the shared renderer and left the visible page blank. It is frozen again once the last visible view of the slot is hidden or closed.
- Additive: `ViewHooks::on_fullscreen` (Windows WebView2 `ContainsFullScreenElementChanged`, no-op on macOS), `ViewHooks::on_loading` (non-`about:` page load start/finish), and `CreateOptions` + `ContentViews::create_with` for `about:blank` cold boot, synchronous host-script stripping on views and popups, and deferred progressive reveal. A host that lists every `ViewHooks` field adds the two new ones or ends with `..Default::default()`.

## 0.1.0

- A parked view is silenced before anything else (Windows: muted; macOS: all media playback suspended). Windows freezes it once a sign-in popup closes and tries a refused freeze again. A view whose page process dies out of sight is closed. `resume` no longer unmutes. `ViewHooks` has `on_still_running` and `on_gone`; `popup_open` and `process_gone` are new. The plain-page white is applied when the document is parsed. Not compiled or run.
- `suspend` and `resume`: a left view keeps its document, frozen on Windows. `ViewSpec::background` (a light and a dark colour) replaces the white first frame; `ViewSpec` has this new field. Not compiled or run.
- Embedded content views with per-slot profiles, an origin rule, capped popups and denied downloads, moved from a host. Not compiled or run.
- A popup request no longer holds the popup lock while its window is built, which froze the app on Windows when a close arrived meanwhile. A second request during a build is refused, and a popup whose view closed during the build is closed.
- `data:` is no longer exempt from the allow rule, and `blob:` is judged by the origin that made it. Popups follow the view's navigation and download rules; a popup's own popups are refused.
- `ContentViews::new` takes a `ViewsConfig` (parent, prefix, popup prefix, popup cap). `Rect::clamped` replaces NaN.
- Camera, microphone, screen capture, location, notifications, clipboard reading, sensors, MIDI, automatic downloads, file access and window management are refused without a prompt. Autoplay and protected playback keep the engine's rule.
- On macOS an embedded frame from another site now loads; until now every frame was held to the allow rule. The main page is judged once it starts loading: a refused one closes the view or popup and is reported once. `on_off_list` takes a third argument: whether the view was closed. Its first request has already been sent, with that slot's cookies.
- A pause request stays in force until the view is shown again (`PAUSE_MEDIA`, `RELEASE_MEDIA`).
- A popup that leaves the allowed sites closes. A view or popup is closed after its own callback returns.
- `tests/guard.rs` puts a hostile page in a real view. It opens windows, so it runs only with `--test guard -- --run`.
- Not compiled or run.
