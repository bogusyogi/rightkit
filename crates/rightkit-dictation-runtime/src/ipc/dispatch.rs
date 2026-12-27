#[allow(unused_imports)]
use super::*;
#[allow(unused_imports)]
use super::{events::*, server::*};

/// Shortest and longest follow-up window the engine opens, in milliseconds.
const FOLLOW_UP_MIN_MS: u64 = 500;
const FOLLOW_UP_MAX_MS: u64 = 30_000;

pub(crate) fn handle(
    runtime: &Arc<Mutex<EngineRuntime>>,
    writer: &Arc<Mutex<io::Stdout>>,
    worker_pump_started: &Arc<AtomicBool>,
    request_id: &str,
    req: Request,
) -> EngineFrame {
    let trace_id = next_id();
    match req {
        Request::Health => {
            let l3 = crate::l3_cleanup::health();
            let status = if l3.circuit_open || l3.failures > 0 || l3.local_fallbacks > 0 {
                rightkit_dictation_core::engine::EngineHealthStatus::Degraded
            } else {
                rightkit_dictation_core::engine::EngineHealthStatus::Ok
            };
            EngineFrame::base(
                EngineSchemaName::EngineHealth,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::Health {
                    status,
                    diagnostics: Some(json!({
                        "notch_host_subscribed":
                            crate::speech_service::session_events::notch_host_subscribed(),
                        "session_subscribers":
                            crate::speech_service::session_events::subscriber_count(),
                        "l3_cleanup": {
                            "circuit_open": l3.circuit_open,
                            "groq_circuit_open": l3.groq_circuit_open,
                            "nvidia_circuit_open": l3.nvidia_circuit_open,
                            "openrouter_circuit_open": l3.openrouter_circuit_open,
                            "consecutive_failures": l3.consecutive_failures,
                            "attempts": l3.attempts,
                            "successes": l3.successes,
                            "failures": l3.failures,
                            "skips": l3.skips,
                            "local_fallbacks": l3.local_fallbacks,
                            "circuit_opens": l3.circuit_opens
                        }
                    })),
                }),
                None,
            )
        }
        Request::Capabilities => EngineFrame::base(
            EngineSchemaName::EngineCapabilities,
            request_id,
            None,
            &trace_id,
            Some(EnginePayload::Capabilities {
                capabilities: {
                    vec![
                        "dictation".into(),
                        "final_only".into(),
                        "focus_tracking".into(),
                        "delivery_precedence".into(),
                    ]
                },
            }),
            None,
        ),
        Request::Info => {
            let mut runtime_guard = runtime.lock();
            if let Err(message) = runtime_guard.ensure_worker() {
                return error_frame(request_id, &trace_id, None, &message);
            }
            drop(runtime_guard);
            if let Err(message) = ensure_worker_event_pump(runtime, writer, worker_pump_started) {
                return error_frame(request_id, &trace_id, None, &message);
            }
            let info = runtime.lock().engine_info();
            EngineFrame::base(
                EngineSchemaName::EngineInfo,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineInfo {
                    mode: info.mode,
                    cold_load_s: info.cold_load_s,
                    engine_version: info.engine_version,
                }),
                None,
            )
        }
        Request::ReplaceEngineConfig { config } => {
            crate::settings::replace_runtime_config(config);
            // Accept configuration and queue model preparation when idle.
            // The shell holds its runtime mutex across this ACK: waiting for
            // model preparation here would still block its next StartDictation
            // even though the capture worker reloads asynchronously. Recording
            // owns a separate reload barrier before inference/final decode.
            let warm: Option<crate::worker::WorkerHandle> = {
                let mut r = runtime.lock();
                if r.is_idle() {
                    r.worker_handle().ok()
                } else {
                    None
                }
            };
            if let Some(handle) = warm {
                if let Err(message) =
                    handle.send(crate::worker::WorkerCmd::ReloadModel { reply: None })
                {
                    return error_frame(request_id, &trace_id, None, &message);
                }
            }
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: "ok".into(),
                    detail: Some("engine_config_replaced".into()),
                }),
                None,
            )
        }
        Request::SetProviderKeys { frame } => {
            // The owner's hand-off snapshot: a full replacement, previous secrets wiped on
            // drop. Nothing about the values is logged; a frame that does not decode leaves
            // the store as it was and is rejected without echoing it.
            match rightkit_dictation_text_pipeline::provider_keys::apply_frame(&frame) {
                Ok((ack, failed)) => {
                    if !failed.is_empty() {
                        let names: Vec<&str> =
                            failed.iter().map(|(name, _)| name.as_str()).collect();
                        tracing::warn!(?names, "owner could not read provider keys; wiped");
                    }
                    EngineFrame::base(
                        EngineSchemaName::EngineAck,
                        request_id,
                        None,
                        &trace_id,
                        Some(EnginePayload::EngineAck {
                            status: "ok".into(),
                            // The owner's Ack frame (hex), checked by the spawner.
                            detail: Some(ack),
                        }),
                        None,
                    )
                }
                Err(_) => error_frame(
                    request_id,
                    &trace_id,
                    None,
                    "provider key hand-off rejected",
                ),
            }
        }
        Request::ReplaceVocabulary {
            terms,
            term_details,
        } => {
            // Prefer `term_details` (carries sounds_like aliases) when the
            // shell sends it; fall back to bare `terms` so an old shell still
            // works. The mirror keeps the string-only `terms()` accessor for
            // ASR bias / casing restore while exposing sound-alike pairs for
            // the LLM prompt block.
            let count = if let Some(details) = term_details.as_ref() {
                if !details.is_empty() {
                    let pairs: Vec<(String, Vec<String>)> = details
                        .iter()
                        .map(|detail| (detail.term.clone(), detail.sounds_like.clone()))
                        .collect();
                    let bare: Vec<String> = pairs.iter().map(|(term, _)| term.clone()).collect();
                    crate::vocabulary::replace_terms_with_aliases(bare, pairs);
                    details.len()
                } else {
                    crate::vocabulary::replace_terms(terms.clone());
                    terms.len()
                }
            } else {
                crate::vocabulary::replace_terms(terms.clone());
                terms.len()
            };
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: "ok".into(),
                    detail: Some(format!("vocabulary_terms={count}")),
                }),
                None,
            )
        }
        Request::StartDictation {
            session_id,
            recording_target,
            recording_context,
            last_pasted,
            start_attempt,
        } => {
            // Get the already-warm worker handle under a brief lock. Model
            // changes are proactively warmed by ReplaceEngineConfig, and the
            // worker keeps the authoritative reload-if-changed fallback. Do not
            // add a second synchronous reload round trip to this hotkey path.
            let handle = match runtime.lock().worker_handle() {
                Ok(h) => h,
                Err(message) => {
                    return error_frame(request_id, &trace_id, Some(&session_id), &message)
                }
            };
            // Flip state under a BRIEF lock. `begin_recording` rejects instead
            // of overwriting when a previous session is still recording or
            // finalizing. Queue Start immediately after that transition. The
            // worker resumes capture first, then overlaps its AX/UIA prefetch
            // with seed capture; doing a synchronous snapshot here delayed and
            // duplicated that exact worker path.
            // `Ok(None)` is the idempotent same-session re-entry — nothing
            // further to do (the dispatch already ran the first time).
            //
            //
            // The shell's last paste is recorded under the same brief lock once the session is
            // accepted, so "delete that" and the casing commands check the text it delivered. A
            // rejected start leaves it alone. It is not pushed to `recent`: the shell owns history.
            let begun = {
                let mut r = runtime.lock();
                let begun = r.begin_recording(&session_id, recording_target, recording_context);
                if begun.is_ok() {
                    if let Some(record) = last_pasted {
                        r.set_last_delivery(record);
                    }
                }
                begun
            };
            match begun {
                Ok(Some(_focus)) => {
                    let _ = handle.send(crate::worker::WorkerCmd::StartRecording {
                        session_id: session_id.clone(),
                        start_attempt,
                    });
                }
                Ok(None) => {}
                Err(message) => {
                    // A rejected start (still finishing the previous dictation, bad state) left
                    // the press's warm stream running: close the attempt so it pauses now
                    // instead of at its bound.
                    if let Some(attempt) = start_attempt {
                        let _ = handle.capture_revoke(Some(attempt));
                    }
                    return error_frame(request_id, &trace_id, Some(&session_id), &message);
                }
            }
            EngineFrame::base(
                EngineSchemaName::RecordingStarted,
                request_id,
                Some(session_id.clone()),
                &trace_id,
                Some(EnginePayload::RecordingStarted {
                    session_id,
                    last_pasted: None,
                }),
                None,
            )
        }
        Request::CaptureSeal {
            start_attempt_id,
            session_id,
            release_age_ms,
            release_edge,
        } => {
            // The seal travels the worker's one ordered command channel, the same path as the
            // stop, and is answered only after the worker applied it: the shell waits for this
            // reply before it sends the key-gated stop. Only a worker that already exists is
            // asked (never spawned). Runs on its own request thread (the runtime lock is held
            // only to fetch the handle), so a busy worker never blocks the read loop.
            // A resident stream uses its streaming timeline, not native epoch proof.
            let resident = release_edge.is_some() && crate::resident_capture();
            let exact = release_edge.is_some() && !resident;
            let handle = runtime.lock().existing_worker_handle();
            let status = match handle {
                Some(handle) => handle
                    .capture_seal(
                        start_attempt_id,
                        session_id.clone(),
                        release_age_ms,
                        release_edge,
                    )
                    .unwrap_or("unavailable"),
                None => "unavailable",
            };
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                session_id,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    // Distinct acknowledgements prevent a new shell accepting an older
                    // engine's silently ignored edge as precise qualification.
                    status: seal_ack_status(status, exact, resident),
                    detail: None,
                }),
                None,
            )
        }
        Request::CaptureWarmup {
            start_attempt_id,
            revoke,
        } => {
            // Only a worker that already exists is warmed: the request must never spawn one, and
            // the worker itself ignores it while a session or wake listening owns the stream and
            // for an attempt that was already started, stopped, cancelled or revoked. The server
            // runs this handler on its read-loop thread, before the accepted reply and before
            // any later request is read, so a warm-up written ahead of its Start is queued ahead
            // of it. The shell does not wait for that: a warm-up that loses the race is fenced by
            // attempt id in the worker (floor and explicit-revoke set). Stop and cancel of the
            // same press stay on their own threads for the same reason.
            let handle = runtime.lock().existing_worker_handle();
            let status = match handle {
                Some(handle) => {
                    let queued = if revoke {
                        handle.capture_revoke(Some(start_attempt_id))
                    } else {
                        handle.capture_warmup(start_attempt_id)
                    };
                    match queued {
                        Ok(()) => "ok",
                        Err(_) => "unavailable",
                    }
                }
                None => "unavailable",
            };
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: status.into(),
                    detail: None,
                }),
                None,
            )
        }
        Request::UpdateRecordingContext {
            session_id,
            context,
            recording_target,
        } => {
            let accepted =
                runtime
                    .lock()
                    .set_recording_context(&session_id, recording_target, context);
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                Some(session_id),
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: if accepted { "ok" } else { "stale" }.into(),
                    detail: None,
                }),
                None,
            )
        }
        Request::TranscribeFile { path, verbatim } => {
            // Clone the worker handle under a brief lock, then run the
            // (multi-second) transcription OUTSIDE the runtime lock so it doesn't
            // block prewarm / ptt / settings calls on the mutex.
            let handle = match runtime.lock().worker_handle() {
                Ok(h) => h,
                Err(message) => return error_frame(request_id, &trace_id, None, &message),
            };
            // The shell cancels by request id when its wait ends. The job is the app's own, so
            // it goes ahead of queued peer jobs.
            let pending = PendingFileTranscription::register(request_id);
            let cancel = pending.cancel_flag();
            let result = reload_before_file(runtime, &handle, &cancel)
                .and_then(|()| handle.transcribe_file_own_options(path, cancel, verbatim));
            match result {
                Ok(transcript) => EngineFrame::base(
                    EngineSchemaName::FileTranscriptionResult,
                    request_id,
                    None,
                    &trace_id,
                    Some(EnginePayload::FileTranscriptionResult {
                        text: transcript.text,
                        srt: transcript.srt,
                        vtt: transcript.vtt,
                        words: transcript.words,
                    }),
                    None,
                ),
                Err(message) => error_frame(request_id, &trace_id, None, &message),
            }
        }
        Request::CancelFileTranscription { request_id: target } => {
            let found = cancel_file_transcription(&target);
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: "ok".into(),
                    detail: Some(if found { "cancelled" } else { "not_running" }.into()),
                }),
                None,
            )
        }
        Request::StopDictation {
            session_id,
            send_enter,
            local_only,
            start_attempt,
        } => {
            let mut r = runtime.lock();
            // Explicit pre-session stop: close the press's attempt and pause its warm stream
            // first, whether or not a session is active (`begin_stop` is a no-op without one).
            if let Some(attempt) = start_attempt {
                if let Some(handle) = r.existing_worker_handle() {
                    let _ = handle.capture_revoke(Some(attempt));
                }
            }
            match r.begin_stop(&session_id, send_enter, local_only) {
                Ok(()) => EngineFrame::base(
                    EngineSchemaName::TranscribingStarted,
                    request_id,
                    Some(session_id),
                    &trace_id,
                    Some(EnginePayload::TranscribingStarted {
                        stop_kind: Some(if local_only {
                            rightkit_dictation_core::engine::StopKind::CancelToHistory
                        } else if send_enter {
                            rightkit_dictation_core::engine::StopKind::SendEnter
                        } else {
                            rightkit_dictation_core::engine::StopKind::Stop
                        }),
                        stop_target: None,
                    }),
                    None,
                ),
                Err(message) => error_frame(request_id, &trace_id, Some(&session_id), &message),
            }
        }
        Request::CancelDictation {
            session_id,
            start_attempt,
        } => {
            let source = cancel_source_from_request_id(request_id);
            tracing::info!(
                target: "cancel_lifecycle",
                phase = "engine_received",
                source,
                session_id,
                request_id,
                "external cancel received"
            );
            {
                let mut r = runtime.lock();
                // Explicit pre-session cancel: close the press's attempt and pause its warm
                // stream first, whether or not a session is active (`cancel_traced` is a no-op
                // without one).
                if let Some(attempt) = start_attempt {
                    if let Some(handle) = r.existing_worker_handle() {
                        let _ = handle.capture_revoke(Some(attempt));
                    }
                }
                r.cancel_traced(&session_id, request_id, source);
            }
            EngineFrame::base(
                EngineSchemaName::TranscribingStarted,
                request_id,
                Some(session_id),
                &trace_id,
                Some(EnginePayload::TranscribingStarted {
                    stop_kind: Some(rightkit_dictation_core::engine::StopKind::Cancel),
                    stop_target: None,
                }),
                None,
            )
        }
        Request::RepasteLast => EngineFrame::base(
            EngineSchemaName::EngineError,
            request_id,
            None,
            &trace_id,
            None,
            Some(EngineErrorPayload {
                code: "E_DELIVERY_HOST_REQUIRED".into(),
                message: "repaste requires the shell delivery host".into(),
                retryable: false,
                diagnostics: None,
            }),
        ),
        Request::CopyLast => {
            let mut r = runtime.lock();
            match r.copy_last() {
                Ok(transcript) => EngineFrame::base(
                    EngineSchemaName::CopyLastResult,
                    request_id,
                    None,
                    &trace_id,
                    Some(EnginePayload::CopyLastResult { text: transcript }),
                    None,
                ),
                Err(message) => error_frame(request_id, &trace_id, None, &message),
            }
        }
        Request::GetState => {
            use crate::runtime::EngineState;

            // State probes carry no error text or delivery content. Keep the
            // transcribing session spelling for existing watchdog peers.
            let state = match runtime.lock().state() {
                EngineState::Idle => "Idle".to_string(),
                EngineState::Recording { .. } => "Recording".to_string(),
                EngineState::Transcribing { session_id } => {
                    format!("Transcribing {{ session_id: {session_id:?} }}")
                }
                EngineState::Error { .. } => "Error".to_string(),
            };
            let payload = EnginePayload::EngineStateSnapshot { state };
            EngineFrame::base(
                EngineSchemaName::EngineStateSnapshot,
                request_id,
                None,
                &trace_id,
                Some(payload),
                None,
            )
        }
        Request::GetRecentHistory { limit } => {
            let records = runtime.lock().recent_history(limit);
            let payload = EnginePayload::RecentHistoryResult {
                records: serde_json::to_value(records).unwrap_or(Value::Null),
            };
            EngineFrame::base(
                EngineSchemaName::RecentHistoryResult,
                request_id,
                None,
                &trace_id,
                Some(payload),
                None,
            )
        }
        Request::ReplaceRecentHistory { records } => {
            let count = records.len();
            runtime.lock().replace_recent_history(records);
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: "ok".into(),
                    detail: Some(format!("records={count}")),
                }),
                None,
            )
        }
        Request::StartWakeListen { model, threshold } => {
            if !crate::settings::wake_lab_marker_present() {
                return error_frame(request_id, &trace_id, None, "Wake Lab marker is absent");
            }
            let threshold = threshold.unwrap_or(0.25).clamp(0.01, 0.99);
            let handle = match runtime.lock().worker_handle() {
                Ok(handle) => handle,
                Err(message) => return error_frame(request_id, &trace_id, None, &message),
            };
            if let Err(message) = handle.start_wake_listen(threshold) {
                return error_frame(request_id, &trace_id, None, &message);
            }
            EngineFrame::base(
                EngineSchemaName::WakeListenStarted,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::WakeListenStarted {
                    status: "started".into(),
                    model: model.or_else(|| Some("kws-hey-zephyr".into())),
                    threshold: Some(threshold),
                    fake: None,
                }),
                None,
            )
        }
        Request::OpenFollowUp { window_ms } => {
            let window_ms = window_ms.clamp(FOLLOW_UP_MIN_MS, FOLLOW_UP_MAX_MS);
            let opened = runtime.lock().worker_handle().and_then(|handle| {
                handle.open_follow_up(std::time::Duration::from_millis(window_ms))
            });
            if let Err(message) = opened {
                return error_frame(request_id, &trace_id, None, &message);
            }
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: "ok".into(),
                    detail: Some(format!("window_ms={window_ms}")),
                }),
                None,
            )
        }
        Request::CloseFollowUp => {
            let was_open = match runtime
                .lock()
                .worker_handle()
                .and_then(|handle| handle.close_follow_up())
            {
                Ok(was_open) => was_open,
                Err(message) => return error_frame(request_id, &trace_id, None, &message),
            };
            EngineFrame::base(
                EngineSchemaName::EngineAck,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::EngineAck {
                    status: if was_open { "closed" } else { "noop" }.into(),
                    detail: None,
                }),
                None,
            )
        }
        Request::StopWakeListen => {
            let total_fires = match runtime
                .lock()
                .worker_handle()
                .and_then(|handle| handle.stop_wake_listen())
            {
                Ok(total_fires) => total_fires,
                Err(message) => return error_frame(request_id, &trace_id, None, &message),
            };
            EngineFrame::base(
                EngineSchemaName::WakeListenStopped,
                request_id,
                None,
                &trace_id,
                Some(EnginePayload::WakeListenStopped {
                    status: "stopped".into(),
                    total_fires: Some(total_fires),
                }),
                None,
            )
        }
        Request::ReconfigureL3 { .. } => error_frame(
            request_id,
            &trace_id,
            None,
            "live L3 reconfigure is not enabled in this engine",
        ),
        Request::Shutdown => EngineFrame::health(request_id, &trace_id),
    }
}

