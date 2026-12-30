# Changelog

## Unreleased

- `worker::CONTROL_ALIGNMENT_BUDGET` is public, so a replay runs the search under the time the app gives it.

## 0.4.12

- **Fixed:** the search for the spoken "zephyr stop" or "zephyr send" in the audio gets up to 3 seconds instead of 400 ms. The short limit ended 10 of 27 searches on a busy Windows laptop, so a misheard command such as "is for send" stayed at the end of the text. Most searches still take 100 to 500 ms.

## 0.4.11

- **Fixed:** a dictation ended by a confirmed "zephyr stop" or "zephyr send" is always pasted, and "send" always presses Enter, as in October. When the command's words were not found in the text, or finding them ran out of its 400 ms, the dictation went to History only, with nothing pasted or copied. In the field that was about one in six voice-stopped dictations.

## 0.4.10

- Internal: four command line tests moved out of the library source. No behaviour change.

## 0.4.9

- **Fixed:** the speech detector loads on macOS again. Keyword spotting built the first ONNX session, so the detector was refused on every start: the opening two-second command probe, silence auto-stop and the silent-recording discard never ran.

## 0.4.8

- **Fixed:** on Windows a standalone spoken command restores the window captured at recording start before it is dispatched, as in October. Not compiled.

## 0.4.7

- Prioritize live Mac dictation while leaving queued file work at normal priority.

## 0.4.6

- Resume a resident stream on press without opening a precise epoch. Distinguish resident recording cutoffs from exact native capture acknowledgements.

## 0.4.5

- Speech file requests with explicit English apply N0 before polish. Verbatim & automatic multilingual transcription keep their previous behavior.

## 0.4.4

- Hosts can reuse a resident microphone stream across recordings & drain the streaming samples on stop.
- **Fixed:** a non-UTF-8 command-line argument no longer panics the engine. Not compiled.
- **Fixed:** a relative `coreml_model_dir` in the launch frame is refused, as the models-root rule says. Not compiled.
- **Fixed:** a file job waits at most 10 minutes for a dictation to end, then fails. Not compiled.
- **Fixed:** the IPC server answers `busy` beyond 64 request threads, instead of spawning without limit. Not compiled.
- **Fixed:** a `ReplaceRecentHistory` payload that does not decode is refused and leaves the recent list as it was. Not compiled.
- **Fixed:** the diagnostic writer queue is bounded; jobs are dropped when it is full. Not compiled.
- **Fixed:** a failed speech-service start stops its listener, as dropping the service does. Not compiled.
- **Fixed:** the panic report logs the thread and location, not the panic message. Not compiled.
- **Fixed** (not compiled): on macOS, a dictated transform whose selection had moved lost the words; they are now copied to the clipboard, as on Windows.

## 0.4.2

- When a selection changes during a transform, macOS now copies the result to the clipboard like Windows. Neither platform requests Enter on this fallback. (K-064-1)

## 0.4.1

- **Changed:** `windows_audio_lifecycle` is now a re-export of `rightkit_audio::lifecycle`, which had the same code. The path is deprecated and stays for hosts. Not compiled. (RightKit audit C4)

## 0.4.0

- Fix, not compiled, no test (needs a real microphone): after a recording the next press opened the microphone cold and could lose the first word. The worker reopens it paused, once, when it is idle. (audit mailright-018-2)
- Fix: a file transcription could fail with "speech model reloaded; retry" at the next dictation, when the language or model had been changed during an earlier one. The engine now waits for a dictation to end and loads the chosen model before it starts the file. Not compiled.
- Fix: a microphone lost while dictating (unplugged, a read error, a failed recovery after sleep) no longer throws the recording away. What was said before is transcribed and kept in History, and the reason is shown; a recording without words reports the failure. A recording that ends in History (this one, or a cancel) never runs its words as a voice command.
- With the default input setting, a Bluetooth default microphone gives way to a better one through `rightkit-audio`; a replacement that does not open, errors or delivers no frames falls back to the system default, and one whose finished recording is all zeros is not used for the next. The choice is logged as `capture_input`.
- Breaking: the re-exported inference modules come from `rightkit-dictation-inference` 0.3.0 and `WorkerEvent` gains `VadStatus`. A host that also depends on the inference crate moves to 0.3.0 with this release.
- A headless speech service (`--speech-service`) started for an app that configured its own non-HeardRight speech role takes `HostRole::Neutral`, so that app's own engine can take over from it. HeardRight and hosts that configure no role keep `HeardRightHeadless`.
- A `Neutral` headless service does not exit when idle: no other app can start it again. HeardRight's headless host still exits after 10 idle minutes.
- A host that finds the model lease held before the holder has published its record waits up to 30 s for the record, then asks for the takeover, instead of failing as busy.
- Requires `rightkit-dictation-inference` 0.3.0.
- A host that yields to a takeover first stops a live recording and keeps its transcript in history (not typed), waiting up to 15 s; after that it cancels the recording and leaves the app's draft row for recovery. No new recording starts once it is yielding. A recording stopped this way runs no voice command and sends no keystroke, even if it sounds like a command. The 15 s also cover telling the app and sending the transcript, and the host does not leave before the transcript is sent or that time is up.

