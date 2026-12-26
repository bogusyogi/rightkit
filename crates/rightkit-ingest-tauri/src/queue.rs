//! `Queue` — shell-side facade for the sidecar queue.
//!
//! The Tauri shell is sidecar-only as of the 2026-06-18 decommissioning: every
//! queue method forwards to the resident engine sidecar through
//! `EngineSupervisor` and `EngineRequest`. The previous in-process backend was
//! removed in Task 5 of `docs/plans/2026-06-18-sidecar-decommissioning.md`.

use std::sync::Arc;

use rightkit_ingest_protocol::host::host;
use rightkit_ingest_protocol::{
    parse_duplicate_rejection, AuthStateSnapshot, DoctorReport, EngineError, EngineRequest,
    EntitlementsSnapshot, HistoryRow, JobInfo, Settings, SubmitOutcome, TranscriptDetail,
    WhisperRuntimeStatus,
};

use crate::engine_supervisor::EngineSupervisor;

/// Default `yt-dlp` command, returned to `commands.rs` so auth-cookie import
/// uses same installed runtime as engine queue worker. Resolves only installer resources.
pub fn default_ytdlp_cmd() -> Vec<String> {
    vec![installed_ytdlp_path()
        .unwrap_or_else(|| {
            crate::runtime_paths::missing_program(&crate::runtime_paths::ytdlp_binary_name())
        })
        .to_string_lossy()
        .into_owned()]
}

fn installed_ytdlp_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resource = rightkit_onnx::installed_resource_dir(&exe)?;
    Some(
        resource
            .join("runtime")
            .join(crate::runtime_paths::ytdlp_binary_name()),
    )
}

/// Per-platform PDFium dynamic-library filename (shared with the engine).
pub use rightkit_ingest_protocol::pdfium_library_name;

/// Typed queue-facade error text. Every facade method returns this string to
/// the Tauri command surface, which hands it to the UI unchanged. The stable
/// `[code]` prefix (`down`, `timeout`, `not_ready`, ...) lets the frontend and
/// logs tell a dead engine from a rejected job without parsing prose.
pub fn engine_error_text(error: &EngineError) -> String {
    let message = error.message.trim();
    if message.is_empty() {
        format!("[{}] {}", error.code, crate::text().engine.request_failed)
    } else {
        format!("[{}] {message}", error.code)
    }
}

/// Error text for a job the engine accepted at the RPC level but refused
/// itself (`rejected` array in the reply).
pub fn rejected_job_error_text(reason: &str) -> String {
    format!(
        "[rejected] {}",
        crate::text()
            .add
            .rejected
            .replace("{reason}", reason.trim())
    )
}

/// Error text for a submit skipped because the URL is already queued or
/// running. Used only where a duplicate must read as a refusal (`submit`).
pub fn duplicate_notice_text(input: &str) -> String {
    host().text.already_queued.replace("{input}", input.trim())
}

/// Managed Tauri state. Constructed once in `main.rs::setup` from the
/// `EngineSupervisor` that owns the live sidecar process.
pub struct Queue {
    supervisor: Arc<EngineSupervisor>,
}

impl Queue {
    /// Construct from a sidecar supervisor. Sole constructor after
    /// decommissioning.
    pub fn from_sidecar(supervisor: Arc<EngineSupervisor>) -> Self {
        Queue { supervisor }
    }

    /// The live sidecar supervisor — the cloud-sync engine bridge rebuilds
    /// against it when the iCloud-sync toggle flips on.
    pub fn supervisor(&self) -> Arc<EngineSupervisor> {
        self.supervisor.clone()
    }

    /// Submit a job to the engine. Returns `Err(String)` when the engine is
    /// down, restarting, or otherwise unable to accept the call so the Tauri
    /// command surface can surface the error to the UI instead of silently
    /// dropping the user's source. S-6 queue-error-propagation. A duplicate of
    /// an active job is an `Err` here; use `submit_outcome` to tell it apart.
    pub fn submit(&self, job: JobInfo) -> Result<(), String> {
        match self.submit_outcome(job)? {
            SubmitOutcome::Queued => Ok(()),
            SubmitOutcome::Duplicate(duplicate) => Err(duplicate_notice_text(&duplicate.input)),
        }
    }

