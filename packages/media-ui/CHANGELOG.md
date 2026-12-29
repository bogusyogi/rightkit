# Changelog

## 0.3.15

- Fixed: `MediaThumbnail` keys its media element and failure state by resolved source and kind so changing a broken URL recovers, and applies `frameAt` updates (including returning to `0`) to an already-loaded video.

## 0.3.14

- Fixed: `exportImageEdit` falls back to pixel-level adjustment filtering when `CanvasRenderingContext2D.filter` is unsupported or ignored (such as macOS WKWebView), so saved images retain brightness, contrast, saturation, hue, grayscale, sepia and blur edits.

## 0.3.13

- Toolbar buttons that show their name carry the class `rk-iv-btn-named`, so a host can lay them out in a row.
- The words in the crop, adjust, resize and text panels are plain and start with a capital.

## 0.3.12

- The size badge gives the exact height of the file when a smaller copy is on screen; it could be one pixel off.
- An edit too large to save says how large it is and what the limit is.

## 0.3.11

- Added: `sourceSize`, the pixel size of the file when a smaller copy is on screen. The size badge showed the size of the copy (a 50-megapixel photo read 1920 × 1280).
- Fixed: the size badge follows a quarter turn.

## 0.3.10

- Added: `imageToolIcons` adapter. A tool with an icon shows it; Crop and Adjust keep their names.
- Changed: image tools are ordered undo, change, add, zoom.

## 0.3.9

- Fixed: Reset clears the edits at once. It asked a question whose answer was ignored; Undo brings the edits back.

## 0.3.8
- Changed: moving text on an image is one undo step for the whole drag, drawn once per frame, and the editor keeps 200 undo steps.

## 0.3.7

- Added: the image viewer can show a screen-size picture first and load the full picture on demand. Every save, print and edit uses the full picture or stops with a message.
- Added: print fitted to the page or at actual size.
- Fixed: the crop handles, zoom list and colour swatches show keyboard focus.

## 0.3.6 (unpublished)

