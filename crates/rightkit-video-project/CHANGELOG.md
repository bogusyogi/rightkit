# Changelog

## 0.1.5 (unpublished)

- `finishing` and, under `engine-commands`, `cmd::colour` (`colour.get`, `colour.set`, `colour.scopes`, `colour.chain`), moved from CutRight: settings precedence (project, recipe, app), the burn and caption-style rules, framing approval, the saved encoder and the finishing filters. The application passes its app-wide keys, default presets, refusal words and cache cap. `engine-commands` now adds `rightkit-color`.
- Requires `rightkit-fs` 0.5.6: the sweep of 0.5.3 to 0.5.5 does not check the computer, so it could remove a temp another computer on a shared folder was still writing.
- A render, ingest or still render killed midway left its temp file, which can be very large, in the project for good. The next run into that folder now removes it, unless the computer was restarted in between: then it stays. Temps left by earlier versions stay. A project copy or bundle that skips temp files must also skip names with `.rkowned-`. Not compiled.
- Security: a batch state file, which an imported project can carry, could name a cover or output key outside the batch, so choosing a new cover deleted or wrote that file. Such a state file is now refused. Not compiled.
- Security: `colour.chain` saved its FFmpeg filter text under the project's `.cache`, which an imported project can carry, and `media.thumbnail` passed it to FFmpeg. The chain is now saved under the application's data folder, keyed by project folder; a project's own `.cache/colour-chains` is ignored. Not compiled.

## 0.1.4 (unpublished)

- `batch` under `engine-commands` owns delivery state, resume, finishing pins, QA evidence matching, and covers. Hosts keep their existing schema string and supply settings, render, QA, and thumbnail integrations. Manifests written before finishing pins still load.

## 0.1.3 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- New, additive (feature `engine-commands`, off by default): `engine`, the project-method layer engine command modules share (JSON and transcript files, analysis layout, clip occurrence ranges, flat settings files, project font, bundled media tools, renders listing, `parse_fps`), and `cmd` (`projects.create`, `slot.fill`, `storage.status`, `storage.clear`). Moved, code unchanged, from `rightkit-engine-host` 0.1.x `project` and `project_cmd`. `engine::SETTINGS_SCHEMA_ID` is `video-project-settings` (was `cutright-settings`); flat settings files carry no schema id, so nothing on disk changes. Adds optional dependencies on `rightkit-engine-host` 0.2.0, `rightkit-transcript`, `rightkit-app-settings` and `rightkit-cache`.
- New, additive (feature `channel-recipe`, off by default): `channel_recipe::validate(body, styles)`, the read-only check of a channel recipe body against the presets a render accepts, moved unchanged from `rightkit-pipeline` 0.1.x (it is a render-preset check, not a generation client). Adds an optional dependency on `rightkit-color`.
- The crate documentation no longer calls it the CutRight project layer.

## 0.1.2 (unreleased)

- Calls `rightkit_ffmpeg::verify_ffmpeg_handle` / `verify_ffprobe_handle` (renamed from `verify_*_or_development`); requires `rightkit-ffmpeg` 0.2.16.
- Removed test-only code: the `RIGHTKIT_FFMPEG`/`RIGHTKIT_FFPROBE` override stub and `MediaTools::resolve_with`; `resolve` always verifies both bundled tools (Adrian, 2026-11-03: "make sure no debug assertions in their respective apps/ repos"; "My decision was no unit tests. Only e2e."; "dev mode, is mine. im the fucking owner, my data. no dummy data ... real data. snapshot and restore."). Release behaviour unchanged.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-project` (CutRight).