fn seal_ack_status(status: &str, exact: bool, resident: bool) -> String {
    if exact && matches!(status, "sealed" | "held" | "noop") {
        format!("{status}_exact")
    } else if resident && matches!(status, "sealed" | "held" | "noop") {
        // Resident capture has a streaming-timeline cut, not native epoch proof. Keep that
        // distinction explicit so the shell cannot mistake a legacy acknowledgement for exact
        // capture, or reject the valid resident cut.
        format!("{status}_resident")
    } else {
        status.to_string()
    }
}

/// A model or language chosen during a dictation is not loaded yet, and the next recording start
/// would load it, failing a running file job. Waits out a dictation, then loads it.
fn reload_before_file(
    runtime: &Mutex<EngineRuntime>,
    handle: &crate::worker::WorkerHandle,
    cancel: &AtomicBool,
) -> Result<(), String> {
    // A dictation that never ends must not hold the file job forever.
    const DICTATION_WAIT_LIMIT: std::time::Duration = std::time::Duration::from_secs(600);
    let waited_since = std::time::Instant::now();
    let reply = loop {
        if cancel.load(Ordering::Acquire) {
            return Err(crate::worker::FILE_CANCELLED.to_string());
        }
        {
            let runtime = runtime.lock();
            if runtime.is_idle() {
                // Queued under the lock, so it is ahead of any later recording start.
                break handle.request_reload_model()?;
            }
        }
        if waited_since.elapsed() >= DICTATION_WAIT_LIMIT {
            return Err("a dictation did not end; the file job was not started".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    match crate::worker::WorkerHandle::wait_reload_model(&reply) {
        // A cold load can outlast the wait. The reload is queued ahead of the file, so submit it.
        Err(message) if !message.ends_with("reload timed out") => Err(message),
        _ => Ok(()),
    }
}

pub(crate) fn ensure_worker_event_pump(
    runtime: &Arc<Mutex<EngineRuntime>>,
    writer: &Arc<Mutex<io::Stdout>>,
    started: &Arc<AtomicBool>,
) -> Result<(), String> {
    if started
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(());
    }
    if let Err(error) = spawn_worker_event_pump(runtime.clone(), writer.clone()) {
        started.store(false, Ordering::SeqCst);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn error_frame(
    request_id: &str,
    trace_id: &str,
    session_id: Option<&str>,
    message: &str,
) -> EngineFrame {
    EngineFrame::base(
        EngineSchemaName::EngineError,
        request_id,
        session_id.map(str::to_string),
        trace_id,
        None,
        Some(EngineErrorPayload {
            code: if rightkit_dictation_core::engine::is_duration_limit_message(message) {
                rightkit_dictation_core::engine::ERROR_DURATION_LIMIT
            } else {
                "E_ENGINE"
            }
            .into(),
            message: message.to_string(),
            retryable: false,
            diagnostics: None,
        }),
    )
}

/// Wire name of a schema: the `method` of its request envelope.
pub(crate) fn schema_method(schema: &EngineSchemaName) -> Option<String> {
    serde_json::to_value(schema)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
}

/// Identity of this engine process, sent in `hello` and on every event envelope (`generation`).
/// The shell fences on it: an event whose instance is not the current process's is stale.
pub(crate) fn engine_instance() -> &'static str {
    static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        format!("{:x}-{:x}", std::process::id(), nanos)
    })
}

/// Write one frame: encode, write and flush all happen while the writer's lock is held, so
/// frames from the request loop, handler threads and the worker event pump never interleave.
pub(crate) fn write_locked<W: Write, T: serde::Serialize>(
    writer: &Mutex<W>,
    frame: &T,
) -> Result<(), FrameError> {
    let mut guard = writer.lock();
    write_json_line_flush(&mut *guard, frame, UNCAPPED)
}

/// One envelope line on stdout (see [`write_locked`]).
pub(crate) fn write_wire_frame<T: serde::Serialize>(
    writer: &Arc<Mutex<io::Stdout>>,
    frame: &T,
) -> Result<(), FrameError> {
    write_locked(writer, frame)
}

/// An output failure on a handler or event thread cannot be reported to anyone, and a sidecar
/// that cannot report terminal state must not retain delivery authority: exit so the supervisor
/// revokes and restarts this process.
fn exit_on_write_failure(result: Result<(), String>) {
    if let Err(error) = result {
        eprintln!(
            "{} fatal IPC output failure: {error}",
            crate::host::identity().engine_name
        );
        std::process::exit(1);
    }
}

/// Write `frame` as an id-less event; exit the process if the write fails.
pub(crate) fn emit_frame(writer: &Arc<Mutex<io::Stdout>>, frame: &EngineFrame) {
    exit_on_write_failure(write_event_frame(writer, frame));
}

/// Write the response for `id`; exit the process if the write fails.
pub(crate) fn respond_or_exit(writer: &Arc<Mutex<io::Stdout>>, id: u64, frame: &EngineFrame) {
    exit_on_write_failure(
        write_wire_frame(writer, &response_to_wire(id, frame))
            .map_err(|error| format!("write IPC response: {error}")),
    );
}

type PendingFileMap = std::sync::Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>;

/// Cancel flags of the file transcriptions this engine is running for the shell, by the id of the
/// request that started each. A request that finished has no entry.
fn pending_file_transcriptions() -> &'static PendingFileMap {
    static PENDING: std::sync::OnceLock<PendingFileMap> = std::sync::OnceLock::new();
    PENDING.get_or_init(Default::default)
}

