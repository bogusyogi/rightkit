# Changelog

## 0.2.0 (unpublished)

- **Fixed:** a new project is refused once 100 names are taken, instead of being written into an occupied folder. Not compiled.
- **Fixed:** `storage.status` still lists the cache folders when no absolute home is resolved, and `storage.clear` of a folder with no project.json, or a relative folder, is refused. Not compiled.
- **Fixed:** a relative project font is read from the project folder, not the engine's working directory; `..` in it is refused. Not compiled.
- **Fixed:** a project whose copied source names a path outside its folder fails to open as corrupt. Not compiled.
- **Fixed:** an in-place source under `media/` that is a link is refused, and a name containing `..` is accepted. Not compiled.
- **Fixed:** cover art is no longer taken for the video in the VFR check, or encoded into the intermediate. Not compiled.
- **Fixed:** a caption cue outside the transcript words fails the render instead of being dropped silently. Not compiled.
- **Changed:** the verified-source memo is capped at 4096 entries. Not compiled.

- Security (not compiled): a network or device path named by a project is judged by its text and never stat'ed or opened by `bundle.export` (listed as an external `network_path`), the project font, or caption placement; on Windows looking at one sends that server the person's sign-in.
- **Fixed (not compiled):** a render that misses the loudness tolerance no longer replaces the older delivery first; the file is checked where it was written.

- **Fixed:** cancelling a render did not stop automatic caption placement; it does now. Not compiled. (RightKit audit r12 V6)

- **Fixed:** waveforms cached before the content check could still be served; they are computed again. Not compiled. (RightKit audit r12 V9)
- **Changed:** placing narration registers (and so hashes) the asset once instead of twice. Not compiled. (RightKit audit r12 V11)

- **Fixed:** two caption previews at once shared their temp files, and a hung ffmpeg hung the preview. Each has its own folder now, and both ffmpeg runs end after 60 s. Not compiled. (RightKit audit r12 V12)

- **Changed:** `media.waveform` no longer holds the decoded audio in memory; new `waveform::RmsEnvelope` builds the envelope from pieces. Bar edges are now whole milliseconds. Not compiled. (RightKit audit r12 V10)

- **Fixed:** automatic caption placement ran three ffmpeg processes per clip with no time limit, also on a dry run. It now samples at most 40 clip ranges, gives each frame 30 s, and a dry run skips it (no `caption_placement` in its report). Cancelling the job still does not reach it. Not compiled. (RightKit audit r12 V6)

- Added feature `test-support`: `testing::project_with_source`, a project with one registered source for tests. Not compiled.

- **Changed:** `audio.reverb_throw` writes only a new file: an output that already exists is refused, so a rerun needs the earlier output removed or renamed. Its volume measurement now has the same time limit as its other steps (new `worker::capture_ffmpeg`). Not compiled. (RightKit audit r12 V4)


- **Changed:** `recipe.run` stops and names the step when a cut, music bed or cards it added were undone or edited over, and changes nothing then. A changed recipe replaces exactly the clips its own cut or bed created (as `autoedit.apply` reports them, so it needs `rightkit-autoedit` 0.2.2), as one undo step, where it used to cut again in front of them; if one was trimmed, split, moved or had its effects changed since, it stops and names it unless `replace_edited: true`. Clips of your own before or after the cut do not count; one inside it stops the re-cut and, with `replace_edited`, keeps its time from the start of the cut, and a music bed you removed stays removed. `keep_timeline: true` renders the timeline as it is. An upgraded project whose earlier music bed has no record of how it was made needs `replace_edited: true` once to change it. A cut now goes after the clips already on the timeline (`place: "front"` for the old order), the result names it as `placed`, and a rerun without `place` keeps it. Before, it skipped the step as done. Not compiled. (RightKit audit r12 V5)

- **Fixed:** a replaced source file put its waveform into the cache under the old content id; the file is now hashed before it is decoded. Not compiled, no test. (RightKit audit r12 V9)

