# Changelog

## 0.3.1
- Fixed: `probe` gives up after 120 s with an `Ffprobe` error instead of blocking on a hung file; the plan's `ort_dylib` carries the runtime file name, not its install folder; `RenderOptions::default` names libx264 off macOS and Windows instead of a Windows-only encoder. Not compiled.
- Fixed: a face head whose objectness values are shorter than its class values yields no faces instead of panicking. Not compiled.
- Fixed: a span that decodes no frames no longer aborts the sample when another span decoded. Not compiled.
- Fixed: `render` refuses an output that is the source, and a plan with no keyframes, as `Invalid`. Not compiled.

- **Changed:** `track` is now a re-export of `rightkit_video_project::reframe_track`, which holds this crate's code; `rightkit-video-project` is no longer optional. The path is deprecated and stays for hosts. `track::SmoothingParams` and its 0.02 dead zone are unchanged for this crate\'s callers. Not compiled. (RightKit audit C3)

## 0.3.0

- Breaking: `ort_rt::dylib_candidates` is removed. `ort_rt::configure` binds through `rightkit_onnx::bind_app_runtime`, the one list of places an app's bundled runtime sits, and on Windows its folder now goes on `PATH`. Not compiled.

## 0.2.2 (unreleased)
- `store` owns the plan files (one per source and aspect), their lock, the policy approval and the face tracks a delivery needs; `engine-commands` adds `cmd`, the `reframe.*` commands over a rightkit-video-project project. Moved from CutRight; plan files and command results are unchanged. Not compiled.
- The render no longer puts the output name into the FFmpeg filter graph as typed: a name with `,` or `;` could add a filter.
- `reframe.render` refuses an `out` that is not one file name: `C:x.mp4` left the project on Windows.
- Requires `rightkit-fs` 0.5.6: the sweep of 0.5.3 to 0.5.5 does not check the computer, so it could remove a temp another computer on a shared folder was still writing.
- Fixed: a render killed midway left its temp file beside the output for good, although 0.2.1 said the next render removes it: `rightkit_fs::sweep_stale_temps` removes nothing. A render now reserves its temp with `rightkit_fs::OwnedTemp`, and the next render into that folder removes this crate's temps whose process is confirmed gone; a temp left before a restart of the computer stays. Temps left by earlier versions stay. Not compiled.

## 0.2.1

- A render killed midway left its temp file beside the output for good. The next render into that folder now removes it, unless the computer was restarted in between. Temps left by earlier versions stay. Not compiled.
- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-models` 0.5 -> 0.7, `rightkit-onnx` 0.2 -> 0.3. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Calls `rightkit_ffmpeg::verify_ffmpeg_handle` / `verify_ffprobe_handle` (renamed from `verify_*_or_development`); requires `rightkit-ffmpeg` 0.2.16.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-reframe` (CutRight).