/// One running file transcription's entry in the cancel map; dropping it removes the entry.
pub(crate) struct PendingFileTranscription {
    request_id: String,
    cancel: Arc<AtomicBool>,
}

impl PendingFileTranscription {
    pub(crate) fn register(request_id: &str) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        pending_file_transcriptions()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(request_id.to_string(), Arc::clone(&cancel));
        Self {
            request_id: request_id.to_string(),
            cancel,
        }
    }

    pub(crate) fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }
}

impl Drop for PendingFileTranscription {
    fn drop(&mut self) {
        let mut pending = pending_file_transcriptions()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A reused id may belong to a newer job; remove only this job's own entry.
        if pending
            .get(&self.request_id)
            .is_some_and(|flag| Arc::ptr_eq(flag, &self.cancel))
        {
            pending.remove(&self.request_id);
        }
    }
}

/// Set the cancel flag of the running file transcription started by `request_id`. False when no
/// such job is running (it finished, or never reached this engine).
pub(crate) fn cancel_file_transcription(request_id: &str) -> bool {
    let flag = pending_file_transcriptions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(request_id)
        .cloned();
    match flag {
        Some(flag) => {
            flag.store(true, Ordering::Release);
            true
        }
        None => false,
    }
}

/// Requests answered at once with `accepted`; their result is reported as an id-less event.
/// The capture warm-up is not listed: the read loop answers it before this check.
pub(crate) fn accepts_immediately(request: &Request) -> bool {
    matches!(
        request,
        Request::StopDictation { .. }
            | Request::CancelDictation { .. }
            | Request::UpdateRecordingContext { .. }
    )
}