    /// Submit a job and report whether it was queued or skipped as a duplicate
    /// of an active job with the same URL (#109).
    pub fn submit_outcome(&self, job: JobInfo) -> Result<SubmitOutcome, String> {
        let jobs = vec![job];
        let result = self
            .supervisor
            .call::<serde_json::Value>(EngineRequest::SubmitJobs { jobs })
            .map_err(|e| engine_error_text(&e))
            .and_then(|value| {
                // The engine may accept the RPC but reject the job itself
                // (e.g. its queue worker died). Honour a `rejected` array so
                // the command surface reports it rather than claiming the
                // submit landed. A duplicate arrives as a typed rejection and
                // is not an error.
                match value
                    .get("rejected")
                    .and_then(|r| r.as_array())
                    .and_then(|r| r.first())
                    .and_then(|r| r.as_str())
                {
                    Some(reason) => match parse_duplicate_rejection(reason) {
                        Some(duplicate) => Ok(SubmitOutcome::Duplicate(duplicate)),
                        None => Err(rejected_job_error_text(reason)),
                    },
                    None => Ok(SubmitOutcome::Queued),
                }
            });
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::submit failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    /// Cancel an in-flight job. Returns `Err(String)` if the engine call
    /// failed so the caller (Tauri command surface) can surface the error to
    /// the UI. S-6 queue-error-propagation.
    /// #248: ask the engine to list a signed-in profile and queue one images
    /// job per post. The child jobs arrive as ordinary `JobUpdate` events.
    pub fn submit_profile_images(
        &self,
        url: String,
        limit: Option<u32>,
    ) -> Result<rightkit_ingest_protocol::ProfileImagesResponse, String> {
        self.supervisor
            .call::<rightkit_ingest_protocol::ProfileImagesResponse>(
                EngineRequest::SubmitProfileImages { url, limit },
            )
            .map_err(|e| crate::commands_images::profile_error_text(&e))
    }

    /// #251: ask the engine to enumerate a playlist or channel and queue one
    /// child job per video with the parent's media spec.
    pub fn submit_playlist(
        &self,
        url: String,
        limit: Option<u32>,
        media: Option<rightkit_ingest_protocol::MediaSpec>,
    ) -> Result<rightkit_ingest_protocol::PlaylistResponse, String> {
        self.supervisor
            .call::<rightkit_ingest_protocol::PlaylistResponse>(EngineRequest::SubmitPlaylist {
                url,
                limit,
                media,
            })
            .map_err(|e| engine_error_text(&e))
    }

    pub fn cancel(&self, id: String) -> Result<(), String> {
        let result = self
            .supervisor
            .call::<serde_json::Value>(EngineRequest::CancelJob { id })
            .map(|_| ())
            .map_err(|e| engine_error_text(&e));
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::cancel failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    /// Drop a job from the capture queue. Returns `Err(String)` if the engine
    /// call failed so the caller can surface the error to the UI. S-6
    /// queue-error-propagation.
    pub fn remove(&self, id: String) -> Result<(), String> {
        let result = self
            .supervisor
            .call::<serde_json::Value>(EngineRequest::RemoveJob { id })
            .map(|_| ())
            .map_err(|e| engine_error_text(&e));
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::remove failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    /// Push the latest settings snapshot to the sidecar. Returns `Err(String)`
    /// if the running engine did not take it; the snapshot is registered with
    /// the supervisor either way, so a replacement engine receives it as part of
    /// its handshake. The error is surfaced to the UI so the user
    /// knows the change may not have applied yet. S-6 queue-error-propagation.
    pub fn set_settings(&self, settings: Settings) -> Result<(), String> {
        let result = self.supervisor.set_settings(settings);
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::set_settings failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    /// Push a fresh entitlements snapshot to the sidecar after a license
    /// activation/deactivation. The shell remains the source of truth for the
    /// on-disk license blob; the snapshot is a derived view. Returns the
    /// supervisor's error if the running engine did not take it so the UI
    /// can see the failure. S-6 queue-error-propagation.
    pub fn replace_entitlements(&self, snap: EntitlementsSnapshot) -> Result<(), String> {
        let result = self.supervisor.set_entitlements(snap);
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::replace_entitlements failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    /// Push a fresh auth snapshot to the sidecar after a sign-in / cookie
    /// import / clear. Returns the supervisor's error if the running engine did not take it
    /// so the UI can see the failure. S-6 queue-error-propagation.
    pub fn replace_auth(&self, snap: AuthStateSnapshot) -> Result<(), String> {
        let result = self.supervisor.set_auth(snap);
        if let Err(ref msg) = result {
            eprintln!(
                "[{}] Queue::replace_auth failed: {msg}",
                crate::shell_config::config().log_family
            );
        }
        result
    }

    pub fn snapshot(&self) -> Vec<JobInfo> {
        match self
            .supervisor
            .call::<Vec<JobInfo>>(EngineRequest::GetSnapshot)
        {
            Ok(v) => v,
            Err(e) => {
                // S-7 will migrate this eprintln to structured logging; we
                // intentionally keep the same line so the migration lands in
                // one place. Snapshot failures are recoverable — the next
                // call will see whatever the engine has at that point.
                eprintln!(
                    "[{}] Queue::snapshot failed: {e:?}",
                    crate::shell_config::config().log_family
                );
                Vec::new()
            }
        }
    }

    pub fn get_history_page(
        &self,
        query: Option<String>,
        cursor: Option<String>,
        limit: Option<u32>,
        sort: Option<rightkit_ingest_protocol::HistorySort>,
    ) -> Result<rightkit_ingest_protocol::HistoryPage, String> {
        self.supervisor
            .call::<rightkit_ingest_protocol::HistoryPage>(EngineRequest::GetHistoryPage {
                query,
                cursor,
                limit,
                sort,
            })
            .map_err(|e| engine_error_text(&e))
    }

    /// Slim reply: text preview plus the `variants` list.
    pub fn get_transcript(&self, id: String) -> Result<TranscriptDetail, String> {
        self.supervisor
            .call::<TranscriptDetail>(EngineRequest::GetTranscript { id })
            .map_err(|e| engine_error_text(&e))
    }

    /// Every variant in one reply (export path).
    pub fn get_transcript_full(&self, id: String) -> Result<TranscriptDetail, String> {
        self.supervisor
            .call::<TranscriptDetail>(EngineRequest::GetTranscriptFull { id })
            .map_err(|e| engine_error_text(&e))
    }

    pub fn transcript_variant(
        &self,
        id: String,
        kind: rightkit_ingest_protocol::TranscriptVariantKind,
    ) -> Result<rightkit_ingest_protocol::TranscriptVariant, String> {
        self.supervisor
            .call::<rightkit_ingest_protocol::TranscriptVariant>(
                EngineRequest::GetTranscriptVariant { id, kind },
            )
            .map_err(|e| engine_error_text(&e))
    }

    pub fn get_transcript_row(&self, id: String) -> Result<HistoryRow, String> {
        self.supervisor
            .call::<HistoryRow>(EngineRequest::GetTranscriptRow { id })
            .map_err(|e| engine_error_text(&e))
    }

    pub fn delete_transcript(&self, id: String) -> Result<(), String> {
        self.supervisor
            .call::<serde_json::Value>(EngineRequest::DeleteTranscript { id })
            .map(|_| ())
            .map_err(|e| engine_error_text(&e))
    }

    pub fn doctor(&self) -> Result<DoctorReport, String> {
        self.supervisor
            .call::<DoctorReport>(EngineRequest::Doctor)
            .map_err(|e| engine_error_text(&e))
    }

    pub fn whisper_runtime_status(&self) -> Result<WhisperRuntimeStatus, String> {
        self.supervisor
            .call::<WhisperRuntimeStatus>(EngineRequest::WhisperRuntimeStatus)
            .map_err(|e| engine_error_text(&e))
    }

    /// Stop sidecar plus any external tools it spawned during app teardown.
    /// Tauri's `ExitRequested` hook calls this before managed state is dropped,
    /// so Windows taskkill can still walk the live process tree.
    pub fn shutdown(&self) {
        self.supervisor.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::{duplicate_notice_text, engine_error_text, rejected_job_error_text};
    use rightkit_ingest_protocol::EngineError;

    #[test]
    fn engine_error_text_carries_code_and_message() {
        let down = EngineError::new("down", "engine is down");
        assert_eq!(engine_error_text(&down), "[down] engine is down");
    }

    #[test]
    fn engine_error_text_is_not_debug_dump() {
        let timeout = EngineError::new("timeout", "rpc timed out after 30s");
        let text = engine_error_text(&timeout);
        assert!(!text.contains("EngineError {"), "debug dump leaked: {text}");
        assert!(text.starts_with("[timeout]"));
    }

    #[test]
    fn engine_error_text_handles_empty_message() {
        let bare = EngineError::new("decode", "   ");
        assert_eq!(engine_error_text(&bare), "[decode] request_failed");
    }

    #[test]
    fn duplicate_notice_names_the_input() {
        crate::test_support::install_for_tests();
        assert_eq!(
            duplicate_notice_text(" https://example.com/a "),
            "already_queued: https://example.com/a"
        );
    }

    #[test]
    fn rejected_job_reason_is_typed_and_trimmed() {
        assert_eq!(
            rejected_job_error_text(" worker died "),
            "[rejected] rejected: worker died"
        );
    }
}
