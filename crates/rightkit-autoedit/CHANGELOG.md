# Changelog

## 0.2.3

- **Changed:** the autonomy ladder is `rightkit_review::ladder`. A saved ladder now carries its schema and version; older files are read, but an earlier autoedit cannot read a new one. Not compiled. (RightKit audit, autonomy ladder)

- **Fixed:** a beat-cut word shorter than a frame could give a clip with no frames. Not compiled. (RightKit audit r12 V8)

- Test: `phrase.search` through the command, with a query in another case. Not compiled. (RightKit audit r12 V2)

- **Fixed:** `autoedit.beats` played up to 100 ms of source twice where two clips met. Not compiled. (RightKit audit r12 V8)

- **Fixed:** `phrase.search` missed every transcript word that has a capital letter. Not compiled. (RightKit audit r12 V2)
- **Changed:** the analysis envelope is built as the audio is decoded instead of from the whole file in memory. Not compiled. (RightKit audit r12 V10)

## 0.2.2
- `autoedit.apply` returns the ids it created as `clips: {video, audio}` (both empty for `already_applied`). Not compiled.
- `cuts::beat_cut` and `cmd::beats` (`autoedit.beats`), moved from CutRight's cutaway skill (`build_wx.py`): the word-exact cut of an editor's keep list (gap 0.22 s, lead 0.04 s, tail 0.06 s, its filler list, 24000/1001). Word times come from the project transcript (the shared speech service), not a model run by the script (`whisperx_align.py`). Needs `rightkit_video_project::keeplist` (0.1.6). Not compiled.
- The 16 kHz decode is `rightkit_ffmpeg::mono16k::decode_16k_mono`; the private copy is gone. A spawn or read failure now reads `could not start ffmpeg: …` or `reading ffmpeg output: …`. Not compiled.
- `cmd::retention::m_retention_show` (`retention.show`), moved from CutRight. Not compiled.
- `cmd::search` (`phrase.search`) and `cmd::variants` (`variants.create`, `variants.list`, `variants.promote`, `variants.compare`), moved from CutRight. The audio envelope is `rightkit_video_project::waveform::rms_envelope`; requires `rightkit-video-project` 0.1.6. Not compiled.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- New (feature `engine-commands`): `cmd::retention`, the audience-retention feedback commands (`retention.import`, `retention.list`, `retention.proposals`, `retention.apply`): a retention CSV bound to one render becomes reviewable cut proposals and one timeline revision. Moved, code unchanged, from `rightkit-social-analytics` 0.1.x, which no longer depends on video crates.
- Breaking (feature `engine-commands`): requires `rightkit-engine-host` 0.2.0 (the `Env` the commands take) and `rightkit-video-project` 0.1.3; the shared project-method helpers are `rightkit_video_project::engine` (were `rightkit_engine_host::project`).

## 0.1.2 (unpublished)

- Calls `rightkit_ffmpeg::verify_ffmpeg_handle` / `verify_ffprobe_handle` (renamed from `verify_*_or_development`); requires `rightkit-ffmpeg` 0.2.16.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- New, additive (feature `engine-commands`, off by default): the `cmd` module, engine command handlers moved from CutRight's `cutright-engine`: `cmd::autoedit` (auto-edit analysis, plans and apply), `cmd::autonomy` (persistent autonomy levels), `cmd::rules` (scoped editing rules and resolution), `cmd::style` (`style.measure`) and `cmd::mic` (`mic.align`). Adds optional dependencies on `rightkit-engine-host` (feature `project-cmd`) and `chrono`.

## 0.1.0 (unreleased)

- First RightKit release: CutRight's cuts, editorial, variants and rules crates as modules of one crate.
- Real-FFmpeg tests use `RIGHTKIT_FFMPEG` and the missing-asset policy.
