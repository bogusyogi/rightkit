use super::*;

pub(super) fn handle_request(eng: &Arc<Engine>, id: u64, method: EngineRequest) -> Frame {
    use rightkit_ingest_protocol::{err_response, ok_response};
    match method {
        EngineRequest::SubmitJobs { jobs } => {
            // The engine is the queue of record (Checkpoint 8a plan:
            // recovery is exactly once, owned by the engine). Submit
            // each job; the worker thread drives it through Detecting →
            // Error(8a). The Response carries the count of accepted jobs.
            //
            // IMPORTANT: the worker emits events via the broadcast channel
            // while we're holding the queue mutex. To make those events
            // observable to the supervisor's events channel, the supervisor
            // MUST have already subscribed before the worker runs. The
            // supervisor's `subscribe()` returns a receiver positioned at
            // the channel head; events emitted AFTER `subscribe()` are
            // visible. We do the `submit` AFTER returning the response so
            // the supervisor's test can `try_recv` the events that follow.
            //
            // The worker's picks are already queued in the channel —
            // submitting here enqueues one more `Job` for it to pick up
            // off the `QueueMsg` channel. The worker runs on its own thread
            // and emits events synchronously after picking the job.
            // Partial batch acceptance must survive a later failure: each
            // submit is independent, accepted jobs stay queued, and the
            // response reports both counts so the shell knows the batch was
            // not atomic.
            let mut accepted = 0usize;
            let mut rejected: Vec<String> = Vec::new();
            // One submit-gate hold for the whole batch (#237).
            let outcomes = eng.queue.lock().submit_batch(jobs);
            for outcome in outcomes {
                match outcome {
                    Ok(rightkit_ingest_protocol::SubmitOutcome::Queued) => accepted += 1,
                    Ok(rightkit_ingest_protocol::SubmitOutcome::Duplicate(duplicate)) => {
                        rejected.push(rightkit_ingest_protocol::duplicate_rejection_text(
                            &duplicate,
                        ));
                    }
                    Err(err) => rejected.push(err),
                }
            }
            if rejected.is_empty() {
                ok_response(id, serde_json::json!({ "accepted": accepted }))
            } else {
                ok_response(
                    id,
                    serde_json::json!({ "accepted": accepted, "rejected": rejected }),
                )
            }
        }
        EngineRequest::CancelPlayback { request_id } => {
            crate::playback::cancel(&request_id);
            ok_response(id, serde_json::json!({}))
        }
        EngineRequest::PreparePlayback { .. } => err_response(
            id,
            rightkit_ingest_protocol::EngineError::new(
                "playback",
                "PLAYBACK_PREPARE: playback requests run off the request loop",
            ),
        ),
        EngineRequest::CancelJob { id: job_id } => {
            eng.queue.lock().cancel(job_id);
            ok_response(id, serde_json::json!({}))
        }
        EngineRequest::RemoveJob { id: job_id } => {
            eng.queue.lock().remove(job_id);
            ok_response(id, serde_json::json!({}))
        }
        EngineRequest::GetSnapshot => {
            let snap = eng.queue.lock().snapshot();
            match serde_json::to_value(&snap) {
                Ok(v) => ok_response(id, v),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new(
                        "encode",
                        format!("snapshot encode: {e}"),
                    ),
                ),
            }
        }
        EngineRequest::GetHistoryPage {
            query,
            cursor,
            limit,
            sort,
        } => {
            let settings = eng.settings.lock().clone();
            match history::get_history_page(&settings, query, cursor, limit, sort) {
                Ok(page) => match serde_json::to_value(page) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new(
                            "encode",
                            format!("history encode: {e}"),
                        ),
                    ),
                },
                Err(e) => {
                    err_response(id, rightkit_ingest_protocol::EngineError::new("history", e))
                }
            }
        }
        EngineRequest::GetTranscript { id: transcript_id } => {
            let settings = eng.settings.lock().clone();
            match history::get_transcript(&settings, &transcript_id) {
                Ok(detail) => match serde_json::to_value(detail) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new(
                            "encode",
                            format!("transcript encode: {e}"),
                        ),
                    ),
                },
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("transcript", e),
                ),
            }
        }
        EngineRequest::GetTranscriptFull { id: transcript_id } => {
            let settings = eng.settings.lock().clone();
            match history::get_transcript_full(&settings, &transcript_id) {
                Ok(detail) => match serde_json::to_value(detail) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new(
                            "encode",
                            format!("transcript encode: {e}"),
                        ),
                    ),
                },
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("transcript", e),
                ),
            }
        }
        EngineRequest::GetTranscriptVariant {
            id: transcript_id,
            kind,
        } => {
            let settings = eng.settings.lock().clone();
            match history::get_transcript_variant(&settings, &transcript_id, kind) {
                Ok(variant) => match serde_json::to_value(variant) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new(
                            "encode",
                            format!("transcript variant encode: {e}"),
                        ),
                    ),
                },
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("transcript", e),
                ),
            }
        }
        EngineRequest::GetTranscriptRow { id: transcript_id } => {
            let settings = eng.settings.lock().clone();
            match history::get_transcript_row(&settings, &transcript_id) {
                Ok(row) => match serde_json::to_value(row) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new(
                            "encode",
                            format!("transcript row encode: {e}"),
                        ),
                    ),
                },
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("transcript", e),
                ),
            }
        }
        EngineRequest::ImportTranscript { item } => {
            let settings = eng.settings.lock().clone();
            match history::import_transcript(&settings, &item) {
                Ok(imported_id) => ok_response(id, serde_json::json!({ "id": imported_id })),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("import_transcript", e),
                ),
            }
        }
        EngineRequest::DeleteTranscript { id: transcript_id } => {
            match delete_transcript_and_attempts(eng, &transcript_id) {
                Ok(()) => ok_response(id, serde_json::json!({})),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("delete_transcript", e),
                ),
            }
        }
        EngineRequest::ClearLogs => match crate::logging::clear_file_log() {
            Ok(()) => ok_response(id, serde_json::json!({})),
            Err(error) => err_response(
                id,
                rightkit_ingest_protocol::EngineError::new("clear_logs", error.to_string()),
            ),
        },
        EngineRequest::Health => ok_response(
            id,
            serde_json::json!({
                "rpc_version": RPC_VERSION,
                "build": rightkit_ingest_protocol::host::host().engine_version,
                "checkpoint": "8b_article_browser_pdf_threads_enrichment_ocr_carousel_asr",
            }),
        ),
        EngineRequest::Doctor => {
            let settings = eng.settings.lock().clone();
            let paths = eng.paths.lock().clone();
            match serde_json::to_value(runtime::build_doctor_report(&settings, &paths)) {
                Ok(v) => ok_response(id, v),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new(
                        "encode",
                        format!("doctor encode: {e}"),
                    ),
                ),
            }
        }
        EngineRequest::WhisperRuntimeStatus => {
            match serde_json::to_value(runtime::build_whisper_runtime_status()) {
                Ok(v) => ok_response(id, v),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new(
                        "encode",
                        format!("runtime status encode: {e}"),
                    ),
                ),
            }
        }
        EngineRequest::SubmitPlaylist { url, limit, media } => {
            match run_playlist_request(eng, &url, limit, media) {
                Ok(done) => match serde_json::to_value(done) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new("encode", e.to_string()),
                    ),
                },
                Err(error) => err_response(id, error),
            }
        }
        EngineRequest::SubmitProfileImages { url, limit } => {
            match run_profile_images_request(eng, &url, limit) {
                Ok(done) => match serde_json::to_value(done) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new("encode", e.to_string()),
                    ),
                },
                Err(error) => err_response(id, error),
            }
        }
        EngineRequest::CloudSyncPlanMedia { mode, quality } => {
            match crate::cloud_sync::plan_media(mode, quality.as_deref()) {
                Ok(plan) => match serde_json::to_value(plan) {
                    Ok(v) => ok_response(id, v),
                    Err(e) => err_response(
                        id,
                        rightkit_ingest_protocol::EngineError::new("encode", e.to_string()),
                    ),
                },
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("cloud_sync_quality", e),
                ),
            }
        }
        EngineRequest::CloudSyncControl { dir, op } => {
            let status = crate::cloud_sync_service::control(
                std::path::Path::new(&dir),
                op,
                || -> Arc<dyn crate::cloud_sync_bridge::EngineBridge> {
                    Arc::new(LocalCloudBridge(eng.clone()))
                },
            );
            match serde_json::to_value(status) {
                Ok(v) => ok_response(id, v),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("encode", e.to_string()),
                ),
            }
        }
        EngineRequest::CloudSyncTransportReply { call_id, reply } => {
            match crate::cloud_sync_transport::shared_mailbox().reply(call_id, reply) {
                Ok(()) => ok_response(id, serde_json::json!({})),
                Err(e) => err_response(
                    id,
                    rightkit_ingest_protocol::EngineError::new("cloud_sync", e),
                ),
            }
        }
        EngineRequest::CloudSyncTransportPoll { .. } => err_response(
            id,
            rightkit_ingest_protocol::EngineError::new(
                "cloud_sync",
                "transport polls run off the request loop",
            ),
        ),
        other => err_response(
            id,
            rightkit_ingest_protocol::EngineError::new(
                "not_implemented",
                format!("engine sidecar does not implement {:?}", other.name()),
            ),
        ),
    }
}

