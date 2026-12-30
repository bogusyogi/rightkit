# Changelog

## 0.7.1

- Fixed: text in the box that changed while the user talked no longer stops the paste when that box still has the focus. The transcript went to the clipboard only.

## 0.7.0

- Breaking: needs `rightkit-tauri-shell` 0.10 and tauri 2.13. No other change. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.6.5

- Reserve a toggle that arrives while its push-to-talk chord abort is still saving. Wait only for that session to finish. Stop or cancel withdraws the pending start.

## 0.6.4

- Use `runtime::use_resident_capture()` only with rightkit-dictation-runtime 0.4.6 or compatible resident acknowledgements. Recognize resident capture acknowledgements and drain temporary macOS clipboard objects after each engine event.

## 0.6.3

- Fixed: a poisoned backend or runtime lock no longer leaves a deferred engine restart unrun. Not compiled.
- Fixed: polling the engine info while the engine is down starts one restart at a time. Not compiled.
- Fixed: a failed surface after a saved settings patch still restarts and syncs the engine, then reports the error. Not compiled.
- Fixed: a failed watchdog recovery is logged as `transcribe_watchdog_recover_failed`. Not compiled.

## 0.6.2

- Hosts can set `optional_send_chord` to `""` to skip registering a second send shortcut. The primary shortcuts retain their own conflict reporting on startup and retry.

## 0.6.1

- Opt into independent keyboard shortcuts with `DictationHotkeys::with_independent_chords`. When another application holds the hub shortcut, dictation & send stay active. The optional status lists every unavailable chord for retry. Existing hosts retain grouped registration.

## 0.6.0

- Known limit: a destination sampled late (on Windows, at stop) still replaces the one taken at the hotkey, so the record can name the later window. Nothing is typed into it.
- Additive, moved from a host, not compiled: `launch_notices::log_notice_reply` logs a notice its surface rejected or could not be asked to show.
- Additive, moved from a host, not compiled: `settings_policy::{STANDARD_BACKEND_POLICY, AUTO_LANGUAGE}` and `settings_import::{STANDARD_IMPORT_KEYS, STANDARD_IMPORT_MAPS, STANDARD_SHORTCUT_PREFIX}`.
- Tests: `UserHotkeys::register` and `apply_patch` of a gated set in a test or hidden session are refused before the settings are read; `tauri`'s `test` feature is a dev-dependency. Not compiled.
- Additive, moved from a host, not compiled: `host_session::HostSession` (what a test or hidden session leaves alone: activation recovery, engine boot, focus observer and input hooks), `user_hotkeys::{ShortcutGate, UserHotkeys::{gated, readable_conflict, save_patch, register_and_boot}}`, `quit::release_before_exit`, `window_return::repaste_from_window` and `setup_calibration::CalibrationHost::start_after_meter`.
- Additive, moved from a host, not compiled: `legal_receipt::save` (feature `host-services`) and `lifecycle::background_sync_busy_reason` (macOS).
- Additive, moved from a host, not compiled: `app_host::pill_actions::PillActions::{copy_text_or_log, start_for_view, stop_for_view, stop_and_send_for_view, cancel_for_view, press_control, open_clip_later}`.
- Written, not compiled. `app_host::standard::HostWindowsInput` installs the Windows hooks, applies the stored push-to-talk and middle-click choices and wires the click; `engine_boot::boot_engine_at_startup` gates the launch boot, reclaims the retired model store first and falls back when the spawn fails; `state_emission::arm_for_state` arms what a committed state arms; `SplashPresses` gains `retry_or`, `copied_diagnostics` and `revealed_diagnostics`. `HostMacInput` takes `menubar_state`; its two focus coverage fields are gone, the runtime owns the coverage.
- Additive, moved from a host, not compiled: `splash::SplashButton::{ALL, region, from_region}` and `setup_calibration::stop_capture_when_hidden`.
- `app_host::pill_actions::PillPress::for_control`, `splash::SplashPresses`, `renderer_events::forward_native_event`, `settings_policy::BackendPolicy::retire_stored`, and `legal_receipt` behind the new feature `host-services`. Moved from a host app. Additive. Not compiled.
- Fix: turning AI polish off or removing a key while a file was being transcribed waited for the file to end, so the next dictation could still go to the cloud. The change now reaches the engine at once; only the engine restart waits. Not compiled.
- Fix: a file timed out and its text was lost when the user dictated while it ran. `runtime::transcribe_file` now waits up to 900 s for any file size. Not compiled.
- Fix: changing the language or speech model while a file was being transcribed failed the file. The change now applies when the file ends; dictations until then use the old one. Not compiled.
- Fix: installing the shared speech model while a file was being transcribed failed as busy. It now waits for the file to end. Not compiled.
- Fix: transcribing a long file held the runtime lock, so Quit froze the app and no dictation could start until it ended. `runtime::transcribe_file(path, verbatim)` holds the lock only to ready the engine and save the row; a host switches to it. A model switch or engine restart waits or is refused while `runtime::file_job_running()`. Not compiled.
- Fix: Retry for a taken second send chord hid the warning and left the chord dead. It now registers the shortcuts again and keeps the warning if the chord is still taken. Not compiled.
- **Breaking**, fix: the delivery tip never received the destination of an ordinary dictation. It now does; `lifecycle::emit_delivery_recorded` takes the target. Not compiled.
- Fix: voice key commands showed the wrong word ("copy" showed Done, redo showed Saved). `command_outcome::classify` compares whole chords from the `chords=` field of `rightkit-dictation-command-host`; an older engine's detail classifies as `Other`. Not compiled.
- Fix: starting a dictation from the menu froze the app until the microphone was live. The toggle now runs on its own thread. Not compiled.
- Fix: releasing or cancelling push-to-talk with nothing recording left the pill on Processing. Processing now shows only when something is transcribing. Not compiled.
- `settings_import` fixes: a refused settings open or an unreadable vocabulary fails the call, undo keeps later choices and never shortens history, shortcuts are saved together or else singly, `rollback` returns `UndoResult { kept }`, and `CommitPatch` takes the expected revision. Uses `PersistedVocabulary::check_loaded`. Written, not compiled.
- `user_hotkeys`, `launch_notices`, `settings_import`, `app_host::standard::HostSurface`, `engine_events::spawn_voice_start`, `asr_compat::Thresholds::STANDARD`, `asr_compat_report::run_in_folders`, `mic_meter::channel_payload`, `dictation_control::repaste_after_focus_returns` and `DictationSurfaces::after_restore`: a shortcut set the user can change, a host without a pill, and taking over a sibling app's settings. Moved from a host app. Additive. Written, not compiled.
- **Breaking**, fix: `dictation_control::set_history_retention` takes the number of rows the user agreed to lose and returns `RetentionChange`. A shorter period deleted older dictations and their cloud copies at once; it now answers `needsConfirm` with the number and changes nothing. Not compiled.