## 0.3.3

- The stdio file transcription request honours `verbatim`; add `WorkerHandle::transcribe_file_own_options`.

## 0.3.2

- Chained commands in finalize (Prana SPK-2, L-01, V-03; additive). A final transcript that is a chain ("open Claude and go to the first chat", "open Chrome and go to my dashboard", "play X", "open X in Y") runs through `rightkit_voice_commands::destinations::run_chain` before the single-command classification (Pro only; not for a command the worker already auto-fired). Result is `CommandDispatched` (`chain`, step count) or `CommandFailed` with the reason and the step that stopped. A lone "play X" or "open X in Y" needs a saved name, so dictation is not taken for a command. `host::configure_chain_ui(Box<dyn ChainUi>)` (once per process) supplies target resolution, read-back, select and the one-time question for an unknown destination name; with none configured, steps that need the screen stop with a reason and an unknown name stops the chain. A name the user answers is saved in the app data folder (`destinations.json`).
- `host::configure_speech_role(HostRole)` / `host::speech_role()` (once per process): the role of the app-spawned engine in the speech service, default `HeardRightShell`. Prana sets `HostRole::Prana`, so it hosts the engine only where HeardRight does not and yields to a takeover (V-06).
- Needs `rightkit-voice-commands` 0.1.3, `rightkit-dictation-command-host` 0.3.7 and `rightkit-speech-client` 0.5.2. Not compiled here.

## 0.3.1

- Session events on the speech service (Prana SPK-1b; protocol minor 5; additive and off until a client subscribes). The service record now says `protocol_minor` 5. A connection that sets `protocol_minor >= 5` on its request frames sees `session_events` in its capabilities and may send `session_subscribe` / `session_unsubscribe` (`rightkit-speech-client` 0.5.1); the peer must already pass the Orthic signature check. Any other connection gets the same frames as in 0.3.0: no new capability, and `session_control` is refused as not allowed. Cancel and capture (minor 4) are still not offered.
- New `speech_service::session_events`: `notch_host_subscribed()` (true while a subscriber with `renders` true is registered), `subscriber_count()`, `active()`, `publish(event, utterance_id)`, `publish_with(utterance_id, build)`, `observe_classification`, `dropped_total()`. Each subscriber has its own bounded queue (64) drained on its own thread: a full queue drops its oldest event and counts it, `seq` (from 1 per subscription) is assigned before the drop so the gap shows, and the audio, worker and finalize paths never wait on a socket. Subscriptions end with their connection; at most 4 per connection. A subscribe is answered with an `engine_health` ok frame for the request id.
- Fed from the engine's own state: `Listening` when a recording starts, `Partial` for each streaming commit, `Final` and `Routed` (`dictation`, `command`, `handoff`) when a recording is finalized, `TaskState` for an accepted hand-off. Words are built only while someone is subscribed and are never logged. A command publishes `Routed` only; a cancel-to-history recording publishes nothing.
- The command classification calls in finalize and the worker's opening probe use `command_classify::classify_tapped` (`rightkit-dictation-command-host` 0.3.6). The value they get is the one `classify_action` / `classify_streaming` returned; the tap logs the verdict only, at debug level, and only while subscribed.
- Engine IPC: the `Health` reply's `diagnostics` gains `notch_host_subscribed` (bool) and `session_subscribers` (count). Nothing else on the engine IPC changes.
- Needs `rightkit-speech-client` 0.5.1 and `rightkit-dictation-command-host` 0.3.6.

## 0.3.0