- **Fixed:** `audio.reverb_throw` could overwrite its input through another spelling of its path, and a failed last step left a half-written output. Not compiled. (RightKit audit r12 V4)
- **Changed, source-incompatible:** `reframe_track` is now the one copy, taken from `rightkit-reframe`: the crop holds still inside `SmoothingParams::dead_zone` (new field, default 0: no dead zone, as before), `SmoothingParams` serializes, and `source` is a `String` instead of `&'static str` (the collapsed anchor is no longer `Copy`). Not compiled. (RightKit audit C3)
- Source-incompatible with the 0.1.6 of RightKit 50b1210a6, which was never published (the published 0.1.4 has none of these APIs, so the number stays): `cmd::render::RenderHost::finish` is replaced by `finishing()` and `face_tracks()`, the latter returning the face tracks alone; only `cmd::render` places captions, so `FinishRequest::place_captions` is removed; and the framing closure of `Finishing::render_finish` now takes whether to approve the framing without a reviewer. Not compiled.
- Additive, moved from CutRight, not compiled: `batch::Thumbnail`, the frame a `media.thumbnail` reply made, for `BatchHost::thumbnail`.
- Moved from CutRight, not compiled: `engine::cancel_job` (the `{job}` cancel reply) and `finishing::framing_auto_approves` (a dry run never approves framing).
- New, moved from CutRight's cutaway and finish skills: `keeplist` (the `START END label` list an editor writes) and `cmd::reverb` (`audio.reverb_throw`: a dry clip whose last 0.7 s bloom into a SoX Freeverb tail, peak -3 dB). Needs `sox` on PATH. Not compiled.
- Additive, moved from CutRight, not compiled: under `engine-commands`, `cmd::settings` (`settings.get`/`set` with revision, compare-and-set and the library caption-style copy; the host supplies its `recipe` check), `cmd::export` (`export.fcpxml`, `export.otio`) and `cmd::transcript` (`transcript.show`); with no feature, `project::default_project_home`, which `cmd::storage::default_project_root` now calls. Requires `rightkit-app-settings` 0.4.7.
- New, moved from CutRight: `cmd::render` (the project `render` over a host's `RenderHost`, with the automatic caption placement and its saved evidence), `render::{RenderFinish, next_job_id}`, `Finishing::render_finish`, `source::{verify_id, verify_timeline, verify_placed}` and `captions::music_duck_windows`. Not compiled.
- The refusal of a folder that is not a project names the product the host sets with `error::set_product_name`, and none when unset. Not compiled.
- Additive, moved from CutRight: `transcribe` (feature `transcribe`, the `transcribe` command over `rightkit-transcribe`; the host supplies speech options and wording) and, under `engine-commands`, `waveform` (`rms_envelope`, `media.waveform` peaks and their cache). `engine::check_settings_values` and `engine::source_duration_ms` are the settings store's value rules and the transcript length cap, now public; `finishing::room_tone_on` is new. Requires `rightkit-ffmpeg` 0.3.6. Not compiled.
- `place`: append, narration, music bed, B-roll splice and silent windows for media under `media/`, with host-named tracks, `short_hash` and `bounded_source_end`. A still refuses a hash that is not 64 hex digits and an image outside `media/`. Not compiled.
- The renders list reports a render record that cannot be read in a new record_error field instead of silently showing null. Not compiled.

## 0.1.5 (unpublished)
- New, moved from CutRight: `relink` (verify every registered source, relink only to identical bytes, append-only history) and, under `engine-commands`, `cmd::project` (`project.init`/`show`, `source.add`, `edit`, `undo`, `redo`, request parsing; the host runs `render` and supplies `ProjectHost`), `cmd::sources` (`source.list`/`verify`/`relink`) and `cmd::projects::m_projects_list` with its card index (adds optional `rightkit-db`). Not compiled.
- Additive, from a host: `doctor_rows` (feature `doctor-rows`), the `data_dir`, `resource_dir`, `editing_ffmpeg` and `hdr_to_sdr` rows of a video engine's doctor report. Written, not compiled.
- New, additive (feature `bundle`, off by default): `bundle` owns `bundle.export` and `bundle.import`, portable project bundles moved from CutRight. The host supplies the manifest kind, engine version, staging prefix and `BundleLimits`. Requires `rightkit-fs` 0.5.6. Not compiled.
- Security (`bundle`, against the code it replaces): import accepted members export never writes, including `exports/batches/*.json`, `renders/`, `qa/` and lock files; two members that land on one file; and source records naming files the bundle does not carry. All are refused.
- Security (`bundle`): a member named by another name of an earlier file, such as the Windows 8.3 short name `project/PROJEC~1.JSO` or `SETTIN~1.JSO`, replaced the checked `project.json` or `settings.json` in staging, passing the overwrite and source-record refusals. A staged file is never replaced: a later member landing on it with other bytes is refused. Not compiled.
- Security (`bundle`): a network or device path (`\\host\share`, `//`, `\\?\UNC\`) in a source record, in `settings.json` or in a generated-source record entered the imported project, where a later verify or export opened it. Such a bundle is refused, including one exported as `referenced` from sources on a network share; a `settings.json` that is not JSON is refused too. Local absolute references still import. Not compiled.
- Security (`bundle`): import opened and hashed whatever path the manifest named, so a network path handed the person's sign-in to that server; such a path is reported `network_path` and not opened.
- Security (`bundle`): no bound on the manifest, on JSON members read whole, on member count or on total size; `BundleLimits` bounds each.
- `batch`: `rel`, `keep_image` and `verify_render` are public, for `rightkit-video-delivery`; covers and output checks use them.
- Security: a render, `clip.export` included, wrote through a symlink or junction in the project, so a linked `renders` or `renders/.color` in a project from elsewhere replaced files outside it. Such a link is now refused. Not compiled.
- `cmd::clip` (`clip.export`, with the `ClipHost` trait for captions, framing, finishing and the quality gate) and `cmd::renders` (`renders.delete`), under `engine-commands`, moved from CutRight. Not compiled.
- Requires `rightkit-fs` 0.5.6: the sweep of 0.5.3 to 0.5.5 does not check the computer, so it could remove a temp another computer on a shared folder was still writing.
- A render, ingest or still render killed midway left its temp file, which can be very large, in the project for good. The next run into that folder now removes it, unless the computer was restarted in between: then it stays. Temps left by earlier versions stay. A project copy or bundle that skips temp files must also skip names with `.rkowned-`. Not compiled.
- Security: a batch state file, which an imported project can carry, could name a cover or output key outside the batch, so choosing a new cover deleted or wrote that file. Such a state file is now refused. Not compiled.
- `captions` under `engine-commands`, moved from the CutRight engine: timeline cue track, `captions.*` and `caption_styles.*` commands, caption sets and automatic caption band. `captions.preview` no longer gives ffmpeg the host's stdin or stdout, which let it read an engine's request pipe. `burn_track` returns cues with their words and honours the captions-off rule, so a CutRight clip export no longer drops styled captions or burns them when turned off.
- `finishing` and, under `engine-commands`, `cmd::colour` (`colour.get`, `colour.set`, `colour.scopes`, `colour.chain`), moved from CutRight: settings precedence (project, recipe, app), the burn and caption-style rules, framing approval, the saved encoder and the finishing filters. The application passes its app-wide keys, default presets, refusal words and cache cap. `engine-commands` now adds `rightkit-color`.
- Security: `colour.chain` saved its FFmpeg filter text under the project's `.cache`, which an imported project can carry, and `media.thumbnail` passed it to FFmpeg. The chain is now saved under the application's data folder, keyed by project folder; a project's own `.cache/colour-chains` is ignored. Not compiled.
- New (moved from CutRight): `recipe_library`, the `recipes.*` library over a `LibraryHost` (`channel-recipe`); `recipe`, the resumable `recipe.run` / `status` / `cancel` over a `RecipeHost` (`engine-commands` and `channel-recipe`); `cmd::probe`, `source.probe`; `channel_recipe::{project_recipe, ProjectRecipe, FINISHING_KEYS}`; `render::{FORMATS, format_preset, format_aspect}`. Schema id, defaults and card limits come from the application. Fixed: the library lock held only inside one process, so two processes saving at once could lose a write despite `expect_version`; it is now a file lock. A recipe's `lut_path` on a network share is refused at save and apply, so applying one no longer sends the person's sign-in to it (needs `rightkit-fs` 0.5.6). A damaged asset journal or probe cache no longer panics the engine. A corrupt library file or `recipe_ref` message now starts "project data is corrupt: ".
- `batch`: a cover chosen by another process during a long QA was overwritten, image and record. The cover is read again after QA and checked under the state lock before anything is written. Not compiled.
- Security, `batch`: a `lut_path` in a project's settings naming a network share made `batch.status` contact that server with the person's sign-in. It is refused before the disk is asked, unless it lies in the project folder. Needs rightkit-fs 0.5.6. Not compiled.
- `batch`: on a network-share project spelled with `..`, a render was saved by its `\\server` path and the batch then refused to load. It is saved relative to the project, and a state file that would not load is not written. Not compiled.
- `batch`: two engine processes writing one batch state file could drop each other's change (a chosen cover, an output's state). Writes now take a lock file beside the state files. Not compiled.
- New, additive: `reuse::existing_render` finds a finished render whose record still binds it to the revision, finishing and bytes a new render would have. Moved from CutRight's engine. Not compiled.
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
