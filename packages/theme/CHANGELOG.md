# Changelog

## 0.4.0

- **Breaking:** `wordmark.css` and `fonts/` are gone. The file declared the family `"Tanker"` and drew Hanken Grotesk SemiBold, so an app that asked for Tanker got another face without an error. An import of `@rightkit/theme/wordmark.css` now fails the build. Draw the wordmark from the app's own outlines with `Wordmark` from `@rightkit/platform-ui/react`. `wordmarkFont` and `--rk-wordmark-font` are unchanged, for apps that set their name as text.

## 0.3.7

- Fonts: the Tanker file (Fontshare, ITF Free Font License) is removed. `wordmark.css` keeps the family name `"Tanker"` and now draws Hanken Grotesk SemiBold (SIL OFL 1.1; licence in `fonts/OFL-HankenGrotesk.txt`). The wordmark looks different. A direct path to `fonts/Tanker-400.woff2` no longer resolves.

## 0.3.6

Additive. No existing export, token or default changes.

- `paletteTokens(palette, shape)` (`src/palette.ts`): derives the shared `--rk-*` map and the named resolved colours from a host's palette (`ThemePalette`). It holds the fallbacks, the split-chrome rule (`chrome` present means split), the 4.5:1 text rule on every surface the text can sit on, and the status inks and softs. `PaletteShape` takes the host's status inks (`status`, required: the package holds no colours) and its taste values (`radius`, `scrim`, `pop`), whose defaults are neutral (square, no shadow, transparent scrim). Returns `{ mode, resolved, tokens }`: `tokens` holds only `--rk-*`, `resolved` holds the colours a host builds its own names from.

## 0.3.5

Additive. No existing export, token or default changes, and no `--rk-*` shell token is touched.