/// Session an accepted-style request belongs to (stamped on its completion event).
pub(crate) fn accepted_session_id(request: &Request) -> Option<String> {
    match request {
        Request::StopDictation { session_id, .. }
        | Request::CancelDictation { session_id, .. }
        | Request::UpdateRecordingContext { session_id, .. } => Some(session_id.clone()),
        _ => None,
    }
}

/// The immediate `response` to an accepted-style request.
pub(crate) fn accepted_response(id: u64) -> WireFrame {
    WireFrame::ok(id, json!({ "accepted": true }))
}

/// The `hello` envelope (adds `instance` to the standard fields).
pub(crate) fn hello_envelope() -> Value {
    json!({
        "type": "hello",
        "engine": crate::host::identity().engine_name,
        "version": engine_version(),
        "contract_version": CONTRACT_VERSION,
        "instance": engine_instance(),
    })
}

/// The unsolicited `event` envelope for `frame`: no request id, `session_id` set, and the
/// engine `generation` in the payload next to the frame.
pub(crate) fn event_envelope(frame: &EngineFrame) -> Result<WireFrame, String> {
    let body =
        serde_json::to_value(frame).map_err(|error| format!("serialize IPC event: {error}"))?;
    Ok(WireFrame::Event {
        id: None,
        session_id: frame.session_id.clone(),
        event: json!({ "generation": engine_instance(), "frame": body }),
    })
}