/// Requests served by `crate::model_ops` on their own thread.
pub(super) fn is_model_request(method: &EngineRequest) -> bool {
    matches!(
        method,
        EngineRequest::ModelStoreStatus { .. }
            | EngineRequest::ModelStoreEnsure { .. }
            | EngineRequest::ModelStoreUnregister
    )
}

fn encode_model_result<T: serde::Serialize>(
    value: &T,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    serde_json::to_value(value)
        .map_err(|e| rightkit_ingest_protocol::EngineError::new("encode", e.to_string()))
}

fn run_model_request(
    eng: &Engine,
    id: u64,
    method: EngineRequest,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    use crate::model_ops;
    // Events are written on this thread, before the caller writes the
    // response, so no progress frame can follow its request's answer. They
    // carry the request id: that is the progress the shell's long-call
    // inactivity deadline counts.
    let emit = |event: EngineEvent| {
        let _ = super::main_stdio::write_frame_stdout(&rightkit_ingest_protocol::event_frame(
            Some(id),
            &event,
        ));
    };
    match method {
        EngineRequest::ModelStoreStatus { deep } => {
            encode_model_result(&crate::model_report::collect_status(deep))
        }
        EngineRequest::ModelStoreEnsure { model_id } => {
            let resource_dir = eng.paths.lock().resource_dir.clone();
            let status = model_ops::ensure(&emit, &resource_dir, model_id.as_deref())?;
            encode_model_result(&status)
        }
        EngineRequest::ModelStoreUnregister => encode_model_result(&model_ops::unregister()?),
        other => Err(rightkit_ingest_protocol::EngineError::new(
            "not_implemented",
            format!("not a model-store request: {:?}", other.name()),
        )),
    }
}

