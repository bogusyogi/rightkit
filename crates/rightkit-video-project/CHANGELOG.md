# Changelog

## 0.1.6 (unpublished)

- New (moved from CutRight): `recipe_library`, the `recipes.*` library over a `LibraryHost` (`channel-recipe`); `recipe`, the resumable `recipe.run` / `status` / `cancel` over a `RecipeHost` (`engine-commands` and `channel-recipe`); `cmd::probe`, `source.probe`; `channel_recipe::{project_recipe, ProjectRecipe, FINISHING_KEYS}`; `render::{FORMATS, format_preset, format_aspect}`. Schema id, defaults and card limits come from the application. Fixed: the library lock held only inside one process, so two processes saving at once could lose a write despite `expect_version`; it is now a file lock. A recipe's `lut_path` on a network share is refused at save and apply, so applying one no longer sends the person's sign-in to it (needs `rightkit-fs` 0.5.6). A damaged asset journal or probe cache no longer panics the engine. A corrupt library file or `recipe_ref` message now starts "project data is corrupt: ".

## 0.1.5 (unpublished)

- `batch`: a cover chosen by another process during a long QA was overwritten, image and record. The cover is read again after QA and checked under the state lock before anything is written. Not compiled.
- Security, `batch`: a `lut_path` in a project's settings naming a network share made `batch.status` contact that server with the person's sign-in. It is refused before the disk is asked, unless it lies in the project folder. Needs rightkit-fs 0.5.6. Not compiled.
- `batch`: on a network-share project spelled with `..`, a render was saved by its `\\server` path and the batch then refused to load. It is saved relative to the project, and a state file that would not load is not written. Not compiled.
- `batch`: two engine processes writing one batch state file could drop each other's change (a chosen cover, an output's state). Writes now take a lock file beside the state files. Not compiled.
- New, additive: `reuse::existing_render` finds a finished render whose record still binds it to the revision, finishing and bytes a new render would have. Moved from CutRight's engine. Not compiled.
- Requires `rightkit-fs` 0.5.6: the sweep of 0.5.3 to 0.5.5 does not check the computer, so it could remove a temp another computer on a shared folder was still writing.
- A render, ingest or still render killed midway left its temp file, which can be very large, in the project for good. The next run into that folder now removes it, unless the computer was restarted in between: then it stays. Temps left by earlier versions stay. A project copy or bundle that skips temp files must also skip names with `.rkowned-`. Not compiled.
- Security: a batch state file, which an imported project can carry, could name a cover or output key outside the batch, so choosing a new cover deleted or wrote that file. Such a state file is now refused. Not compiled.
- `source::VerifiedSources` re-checks a source without re-hashing an unchanged file (moved from CutRight's preview). `tools::bundled_title_font(resource_dir)` and `tools::TITLE_FONT_RELATIVE_PATH` are available without `engine-commands`.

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
