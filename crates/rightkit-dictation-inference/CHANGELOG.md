# Changelog

## 0.4.3

- File transcription also accepts the catalog's approved `decode-av1` FFmpeg on macOS, so one bundled FFmpeg serves an app that carries `rightkit-ingest-engine` too. Any other FFmpeg is refused as before.

## 0.4.2

- "zephyr stop", "send" and "cancel" are heard more often: the spotter keeps 12 paths instead of 8 while recording. On 926 recordings of one speaker it caught 255 commands instead of 252 (4 gained, 1 lost), heard 4 more at the first attempt, and every new trigger that could be transcribed was a spoken command. The hey-wake listener keeps 8.

## 0.4.1

- The default Windows TDT directory is `parakeet_tdt_ultra_static1500_fp16int4_20261230`.

## 0.4.0

- New `control_cleanup::cut_confirmed_command`: cuts a confirmed "zephyr stop" or "zephyr send" off the transcript from the wake time and the transcript's own word times. No model runs.
- Breaking: `AsrRuntime::with_inference_lease_until` is gone. Only the replaced search used it.

## 0.3.7

- Requires `rightkit-asr` 0.7.0, which re-exports keyword spotting from `rightkit-kws`.
- Internal: two test programs are one. No behaviour change.

## 0.3.6

- `vad::initialize_ort` (was the hidden `initialize_ort_for_probe`): an engine calls it at startup, before it loads any model, so the speech detector is not refused once keyword spotting has built a session.

## 0.3.5

- Restored: Parakeet dictation drops `um` again (through `rightkit-asr` 0.6.2). Written without compiling.

## 0.3.4

- Windows Zephyr Send alignment on long recordings now skips unrelated decoder context when the full search region fits near the end. Preserve original timestamps and the existing deadline.

## 0.3.3

- Retry failed accelerator predictions once on CPU & confirm pending voice commands in shorter context.

## 0.3.2

- Use canonical English filler removal on raw file text & timed words together. Regenerate captions from the retained timestamps.

## 0.3.1

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- **Fixed**, Windows: a model path that is not valid text is refused with an error naming it, instead of being rewritten to another path. Not compiled.

## 0.3.0

- The CoreML Whisper decode loop, mel front end, filter file and logits filters, the whisper.cpp struct declarations and the Whisper language table come from `rightkit-asr`; public paths and behaviour are unchanged. Needs the `rightkit-asr` release that adds `whisper::coreml::greedy` and `whisper::abi`. Not compiled; needs an ASR parity run on macOS and Windows. (RightKit audit C1)
- Whisper removed "um" from German and Portuguese speech, where it is a word. It is now removed only when the locked or detected language is English. Needs the `rightkit-asr` release that adds `strip_mandatory_fillers_text_for`. Not compiled.
- CoreML array functions come from `rightkit-asr`: a shape that disagrees with the data is an error and a write past the end panics, instead of writing outside the array. Needs the `rightkit-asr` release that exports them.
- Breaking: `TriggerAudioCut` gains a variant, so an exhaustive match adds an arm. `TriggerAudioCut::EmptyPreCommand`, and trigger audio is cut from the first voiced sample. Requires `rightkit-asr` 0.6.0.

## 0.2.5

- Publish the dependency requirements main already declares: `rightkit-audio` 0.4.0, where the published 0.2.4 requires 0.3.1; `rightkit-fs` 0.5.0 (cfg(target_os = "macos")), where the published 0.2.4 requires 0.4.9. The 0.2.4 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.4

- Remove a literal stop/send suffix once. Ambiguous renderings require acoustic or token timing evidence.
- Allow a shared deadline for optional alignment lease acquisition and model calls. A backend call already running finishes before the worker yields.

## 0.2.3 (2026-11-19)

- Allow hosts to set bounded wake-spotter thread, beam, blank, timing and onset-history options. Default settings preserve the existing wake policy.
- Include chosen cut timing and source in onset diagnostics when a non-default cut source is selected.

## 0.2.2 (2026-11-16)

Host switches for the wake detector's cut policy and debounce, so a host that runs its own fork of `kws.rs` can move onto this crate. Additive and default-equal: a host that sets none of the new `KwsSwitches` fields gets the 0.2.1 behaviour, cut samples and labels.

- New `KwsSwitches::cut_source` (`KwsCutSource`: `WakeCandidate` default, `ConfirmAligned`, `ConfirmFirstToken`, `ConfirmEarlier`, `WakeWithinConfirm` and the three `*Emission` variants) and `KwsSwitches::cut_source_shift_ms` (default -200, read by `ConfirmAligned` only). With a non-default source a latched command's cut is re-decided from the confirm path's first-token sample (aligned estimate or emission timestamp) behind a temporal plausibility guard; the sources other than `ConfirmAligned` return no boundary (the command keeps its text, carries no timed token, no audio cut is attempted) instead of falling back to the wake candidate's cut. The default source returns the wake candidate untouched, so the cut and its source label are exactly as before.
- New `KwsSwitches::wake_refractory_samples` (default 0, off) and `KwsSwitches::wake_start_proximity_samples` (default 0, off): drop a wake detection that starts within the window after the previous accepted detection's start (refractory, survives candidate expiry, cleared by a reset), or within the window of the held candidate's start (proximity), before the overlap rule, which still runs.
- `KwsSwitches::validate` rejects a non-default `cut_source` combined with `fricative_strict` (the wake candidate then carries no cut) or `shared_front_end` (not qualified together).
- Not ported, still different from a host's fork: configurable threads, beam width, trailing-blank, decode step, confirm context, confirm timeout, fresh-confirmation tail, keyword-span and onset-history parameters (constants here); the onset report's cut-evidence fields; the text of three stream error messages.
- The package no longer ships `src/asr_stage_timing.rs`, a benchmark stage-timing type that `src/lib.rs` never declared and nothing used (the `rightkit_asr_stage_timing` tracing target is unrelated). No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.2.1 (2026-11-16)

