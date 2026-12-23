//! `cloud_sync_bridge` (#27) — what the sync mapper and hooks need from the
//! desktop engine's own queue and history. The sync worker now runs inside the
//! engine process, so [`EngineBridge`] is an in-process seam (the engine binary
//! implements it over its queue and history; tests substitute a fake), not an
//! RPC client. Moved from the shell's `cloud_sync::engine`.
//!
//! `import_transcript` lands a phone-published transcript in desktop history;
//! the engine writes the txt/md/timed artifacts and upserts the history row
//! under the canonical item id, so a re-import merges instead of duplicating.

use rightkit_ingest_protocol::{
    HistoryPage, HistoryRow, JobInfo, Kind, Stage, TranscriptDetail, TranscriptImport,
};

use crate::cloud_sync_schema::{QueueRequestPayload, TranscriptPayload};

/// What the sync layer needs from the desktop engine. Sync, blocking calls,
/// driven from the sync worker thread.
pub trait EngineBridge: Send + Sync {
    /// Submit one job. The caller owns `job.id`. A queue rejection is an `Err`
    /// carrying the reason, which the hooks put on the phone's request row.
    fn submit(&self, job: &JobInfo) -> Result<(), String>;
    fn cancel(&self, job_id: &str) -> Result<(), String>;
    /// Look a job up in the queue snapshot; None = gone/unknown.
    fn job(&self, job_id: &str) -> Result<Option<JobInfo>, String>;
    /// Full transcript for a finished job (desktop convention: transcript id
    /// == job id).
    fn transcript(&self, job_id: &str) -> Result<TranscriptDetail, String>;
    /// Every history row (paged to exhaustion) for publish reconciliation.
    fn history(&self) -> Result<Vec<HistoryRow>, String>;
    fn delete_transcript(&self, id: &str) -> Result<(), String>;
    /// Land a transcript that came FROM iCloud into desktop history.
    /// Returns the local transcript id.
    fn import_transcript(&self, item: &TranscriptImport) -> Result<String, String>;
}

/// The history-import form of a remote transcript: the payload's fields with
/// the item id kept as its canonical identity.
pub fn import_for(p: &TranscriptPayload) -> TranscriptImport {
    TranscriptImport {
        item_id: p.id.clone(),
        title: p.title.clone(),
        text: p.text.clone(),
        markdown: p.markdown.clone(),
        timed_json: p.timed_json.clone(),
        source: p.source.clone(),
        kind: p.kind.clone(),
        duration_s: p.duration_s,
        created_at_ms: p.created_at_ms,
        origin_device_id: Some(p.origin_device_id.clone()),
        request_id: p.request_id.clone(),
    }
}

/// Job id for a claimed request: `qr-<id>`, so a Mac-run job is traceable
/// back to its CloudKit record name (`qr-<id>`) and the phone's request.
pub fn engine_job_id(request_id: &str) -> String {
    format!("qr-{request_id}")
}

/// Item id for a Mac-produced transcript: `mac-<job id>` keeps Mac and
/// phone item-id namespaces disjoint by construction.
pub fn transcript_item_id(job_id: &str) -> String {
    format!("mac-{job_id}")
}

/// Map a QueueRequest onto the engine `JobInfo` the desktop queue would have
/// built had the user pasted the URL here. `id` carries the request so the
/// completion watcher can find it; `kind` is re-derived with the same
/// classifier the desktop `add_jobs` path uses; the media comes from the
/// engine's own mapping ([`crate::cloud_sync::plan_media`]).
pub fn job_for_request(request: &QueueRequestPayload) -> Result<JobInfo, String> {
    let kind: Kind = rightkit_media_fetch::detect::classify(&request.url).into();
    let media =
        crate::cloud_sync::plan_media(request.mode.into(), request.quality.as_deref())?.media;
    Ok(JobInfo {
        id: engine_job_id(&request.id),
        input: request.url.clone(),
        kind,
        stage: Stage::Queued,
        pct: 0,
        title: None,
        error: None,
        error_kind: None,
        needs_auth: None,
        media,
        attach_to: None,
        prepared: None,
    })
}

/// Human-readable per-stage text for the phone's `QUEUED ON MAC` row —
/// becomes `statusDetail` on the QueueRequest record.
pub fn status_detail(stage: Stage, pct: u8) -> String {
    let phase = match stage {
        Stage::Queued => "Queued on this Mac",
        Stage::Detecting => "Reading the link",
        Stage::Downloading => "Downloading",
        Stage::Fetched => "Downloaded — waiting to transcribe",
        Stage::Transcribing => "Transcribing",
        Stage::Writing => "Writing the transcript",
        Stage::Done => "Done",
        Stage::Error => "Failed",
        Stage::Cancelled => "Cancelled",
    };
    match stage {
        Stage::Downloading | Stage::Transcribing | Stage::Writing if pct > 0 => {
            format!("{phase} — {pct}%")
        }
        _ => phase.to_string(),
    }
}

/// Page `fetch_page` to exhaustion (`None` cursor = first page). The history
/// reads behind [`EngineBridge::history`] share this loop, so a short read can
/// never pass for the whole history.
pub fn all_history<F>(mut fetch_page: F) -> Result<Vec<HistoryRow>, String>
where
    F: FnMut(Option<String>) -> Result<HistoryPage, String>,
{
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = fetch_page(cursor.clone())?;
        rows.extend(page.rows);
        match page.next_cursor {
            Some(next) if !next.is_empty() => cursor = Some(next),
            _ => break,
        }
    }
    Ok(rows)
}
