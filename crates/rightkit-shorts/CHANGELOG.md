# Changelog

## 0.3.1 (unreleased)

- `cmd::batch_evidence` holds the QA evidence of a batch output, moved here from `rightkit-review`, which no longer has its `engine-commands` feature.

## 0.3.0
- **Breaking:** `Proposals` gains `windows_truncated`, set when the window cap ends the search; the command output reports it. Not compiled.

- Fixed: a proposal with an empty clip range is refused instead of running to the end of the source. Not compiled.
- Fixed: a saved profile with a zero pacing decay span, an inverted pacing band or a negative visual-support weight is refused on load. Not compiled.
- Fixed: a proposal id that is not a plain file stem (for example `../x`) is refused before it becomes a render file name. Not compiled.
- Fixed: a cue matches only its own inflections, so "secret" no longer matches "secretary" in the hook, payoff, proof and brand scores. Not compiled.
- New, additive (feature `engine-commands`): `cmd::batch`, the renders and QA of one durable batch output: the main timeline through the host's `render` and `qa.run`, a saved variant rendered from and judged against its own timeline. Moved from CutRight. The feature now pulls `rightkit-review`'s `engine-commands`. Not compiled.
- Breaking: `cmd::shorts::ShortFinish` is `rightkit_video_project::render::RenderFinish` under its old name, and `ShortsHost::speech_windows` is removed: the render ducks music under `rightkit_video_project::captions::music_duck_windows`. Not compiled.
- New, additive (feature `engine-commands`): `cmd::shorts::{render_variant, VariantRender, VariantFile}`, the render of any saved variant, which `shorts.accept` now uses. Not compiled.
- Requires `rightkit-llm` 0.9.0 and `rightkit-video-project` 0.1.6.
- Fix: a `shorts.propose` dry run read the model key and made the paid ranking call. A dry run now ranks heuristically and says so in `ranking.fallback_reason`. A test runs the command with a key provider that panics, then `m_shorts_propose` itself as a dry run, and the release gate also tests the crate with `engine-commands`. Not compiled.
- Breaking: the secret store service is the host's. `SECRET_SERVICE` is removed, and `AnthropicProvider::from_secret_store` and `cmd::shorts::m_shorts_propose` take the service name. A host passes the name it used before, so stored keys still resolve. Not compiled.
- Fix: `shorts.accept` replaced a variant of the same name even when the person had edited it, losing the edits. It now refuses such a variant, or one it cannot read; accepting again over an unedited variant still works. Not compiled.
- New, additive: `Proposal::trim` moves a proposal to bounds a person trimmed, on word edges.
- New, additive (feature `engine-commands`): `cmd::shorts` with `shorts.propose` and `shorts.accept`, moved from CutRight's engine. The host supplies the finished look, render jobs and QA tools through `ShortsHost`. The feature now pulls `rightkit-review` (`render-qa`) and `rightkit-autoedit`'s `engine-commands`, and requires `rightkit-video-project` 0.1.5. Not compiled.
- The OCR index of a source can now be cancelled by the host instead of running to its timeout. Not compiled.

## 0.2.5

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.4 requires 0.4.9. The 0.2.4 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.4 (2026-11-16)

- Requires rightkit-llm 0.7.0. No behaviour change.

## 0.2.3

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.2.2

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version (`rightkit-llm` 0.5.0); published 0.2.1 still required 0.4.0.

## 0.2.1

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- Breaking: requires `rightkit-autoedit` 0.2.0; with feature `engine-commands`, `rightkit-engine-host` 0.2.0 (the `Env` the commands take) and `rightkit-video-project` 0.1.3, whose `engine` module holds the shared project-method helpers (were `rightkit_engine_host::project`).

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- New, additive (feature `engine-commands`, off by default): `cmd::moments`, the `moments.ocr_index` and `moments.search` engine handlers (on-screen-text moment search over `rightkit-ocr` and `rightkit-search`), moved from CutRight's `cutright-engine`. The OCR model directory is the `model_dir` argument only (no environment variable, no test-mode feature). Uses `rightkit-fs` for the atomic index write and source hash.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-shorts` (CutRight).