/// The `response` envelope for a handled request. A reply frame that carries `error` is an
/// `ok:false` response with the whole frame under `error.details.frame`, so the shell can hand
/// the engine's own error frame back to its caller unchanged.
pub(crate) fn response_to_wire(id: u64, frame: &EngineFrame) -> WireFrame {
    match &frame.error {
        None => WireFrame::ok(id, serde_json::to_value(frame).unwrap_or(Value::Null)),
        Some(error) => {
            let wire = WireError {
                code: error.code.clone(),
                message: error.message.clone(),
                retryable: error.retryable,
                details: serde_json::to_value(frame)
                    .ok()
                    .map(|f| json!({ "frame": f })),
            };
            WireFrame::err(id, wire)
        }
    }
}

/// Write `frame` as an id-less event envelope carrying the engine generation.
pub(crate) fn write_event_frame(
    writer: &Arc<Mutex<io::Stdout>>,
    frame: &EngineFrame,
) -> Result<(), String> {
    let envelope = event_envelope(frame)?;
    write_wire_frame(writer, &envelope).map_err(|error| format!("write IPC event: {error}"))
}

pub(crate) fn emit_event(
    writer: &Arc<Mutex<io::Stdout>>,
    schema_name: EngineSchemaName,
    session_id: Option<String>,
    payload: Option<EnginePayload>,
) {
    let frame = EngineFrame::base(
        schema_name,
        &next_id(),
        session_id,
        &next_id(),
        payload,
        None,
    );
    emit_frame(writer, &frame);
}