/// Run a model-store request on its own thread and write its response when it
/// finishes. A panic still answers, so the shell's wait never hangs.
pub(super) fn spawn_model_request(eng: &Arc<Engine>, id: u64, method: EngineRequest) {
    use rightkit_ingest_protocol::{err_response, ok_response, EngineError};
    let worker = eng.clone();
    let spawned = thread::Builder::new()
        .name("ingest-engine-model-request".into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_model_request(&worker, id, method)
            }));
            let response = match outcome {
                Ok(Ok(value)) => ok_response(id, value),
                Ok(Err(error)) => err_response(id, error),
                Err(_) => err_response(
                    id,
                    EngineError::new("model_store", crate::text().engine.model_request_crashed),
                ),
            };
            if let Err(e) = super::main_stdio::write_frame_stdout(&response) {
                eprintln!(
                    "[{}] write Response failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                std::process::exit(6);
            }
        });
    if let Err(e) = spawned {
        let response = err_response(
            id,
            EngineError::new("model_store", format!("could not start model task: {e}")),
        );
        let _ = super::main_stdio::write_frame_stdout(&response);
    }
}

/// WS-6: cancel every non-terminal queue attempt whose `attach_to` points at
/// `target_id`. Attempts carry their own ids, so they are distinct queue
/// rows — removing the *item's* queue row alone would leave them running.
fn cancel_attach_attempts(eng: &Arc<Engine>, target_id: &str) {
    let attempt_ids: Vec<String> = eng
        .queue
        .lock()
        .snapshot()
        .into_iter()
        .filter(|job| {
            job.attach_to.as_deref() == Some(target_id)
                && !matches!(
                    job.stage,
                    rightkit_ingest_protocol::Stage::Done
                        | rightkit_ingest_protocol::Stage::Error
                        | rightkit_ingest_protocol::Stage::Cancelled
                )
        })
        .map(|job| job.id)
        .collect();
    for attempt_id in attempt_ids {
        eng.queue.lock().cancel(attempt_id);
    }
}

