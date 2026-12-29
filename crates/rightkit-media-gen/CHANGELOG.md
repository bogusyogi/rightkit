# Changelog

## 0.3.1

- Split into `rightkit-media-gen-core`, `-providers` and `-local` 0.1.0; every public path is re-exported here, so callers do not change. Items those crates share are now public. Compiled and tested on Linux.
- `store::Resolved::AlreadySettled` now holds `Box<Job>` (clippy `large_enum_variant`).

## 0.3.0

- Fixed: Nano Banana refuses an unlisted `aspect` (e.g. 16:10) with `invalid_request` instead of sending 1:1; the `17:22` alias is gone. Not compiled.
- Fixed: a Nano Banana JSON reply over 1 MiB fails as `bad_response`; downloads keep their 1 GiB cap. Not compiled.
- Fixed: an API error message from OpenAI, Nano Banana or Replicate or WaveSpeed is redacted before it is cut to 300 characters, so a key across the cut no longer leaks. Not compiled.
- Fixed: the Real-ESRGAN doctor reports a binary ready only when it prints its usage text and does not exit 126 or 127. Not compiled.
- Fixed: a Replicate model of `.` or `..` segments is refused. Not compiled.
- Fixed: two reference masks saved with the same name in one millisecond get different files. Not compiled.
- Fixed: two concurrent route-preference saves are merged in one transaction, so neither field is lost. Not compiled.
- Fixed: a generate call whose job runner does not start returns `runner_unavailable` instead of waiting on the job. Not compiled.
- Fixed: an Internet Archive item is `cleared` only with a Creative Commons or public-domain licence URL. Not compiled.
- Fixed: a `%` or `_` in an asset id no longer matches every job's result. Not compiled.

- **Fixed** (not compiled): a stock picture whose download failed is tried again when the run is resumed; its page was counted as done.

- Fixed, not compiled, money: a caller's `params.estimate_usd` of almost nothing passed every spend cap. It now counts no lower than the model's table price, and on Higgsfield, which has none, no lower than the provider's quote (asked for a new job, not on a dry run).
- Fixed, not compiled, money: Stable Audio 2.5 was reserved at $0.05 a clip and bills $0.20, so a spend cap admitted four times what it allowed. Both music models took up to 600 seconds; they make 190 (2.5) and 47.
- Fixed, not compiled: one unreadable entry ended the gallery walk of its folder and the rest was missing. The walk goes on, and each such entry counts in `skipped_path_count`. (audit mailright-015-3)
- Fixed, not compiled: with a cap below what was already spent, free local work (estimate 0) was refused. A zero estimate is no longer checked against any limit; its attempt row is still kept. (audit mailright-015-2)
- Fixed, not compiled, money: cancelling a paid request before its reply came released its reservation. The reply then failed with `spend_already_settled`, so a charged result counted in no cap and got no asset row. The reservation now stays until the reply settles it; if the process dies first, the next start (`recoverable_jobs`) counts it as spent at its estimate. A provider job id that arrives after the cancel is written in a job event. (audit mailright-015-1)
- Added `reference_sources` (configured image folders: a newest-first listing over every file, network and device paths refused before disk access) and `reference_run` (one locked image run with dry run, the one-time upload approval, and at most one job per request even when its record cannot be written). The host supplies folders, project rules, styles, prompt and locks. Written, not compiled.
- Fixed, money: a stored request that cannot be read is refused at the spend reservation (`invalid_caller_budget`) and by `CallerBudget::from_request_json`; it was read as having no caller budget. Jobs stored without a budget are unchanged, and `job.status` still shows such a job. Written, not compiled.
- Fixed: a local Blender video without transparency (turntable, exploded view, film) failed to encode, because it asked for `libx264`, which the bundled ffmpeg does not carry. It now uses the platform H.264 encoder by `rightkit_ffmpeg::h264_rule`. Not compiled. (audit viewright-012-2)
- Fixed, security: a network path in `params.image_path` of `wan2gp-i2v` was looked up on disk, which on Windows contacts that server. It is now refused from its text. Not compiled. (audit viewright-012-3)
- Fixed: a Higgsfield request failed `price_unknown` when the key was in the key store and not in the environment. The price is now asked with the stored key of the host's context. Not compiled. (audit viewright-012-4)
- Fixed, privacy: routing (`media.route`, and a `generate` that names no provider) no longer asks Higgsfield for a price. It read the stored key and sent the prompt before `privacy: local_only` was applied. A route's Higgsfield price is unknown unless the request states `params.estimate_usd`; a request that goes to Higgsfield is still priced with the stored key. Not compiled.
- **Breaking**, money: a cloud route with no price is `est_usd: null`, `est_source: unknown` (was: 0, which ranked first under `spend: cheapest`). Such a route, or one whose estimate for the request failed, is never chosen by price; naming it still works. `routing::Candidate::est_usd` is `Option<f64>`. Not compiled.
  - Step for GenRight, whose route panel is its own copy: show `est_usd: null` as price unknown.
