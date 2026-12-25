# Changelog

## 0.1.1

- Moved from an app: OKLCH conversion with a gamut check (`to_oklch`, `from_oklch`), the pair check against a minimum (`check_pair`, `AA_NORMAL`, `AA_LARGE`, `AAA_NORMAL`) and, behind the new `engine-commands` feature, the `color.contrast`, `color.oklch`, `color.oklch_to_hex` and `color.audit` commands. Not built or run.

## 0.1.0 (unpublished)

- First release (rightkit#847): `Rgb`, `relative_luminance`, `contrast_ratio`, `readable_on`, `is_light`; the maths of `@rightkit/theme` `color.ts` and of `RightKitUI.RightKitContrast`. Pulse rows 31 and 32 of `.rightkit/ownership-exceptions.json` (`ClipInk.isLight`, `clip_strip/draw.rs is_light`) move onto it.
