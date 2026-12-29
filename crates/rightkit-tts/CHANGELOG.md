# Changelog

## 0.3.4

- Fix: `SystemTts::synthesize` allocates a unique per-synthesis temp directory with an RAII recursive cleanup guard so concurrent calls never collide on `segment-0.wav`/`.aiff` or leave intermediates behind on error.
- Fix: `Speaker::stop` / `Speaker::stop_all` track in-flight cut generations so the speaking thread waits for cancellation and flush hooks to finish outside the lock before starting the next queued utterance.
- Fix: `OutputSink::push` bounds stereo/multichannel interleaving to available free whole frames (capped per call) in a reusable scratch buffer while still calling `push_samples(&[])` when full, eliminating quadratic backpressure copying.

## 0.3.3

- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.

All notable changes to `rightkit-tts`. Versions follow Cargo semver; while the
version is `0.x`, a minor bump may carry breaking changes.

## 0.3.2

- New `speech_out` module (VO-4, `docs/contracts/voice.md` in the Pulse repository): `Speaker` says text sentence by sentence, queueing each sentence to the sink as soon as it is made, so the first is audible while the rest is still synthesised. Each `speak` returns an `UtteranceId`; `stop(id)` ends that utterance at once (synthesis interrupted, queued audio flushed) and `stop_all` is the barge-in, returning after the flush. `SpeechEvent::FirstAudio` reports time to first audio. `SpeechSynth` and `SpeechSink` are traits; adapters `QtsSynth` (feature `client`), `SystemSynth` (feature `system`) and `OutputSink` (new feature `playback`, rightkit-audio output; it also feeds the echo reference). One new thread per `Speaker`, declared in the resources table. Additive. Time to first audio and the choice of voice are not measured.

## 0.3.1 (2026-11-16)

- Added (feature `engine`) `worker::worker_main(args) -> !` and `worker::worker_main_with(args, model_dir_env) -> !`: the whole worker `main` (parse the arguments, resolve the model folder, vocoder and backend, run the engine loop; a bad argument or an unresolvable model folder exits 64). The crate's own `rightkit-tts-worker` binary is now `worker_main(std::env::args().skip(1))` and behaves as before; a host that ships the worker under its own name calls the same function from its `main`, after any start-up of its own. `worker_main_with` names the host's own variable in the "cannot resolve the model folder" message; which variables are read is unchanged.

## 0.3.0