- Porcelain page-body design system. `@rightkit/theme/porcelain.css` carries the page-body tokens (`--rk-porcelain-*`: page, sidebar-grade, card, ink and its two lighter steps, hairline, OK, warning and its background, the liquid form's three stops and amber, the ring colours, the type scale, the card radius 16, the button radius 10 and its 44 px floor) scoped to `.rk-porcelain`, light and dark, and the liquid form `.rk-liquid` drawn in CSS with its five states (`--working`, `--listening`, `--needs-you`, `--done`, resting by default). Reduced motion removes every animation. The scope is the page body: the app shell (`@rightkit/react-shell`: sidebar, titlebar, nav, the fused selected row) and its tokens are not restyled and `.rk-porcelain` must not be put on the chrome.
- `PORCELAIN`, `PORCELAIN_SHAPE`, `LIQUID_STATES`, `LiquidState`, `liquidClassName(state)` and `liquidNeedsCount(state)` in the root export: the same values as data, for hosts that set them from script. The Rust (`rightkit-theme` 0.1.2 `porcelain`) and Swift (`RightKitDesign`) surfaces carry the same hex values; there is no generated drift check yet.

## 0.3.4

- `rgbChannels(value, { fallback })` and `applyTokens(..., { rgbCompanions, rgbFallback })`: an opt-in tolerant path for colours that may not be hex. A non-hex value is read as comma-separated `rgb(r, g, b)` / `rgba(r, g, b, a)` (integer channels), and anything else gives the fallback string (for example `"0 0 0"`) instead of throwing, so a persisted custom colour cannot break `applyTokens`. Without the option nothing changes: non-hex still throws.

## 0.3.3

Additive. The root export list is unchanged; `parseBrand` accepts every input it accepted before.

- `themeBootScript(storageKey, { qaOverride })`: `"light"` or `"dark"` beats the stored choice (`null` or `"system"` overrides nothing). This is the option `@rightkit/react-shell`'s copy of the script had; that package now calls this function, so there is one implementation. Without `qaOverride` the script text is byte-identical to before; with it the text is byte-identical to what `@rightkit/react-shell`'s `themeBootScript` produced.
- `BrandFile.wordmark` is the product name; the font is `wordmarkFont`. A `wordmark` that is a font-family list (two or more comma-separated entries, one a lower-case CSS generic family such as `sans-serif` or `system-ui`) did nothing and hid the mistake. `applyBrand` now reports it once with `console.warn` outside production builds and still applies the brand. `parseBrand` does not reject it. The check cannot reject a product name: it needs a comma and a bare generic family keyword as an entry.

## 0.3.2 — unpublished staging

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `vitest.config.ts`, the `test` script and the devDependencies `@rightkit/qa-chrome` and `vitest`. Nothing shipped changes.

Additive. Every existing default and export is unchanged.

Added:
- Issue #986: `createPresetStore({ presets, storageKey, legacyKeys, storage })` (`src/presets.ts`): preset-id persistence with legacy-key migration over `presetTokens`, every storage access guarded. The derived second hairline `--rk-line-2` (`deriveLineSecond`: the line nudged 6% toward the opposite pole) is added unless the preset sets it. The preset lists stay per app.
- Issue #686: `presetCss(presets, { modeAttribute })` emits `:root[data-palette="<id>"][data-theme="light"]` for a `mode: "light"` preset; `TokenPreset.label?` and `presetOptions(presets)` give a labelled picker list.
- Issue #987: `SUITE_DEFAULTS` gain the status aliases `success`, `success-soft`, `success-border`, `warning`, `warning-bg`, `star` per mode, and `SUITE_MOTION` (`--rk-dur-1`, `--rk-ease-out`, `--rk-ease-spring`). All are overridable in a brand file's `tokens`.
- Issue #1016: `stage` is overridable and defaults to `#0B0C0D` in both modes (`--rk-stage`). `checkSuiteDefaults(shellCss)` and the CLI `rightkit-theme suite-defaults <shell.css>` compare `SUITE_DEFAULTS` and `SUITE_MOTION` with react-shell's `shell.css` (drift check).
- Issue #864: the Tanker wordmark face ships as `fonts/Tanker-400.woff2` with `@font-face` in `wordmark.css` (export `@rightkit/theme/wordmark.css`).
- Issue #1064: `rgbChannels(hex)` (space-separated `R G B`) and `applyTokens(record, root, { skipUnchanged, rgbCompanions })`: diffing apply and `<name>-rgb` companions. The default call is unchanged.

## 0.3.1 — unpublished staging

- Repairs runtime token and theme behavior.

## 0.3.0 (2026-10-17)

Fixed:
- `applyBrand` writes `--rk-wordmark-font` in dark mode as well as light, matching `generateCss` (#535). Test: `applyBrand wordmark font` in `src/tokens.test.ts`.

Added:
- `fontTokens({ body })` maps a body font stack onto `--rk-font-body` (#614).
- `presetCss(presets, { attribute })` emits one `:root[data-palette="<id>"]` block per `TokenPreset` (base tokens; accents stay runtime via `presetTokens`) (#618).
- `aliasCss(map, selector?)` emits a `:root` block of `var(--target)` aliases, the stylesheet form of `aliasTokens` (#618).
- `tailwindThemeCss(tokens, { prefix })` emits a Tailwind v4 `@theme` block from any token record, so `presetTokens` output can feed `@theme`. `generateCss` gains `tailwindPrefix` (default `--color-`, output unchanged) (#618).

Not built or run; verification is the root integration batch.

Added (M2-G1, CodeRight dark-default contract):
- `themeAttributeValue`, `applyThemeAttribute` and `ThemeAttributeOptions { darkRemovesAttribute }`: with the option, a resolved dark theme removes `data-theme` and only light is written. `themeBootScript(storageKey, { darkRemovesAttribute })` follows the same rule. Default unchanged (`false`: dark writes `data-theme="dark"`; the boot script output is byte-identical without options).
- The persisted store itself (`createThemeStore`) lives in `@rightkit/app-shell`, outside this package: wiring the same option into its `apply` is a separate app-shell change (see the M1-M2 owner-fix report).

## 0.2.4

Added:
- `prefersDark()` and `onPrefersDarkChange(cb)`: read the OS dark preference (`(prefers-color-scheme: dark)`) and subscribe to its changes. `onPrefersDarkChange` returns an unsubscribe, falls back to `addListener` on old Safari, and both are SSR-safe (`false` and a no-op when `window` or `matchMedia` is missing). Apps can drop their own `matchMedia` copies (ownership fingerprint `theme.runtime.prefers-dark`).

## 0.2.3

Added:
- `applyTokens(record, root?)`: sets arbitrary CSS custom properties on inline style, skips `undefined`, and returns an undo that restores previous inline values. Names are validated.
- `aliasTokens(map)`, and `SUITE_ALIASES`, the same map as `@rightkit/app-shell/suite-aliases.css` (a test keeps them identical). `--wordmark` maps to `--rk-wordmark-font` without the CSS file's `inherit` fallback.
- `presetTokens(preset, accentId?)` for theme preset x accent palettes, and `fontTokens({ mono, wordmark })` for the font token hook.
- `applyBrand(brand, mode, root, { applySuiteAliases })`. Default `false`: the flat suite aliases are written only when asked, so apps that own `--ink` or `--panel` keep them.

Fixed:
- `applyBrand` writes its tokens through `applyTokens`, so its undo behaviour is unchanged.

## 0.2.2 — 2026-10-10

- Test-only: the real-browser e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade (`@rightkit/qa/chrome` re-exports it). No runtime change.

## 0.2.1 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.2.0 — 2026-10-07

Breaking:
- Token overrides are emitted as `--rk-<name>` to match @rightkit/app-shell 0.2.0.
- `wordmark` is the product name as written (informational, never emitted). The font stack moved to `wordmarkFont`, emitted as `--rk-wordmark-font`.