## 0.5.0

- Breaking fix: `splash::retry` returns the error when the relaunch helper cannot start, and the application stays open for the host to tell the user. It used to fall back to `DictationShell::restart_app`, which quits first and could end with no application open. `restart_app` is removed from the trait; a host deletes its implementation.
- The crate's own Windows test programs carry the Common Controls v6 manifest, so they start; without it every unit test died before it ran.
- `quit::quit_application` (feature `tauri`): the ordered quit: keys, resident engine, pill, paused media, exit. Moved from a host app. Additive. Written, not compiled.
- `hub_morph::{animate_hub_from_pill, animate_hub_to_pill}` (feature `tauri`, macOS): the main-thread check and the pill view's hub morph for a Tauri window. Moved from a host app. Additive. Written, not compiled.
- `settings_effects::DictationSurfaces`: which setting each desktop surface reads, with the same save, restart and sync order as `SettingsEffects`. `model_host::{DownloadPolicy, ModelHost::install, logged_download}`: one model download and its result log. `capture_folder::{open_audio, has_audio}`. Moved from a host app. Additive. Requires `rightkit-dictation-models` 0.4.0. (bogusyogi/heardright#349)
- `app_host::standard::StandardHost`: a `DictationHost` built from the application's delivery and streaming hosts, stores and values. Moved from a host app. Additive. (bogusyogi/heardright#349)
- `app_host::pill_actions::PillActions` (feature `tauri`): what the pill's buttons do, shared by the Windows and macOS views. Moved from a host app.
- `app_host::menubar::DictationMenubar` (feature `tray`, macOS): the menu helper's actions and Shortcuts intents. Moved from a host app. `tray` now enables `rightkit-tauri-shell/menubar-helper`.
- New dependencies `rightkit-dictation-pill` and `rightkit-media-control`.
- Breaking: `shell_events::ShellEventNames` gains `vad_status`, the event name `emit_shell_event` sends `ShellEvent::VadStatus` under. A host that matches `ShellEvent` itself adds the `VadStatus` arm.

- `runtime::sidecar_running_lock_free`: whether the engine process is alive and handshaken, read without the runtime lock.
- Requires `rightkit-dictation-app-runtime` 0.4.0.

## 0.4.5

- `setup_calibration`, `mic_meter`, `microphone_permission` (feature `tauri`): the recognition test step, the setup microphone meter and the permission host. Moved from HeardRight. (bogusyogi/heardright#349)
- `settings_effects::apply_at_revision`, `pill_looks::{event_for_visibility_refresh, refresh_after_visibility_change}`, `model_host::{EngineInfo, engine_info}`, and `VocabularyCommandStore` for `PersistedVocabulary`. Moved from HeardRight. Additive. (bogusyogi/heardright#349)
- `rightkit-audio` is now a dependency on every target; `rightkit-app-settings` is new and `rightkit-text-polish` is used with `store`.
- Tests: a retired selection runs until its replacement is on disk.
- `transcribe_file_options(path, verbatim)` on the runtime: a verbatim file transcript, with no text pipeline.
- Tests for a cancelled dictation (nothing is inserted, late results are dropped) and for one insertion per final result. No behaviour change. (bogusyogi/heardright#349)

## 0.4.4

- `focus_diagnostics`, `pill_looks`, `shell_events`, `onboarding_hotkeys`. Moved from HeardRight. (bogusyogi/heardright#349)
- `dictation_hotkeys`, `dictation_tray` (feature `tray`) and `forward_drag_drop`: the shortcut set, conflict status, tray actions and dropped files. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.4.3

- New module `model_host` (moved from HeardRight, heardright#349): `ModelHost` implements the `install_flow` hosts over the runtime lock and the sidecar, and runs the prewarm with its progress; the app gives its settings, paths and wording in `ModelPolicy`.
- `dictation_control::{copy_last_delivery, clip_rows}`: the engine's copy-last path, and the newest history rows for a clip card.
- New module `settings_effects`: `SettingsEffects::apply` saves a settings patch, then runs the surfaces of the patched keys and at most one engine restart.
- `asr_compat_report::run_on_runtime`: the sample check through the runtime, with its log events.
- `splash::is_stalled` is no longer limited to macOS; the Windows splash uses the same rule.
- `ModelHost::restart_resident`: a new resident engine on the current settings and model.
- `hotkey_wiring::on_middle_click`: the Windows middle-click action, with the onboarding control test.
- Additive.

## 0.4.2

- Add `sidecar::wait_for_dictation_idle(budget)`: waits for no dictation to be recording, transcribing or pasting, woken by each state change (`SharedState::set` notifies a condition variable) instead of a poll. `runtime::wait_for_state_lock_free` is the generic form. A host that polled `dictation_idle` on an interval can call it (HeardRight #527). Additive.

## 0.4.1

- A press released while its start is still pending no longer leaves the pill on recording. `PendingStart::stop_requested` reports a pending stop; the start cancels the press as empty when capture is not live 750 ms after the stop (`start_stopped_not_live`), or when the start has not reached the engine start frame 1 s after the press (`start_released_send_deadline`), and does not paint the Recording pill for a press whose stop is already pending. `await_capture_live` measures `CAPTURE_LIVE_WINDOW` with a clock deadline instead of summed nominal sleeps (a Windows sleep runs 15.6 to 31 ms, so the bound was 4 to 8 s). A `held` seal reply is confirmed only once the start frame was sent (`PendingStart::note_start_frame_sent`), not on the warm-up alone. `PendingStart::cancel` is public. New telemetry lines: `start_gate_wait`, `start_runtime_lock_wait`, `start_prepare`, `start_backend_send`, `start_capture_live_wait`.
- A `SessionReset` that carries `HostCommand::TransformLastPaste` is acted on: the shell looks up the confirmed paste by its delivery id, calls the new `DictationHost::transform_last_paste(transcript, transform)` and reports the result on the pill as a dispatched or failed command. Before, the host command was dropped and the legacy failure showed instead, so "uppercase that", "lowercase that", "title case that" and "capitalize that" always failed. The default of the new method refuses. Additive.

## 0.4.0

- Removed `dev_seed_history_record` (the `Runtime` method and the engine runtime's): it wrote a made-up delivery into the real history. No fake data exists in QA (Adrian, 2026-11-03 "no dummy data ... real data. snapshot and restore"; 2026-11-30 "i have said multiple times that no fake data"). HeardRight's `seed_history` QA command, its only caller, is gone (heardright 3f195de6). Breaking: a caller dictates for real instead.

## 0.3.6

- A stop whose capture seal the engine does not confirm within `CAPTURE_SEAL_WAIT` (300 ms) proceeds instead of cancelling the session. The engine's stop seals the recording itself, and the release instant travels in the seal frame, so a late seal still cuts at the release. Before, `seal_capture_for_stop_at` cancelled a committed session on a missing or late reply and every stop path returned `Capture release could not be sealed; recording discarded.`, contrary to the function's own contract; on a busy machine whole dictations were lost (HeardRight Windows journey J-016, 29 Nov). `seal_capture_at_recorded_release` returns whether the engine confirmed and the deferred stop runs either way. The telemetry line `capture_seal_unconfirmed` (`phase=stop_proceeds`) marks the case.

## 0.3.5

- Add `state_decisions::{session_busy, TrayLook, tray_look, AlertSignal, microphone_alert}`: the in-flight check (recording, transcribing or pasting), the tray icon look per committed state, and the microphone-blocked alert decision (raise on a denied-capture error, clear on recording or transcribing, else keep). `sidecar` now uses `session_busy` in place of its private copy.
- Add `sidecar::prewarm_staged`: the lock-free process start and handshake followed by the runtime prewarm. Additive.

## 0.3.4

- Add `vocabulary_commands` (`VocabularyCommandStore`, `add_vocabulary`, `accept_vocab_suggestion`, `remove_vocabulary`, `import_vocabulary`): validate, mutate the host's store, then sync the engine.
- Add `sidecar::dictation_idle`: whether no dictation is recording, transcribing or pasting; a runtime that cannot be locked is not idle.
- Add `model_update_prompt_events` (`ModelUpdatePromptEvents`, `emit_model_update_prompt`): the two renderer events of a model update prompt, with the host's event names, tab and delivery.
- Add `whisper_host` (`WhisperServices`, `WhisperProgress`, `whisper_model_status_for`, `download_whisper_model_for`): a `WhisperHost` over the host's three services and a progress closure.
- Additive only: no existing item changes.

## 0.3.3

- Add `file_transcribe` (`preflight_media_file`, `host_read_check`, `files_settings_url`, `validate_export_path`, `write_text_export`, default extension lists): media-file preflight and guarded transcript export. Host passes extension lists & app name. Additive.
- Add `asr_compat_report` (`run_sample_check`, `report_for`, `CompatReport`, `CompatLabels`, `SampleTranscript`): the serialisable compatibility result and the whole captured-sample check over `asr_compat`; host passes thresholds, profiles & message templates. Additive.
- Add `engine_cache` (`recompile_resident_cache`, `selected_model_missing`, `streaming_final_from`): composed cache-clear-and-restart under the backend-transition gate, selected-model-missing check & `ReconcileOutcome` to `StreamingFinal` conversion. Additive.
- Add `onboarding_gates` (`registration_gate`, `registration_refusal`, `enable_onboarding_dictation_test`) for hotkey registration after onboarding. Additive.
- Add `RendererEvents::emit_on_main_thread` (feature `tauri`) for emits from input-hook threads with a completion callback. Additive.

## 0.3.2

- Add host-configured ASR sample evaluation, capture-folder migration, command-outcome classification, hotkey gates & settings policy.
- Add opt-in `tauri` feature for routed renderer delivery & native drag/drop conversion over existing `renderer_routes`; hosts keep manifests, window/event names & copy.

## 0.3.1

- Pair native release edges with their capture attempt; keep wake word and existing activation routes available.

## 0.3.0

- Serialize partial streaming with session stop/cancel/start; reject stale sessions, duplicate revisions & changed engine generations before host input. Keep post-stop drafts available for recovery.

- Shared repaste control emits stored recovery/history on refusal without another effect; renderer channel names are JSON encoded; new event/hotkey diagnostics classify errors without content.
- Add shared shell/event/lifecycle/hotkey/control/renderer routing paths consumed by current app wrappers. `DictationShell` carries per-handle operations; `DictationHost` adds host policy, platform callbacks & required history-export labels. Copy, theme, event/window names & composition stay in host.

- Breaking host contract: `streaming_take_for_final` returns `StreamingFinal` (`NothingWritten`, `Reconciled { remainder }`, `Stopped { tag, cause }`). Stopped or uncertain prior writes bypass final delivery & Return, preserving full transcript with clipboard untouched. Reconciled streams insert only remainder; recovery/history keep full transcript.
- Add donor `dictation_error::error_log_code` & `history_error_log_code`, already called by current app command/event paths.
- Add host-configured final delivery, destination capture, focus coverage, state decisions & serialized state emission modules. App copy, theme & composition remain host-owned.
- Repaste uses host delivery backend once, persists its returned outcome & succeeds only for a confirmed paste. Copy reads host last-delivery/history state directly. Cancelled, draft, synced & file rows remain excluded from restored manual delivery.
- Default final delivery preserves clipboard & returns a recovery record until host supplies delivery policy. It never calls insertion callback.
- Raise command-host, models & app-runtime floors to 0.3.0, core to 0.3.2, telemetry to 0.2.2 & transcript-library to 0.1.4. Add automation 0.7.1 for platform destination proofs.
- Last-paste casing requests return a command failure. The shell needs an editor-authoritative, conditional replacement of the prior insertion before it can support this operation.

## 0.2.2

- Sidecar state-probe mismatch logs omit reply contents & session identifiers, including transcript-bearing replies from older peers & unknown state strings.

## 0.2.1

HeardRight's runtime is compared with this crate and every difference in its output is taken; nothing changes for a host that makes no call below.

- `host::set_product_name(&str)` (once per process; returns `false` when already set) names the product in the pill label shown when Windows refuses microphone access ("Microphone access is off for `<name>` in Windows Settings"; default "this app"). `host::product_name()` returns it.
- `host::set_engine_name(&str)` (once per process) names the engine process in the message logged when it crashes ("`<name>` crashed"; default "engine crashed").
- Compared and kept: the final-delivery policy, focus pins and start-field capture that HeardRight's runtime holds inline stay in the host (`DictationHost::deliver_final` and the `capture_*` methods).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-dictation-app-runtime` 0.1 -> 0.2, `rightkit-dictation-command-host` 0.1 -> 0.2, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-dictation-models` 0.1 -> 0.2, `rightkit-dictation-telemetry` 0.1 -> 0.2. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Removed (breaking): the `*_for_test` hooks (`apply_sidecar_control_tail_for_test`, `watchdog_progress_event_for_test`, `transcribe_watchdog_due_for_test`, `state_emission_permitted_for_test`, `stale_error_expiry_rejected_for_test`, `shared_state_clone_shares_for_test`, `lock_free_facades_absent_for_test`) and the `controller` re-export (the module is gone from rightkit-dictation-core 0.2.3). Adrian, 2026-11-03: "My decision was no unit tests. Only e2e."; "dev mode, is mine ... real data. snapshot and restore."
- Removed (breaking, rightkit#1437): the `test-mode` feature (and its forwarding to `rightkit-dictation-core` and `rightkit-dictation-app-runtime`); the runtime-lock depth assertions; the `RIGHTKIT_DICTATION_ENGINE`, `RIGHTKIT_SIDECAR_AUTORESTART` and `RIGHTKIT_HISTORY` switches; and the in-process `RuntimeApp::Fake` runtime with its fixed "Test transcript" engine. `RuntimeApp` is the engine runtime only. Release behaviour is unchanged. A build that enables `rightkit-dictation-tauri/test-mode` no longer resolves: drop the feature.
- Why: Adrian, 2026-11-03: "no debug assertions"; "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore."
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from HeardRight. Platform delivery, focus capture, history stores,
  settings, vocabulary, sync and media control are reached through `host::DictationHost`.
- Environment switches renamed to `RIGHTKIT_DICTATION_ENGINE`, `RIGHTKIT_SIDECAR_AUTORESTART`, `RIGHTKIT_HISTORY`.
- `watchdog_tick` takes the state-emission closure instead of an app handle.
- The microphone-denied pill label no longer names the product.
