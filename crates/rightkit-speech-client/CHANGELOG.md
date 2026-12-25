# Changelog

## 0.5.6

- Fixed, written, not compiled: the dictation microphone is open only while a session holds it. `start` is `MicBusy` while another session is opening, recording or stopping; `cancel` reaches a session that is opening or stopping, and a cancel made before the session is freed delivers no text; `stop` while the microphone opens is remembered and both calls are `Cancelled`; a panic while opening or stopping frees the session; a session's last events come before any event of the next one, so a `VoiceEvents` sink must not call back into `Dictation`; a dropped `CpalRecorder` closes its microphone. Additive: `Dictation::start_for` and `Dictation::release`, so a closed window keeps no microphone.
- Additive, not compiled: `QueueReason::WAITING_FOR_MODEL_LEASE` and `is_waiting_for_model_lease` name the reason that arrives as `Other`.
- Additive, not compiled: `service_running`, moved from `rightkit-ingest-engine`.
- Additive, moved from a host, not compiled: `Dictation::held`, `VoiceFailure::{refused_caller, joined_start, joined_stop}` and `dictation::settings::open_mic_privacy`: which failure a host command answers. (bogusyogi/coderight#567)

## 0.5.5
- Additive, moved from a host, not compiled: `host::InstalledHost::settled`.

- Additive, moved from hosts that transcribe whole files, not compiled: `CancelToken: From<Arc<AtomicBool>>` (the host's own cancel flag) and `batch_stall_timeout`.
- Fixed: a recording the host could not take (no host, lost, unavailable, queue full, timeout) is kept instead of deleted; additive `Dictation::retry` sends it again. The app offers the retry. Written, not compiled.
- Fixed: a microphone lost while recording no longer throws the recording away: what it heard is transcribed, and `VoiceEvent::CutShort` (`voice_cut_short`) says why it ends early. Additive: `Recorder::cut_short`. Written, not compiled.
- Moved from a host, written, not compiled: `voice_card` (`Card`, `Phase`) over `SessionEventFrame`, and `card_feed` (`CardFeed`). `SessionRoute` can be serialised.
- Additive, moved from a host: `host::{UnhostedFallback, InstalledHost, ensure_installed_host}`. Written, not compiled.
- Additive, moved from a host, not compiled: `Dictation::system`, `Dictation::availability_of` and `VoiceEvent::is_failure`. (bogusyogi/coderight#567)
- Additive, moved from a host: `watch_sessions` with `SessionWatch`, `SessionSignal` and `SessionWatcher`, the standing subscription to a host's session events. Written, not compiled.

## 0.5.4

- New opt-in `dictation` feature and module: `Dictation` (push-to-talk session), `CpalRecorder`, `RecordingFolder`, `VoiceCode`, `VoiceEvent`, availability and microphone privacy settings targets. The app supplies the recording folder name, capture thread name and request id prefix. Additive; the default build is unchanged. Not compiled here.
- Additive, moved from a host. `ensure_host` with `HostLaunch`, `Stance` and `answers_handshake`: yield to the speech host that answers, or start the installed engine for a role that hosts. Not compiled or run.

## 0.5.3

- F07 (Adrian, 7 December 2026: "add a neutral host role at the lowest rank that never takes over, and move CTL_SPEECH_ROLE to it. Additive."; bogusyogi/rightkit#2099): `HostRole::Neutral`, wire value `neutral`, rank 5, below every other role, also accepted by `from_wire`, `parse_env` and `rank_table`. A caller with this role never gets `HostPlan::TakeOver` (the daemon asks for a takeover only against a higher rank number), so it uses whichever host runs or starts the installed HeardRight. An exhaustive `match` over `HostRole` outside this crate needs an arm.
All notable changes to `rightkit-speech-client`. Versions follow Cargo semver; while the
version is `0.x`, a minor bump may carry breaking changes.

## 0.5.2

- New `HostRole::Prana` (Prana SPK-2, V-06; additive on the wire: wire name `prana`, `HR_SPEECH_SERVICE_ROLE` spelling `prana`, rank 4, in `rank_table`). Every other role outranks it, so `plan_host(root, HostRole::Prana)` uses a running host, starts an installed HeardRight engine, and hosts itself only when neither exists; a takeover by a HeardRight role is obeyed. A client built before this version cannot read a `service.json` whose role is `prana` (an unknown role fails to parse), so HeardRight repins before it can see a Prana-hosted service. Source-breaking only for an exhaustive `match` on `HostRole`; none exists in this repository. Not compiled here.

## 0.5.1

- Protocol minor 5 (Prana SPK-1; additive, capability-gated, version-negotiated). Nothing that exists changes: `ServiceEnvelope::request`, `ServiceRequest`, `Capabilities` (no new field), `SERVICE_ALLOWED_SCHEMAS`, `SERVICE_ALLOWED_SCHEMAS_CAPTURE`, the minor-4 frames and every minor 0 to 4 byte on the wire are as in 0.5.0. A host or client at minor 4 or below never sees the new frames.
- Session events: `CAPABILITY_SESSION_EVENTS`, `SCHEMA_SESSION_CONTROL` (`session_subscribe`, `session_unsubscribe`), `SCHEMA_SESSION_EVENT`, `SessionSubscription { subscriber, renders }`, `SessionEvent` (`Listening`, `Partial`, `Final`, `Routed`, `TaskState`; non-exhaustive), `SessionRoute`, `SessionEventFrame { seq, utterance_id, event }`, `ServiceEnvelope::{session_subscribe, session_unsubscribe, session_event_frame, session_event}`, `Capabilities::supports_session_events`, `ExtendedRequest::{SessionSubscribe, SessionUnsubscribe}` (the enum was already non-exhaustive), `SERVICE_ALLOWED_SCHEMAS_SESSION`, and `is_allowed_schema_for_minor` accepts the control schema from minor 5.
- Conversation-engine capability: `CAPABILITY_CONVERSATION_ENGINE`, `ConversationEngineInfo`, `ConversationEngineKind` (`Cascade`, `Duplex`), `ServiceEnvelope::{capabilities_with_conversation, conversation_engines}`, `Capabilities::supports_conversation_engine`. With an empty list `capabilities_with_conversation` equals `capabilities_with`.
- Constant `SERVICE_PROTOCOL_MINOR_SESSION` (5). `SERVICE_PROTOCOL_MINOR` stays 0. Nothing here hosts or publishes anything: a host that lists the capabilities does so in its own crate. Not compiled here.

## 0.5.0

- Breaking for dependents: dependency requirements `rightkit-daemon` 0.5 -> 0.8. 0.4.2 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.5.0 instead of changing 0.4.2 in place (#1572). No source change in this crate since 0.4.2.

## 0.4.2 (unpublished)

- Added `transcribe_via_running_host(suite_root, ServiceRoute, &CancelToken, TranscribeOptions) -> RouteOutcome` (#1098): the gated service route. Uses a running host only when it is another process, speaks this protocol major, the input fits one window (`audio_ms <= window_ms`) and the host advertises file transcription and verbatim; submits with verbatim on; never launches a host or requests a takeover; any failure after the gate returns `UseLocal(LocalReason::SubmitFailed)` so the caller falls back to local; cancel returns `Cancelled` within about 25 ms even while the connect is blocked (worker thread, caller never waits on it). `LocalReason` is typed with a `Display` for logs. The routing contract of #979 (HeardRight first, consumer mic records locally and submits through `transcribe`) is unchanged; ScrapeRight adopts this entry point. Not compiled here.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.4.1 — unpublished staging

- Dependencies: rightkit-daemon 0.4.0 -> 0.5.0 (the daemon version published for HeardRight, rightkit#1322). No public item of this crate exposes a `rightkit_daemon` type (the daemon types stay private to `lib.rs`), so the public API is unchanged and the bump is patch-level.

## 0.4.0 — unpublished staging

- BREAKING (D23): rightkit-transcript 0.3 -> 0.4. `TimedWord` (re-exported from `protocol` and the crate root, and carried in `words: Vec<TimedWord>`) gains a public `source_ms` field, so struct literals and cross-version type identity break. Supersedes the unpublished 0.3.7 staging number.
- Wire: `words[].source_ms` is optional and skipped when `None`; a 0.3 host or client payload without it still parses, and a `None` word serialises exactly as before. Tests: `tests/contract.rs` (`timed_word_source_ms_is_optional_on_the_wire`).

- Dependency floors: rightkit-daemon 0.4.0 (unpublished staging), rightkit-sidecar 0.3.0 and rightkit-transcript 0.4.0.

## 0.3.6

- Protocol minor 4 (additive, capability-gated, version-negotiated; Orthic-Labs/rightkit#108): a cancel frame and capture ownership for the Pulse voice layer (HeardRight dictation, Pulse conversation, batch, meeting). New `capture.rs` with `CaptureRole`, `CaptureOwner`, `CaptureCommand`, `CaptureReply`, `CaptureStatus`, `decide_capture` and the reference host state machine `CaptureArbiter`: priority HeardRight dictation > Pulse conversation > batch, one capture at a time, dictation preempts Pulse and the preempted owner releases at once, a meeting is never silently preempted (dictation needs an explicit confirmation), and heartbeat expiry fences the owner without handing the mic on until release is proven (`prove_release`).
- Wire: schemas `request_cancel` and `capture_control`, capabilities `request_cancel` and `capture_ownership`, `SERVICE_PROTOCOL_MINOR_CAPTURE` (4), `ServiceEnvelope::{cancel_job, capture_request, capture_state_frame, capture_reply, request_extended}`, `ExtendedRequest`, `is_allowed_schema_for_minor`. `request()`, `ServiceRequest`, `SERVICE_ALLOWED_SCHEMAS` and `is_allowed_schema` are unchanged, so older hosts and exhaustive matches are untouched, and a client never sends the new frames to a host without the capability.
- Client: `SpeechClient::{supports_cancel, supports_capture, cancel_job, capture, stop_capture}`. A cancelled file request also writes `request_cancel {job_id}` to a minor-4 host that lists it, then closes the connection as before, without waiting for a reply. `stop_capture` is the local Stop: it closes capture and pending uploads without waiting for a server ack.
- Tests: `tests/capture.rs` (rules, fencing, preemption, frames, allowlist compatibility), and `tests/e2e.rs` runs the cancel frame and capture frames against `hr_fake_host` minor 4 and checks a minor-3 host never sees them. The fake host speaks minor 4.

## 0.3.5

- Republished on the renamed dependencies: `rightkit-sidecar` (was `rightkit-framed-sidecar`). The 0.3.4 on crates.io was packaged before the renames and still named the old crates.
## 0.3.4

- Input staging: `StageInput` (`Auto`, the default; `Always`; `Never`) on
  `TranscribeOptions::stage`, and `TranscribeOptions::stage_limit` (default
  `DEFAULT_STAGE_LIMIT_BYTES`, 4 GiB). `Auto` copies a file the host cannot be expected to
  read (outside the home and per-user temporary directories, under `/Volumes/` on macOS, or on
  another drive on Windows) into a client-owned staging directory under the temporary directory,
  submits the copy, and removes it when the request ends, on success, error or cancel. `Never`
  submits the path as given. `API.md`, "Staging", has the rule.
- Breaking for exhaustive matches on `ClientError` (0.3.4 is unpublished): new
  `InputUnreadable { path, message }`, returned when the host reports that it could not read the
  input (its `E_PERMISSION`, or FFmpeg's denied-read text) instead of the generic `Engine` error,
  and new `StageLimitExceeded { path, bytes, limit }`. `ClientError` is not `#[non_exhaustive]`.
- Launch policy: `Launch` (`Auto`, the default and the historical behaviour; `Never`
  uses a live host as found, never launches and never requests a takeover),
  `HostLauncher`, `HeardRightLauncher` (the default launcher) and
  `transcribe_via_service_policy`. `transcribe_via_service_with` is unchanged and
  delegates with `Launch::Auto`. New `ClientError::NoLiveHost`, returned by `Launch::Never`
  with no live host; code that matches `ClientError` exhaustively needs a new arm.
- Cancel outcome: `cancel_request` and `CancelOutcome`. The protocol has no cancel
  acknowledgement, so the outcomes report what a status query shows (finished, still
  active, no longer active, unknown). Closing a connection does not stop a job on
  HeardRight's queue host; the `CancelToken` docs now say so.
- Cues: `Cue`, `parse_srt_cues` and `FileTranscript::cues`, parsed from the host's own
  `srt` field, which the host already sends. No client-side regrouping.
- Input contract: `preflight_file` checks the two host-enforced conditions a client can
  check (UTF-8 path, existing absolute path). `API.md` lists every host check and its error.
- Added `API.md` and `INDEX.md` to the package.
- Folds the unpublished 0.3.3 entry into this release.

- `TimedWord` is now `rightkit_transcript::TimedWord` (re-exported at the same
  path). Wire fields (`text`, `start_ms`, `end_ms`) are unchanged; the Rust field
  type narrows from `i64` to `u64` (a host sending a negative time is now a
  decode error instead of a negative value). Adds a `rightkit-transcript` dependency.