- `MaskExportOptions.invert` (and so `MaskPainter`'s `exportPng({ invert: true })` and `exportMaskPng`): the unpainted pixels become the edit region. `@rightkit/media-gen-ui` 0.2.0 paints its masks with `MaskPainter` and deleted its own `MaskBrush`, which had this option (shape review 2026-11-11, `@rightkit/media-ui` row). Additive. Taken on the recommended option, pending the owner's confirmation.

## 0.3.5 (2026-11-11)

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `test/` (harness, fixture media), the `test:browser` script and the devDependencies `@rightkit/qa-chrome` and `esbuild`. Nothing shipped changes.

- Issue #714: `MediaThumbnail` (`MediaThumbnailProps`, `DEFAULT_MEDIA_THUMBNAIL_LABELS`): a non-interactive tile preview. A video shows its own frame (muted, metadata only, seeked to `frameAt`), or its `poster`; an audio item shows its `poster` or a glyph; an optional `durationLabel` sits on the tile. It has no controls and takes no focus, and it resolves paths through `adapters.resolveSrc`. Additive.
- Issue #716: `MaskPainter` (forwardRef; `exportPng(options?)`, `hasMask()`, `clear()`) paints a brush or erase mask over an image on a canvas at the image's natural size, with a size slider and a clear action. `exportMaskPng(canvas, { transparentEdit? })`, `maskPixels` and `maskHasPaint` are the pure helpers: the default export is opaque white on painted pixels and opaque black elsewhere; `transparentEdit: true` makes painted pixels transparent. No dependency added. Additive.
- Issue #1242: `useVoiceCall({ events, commands })` is the headless state hook (phases idle, connecting, listening, user-speaking, agent-thinking, agent-speaking, muted, error, ended; partial and final transcript lines; `MAX_VOICE_CALL_LINES` kept), with `reduceVoiceCall`, `initialVoiceCallState` and `voiceCallPhase`. `VoiceCallBar` is the themed view: mute, hang up, an optional input device select, a `settings` slot in a disclosure, and a transcript that folds out and is an aria-live region. The host feeds events from rightkit-speech-client through `events` and performs capture through `commands`; the package adds no capture path. Owner: media-ui, as the issue proposes. Additive.
- Stylesheet: `.rk-media-thumb*`, `.rk-mask*` and `.rk-vc*` rules, all in `:where()`, with a reduced-motion rule. Not compiled.

## 0.3.4

- Fix (regression in 0.3.3): with the image stage focused (any click on the image focuses it), Left/Right no longer paged through the folder, because the stage consumed every arrow key. The stage now handles arrow keys only while the image can pan (zoomed past fit); at fit they are left unhandled, so folder paging receives them as in 0.3.2.
- 0.3.3 notes that were missing: the stage is a Tab stop after the toolbar, its role changed from `img` to `group` with `aria-roledescription="image viewer"`, and it shows a focus ring (`:where(.rk-iv-stage:focus-visible)`, zero specificity, colour from `--rk-iv-accent`). A host with a locked look can override that rule; doing so removes the keyboard focus indicator.

## 0.3.3

- The image stage is now a keyboard target: `tabIndex={0}`, `role="group"` (was `role="img"`, which hid the folder-paging buttons from assistive technology) with `aria-roledescription="image viewer"` and the file name as its label. Zoom (`+`/`-`), actual size (`0`), fit (`f`) and pan (arrow keys) work while it has focus; Ctrl/Cmd/Alt shortcuts and typing in a text field inside the stage are left to the browser. A 2px `:focus-visible` ring uses `--rk-iv-input-focus` (accent by default); override `.rk-iv-stage:focus-visible` to restyle. No other visual change.

## 0.3.2

- Republish with `dist/` present. 0.3.1 was published from an unbuilt tree and cannot be imported (exports point at ./dist/index.js); do not pin 0.3.1. `prepack` now builds.

## 0.3.1 — 2026-10-10

- Test-only: the real-browser e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade (`@rightkit/qa/chrome` re-exports it). No runtime change.

## 0.3.0

- Peer contract change: `react-image-crop` (`^11.1.2`) moved from a regular dependency to an optional peer. Only the `@rightkit/media-ui/image` entry imports it. Apps that import `@rightkit/media-ui/image` must add `react-image-crop` `^11.1.2` to their own dependencies. Root-entry-only apps need no change.

## 0.2.6 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.2.5

Update-stable styling seams; apps no longer need to reset package defaults.

- `styles.css`: every rule is now wrapped in `:where(...)` (zero specificity), so any app
  rule wins regardless of order. Includes `.rk-media-fallback` (`flex-direction: column`)
  and the narrow-screen audio rules.
- The `speedControl="menu"` `<select>` now has its own class `rk-media-speed-menu` and no
  longer carries `rk-media-btn` / `rk-media-speed` (so `min-width: 30px`, `min-height: 30px`,
  `min-width: 34px` and `font-size: 11px` no longer apply to it). Defaults: `font: inherit`,
  `color: inherit`, no border/background, 6px radius, pointer cursor, `0 4px` padding.
  `rk-media-speed` remains the cycle button.
- Visible default changes (only for apps that override nothing): the speed select is
  content-height instead of a 30px minimum, and its text inherits the controls font size
  (12px) instead of 11px. Everything else renders as in 0.2.4.
- README styling contract lists the media-player classes.

## 0.2.4 — 2026-10-07

- `adapters.icons` overrides image-viewer glyphs, starting with the sibling pagers (`caretLeft` / `caretRight`); same semantics as MediaPlayer `icons` (`null` hides).

## 0.2.3

ViewRight parity for image text fonts and the text panel; all additive, defaults unchanged.

- Font fallback split. `fallbackFontStack` / `ImageFontOptions.fallbackStack` now applies only
  when there is no font at all (empty family resolving to no bundled font). New
  `systemFontFallbackStack` / `ImageFontOptions.systemFallbackStack` (default
  `system-ui, sans-serif`) follows a named system font: `"X", system-ui, sans-serif`. Used by
  the display overlay, text-panel preview, export and print. With
  `fallbackFontStack: "'Inter', system-ui, sans-serif"` output equals ViewRight's
  `cssFontFamilyForImageText`.
- New adapters `bundledFontsLabel` (select title, default "Bundled fonts") and
  `bundledFontsEmptyOption` (empty option, default "Bundled").
- Text color control: "color" text span is `aria-hidden`; the swatch gains the diagonal-slash
  overlay (`.rk-iv-swatch-slash`) as in ViewRight.
- Bundled-font select has class `rk-iv-font-bundled`, width token
  `--rk-iv-font-bundled-width` (default 144px).

## 0.2.2

Image viewer defaults now match ViewRight; behaviours 0.2.1 added beyond it are opt-in.

- `rovingFocus` (default `false`): arrow-key roving focus is off by default, so every
  capsule control is its own Tab stop as in ViewRight. Set `true` for the 0.2.1 single tab
  stop with Left/Right/Home/End. `role="toolbar"` and `toolbarLabel` apply either way.
- Buttons now activate on mousedown for any mouse button (as ViewRight's TBtn); click still
  runs only when `event.detail === 0`.
- Fonts: `cssFontFamilyForImageText` / `fontCssForImageText` / `exportImageEdit` take an
  optional options object `{ defaultFontId, fallbackStack }`; an empty font family resolves
  through `defaultFontId`. New adapter `fallbackFontStack` (default
  `"system-ui, sans-serif"`). Adapters `defaultFontId` and `fallbackFontStack` are applied to
  on-screen text, export and print alike. A host passing
  `fallbackFontStack: "'Inter', system-ui, sans-serif"` reproduces ViewRight exactly.
- Save and print stay registered against the export source while a sibling decode is
  in flight (ViewRight behaviour). `blockExportDuringSwap` (default `false`) enables the
  0.2.1 guard that unregisters save and ignores print until the new image has decoded.

## 0.2.1

Image viewer, all additive; 0.2.0 APIs unchanged.

- `toolbarContainer` now portals only the capsule row (`.rk-iv-bar`); tool panels stay
  inside the viewer above the stage (0.2.0 moved the panels too). New optional
  `panelsContainer` portals the panels separately. Portalled parts keep their default
  styling outside `.rk-iv`.
- Capsule is `role="toolbar"` with `toolbarLabel` (default "Image tools") and arrow-key
  roving focus (Left/Right/Home/End, single tab stop, disabled controls skipped).
- Buttons act on mousedown (primary button, `preventDefault`, focus unchanged) and on click
  only when `event.detail === 0`, matching ViewRight's TBtn. Buttons gain a
  `:focus-visible` ring.
- Public styling contract documented in the README; new tokens for capsule, button, input,
  badge and sibling-arrow styling (defaults identical to 0.2.0).
- Dev: jsdom + @testing-library/react devDependencies for toolbar tests.

## 0.2.0

Breaking: the image viewer moved out of the root entry.

- `ImageViewer`, `ImageEditor`, `ImageViewerProps`, `ImageTool` are now exported
  from `@rightkit/media-ui/image`. The root entry no longer imports `fabric`.
- `fabric` is now an optional peer dependency (was a dependency), so player-only
  apps never install it or approve the `canvas` native build. Image apps add
  `fabric` and set pnpm `allowBuilds: { canvas: false }`.
- `react-dom` is a peer dependency (toolbar portal).
- ImageViewer: `toolbarContainer` prop portals the toolbar into a host element.
- Adapters: `defaultFontId`; `acquireResource` may return `{ release, update }`
  (plain release functions still work); `ResourceRequest` gains `dirty` and
  `stateExternalized`, pushed through `update` instead of re-acquiring.
- MediaPlayer: `showArtwork`, `showOpenOriginal`, `icons`, `speeds`,
  `speedControl` ("cycle" | "menu"), `labels`, `renderError`; exports
  `IconName`, `MediaPlayerLabels`, `DEFAULT_MEDIA_PLAYER_LABELS`.
- Text overlay now syncs layer `text` on update; active toolbar tokens
  `--rk-iv-active-bg` / `--rk-iv-active-fg`; styles derive private `--_rk*`
  variables from the public `--rk-media-*` / `--rk-iv-*` inputs.
- Includes the 0.1.1 fix (never published): restore the media `src` after a
  StrictMode effect remount.

## 0.1.0

Initial release.