- Source-breaking for library callers: `cli::TranscribeArgs.file` becomes `files` (several inputs) plus `list`, so this is 0.3.0.
- A Free-tier file over the duration limit fails with the code `E_DURATION_LIMIT` (`rightkit_dictation_core::engine::ERROR_DURATION_LIMIT`) on both the engine IPC and the speech service, instead of `E_ENGINE`. The sentence stays the message. Needs `rightkit-dictation-core` 0.3.8.
- CLI: `rightkit-dictation-runtime` file mode takes several inputs in one invocation (see the CLI notes).

## 0.2.11

- The engine writes three content-free `tracing` lines that do not depend on diagnostics consent: `recording_start` (every phase, including `capture_resumed`), `recording_stop` (reason, total samples, heard voice, send enter; written once the recording ends) and `recording_progress` (captured sample count at each half second of captured audio). QA and hosts wait on these instead of fixed sleeps.

## 0.2.10

- Probe-latency timing, no behaviour change. `asr_keep_warm` is logged at info instead of debug and, with `opening command main ASR decode complete`, carries `idle_before_ms` (how long the main ASR worker waited for this job, the time its GPU sat unused). The opening line also carries `samples`. A new `ASR reload stage timing` line splits each reload batch into the main ASR worker's wait (`main_ms`) and the KWS worker's wait (`probe_ms`).

## 0.2.9

- A release held for a press that began before the session's capture epoch seals an empty clip instead of leaving the clip unsealed. `seal_exact` maps `CaptureCutError::EdgeBeforeEpoch` (the exact edge precedes the epoch: nothing of the clip was spoken before the release) to an empty clip, so the session ends as an empty press. Before, the worker kept the clip unsealed (`session_seal_failed`), stopped pumping, emitted no `RecordingLevel`, and the shell's live-capture wait never passed (HeardRight Windows push-to-talk stuck on recording). A session that starts with a held release now emits one `RecordingLevel` (level 0) so the shell's liveness gate is not starved by a sealed or unsealed worker that never pumps.
- The idle wake diagnostic line (`wake_diagnostics_prefix`) is printed when its `code` changes and otherwise at most every 60 s with the latest values, not every second; the stderr log it fed was 98% of the lines.

## 0.2.8

- A failed exact cut at the release no longer discards the recording. When `seal_exact` fails (a late device buffer on a busy machine, `precise capture timeout: no post-cut watermark`, or a lost epoch) or a held release cannot be taken at the start, the worker keeps the clip unsealed, as a failed drain already did: nothing more is pumped and the stop finalizes the buffer without the cut. Before, the worker cancelled the session and answered the stop with `Capture release could not be sealed; recording discarded.`, so the user lost everything they said. A second exact seal with a different edge keeps the first seal instead of discarding. `session_exact_failed` is removed.

## 0.2.7

