# Changelog

## 0.2.2 (unpublished)

- `store` owns the plan files (one per source and aspect), their lock, the policy approval and the face tracks a delivery needs; `engine-commands` adds `cmd`, the `reframe.*` commands over a rightkit-video-project project. Moved from CutRight; plan files and command results are unchanged. Not compiled.
- The render no longer puts the output name into the FFmpeg filter graph as typed: a name with `,` or `;` could add a filter.
- `reframe.render` refuses an `out` that is not one file name: `C:x.mp4` left the project on Windows.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-models` 0.5 -> 0.7, `rightkit-onnx` 0.2 -> 0.3. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Calls `rightkit_ffmpeg::verify_ffmpeg_handle` / `verify_ffprobe_handle` (renamed from `verify_*_or_development`); requires `rightkit-ffmpeg` 0.2.16.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-reframe` (CutRight).