/// #248: list a signed-in profile and queue one Images job per post. Blocks for
/// the listing (bounded to a minute inside the lister); one listing at a time.
fn run_profile_images_request(
    eng: &Arc<Engine>,
    url: &str,
    limit: Option<u32>,
) -> Result<rightkit_ingest_protocol::ProfileImagesResponse, rightkit_ingest_protocol::EngineError>
{
    use crate::profile_batch as pb;
    let Some(_guard) = pb::ListingGuard::try_begin() else {
        return Err(rightkit_ingest_protocol::EngineError::new(
            "profile_busy",
            crate::text().engine.profile_listing_busy,
        ));
    };
    let entitlements = eng.queue.lock().entitlements_snapshot();
    let lister = crate::browser_lister(&eng.auth.lock().clone());
    crate::with_batch_context(|ctx| {
        pb::run_profile_images(&lister, &entitlements, ctx, url, limit, &|| false, |job| {
            eng.queue.lock().submit(job)
        })
    })
}

/// #251: enumerate a playlist or channel with yt-dlp and queue one child job
/// per entry with the parent's media spec. Blocks for the listing (bounded
/// inside the lister); one listing at a time.
fn run_playlist_request(
    eng: &Arc<Engine>,
    url: &str,
    limit: Option<u32>,
    media: Option<rightkit_ingest_protocol::MediaSpec>,
) -> Result<rightkit_ingest_protocol::PlaylistResponse, rightkit_ingest_protocol::EngineError> {
    use crate::playlist_batch as pl;
    let Some(_guard) = pl::ListingGuard::try_begin() else {
        return Err(rightkit_ingest_protocol::EngineError::new(
            "playlist_busy",
            crate::text().engine.playlist_listing_busy,
        ));
    };
    let entitlements = eng.queue.lock().entitlements_snapshot();
    let lister = crate::yt_dlp_lister();
    crate::with_batch_context(|ctx| {
        pl::run_playlist_batch(
            &lister,
            &entitlements,
            ctx,
            url,
            limit,
            media,
            &|| false,
            |job| eng.queue.lock().submit(job),
        )
    })
}

/// Error code a long-running request reports when its thread panics or cannot start.
fn long_failure_code(method: &EngineRequest) -> &'static str {
    match method {
        EngineRequest::SubmitPlaylist { .. } => "playlist_list",
        EngineRequest::PreparePlayback { .. } => "playback",
        EngineRequest::CloudSyncTransportPoll { .. } => "cloud_sync",
        _ => "profile_list",
    }
}