- Fixed: a local Blender video without transparency was rendered in full before a missing H.264 encoder was reported. It is now refused before Blender starts. Not compiled.
- Fixed, data loss: a voice batch with an `output_dir` wrote `line-001.mp3` and so on over files of that name already in the folder. It now takes the next free name (`line-001 (1).mp3`) and never replaces a file; `studio.voices.export` with an `output_dir` does the same for its audio, zip and `manifest.json`. Read the names from the answer. Not compiled. (audit viewright-042-1)
- Fixed: a WAV export without normalising copied the MP3 a cloud voice returns into a file named `.wav`. It is converted now, so this export needs ffmpeg too (`ffmpeg_missing`). A source that is already WAV is copied as before. Not compiled. (audit viewright-042-2)
- **Breaking**, security: a local file goes to the user's fal storage only with the user's one-time approval of exactly those files and their contents. `confirm_fal_upload` is refused as an unknown field; a request field alone uploads nothing.
  - A refused request (`upload_confirmation_required`) names the approval in `details.approval` (`kind`, `id`) and the request to approve in `details.request`. The app mints a token for it and runs the request again with `approval_token` and `approval_nonce`.
  - The host installs the check with `host::set_consent_check`. Without one, nothing local is uploaded.
  - The bytes read for the upload must have the approved hash.
- **Breaking**, security: creating an avatar at an unpublished price needs the same kind of approval (`avatar_twin`, `avatar_photo`, `avatar_prompt`), bound to the contents of its local files. `confirm_unpublished_price` grants nothing.
- **Breaking**, security: `studio.voices.clone_elevenlabs` uploads a person's voice only with the same kind of approval (`voice_clone`), bound to the request and the recording's contents. `consent: true` still states the speaker's consent and alone uploads nothing (`voice_clone_approval_required`).
- **Breaking**: `typed::GenerateRequest` has no `confirm_fal_upload`; `fal_storage` and `avatars` have no `CONFIRM_FIELD`.
- `caller_path::caller_or_own`: a file in the app's own folders is accepted when those folders are on a network drive; the user chose them.
- Steps for GenRight:
  1. **Required.** A script in the page can call `approve_draft` itself, so a click in the page proves nothing and this crate cannot tell who called. For every kind, `approve_draft` must first show a native prompt from the app process that names the action, the files and where they go, and mint only after the user agrees there.
  2. At startup call `rightkit_media_gen_approvals::install_consent_check()`.
  3. In `approve_draft`, map `fal_upload` to `generate` and `avatar_twin`, `avatar_photo`, `avatar_prompt` to `studio.avatars.create_*`, and `voice_clone` to `studio.voices.clone_elevenlabs`. All of them take `params`, as `character_training` does.
  4. The app's own `characters.rs` calls `fal_storage::upload_file`, which is private now. Take `characters` from `rightkit-prompt-recipes` 0.3.0, whose `register_approval_kinds()` registers `character_upload`, and map that kind to `studio.characters.lock`. To keep the app's copy, build a `fal_storage::Upload` as that crate does and register the kind yourself.
  5. `studio.kdp.run` uses the removed `confirmed` and `CONFIRM_FIELD`. Copy `host::approval::TOKEN_FIELDS` from its input into the engine request instead. Its approval has its own path: the challenge takes kind `fal_upload` with `details.request` of the refusal as `params`, then the app runs `studio.kdp.run`, not `generate`, with the page's own input and the token.
  6. The app's own pages send neither old field. `FalUploadConfirm` and `approveRefused` in `@rightkit/media-gen-ui` 0.3.0 show the flow.