- Breaking for dependents: dependency requirements `rightkit-onnx` 0.2 -> 0.3, `rightkit-tts-qwen` 0.2 -> 0.3. 0.2.5 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.3.0 instead of changing 0.2.5 in place (#1572). No source change in this crate since 0.2.5.

## 0.2.5 (unpublished)

- Removed: the `dev-overrides` feature (and its forward to `rightkit-onnx`). An inherited `ORT_DYLIB_PATH` is stripped from the worker and never read in every build. Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore."
- Declares the `rightkit-tts-worker` helper in `[[package.metadata.rightkit.helpers]]` (build features, bundle location, override variable, signing), so an app and the release tooling know the worker must be built, bundled and signed; Cargo never builds a dependency's `[[bin]]` (rightkit#1346 item 3). No source change.

## 0.2.4 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.3 (2026-10-17)

- Depend on rightkit-child-process 0.5.0 (and rightkit-sandbox 0.5.0 where used); no behaviour change.

## 0.2.2

- Security (behaviour change): the `ORT_DYLIB_PATH` developer override no longer follows `cfg(debug_assertions)` (`client.rs` worker spawn, `models.rs` `bind_ort_runtime`, `developer_env_runtime`). It is now behind the explicit, non-default `dev-overrides` feature, which forwards to `rightkit-onnx/dev-overrides` (Orthic-Labs/rightkit#109). Installed dev builds use the dev profile with debug assertions on; without the feature they now behave like release: the client strips `ORT_DYLIB_PATH` from the worker, `bind_ort_runtime` clears it, and `find_onnxruntime` ignores it. App migration: enable `rightkit-tts/dev-overrides` only from a QA/test feature to keep the old debug-build behaviour. Requires `rightkit-onnx` 0.2.5. Tests: the two env-override tests assert the feature instead of `debug_assertions`. Not built or run locally.

## 0.2.1

- Republished on the renamed dependencies: `rightkit-onnx` (was `rightkit-ort`), `rightkit-child-process` (was `rightkit-process`), `rightkit-tts-qwen` (was `rightkit-qts`). The 0.2.0 on crates.io was packaged before the renames and still named the old crates.
- Fixed: model verification rewrote `.verified.json` on every successful check, even when nothing was hashed and the cache was unchanged, so a read-only check modified the model folder. It now writes only when the cache content changes (found by GenRight, whose unit tests touched a real model folder this way). Not built or run locally.

## 0.2.0 - 2026-10-11

Security (release builds): ONNX Runtime selection no longer reads `ORT_DYLIB_PATH`. Before this
release, `models::find_onnxruntime` went through `rightkit_ort::discover_runtime`, which honours that
variable in every build, and the client exported it to the worker. Now:

- Release builds never read `ORT_DYLIB_PATH`. The client removes it from the worker environment, and
  the worker clears any inherited value at start. Debug builds keep it as a developer override, the
  same gate `rightkit-ort` uses for its developer override.
- A runtime given explicitly with `QtsClient::with_ort_runtime` is used in every build; it must be a
  file, else synthesis fails with `runtime_missing`.
- Without an explicit runtime, release builds search `runtime/` beside the exe, the exe directory,
  and `<data>/runtime/qts`, skipping Windows-ML `System32` copies.

Other changes:

- Wire: `Request::Synth` gains `mode`, `instruct` and `speaker` after `voice_prompt`, all
  `#[serde(default)]`. A new `Mode` enum (`base`, `custom_voice`, `voice_design`; absent means
  `base`). `Reply` is unchanged, and old workers ignore the new keys.
- `rightkit-tts-worker` accepts `--mode <base|custom_voice|voice_design>`, `--vocoder`, `--data-root`
  and `--ort`, and loads the engine for that mode. Unknown arguments and an unknown `--mode` exit 64.
  The worker reports a missing model file as `model_missing: <mode>: <paths>`, which the client
  surfaces with code `models_missing`, the same class as its pre-spawn check. A worker holds one
  engine per mode (below) and never answers `mode_mismatch`.
- `SynthOptions` gains `mode`, `speaker`, `instruct` and `max_interior_silence_ms`. The new
  `SynthOptions::validate` checks the mode's inputs before any worker starts. `speaker` names are
  checked against `PRESET_SPEAKERS` in every build (case and surrounding space ignored, as the engine
  does); a test under `engine` keeps the list equal to `PresetSpeaker::ALL`.
- `max_interior_silence_ms: Option<usize>` (default `None`, output unchanged). Each chunk's interior
  silent runs (|sample| <= 327 at 24 kHz) longer than the cap shrink to exactly the cap, keeping the
  first `max / 2` and last `max - max / 2` samples. This runs after edge trimming and before the join
  pause. The cap converts milliseconds to samples at 24 kHz.
- Data root: `QtsClient::with_data_root(PathBuf)` resolves models, voices and runtime search under the
  caller's root (absolute). `try_data_root` remains the fallback. `RIGHTKIT_TTS_MODEL_DIR` still
  overrides the model folder. New `models::data_root_in`, `model_dir_in`, `try_voices_dir_in`,
  `find_onnxruntime_in`, and `QtsClient::clone_into_library` / `resolve_voice_record`.
- `models::MODE_MANIFESTS` lists the 1.7B CustomVoice and VoiceDesign exports (names only).
  Their sizes and SHA-256 are not pinned yet, so `models::verify_mode` skips them; the worker's
  path check still reports a missing file.
- Requires `rightkit-qts` 0.2.6 (`from_model_dir_for_mode_with_vocoder`, `PresetSpeaker::parse`).
- Requires `rightkit-transcript` 0.3.0 (new `EndSource::SourceBoundary` and `TranscriptError::MissingField`).
  rightkit-tts only constructs `EndSource::Interpolated` and matches no `EndSource` exhaustively, so
  it needs no new arm.
- Breaking for Rust callers: `SynthOptions` and `worker::run` changed. Construct `SynthOptions`
  with `..Default::default()`; the worker is started with `worker::WorkerConfig`.
- `worker_args` is a new module that parses the worker command line.

Locations, worker identity and idle policy (additive; defaults and environment behaviour for a
client that sets none of these are unchanged):

- Model locations: `QtsClient::with_model_dir(dir)` (default folder; beats `RIGHTKIT_TTS_MODEL_DIR`),
  `with_vocoder(path)` (default vocoder), `with_mode_location(ModeLocation { mode, model_dir,
  vocoder })` and the shorthand `with_mode_model_dir(mode, dir)`. `vocoder: None` means the mode
  folder's own `qwen3-tts-vocoder.onnx` when present, else the default vocoder. The client resolves
  all three modes and sends every location to the worker as `--mode-model-dir <mode> <dir>` and
  `--mode-vocoder <mode> <path>` before it reports ready. `WorkerConfig` gains `mode_locations` (and
  `with_mode_location`); `--model-dir` / `--vocoder` stay the starting mode's location.
- One worker, one engine per mode: modes load on first use and are kept; switching mode no longer
  respawns the worker. A respawn happens only when the client's configuration differs (executable,
  locations, runtime, data root, idle window). Cloning always uses the Base engine and the Base
  location, even when the worker started for `VoiceDesign`.
- Pre-spawn presence check per mode (`models::missing_for_mode`, `mode_model_files`): a missing
  file is `models_missing` before any worker starts. The 1.7B file names follow `rightkit-qts`
  (any of f16, q8_0, q6_k, q5_k, q4_k; a bundled export; per-component files). `models::verify_base`
  accepts a vocoder outside the model folder.
- `QtsClient::engine_info(&self, backend)` runs on the client's own configuration; the free
  `engine_info` is unchanged.
- `QtsClient::with_worker_exe(path)`: an exact path that beats `RIGHTKIT_TTS_WORKER`,
  `GENRIGHT_QTS_WORKER` and discovery; when the file is absent the result is `worker_missing`,
  never a fall back. `QtsClient::worker_exe()` returns what a launch would use; both go through one
  resolver.
- Idle policy: `WorkerConfig::idle_timeout: Duration`, worker argument `--idle-secs <n>` and
  `QtsClient::with_idle_secs(n)`. An explicit value wins over `RIGHTKIT_TTS_IDLE_SECS` and
  `GENRIGHT_QTS_IDLE_SECS`; `0` keeps its meaning (a zero window: the worker exits as soon as no
  request is waiting). With nothing explicit the environment decides, then 600 s
  (`worker_args::env_idle_timeout`, `WorkerArgs::idle_timeout`).
- Explicit ONNX Runtime: `models::bind_ort_runtime` sets `ORT_DYLIB_PATH` and puts the runtime's
  directory first on `PATH` before the engine loads, so Windows finds the DLLs beside it. Needs
  `rightkit-ort` 0.2.3 (`prepend_runtime_dir_to_path`; `export_discovered_runtime` now also adds the
  directory when `ORT_DYLIB_PATH` was already set).
- `protocol::PRESET_SPEAKERS` and `is_preset_speaker`; `ModeLocation` and `PRESET_SPEAKERS` are
  re-exported at the crate root.
- Breaking for Rust callers (unpublished 0.2.0): `WorkerConfig` gains `mode_locations` and
  `idle_timeout`.

## 0.1.1

(0.1.0 was already on crates.io; the entries below ship as 0.1.1.)

After the first-release feature list below, before publication:

- Requires `rightkit-transcript` 0.2.0 (the 0.1.x line is no longer in the workspace).
- `thiserror` is now compiled only with `system` (its only user, `SystemTtsError`); `client`-only
  builds drop it.
- Model manifest hashing (`models::sha256_file`) uses `rightkit_fs::digest`; the direct `sha2`
  dependency is gone.
- New fail-closed `models::try_data_root`, `try_model_dir`, `try_voices_dir` (error type
  `DataRootError`): no temp-directory fallback and a relative base is rejected. The client and
  worker use them, so an unresolvable data root now reports `models_missing` / `voice_missing`
  instead of reading from the OS temp directory. `data_root`, `model_dir`, `voices_dir` keep their
  signatures and legacy fallback.

First crates.io release. Features:

- `system`: OS voice backend (`say` and `afconvert` on macOS, SAPI on Windows)
  rendering to an isolated WAV with a word-timed manifest.
- `client`: QTS worker client (`QtsClient`), sentence chunking, and model
  manifest verification.
- `engine`, `metal`, `vulkan`: the Qwen3-TTS worker (`rightkit-tts-worker`
  binary) and its accelerator features.

Earlier history is in the git log of this repository; this file starts at the
publication point.