fn encode_long_result<T: serde::Serialize>(
    value: &T,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    serde_json::to_value(value)
        .map_err(|e| rightkit_ingest_protocol::EngineError::new("encode", e.to_string()))
}

/// #26: build the compatibility playback copy for a saved transcript's media.
fn run_playback_request(
    eng: &Arc<Engine>,
    transcript_id: &str,
    request_id: &str,
    cache_root: &str,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    let settings = eng.settings.lock().clone();
    let resource_dir = eng.paths.lock().resource_dir.clone();
    let path = crate::playback::prepare(
        &settings,
        &resource_dir,
        transcript_id,
        request_id,
        std::path::Path::new(cache_root),
    )?;
    encode_long_result(&rightkit_ingest_protocol::PreparePlaybackResponse {
        path: path.to_string_lossy().into_owned(),
    })
}

/// Profile listings drive a browser for up to a minute, so they run off the
/// request loop (like model requests) and Health/cancel never wait on them.
pub(super) fn is_profile_request(method: &EngineRequest) -> bool {
    matches!(
        method,
        EngineRequest::SubmitProfileImages { .. }
            | EngineRequest::SubmitPlaylist { .. }
            | EngineRequest::PreparePlayback { .. }
            | EngineRequest::CloudSyncTransportPoll { .. }
    )
}

/// Run a profile-images request on its own thread and write its response when
/// it finishes. A panic still answers, so the shell's wait never hangs.
pub(super) fn spawn_profile_request(eng: &Arc<Engine>, id: u64, method: EngineRequest) {
    use rightkit_ingest_protocol::{err_response, ok_response, EngineError};
    let worker = eng.clone();
    let tag = long_failure_code(&method);
    let spawned = thread::Builder::new()
        .name("ingest-engine-profile-request".into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match method {
                EngineRequest::SubmitProfileImages { url, limit } => {
                    run_profile_images_request(&worker, &url, limit)
                        .and_then(|done| encode_long_result(&done))
                }
                EngineRequest::SubmitPlaylist { url, limit, media } => {
                    run_playlist_request(&worker, &url, limit, media)
                        .and_then(|done| encode_long_result(&done))
                }
                EngineRequest::PreparePlayback {
                    id: transcript_id,
                    request_id,
                    cache_root,
                } => run_playback_request(&worker, &transcript_id, &request_id, &cache_root),
                EngineRequest::CloudSyncTransportPoll { wait_ms } => {
                    run_cloud_transport_poll(wait_ms)
                }
                _ => Err(EngineError::new("not_implemented", "not a profile request")),
            }));
            let response = match outcome {
                Ok(Ok(value)) => ok_response(id, value),
                Ok(Err(error)) => err_response(id, error),
                Err(_) => err_response(
                    id,
                    EngineError::new(tag, crate::text().engine.request_crashed),
                ),
            };
            if let Err(e) = super::main_stdio::write_frame_stdout(&response) {
                eprintln!(
                    "[{}] write Response failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                std::process::exit(6);
            }
        });
    if let Err(e) = spawned {
        let response = err_response(
            id,
            EngineError::new(tag, format!("could not start request: {e}")),
        );
        let _ = super::main_stdio::write_frame_stdout(&response);
    }
}

/// Probe requests time several external tools in turn (Doctor), so they run
/// off the request loop: CancelJob and Health keep being served (#235).
pub(super) fn is_probe_request(method: &EngineRequest) -> bool {
    matches!(method, EngineRequest::Doctor)
}

