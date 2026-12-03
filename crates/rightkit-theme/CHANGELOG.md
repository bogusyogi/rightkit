# Changelog

## 0.1.2

Additive.

- Added `porcelain`: the page-body design tokens as `0xRRGGBB` integers (`Palette`, `LIGHT`, `DARK`, `Palette::for_dark`, `Hairline`) with the liquid form's rest and amber stops, and the type and shape values (page title 32 / 600 / -0.03 em, section title 15 / 600, card radius 16, button radius 10 and its 44 floor). The same values as `@rightkit/theme` 0.3.5 `porcelain.css` and `PORCELAIN`. Page body only: no value describes an app shell's chrome.

## 0.1.1

- Added `color::Lab`, `color::srgb_to_lab` and `color::delta_e76` (CIE76 perceptual distance, sRGB to CIELAB under D65) for native UIs.

## 0.1.0 (unpublished)

Issue #960 (resolved theme tokens for non-web UIs).

- New crate. `parse_brand`, `resolve_brand` and the colour maths are ported from `@rightkit/theme` (`brand.ts`, `color.ts`): derived dark accent, 4.5:1 contrast repair, `accent-ink`.
- `design_tokens` and `design_tokens_json` emit per-mode W3C design-token JSON; the `rightkit-theme generate --json` binary writes it, with `--out` and `--check`.
- Not covered: the stylesheet generator, the contrast and hard-coded-colour checks and the runtime `applyBrand`, which stay in `@rightkit/theme`.