#[cfg(test)]
mod accepted_tests {
    use super::*;

    #[test]
    fn capture_seal_ack_keeps_exact_and_resident_routes_distinct() {
        assert_eq!(seal_ack_status("sealed", true, false), "sealed_exact");
        assert_eq!(seal_ack_status("held", false, true), "held_resident");
        assert_eq!(seal_ack_status("noop", false, false), "noop");
        assert_eq!(seal_ack_status("unavailable", true, false), "unavailable");
    }

    #[test]
    fn stop_cancel_and_context_are_accepted_at_once_and_nothing_else_is() {
        assert!(accepts_immediately(&Request::StopDictation {
            session_id: "s".into(),
            send_enter: false,
            local_only: false,
            start_attempt: None
        }));
        assert!(accepts_immediately(&Request::CancelDictation {
            session_id: "s".into(),
            start_attempt: None
        }));
        assert!(!accepts_immediately(&Request::Health));
        assert!(!accepts_immediately(&Request::CaptureWarmup {
            start_attempt_id: 1,
            revoke: false
        }));
        assert!(!accepts_immediately(&Request::StartDictation {
            session_id: "s".into(),
            recording_target: None,
            recording_context: None,
            last_pasted: None,
            start_attempt: None
        }));
    }

    #[test]
    fn accepted_requests_name_their_session_for_the_completion_event() {
        let stop = Request::StopDictation {
            session_id: "s9".into(),
            send_enter: false,
            local_only: false,
            start_attempt: None,
        };
        assert_eq!(accepted_session_id(&stop).as_deref(), Some("s9"));
        assert_eq!(
            accepted_session_id(&Request::CancelDictation {
                session_id: "c1".into(),
                start_attempt: None
            })
            .as_deref(),
            Some("c1")
        );
        assert_eq!(accepted_session_id(&Request::Health), None);
        // The envelope then carries both session and generation.
        let mut frame = error_frame("r", "t", None, "x");
        frame.session_id = accepted_session_id(&stop);
        let envelope = serde_json::to_value(event_envelope(&frame).unwrap()).unwrap();
        assert_eq!(envelope["session_id"], "s9");
        assert_eq!(envelope["event"]["generation"], engine_instance());
    }