- Security: a path named by a caller is refused from its text when it is a network or device path (two leading slashes in any mix), before the disk is asked. On Windows, looking at `\\server\share` contacts that server and can send it the user's login. Covers `asset.import`, `asset.delete`, the avatar and lip-sync inputs, the voice clone, import, batch and export paths, the local Blender and local image inputs, and every upload to fal storage. A drive path in its long form (`\\?\C:\..`), as this crate itself returns on Windows, stays accepted.
- New `caller_path`: the check, for crates that take paths for this one.
- When ONNX Runtime cannot be configured, the music and lipsync errors now say why instead of only that it is not installed.
- Upscaling no longer leaves an empty scratch folder in the temp folder after every run. Not compiled.
- On Windows a resident process no longer keeps serving a library database that was replaced at the same path. Not compiled.

## 0.2.4

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.3 requires 0.4.9; `rightkit-roots` 0.3.0, which the published 0.2.3 does not declare. The 0.2.3 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.3

- Added `host::MediaHostConfig::keychain_guard` (default `true`) and `credentials::KeychainKeys`, so GenRight can drop its last in-tree keychain copy (`genright_protocol::keychain`). With the default, `host::keychain::store_for` denies every operation when `<PREFIX>_NO_KEYCHAIN` is set, as before. `keychain_guard: false` removes that guard: the store is the plain OS store, and the host environment cannot disable it (the universal guard of `rightkit-credentials` still applies, as it does in GenRight's copy). It governs `store_for`, `keychain_store`, the default (no injected source) `Context` store and `KeychainKeys`. `KeychainKeys` is a `CredentialSource` over `host::keychain::keychain_store()` (`KeychainKeys::open()`, service = the host app identifier). Every default keeps RightKit's behaviour; `MediaHostConfig` has one new public field, so a host that builds it without `..Default::default()` adds it.
- GenRight's call: add `keychain_guard: false` to its `MediaHostConfig` in `configure_media`; in `media_context` use `credentials: Some(std::sync::Arc::new(rightkit_media_gen::credentials::KeychainKeys::open()))`; use this crate's `rightkit_media_gen::host::keychain::{store_for, keychain_store, DEVICE_ACCOUNT}` for its other stores; then delete `genright-protocol/src/keychain.rs` (`Keys`, `store_for`, `keychain_store`, `DEVICE_ACCOUNT`).

## 0.2.2

- Added `Context::production_in(data_dir)`: the host's context (the `set_context_factory` one: its job database file name and credential store) rooted at a given data folder, library override cleared. Default (no factory): `Context::new(data_dir)`, as before. `rightkit-media-gen-models`'s install step and `rightkit-media-pipeline`'s brief caller registration call it instead of `Context::new`, so a host's database is the one they open. GenRight needs no extra call beyond its existing `set_context_factory(genright_protocol::media_context)`; it replaces `media_context_in(dir)` with `Context::production_in(dir)`.

## 0.2.1

Taken from GenRight's shipped behaviour so it can drop its own copies. Every default keeps RightKit's behaviour; each option is additive.

- Added `set_context_factory` (set once at startup): a `fn() -> Context` the host registers so [`Context::production`] returns the host's context (its job database file name through `with_db_file_name`, its own credential store through `with_credentials`). Default: no factory, so `Context::production()` is the app data root, `media-gen.sqlite3` and the guarded OS keychain, as before. Every internal `Context::production()` (the detached runner's resume at start, the local-image and Blender providers' job-store reads) goes through it, as do the other crates that call it (`rightkit-media-pipeline`, `rightkit-remote-compute`). Added `runner::resume_recoverable_with(&Context)`; `resume_recoverable()` calls it with `Context::production()`. GenRight registers `rightkit_media_gen::set_context_factory(genright_protocol::media_context)` beside `configure_media`.
- Changed: the local-lease grace override is read through the host prefix, `<PREFIX>_LOCAL_LEASE_GRACE_SECS`, then `RIGHTKIT_LOCAL_LEASE_GRACE_SECS` (default 60 s); `lease::grace_env()` returns the host-prefixed name (`GRACE_ENV` still names the `RIGHTKIT_` one). The lease threads are named `<machine_dir_name>-lease`, `-lease-keeper` and `-lease-watch` (`rightkit-...` with the default host configuration, `genright-...` under GenRight's). With the default prefix nothing changes.
- Added `avatars::price_notice()`: the unpriced-spend notice built from `MediaHostConfig::app_name` (default none, "the app"), returned in `cost_notice` and the `price_confirmation_required` message. With `app_name` `GenRight` it is GenRight's text byte for byte ("... so GenRight cannot estimate or reserve it ... not counted against GenRight's daily cap."). `PRICE_NOTICE` stays as the neutral text. The avatar route listing needs the host's `avatars::set_models_handler` (the `studio.models.catalog` and `studio.models.workers` commands) registered once, as before; without it only the API providers are listed.
- Added the brand catalogue key `gallery_path_fallbacks` (`[{"contains": "/stunning", "code": "SS"}]`, in the value passed to `gallery::set_brand_catalog`; default: absent, no fallback). When the catalogue match returns the catalogue's `default_code`, the gallery lists a file under the `code` of the first entry whose `contains` text occurs in the lower-cased path (no separator rewriting). Only the gallery's brand filter and field use it; `infer_brand_code` is unchanged. GenRight adds `{"contains": "/stunning", "code": "SS"}` to its catalogue to reproduce its `SS` rule (`SS` is not a catalogue brand).
- Added the non-default feature `catalog-1p7b`: `qts::models::Mode1p7bFile` and `MODE_1P7B_MANIFEST` (six pinned names, sizes and SHA-256 of the 1.7B CustomVoice / VoiceDesign exports, `source: None`), GenRight's values unchanged.

## 0.2.0

Folds into 0.2.0 (unpublished). Found by diffing GenRight's `genright-gen` against this crate so a host can drop its copy; every default keeps RightKit's behaviour.

- Added `host::MediaHostConfig`, `host::configure_media` and `host::media_config` (set once at startup, beside `host::configure`): `app_name` (display name in user-visible messages; default none, which keeps the neutral wording "this app" / "the host" / "the catalogue"), `log_prefix` (stderr diagnostics; default `rightkit-media-gen`), `user_agent` (stock search and downloads; default `RightKit-media-gen/0.1 (asset acquisition)`) and `spend_attach_lock_name` (default `spend-attach.lock`; a host with existing locks passes its name). `host::app_or` picks the name or the neutral word.
- Changed: environment variables are read under the host prefix first, then `RIGHTKIT_`: the budget (`<PREFIX>_BUDGET_PROJECT`, `<PREFIX>_BUDGET_REMAINING`, also in the "a budget needs both ..." message), Blender (`<PREFIX>_BLENDER_PATH`, `_BLENDER_ASSETS_DIR`), Wan2GP (`_WAN2GP_DIR`, `_WAN2GP_PYTHON`), `_LIPSYNC_MODEL_DIR`. With the default prefix nothing changes. New `ledger::budget_project_env`, `budget_remaining_env`, `local_wan2gp::dir_env` and `python_env` return the host-prefixed names (the `*_ENV` constants stay and name the `RIGHTKIT_` ones). The worker still reads `RIGHTKIT_BLENDER_ASSETS_DIR` (`local_blender::ASSETS_ENV`), which the provider sets on the Blender process. The `FFMPEG` hint in the lip-sync and voice "no verified ffmpeg" messages and the scratch folder names (`<machine_dir_name>-lipsync-<pid>`, `-realesrgan-`) follow the host too.
- Removed (breaking): the test and dev environment reads GenRight deleted on 2026-11-03: `<PREFIX>_BLENDER_WORKER_DIR` (the worker is found only by discovery), `<PREFIX>_WAN2GP_JOBS` (`local_wan2gp::JOBS_ENV` is gone; `jobs_dir()` is `<organisation root>/wan2gp-jobs`) and `<PREFIX>_MUSICGEN_MODEL_DIR`.
- Changed: Blender renders have a 150-minute deadline across all attempts of a job, persisted in `deadline.json` beside the job (a restart or a retry keeps only the time left; an unreadable file is an error, never a fresh budget). Expiry ends the process tree and the job fails with the typed code `worker_deadline_exceeded` (was: a two-hour per-attempt limit and a plain failure message). Ported from GenRight, which shipped it first.
- Changed: WaveSpeed lipsync-3 is priced per second of input video ($0.135/s; the reservation is the 300 s cap, $40.50; it was a flat $0.05 per call). Ported from GenRight's 2026-11-03 pricing from the official page.
- Changed: fal video requests send only `16:9` or `9:16` as `aspect_ratio` (anything else becomes `auto` or `16:9`, as before the value was passed through unchecked). Ported from GenRight.
- Added catalogue entry `bytedance/seedance-2.5/talking-avatar` (WaveSpeed avatar, priced per audio second), from GenRight's catalogue.

- Removed (breaking): `media`, GenRight's container probe, a second copy of `rightkit_ffmpeg::quickprobe` (the extended one: size, codec, audio codec and frame count). Use `rightkit_ffmpeg::quickprobe` (`probe`, `probe_prefix`, `probe_file`, `probe_media`, `sniff_mime`, `PROBE_PREFIX_BYTES`); the descriptor, import and stock paths now call it.
- Removed (breaking): `host::h264`, a copy of `rightkit_ffmpeg::h264_rule` (19 differing lines, all path prefixes). Use `rightkit_ffmpeg::h264_rule`; lip-sync and `rightkit-media-pipeline` call it.
- Added `typed`: the typed request and result API beside the JSON commands. `MediaGen::new(ctx)` with `estimate`, `submit` (`GenerateRequest` to `Submitted`), `run`, `status` (`JobRecord`), `wait` (`Waited`), `result` (`JobResult` of `Asset`s), `cancel` and `ack`. It is the same path as `api` (validation, routing, spend reservation, durable job, library descriptor); fields the engine adds later are kept in each type's `extra` map.
- Added `store::setting_json` and `store::set_setting_json`: one JSON setting in the `settings` table. `avatars` uses them; `rightkit-media-gen-models` and `rightkit-remote-compute` use them instead of their own copies.
- Changed (breaking): the approval token domain is the host's. `host::approval::set_token_domain` installs it once; the default is `DEFAULT_TOKEN_DOMAIN` (`rightkit-approval-v1`). A host whose clients mint tokens under GenRight's `genright-approval-v1` sets that.
- Changed: the spend ledger's sidecar tables are `media_gen_spend_attempts` and `media_gen_spend_meta`. A database with the old `genright_spend_*` tables is renamed in place on attach, in one transaction, so attempts and schema version carry over.
- Renamed (breaking): `providers::orthic_root` is `providers::tools_root` (the shared tools root, unchanged); the temporary fallback folder takes the host's `machine_dir_name` instead of an organisation name.
- Not done here (listed in the design note): the spend layer thinned onto `rightkit-spend`'s multi-cap reserve, device allowance, invoice reconciliation and budgets; the provider adapters split from the engine core; voices to `rightkit-tts`; local providers to `rightkit-local-gen`.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation (docs/audits/2026-11-11-shape-matrix/reports/genright-redraw.md).

## 0.1.2

- Added `gallery`: GenRight's gallery index (`index_roots`, `IndexFilter`, `GalleryResponse`, `GalleryReport`, `classify`, the brand catalogue and the eyes and jury state lists). It sat in `rightkit-library` as `src/artifacts.rs`, undeclared and never compiled; the shape review (2026-11-11, `rightkit-library` row) gave it its home here, next to the sidecars it reads. Its copies of this crate's names are gone: it uses `host::CALLER_SIDECAR_SUFFIX`, `AssetFacts::unknown()`, `library`'s `pair.json` name and the new `provenance::sibling_facts_path`.
- Added `host::approval::eyes_file_hash` and `host::approval::eyes_record_bound`: the eyes gate's hash and approval-record rule, which `rightkit-media-gen-approvals` and the gallery each had a copy of. `rightkit-media-gen-approvals` 0.1.0 now calls these.
- Added `provenance::sibling_facts_path`; `write_sibling_facts` uses it.
- Additive. Taken on the recommended option, pending the owner's confirmation.

## 0.1.1 (unpublished)

- Removed: the `dev-overrides` feature. ffmpeg and ffprobe resolve only through the catalog-verified bundled binary (`host::ffmpeg::trust` is always `verified`); the `<PREFIX>_FFMPEG`/`PATH` fallback and the `ORT_DYLIB_PATH` developer candidate in `qts::models` are gone. Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." Needs rightkit-ffmpeg 0.2.16 and rightkit-onnx 0.2.10 (the resolver loses its `dev`/`mode` arguments).
- Changed (rightkit#1437): `host::keychain::store_for` guards with `GuardMode::Deny`; `GuardMode::Memory` no longer exists (rightkit-credentials 0.4.6). `<PREFIX>_NO_KEYCHAIN` now denies the credential store instead of swapping in an in-memory one. Adrian, 2026-11-03: "no dummy data, no fucking made up shit. real data. snapshot and restore."

## Unreleased

- The `capabilities` module documentation names `default_models` in plain code instead of linking it: the function is private and rustdoc refuses a public link to a private item under `-D warnings` (Mac release compile 2026-11-07).
- Removed `is_dev_storage_url`, left behind when the development-only provider base override was removed; it no longer compiles against `providers` without `PROVIDER_BASE_OVERRIDES` and could never match.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `genright-gen` (genright).
- `lease` (caller leases that tie a detached local-image runner to the process waiting for it) and `runner` (detached `<engine> job run <id>` runners, their scrubbed stderr logs and resume of recoverable jobs), moved from `genright-engine` `lease.rs` and `worker.rs`. The host engine binary must answer `job run <id>` and `job cancel <id>`.
- `media_commands`: the `media.*` command surface (`media.modalities`, `media.generate`, `media.route`, `media.route_prefs`, `media.still_finish`) and its CLI word map, moved from `genright-engine` `cli_media.rs`; still finishing runs on `rightkit-compose` (feature `still-finish`).
- `voices`: the voice library (`studio.voices.*`: list, presets, provider voices, ElevenLabs and local clones, design, batch, preview, export, legacy voice-folder import), moved from `genright-studio` `voices.rs` with `data/voices/builtin.json`. The local voice-model installer is reached through `voices::set_install_hooks` (the host registers `rightkit-remote-compute`'s model installer). The `studio.voices.import_voiceright` command name is kept for wire compatibility.
- `reference`: `reference.save_png` (store a UI-made PNG such as a painted mask under `<app data>/references/` so a generate request can name it), moved from `genright-engine` `reference_cmd.rs`.