HeardRight's fork of this crate (`heardright-inference`) is compared with it again, so the fork can be replaced by this crate. Everything below is additive; a host that makes none of these calls gets exactly the behaviour, output and stderr text of 0.2.0.

- New host option: `configure_asr_stderr_prefix(&'static str) -> bool` sets the prefix of the two ASR diagnostic lines the CoreML decoder writes to stderr, once, before the first decode (`<prefix>WINDOW_STATS_JSON=...`, `<prefix>DECODER_CALLS ...`). Default `RIGHTKIT_ASR_`; the first call wins and a later one returns `false`. `asr_stderr_prefix()` reads the value in force. The `tracing` target of the stage-timing events stays `rightkit_asr_stage_timing`: a target must be a constant, and nothing filters on it except the default filter of the `windows_asr_bench` example.
- New: `kws_cascade` module that re-exports every item of `kws` and adds `KwsCascade`, an alias of `kws::Kws`, so a host that names the cascade `kws_cascade::KwsCascade` links unchanged.
- New: `CutResolverSwitches` (seam search on or off, the VAD plausibility pre-roll in samples, the residue strip on or off, the cleanup-first forced alignment on or off, the straddling-word tolerance in seconds). `CutResolverSwitches::default()` is the shipped behaviour: seam search on, 4000 samples, residue strip on, alignment on, 0.16 s.
- New: `resolve_trigger_audio_cut_with_switches`, `control_cleanup::cleanup_confirmed_control_with_switches` (explicit `allow_exact_retry`) and `strip_control_residue` (KWS-onset residue strip, then the fired control-tail strip). `resolve_trigger_audio_cut`, `cleanup_confirmed_control` and `cleanup_confirmed_control_with_exact_retry` keep their signatures and call the new code with default switches.
- New: `wake_handoff` (`wake_handoff_start`, `wake_handoff_audio`, `IDLE_AUDIO_WINDOW_SAMPLES`, `WAKE_HANDOFF_MARGIN_SAMPLES`): the idle-wake to recording handoff arithmetic.
- Compared and kept different: `kws.rs` against HeardRight's `kws_cascade.rs` (merged separately); `calibration::run` takes `collect_diagnostics` here and reads an environment switch there; the dead evaluator probes, ONNX beam experiments and hypothesis-batch configuration HeardRight still carries are not ported.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-asr` 0.4 -> 0.5, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-dictation-text-pipeline` 0.1 -> 0.2, `rightkit-onnx` 0.2 -> 0.3, `rightkit-vad` 0.1 -> 0.2. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- **Breaking:** `calibration::run(models_dir, samples, collect_diagnostics)` takes the diagnostics option explicitly; the `RIGHTKIT_CALIBRATION_COLLECT_DIAGNOSTICS` environment switch is removed.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Every environment switch and test-mode path removed: no `rightkit_dictation_core::dev_var!`/`dev_var_os!` read remains (engine path overrides, KWS, VAD/ORT, CoreML and Whisper probes and A/B levers, ONNX beam experiments and time-synchronous pruning, tail-noise padding, beam width, context-bias knobs). Each site now has the behaviour the variable's absence always had. `KwsSwitches::from_env` is gone (`default()` is used), `FrontendLookaheadConfig::from_env` and `AsrRuntime::prepare_frontend_lookahead` are gone, `take_fused_probe_counts`/`take_decoder_probe_counts` are gone, the aligned-array probe (`coreml::aligned_probe`, `coreml_aligned_probe.m`) is gone, and the Windows whisper tuning struct (legacy init, GPU device, flash attention, threads, audio context) is gone. The `windows_engine_commit_probe` example is removed. Adrian, 2026-11-03: "My decision was no unit tests. Only e2e." and "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore."
- File transcription runs only a catalog-verified ffmpeg: the `DevFfmpeg::try_unverified` fallback and the `allow_path` PATH lookup are removed (rightkit-ffmpeg no longer has `dev-overrides`).
- Version stays 0.1.0: the crate is unpublished, so these removals fold into the unreleased first release.

## 0.1.0 (unreleased)

- First RightKit release, moved from `heardright-inference` (tauri-app-next).
- Keyword spotting runs only on the Rust spotter, `rightkit_asr::kws` (rightkit-asr 0.4.0). The Sherpa-ONNX C API backend is gone: no `libloading` of a Sherpa library, no `KwsBackend`, no `RIGHTKIT_KWS_BACKEND` or `RIGHTKIT_SHERPA_LIBRARY_PATH` switch, and the `rust-kws` cargo feature is removed (the spotter is always compiled).
- `sherpa_kws` is now `kws` and `SherpaKws` is `kws::Kws`. `Kws::load(dir)`, `Kws::load_with_switches(dir, switches)` and `Kws::load_for_replay_with_paths(dir, paths)` replace the `*_with_backend` / `*_and_backend` loaders; `Kws::backend` is removed. `engine_paths::sherpa_kws_dir` is `kws_dir` (field `EnginePaths::kws_dir`), and its test-mode override is `RIGHTKIT_KWS_DIR` (was `RIGHTKIT_SHERPA_KWS_DIR`). `AsrRuntime::SherpaKws` is `AsrRuntime::Kws` and its runtime name is `kws`.
- Tests: the Sherpa-vs-Rust per-snapshot comparison tests are removed; the Rust cascade tests stay. Probe examples lose their `--backend` / `backend` arms.
- Staged in the unreleased 0.1.0 section: this crate has not been published, so the removal is not a version bump.