    #[test]
    fn accepted_response_is_ok_true() {
        let value = serde_json::to_value(accepted_response(7)).unwrap();
        assert_eq!(value["type"], "response");
        assert_eq!(value["id"], 7);
        assert_eq!(value["ok"], true);
        assert_eq!(value["result"]["accepted"], true);
    }

    #[test]
    fn events_are_idless_and_carry_the_generation_and_session() {
        let frame = error_frame("r", "t", Some("sess"), "boom");
        let envelope = serde_json::to_value(event_envelope(&frame).unwrap()).unwrap();
        assert_eq!(envelope["type"], "event");
        assert!(envelope.get("id").is_none());
        assert_eq!(envelope["session_id"], "sess");
        assert_eq!(envelope["event"]["generation"], engine_instance());
        assert_eq!(envelope["event"]["frame"]["request_id"], "r");
    }

    #[test]
    fn hello_names_the_instance_and_contract() {
        let hello = hello_envelope();
        assert_eq!(hello["contract_version"], CONTRACT_VERSION);
        assert_eq!(hello["instance"], engine_instance());
    }
}

#[cfg(test)]
mod file_reload_tests {
    use super::*;
    use crate::runtime::EngineState;
    use crate::worker::{WorkerCmd, WorkerHandle};
    use std::time::Duration;