- The open session (VO-2, VO-5). `WorkerCmd::OpenFollowUp` / `CloseFollowUp` and the engine frames `FollowUpOpen` / `FollowUpClose` (rightkit-dictation-core 0.3.6) keep the microphone open for a window (500 to 30000 ms) after a command or a reply. While it is open the worker polls instead of parking (`WakeListener::is_active`). Speech that begins inside it (125 ms of voiced audio, after the agent's own voice is taken out with `rightkit_audio::echo`) starts an addressed recording with no wake word, announced as the existing `WakeFired` event with `model: "follow-up"`; an expired window closes and pauses capture; a key press ends it. A wake alone still submits nothing. The window length is the host's.
- Turn-taking: `host::configure_turn_taking(TurnTaking { policy, model })`. For an addressed recording, `rightkit_audio::turn::TurnTracker` decides when the turn is over instead of the fixed post-speech silence; with no model, a fixed silence. Absent the call, nothing changes.
- `host::configure_echo_path_delay` (default 150 ms) and `host::set_pending_interview_question` (the next addressed hand-off carries `interview:<id>`, cleared when accepted); the hand-off builds with `HandoffIdentity::spoken_reply` (command-host 0.3.3). `WorkerEvent::WakeFired` gains `follow_up`: source-breaking for a pattern that names its fields.

## 0.2.6

- Addressed recordings reach Pulse (VO-1, decision 5 in the Pulse repository's `docs/contracts/voice.md`). A recording that began from the wake word (`FinalTranscript::addressed`, set from the worker's own wake hand-off, `RecordingSession::addressed`) and that no command, AI-transform tail or bare summarize matched is no longer dictated once the host calls the new `host::configure_pulse_handoff(HandoffIdentity)`: finalize phase 2 submits it with `rightkit_dictation_command_host::pulse_handoff::submit_installed`. Only an accepted receipt clears the words (`FinalizeOutcome::CommandDispatched`, action `pulse.task`, detail `<task id> <task status>`); a refused, unreachable or unanswered one keeps them as the new `FinalizeOutcome::HandoffKept { text, message }`, sent to the shell as a transcript event with `cancelled` and `command_failed` set (history, never delivery; the pill's line is in `command_failed`). Nothing is typed or replayed. A recording from the dictation key is never addressed. A host that makes no call keeps today's behaviour. `FinalizeOutcome` gains a variant and `FinalTranscript` a field: source-breaking for an exhaustive `match` and for a struct literal.
- Not done here: the pill following the task after acceptance (the host shows `command_detail` and polls `pulse_handoff::task_pill`), the follow-up window and compound grammar (VO-2), and a way to resend a kept hand-off on the owner's action.

## 0.2.5

- Seal exact capture at the validated release edge and retire the producer before reopening the selected microphone.

## 0.2.4

- Use the inference crate's wake-to-recording audio handoff and expose the production replay policy on macOS as well as Windows.
- Route last-paste casing through a typed reset command for the shell. The legacy engine repaste route now refuses & directs callers to the shell delivery host.

## 0.2.3

- `GetState` returns fixed state labels without error text; transcribing-session correlation retains its existing wire format. Transcript-returning APIs remain unchanged.

## 0.2.2 (2026-11-16)

HeardRight's engine runtime was compared with this crate again, file by file (cli, crash capture, entry, owner diagnostics, speech service, worker, recording finish, finalize, IPC); nothing changes for a host that makes no call below.

- New: `crash_capture::configure_crash_options(CrashOptions)` (once per process, before `install_panic_hook`; returns `false` when already installed). `CrashOptions::dump_helper` names the Windows dump helper file (default `rightkit-dump-helper.exe`). `CrashOptions::abort_in_report_hook` (default `false`) ends the process from inside `rightkit-crash`'s own hook (`CrashConfig::abort_after_report(true)`, rightkit-crash 0.4.0) instead of wrapping the installed hook: a panic an app catches on purpose inside a `CaughtPanicScope` then no longer aborts the process, which the wrapper did. `CrashOptions::DEFAULT` is the old behaviour. The product and version in the reports are still `configure_crash_identity`.
- New: `host::configure_service_log_names(ServiceLogNames)` and `host::service_log_names()` for the names in two speech-service warnings: `unidentified_peer_event` (default `service_peer_unidentified`), `unidentified_peer_reason_first` (default `false`: `reason` after the peer's `pid`, `image` and `kind`) and `untrusted_peer_field_is_reason` (default `false`: the `service_peer_untrusted` refusal is the field `error`; `true` names it `reason`). `ServiceLogNames::DEFAULT` is the old behaviour.
- Compared and kept: HeardRight's `entry.rs` calls `perf_levers::apply_process_qos`, `worker/unified_probe_lane.rs` carries `keep_warm_continuous` and `HR_ASR_KEEP_WARM_PAUSE_MODE`, `recording_pump.rs` an opening-probe and keep-warm pause switch, `recording_finish.rs` the macOS stop-snapshot reorder, `ipc/dispatch.rs` and `ipc/events.rs` the live L3 reconfigure and the drain length. Every one of them reads `perf_levers`, whose values are parsed from `None` (no environment is read in any build), so each takes its default path, which is the path this crate has; porting them would add code no host can reach. `finalize_transcript.rs`'s live-evaluation branch asks `live_eval_suppresses_delivery()`, which is `false` in a shipped build. `owner_diagnostics.rs`'s `resolve_root` is always called with no override. `worker_api.rs`'s wake diagnostics prefix, `entry.rs`'s calibration diagnostics variable, the microphone-permission owner, the product name and the engine name and version are the existing `host::configure_identity` fields.
- Still different: the `target` of two finalize-timing events (`tracing` needs a constant target; this crate says `rightkit_finalize_timing`, nothing in either tree filters on it), the extra `--collect-diagnostics` flag of the `calibrate` one-shot, `spawn_dummy_worker`, and the `kws` module name (`kws_cascade` on the other side, with the inference fork).

## 0.2.1

HeardRight's engine runtime is compared with this crate and every difference in its output is taken; nothing changes for a host that makes no call below.

- New module `host`, once-per-process settings (each returns `false` when already installed). `configure_identity(EngineIdentity)` sets the engine name (hello envelope, ready log line, fatal IPC message, diagnostics JSON), the build identity string (hello envelope, engine info, speech-service response), the product name in "repair the `<name>` installation", the owner in the microphone-permission hint, the wake diagnostics stderr prefix and an optional environment variable that turns on calibration diagnostics in the `calibrate` one-shot as `--collect-diagnostics` does. `EngineIdentity::DEFAULT` is the old behaviour. `identity()` returns the one in force.
- `host::configure_cli(CliIdentity)` turns on the installed command line taken from HeardRight (#309): `<program> transcribe <file> [--format txt|srt|vtt|json] [--out <path>]`, `help`, `--version`, a speech client that queues behind dictation and, with the app closed, starts this executable as a headless speech host. Exit codes 0, 1, 2, 3, 4, 5 and 130. Without the call the engine has no command line and every argument belongs to its other roles. New module `cli` (macOS and Windows, like `entry`).
- Compared and kept: HeardRight's `perf_levers` and `ipc/l3_live.rs` read no environment in a shipped build (every lever is its default; `ReconfigureL3` answers "not enabled"), which this crate already does. Its hand-written Windows and macOS peer verification is `rightkit_daemon::verify_peer` here.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-automation` 0.6 -> 0.7, `rightkit-crash` 0.3 -> 0.4, `rightkit-daemon` 0.5 -> 0.8, `rightkit-dictation-command-host` 0.1 -> 0.2, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-dictation-inference` 0.1 -> 0.2, `rightkit-dictation-models` 0.1 -> 0.2, `rightkit-dictation-text-pipeline` 0.1 -> 0.2, `rightkit-job-queue` 0.5 -> 0.6, `rightkit-logs` 0.3 -> 0.4, `rightkit-onnx` 0.2 -> 0.3, `rightkit-speech-client` 0.4 -> 0.5. 0.1.0 was published before these requirements were raised and before the change below; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572).
- Speech-service peers are checked with `rightkit_daemon::verify_peer` (an Orthic `PeerPolicy`: macOS team `6KLGD3LLKF`, Windows signer `Damned Ventures LLC`) instead of this crate's own copy of the macOS and Windows signature checks; `speech_service/peer_trust.rs` keeps only the identities (388 to 44 lines). The Windows pipe-name tag is `rightkit_daemon::current_user_sid()` instead of its own token query. The `security-framework`, `core-foundation` and `windows-sys` dependencies are gone with that code. Same identities and the same fail-closed refusal; the refusal log line's reason is now `verify_peer`'s error text.

## Unreleased

- Removed the `RIGHTKIT_CALIBRATION_COLLECT_DIAGNOSTICS` environment switch. `calibrate <pcm>` takes an explicit `--collect-diagnostics` argument instead; the shell passes it when it wants diagnostics.
- Removed the test-mode environment levers (`perf_levers`, `RIGHTKIT_*` reads via `dev_var!`), the live L3 reconfigure module (`ReconfigureL3` now answers with the not-enabled error), the live-evaluation hook in finalize, the VAD auto-calibrate and developer ORT-path overrides, and the argv models-base hint; each now runs its shipped behaviour only (Adrian, 2026-11-03: "My decision was no unit tests. Only e2e."; "dev mode, is mine ... real data. snapshot and restore.").
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `heardright-runtime` (tauri-app-next).
- Sherpa removed: keyword spotting is the Rust `rightkit_asr::kws` through `rightkit-dictation-inference`'s `kws::Kws`. The `rust-kws` cargo feature is removed; the `sherpa_kws` re-export is `kws`; `engine_paths::EnginePaths::sherpa_kws_dir` is `kws_dir`; the test-mode directory override is `RIGHTKIT_KWS_DIR` (was `RIGHTKIT_SHERPA_KWS_DIR`); the hey-wake event model label is `kws-hey-zephyr` (was `sherpa-onnx-hey-zephyr`) and the control classifier result is `control_complete_kws` (was `control_complete_sherpa`).
- Staged in the unreleased 0.1.0 section: this crate has not been published, so the removal is not a version bump.