/// Answer a probe request on its own thread and write its response when it
/// finishes. A panic still answers, so the shell's wait never hangs.
pub(super) fn spawn_probe_request(eng: &Arc<Engine>, id: u64, method: EngineRequest) {
    use rightkit_ingest_protocol::{err_response, EngineError};
    let worker = eng.clone();
    let tag = method.name();
    let spawned = thread::Builder::new()
        .name("ingest-engine-probe-request".into())
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_request(&worker, id, method)
            }));
            let response = match outcome {
                Ok(frame) => super::main_stdio::bounded_reply(frame),
                Err(_) => err_response(
                    id,
                    EngineError::new(tag, crate::text().engine.request_crashed),
                ),
            };
            if let Err(e) = super::main_stdio::write_frame_stdout(&response) {
                eprintln!(
                    "[{}] write Response failed: {e}",
                    rightkit_ingest_protocol::host::host().engine_name
                );
                std::process::exit(6);
            }
        });
    if let Err(e) = spawned {
        let response = err_response(
            id,
            EngineError::new(tag, format!("could not start request: {e}")),
        );
        let _ = super::main_stdio::write_frame_stdout(&response);
    }
}

/// #27: hold for the next CloudKit call the sync worker is waiting on and hand
/// it to the shell's transport pump. Off the request loop, because it blocks.
fn run_cloud_transport_poll(
    wait_ms: u32,
) -> Result<serde_json::Value, rightkit_ingest_protocol::EngineError> {
    let call = crate::cloud_sync_transport::shared_mailbox()
        .poll(std::time::Duration::from_millis(u64::from(wait_ms)));
    encode_long_result(&rightkit_ingest_protocol::CloudTransportPoll { call })
}

/// Delete a history row and stop every transcription attempt aimed at it. Shared
/// by the `DeleteTranscript` request and the iCloud sync bridge, so a row removed
/// by a cloud tombstone is cleaned up exactly like one the user deleted.
fn delete_transcript_and_attempts(eng: &Arc<Engine>, transcript_id: &str) -> Result<(), String> {
    let settings = eng.settings.lock().clone();
    match history::delete_transcript(&settings, transcript_id) {
        Ok(()) => {
            // WS-6: deleting the item stops any transcription attempt
            // running against it — a late completion would be
            // discarded anyway, so free the worker now.
            cancel_attach_attempts(eng, transcript_id);
            eng.queue.lock().remove(transcript_id.to_string());
            Ok(())
        }
        Err(e) => {
            // A row that is already gone must not keep a zombie
            // attempt running against it either.
            if !history::attach_target_exists(
                std::path::Path::new(&settings.output_dir),
                transcript_id,
            ) {
                cancel_attach_attempts(eng, transcript_id);
            }
            Err(e)
        }
    }
}

/// #27: the engine's own queue and history as the iCloud sync worker's bridge.
struct LocalCloudBridge(Arc<Engine>);

impl crate::cloud_sync_bridge::EngineBridge for LocalCloudBridge {
    fn submit(&self, job: &rightkit_ingest_protocol::JobInfo) -> Result<(), String> {
        self.0.queue.lock().submit(job.clone())
    }

    fn cancel(&self, job_id: &str) -> Result<(), String> {
        self.0.queue.lock().cancel(job_id.to_string());
        Ok(())
    }

    fn job(&self, job_id: &str) -> Result<Option<rightkit_ingest_protocol::JobInfo>, String> {
        Ok(self
            .0
            .queue
            .lock()
            .snapshot()
            .into_iter()
            .find(|job| job.id == job_id))
    }

    fn transcript(
        &self,
        job_id: &str,
    ) -> Result<rightkit_ingest_protocol::TranscriptDetail, String> {
        let settings = self.0.settings.lock().clone();
        history::get_transcript_full(&settings, job_id)
    }

    fn history(&self) -> Result<Vec<rightkit_ingest_protocol::HistoryRow>, String> {
        let settings = self.0.settings.lock().clone();
        crate::cloud_sync_bridge::all_history(|cursor| {
            history::get_history_page(&settings, None, cursor, Some(200), None)
        })
    }

    fn delete_transcript(&self, id: &str) -> Result<(), String> {
        delete_transcript_and_attempts(&self.0, id)
    }

    fn import_transcript(
        &self,
        item: &rightkit_ingest_protocol::TranscriptImport,
    ) -> Result<String, String> {
        let settings = self.0.settings.lock().clone();
        history::import_transcript(&settings, item)
    }
}

#[cfg(test)]
mod tests;