    #[test]
    fn a_file_waits_out_the_dictation_and_loads_the_chosen_model_first() {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (_event_tx, event_rx) = std::sync::mpsc::channel();
        let mut engine = EngineRuntime::new(std::path::PathBuf::from("."));
        engine.worker = Some(WorkerHandle {
            cmd_tx: Some(cmd_tx),
            event_rx: Arc::new(Mutex::new(event_rx)),
            cancel_epoch: Arc::default(),
            wait_signal: Arc::default(),
            file_jobs: Arc::default(),
        });
        engine.state = EngineState::Recording {
            session_id: "s".into(),
        };
        let runtime = Arc::new(Mutex::new(engine));
        let job = {
            let runtime = Arc::clone(&runtime);
            std::thread::spawn(move || {
                handle(
                    &runtime,
                    &Arc::new(Mutex::new(io::stdout())),
                    &Arc::new(AtomicBool::new(false)),
                    "transcribe_file:test-reload",
                    Request::TranscribeFile {
                        path: std::path::PathBuf::from("a.wav"),
                        verbatim: false,
                    },
                )
            })
        };
        // Nothing reaches the worker while the dictation is on.
        assert!(cmd_rx.recv_timeout(Duration::from_millis(300)).is_err());
        runtime.lock().state = EngineState::Idle;
        let Ok(WorkerCmd::ReloadModel {
            reply: Some(reload),
        }) = cmd_rx.recv_timeout(Duration::from_secs(2))
        else {
            panic!("the model is loaded before the file is submitted");
        };
        assert!(cmd_rx.recv_timeout(Duration::from_millis(300)).is_err());
        reload.send(Ok(true)).unwrap();
        let Ok(WorkerCmd::TranscribeFileJob { reply, .. }) =
            cmd_rx.recv_timeout(Duration::from_secs(2))
        else {
            panic!("the file follows the load");
        };
        reply.send(Err("done".into())).unwrap();
        job.join().unwrap();
    }
}

#[cfg(test)]
mod file_cancel_tests {
    use super::*;

    #[test]
    fn cancel_flips_the_flag_of_a_live_request_only() {
        let live = PendingFileTranscription::register("transcribe_file:test-live");
        let flag = live.cancel_flag();
        assert!(!flag.load(Ordering::Acquire));
        assert!(!cancel_file_transcription("transcribe_file:test-other"));
        assert!(!flag.load(Ordering::Acquire));
        assert!(cancel_file_transcription("transcribe_file:test-live"));
        assert!(flag.load(Ordering::Acquire));
        drop(live);
        // Finished: no entry is left, so a late cancel finds nothing.
        assert!(!cancel_file_transcription("transcribe_file:test-live"));
    }

    #[test]
    fn a_finished_job_does_not_remove_the_entry_of_a_reused_id() {
        let first = PendingFileTranscription::register("transcribe_file:test-reuse");
        let second = PendingFileTranscription::register("transcribe_file:test-reuse");
        drop(first);
        assert!(cancel_file_transcription("transcribe_file:test-reuse"));
        assert!(second.cancel_flag().load(Ordering::Acquire));
    }
}
