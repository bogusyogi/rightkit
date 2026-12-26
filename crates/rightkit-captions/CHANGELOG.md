# Changelog

## 0.1.2 (unpublished)

- `track` (timeline cue track, correction matching, burn-in cut), `sets` (per-language caption sets), `validate_style_id` and `placement::prefers_upper_band`, moved from the CutRight engine.
- Fixed: `band_edges` no longer panics on a frame 10 to 14 rows high. Not compiled.
- Fixed: a styled caption cue that starts before the previous one ends is shown after it, not dropped. Not compiled.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-captions` (CutRight).
