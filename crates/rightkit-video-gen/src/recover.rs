//! Restart recovery and the request list: what was journaled, what the engine says of it, and
//! finishing the import and placement a stopped host left open.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_media_gen_client::{
    Commit, ImportRecord, JobCancel, JobRecord, Journal, MediaKind, Recovery, RequestEntry,
    RequestState,
};
use rightkit_video_project::place::{self, PlaceArgs, PlaceMode};
use rightkit_video_project::source::register_in_place;
use rightkit_video_project::{Access, MediaTools, Project};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::assemble::{assemble_requests, ASSEMBLE_JOB_PREFIX};
use crate::error::{Error, Result};
use crate::generate::generate_job;
use crate::generated::{place_generated, records_source};
use crate::host::{asset, clip_key, is_still, source_json, valid_id, Host};
use crate::regenerate::is_regeneration;

/// Journaled request and job states. Read-only; `live` adds a `job status` call per submitted
/// request.
pub fn jobs(host: &Host<'_>, dir: &Path, request_id: Option<&str>, live: bool) -> Result<Value> {
    let project = Project::open(dir, Access::Read)?;
    let dir = project.dir.clone();
    let journal = Journal::open(&dir).read()?;
    let engine = if live { (host.engine)().ok() } else { None };
    let orch = engine.map(|e| host.quiet(&dir, &e));
    let live_status = |e: &RequestEntry| -> Option<JobRecord> {
        let (orch, job) = (orch.as_ref()?, e.job_id.as_deref()?);
        orch.client().job_status(job).ok()
    };
    let rows: Vec<Value> = journal
        .requests
        .values()
        .filter(|e| request_id.is_none_or(|r| e.request_id == r))
        .map(|e| e.row(journal.imported(&e.request_id), live_status(e).as_ref()))
        .collect();
    Ok(json!({"jobs": rows, "dir": dir}))
}

/// The placement `generate` resolved at submit, journaled on the request.
#[derive(Debug, Deserialize)]
struct PlaceIntent {
    mode: String,
    #[serde(default)]
    still_s: Option<f64>,
    #[serde(default)]
    start_s: Option<f64>,
    #[serde(default)]
    end_s: Option<f64>,
    #[serde(default)]
    link_clip: Option<String>,
    #[serde(default)]
    duck_db: Option<f64>,
    #[serde(default)]
    gain_db: Option<f64>,
}

/// Places one recovered asset from its journaled intent, with the same arguments and clip id
/// `generate` uses.
fn place_recovered(
    host: &Host<'_>,
    project: &mut Project,
    tools: &MediaTools,
    rec: &ImportRecord,
    kind: MediaKind,
    intent: &Value,
) -> Result<Vec<Value>> {
    let intent: PlaceIntent = serde_json::from_value(intent.clone())
        .map_err(|e| Error::new("place_intent", e.to_string()))?;
    let d = host.defaults;
    Ok(place::place(
        project,
        tools,
        host.tracks,
        &asset(rec, kind),
        &PlaceArgs {
            mode: PlaceMode::parse(&intent.mode)?,
            clip_id: format!("gen-{}", clip_key(rec)),
            still_s: intent.still_s.unwrap_or(d.still_s),
            start_s: intent.start_s,
            end_s: intent.end_s,
            link_clip: intent.link_clip,
            duck_db: intent.duck_db.unwrap_or(d.duck_db),
            gain_db: intent.gain_db.unwrap_or(d.gain_db),
        },
        &Arc::new(AtomicBool::new(false)),
    )?)
}

/// The state a failed commit reports, and why.
type CommitFailure = (&'static str, Error);

/// Registers and places one recovered result: a generated source as its shots, anything else as
/// sources plus the journaled placement. Every step is skipped when already done.
fn commit_import(
    host: &Host<'_>,
    dir: &Path,
    tools: &MediaTools,
    entry: &RequestEntry,
    records: &[ImportRecord],
) -> std::result::Result<Value, CommitFailure> {
    let import_failed = |e: Error| ("import_failed", e);
    let generated = records_source(dir, records).map_err(import_failed)?;
    let Some(first) = records.first() else {
        return Ok(json!({"sources": [], "placed": []}));
    };
    let mut project = Project::open(dir, Access::Write).map_err(|e| import_failed(e.into()))?;
    if let Some(imported) = generated {
        let manifest = place_generated(&mut project, tools, host.tracks.video, &imported)
            .map_err(|e| ("place_failed", e))?;
        return Ok(json!({"sources": [], "placed": [], "manifest": manifest}));
    }
    let mut sources = Vec::new();
    for r in records {
        if is_still(r, r.kind.unwrap_or(MediaKind::Video)) {
            sources.push(json!({"asset_id": r.asset_id, "source": null}));
            continue;
        }
        let info = register_in_place(&mut project, tools, &r.media_rel, Some(&r.blake3))
            .map_err(|e| import_failed(e.into()))?
            .info;
        sources.push(json!({"asset_id": r.asset_id, "source": source_json(&info)}));
    }
    let placed = match &entry.place {
        Some(intent) => place_recovered(host, &mut project, tools, first, entry.kind, intent)
            .map_err(|e| ("place_failed", e))?,
        None => Vec::new(),
    };
    Ok(json!({"sources": sources, "placed": placed}))
}

/// Whether the generate or assemble that bought `request_id` is still running in this process:
/// it commits and acknowledges the result itself.
fn is_running(host: &Host<'_>, dir: &Path, request_id: &str) -> bool {
    host.jobs.get(&generate_job(request_id)).is_some()
        || host
            .jobs
            .list()
            .iter()
            .filter_map(|job| job.id.strip_prefix(ASSEMBLE_JOB_PREFIX))
            .any(|aid| assemble_requests(dir, aid).iter().any(|r| r == request_id))
}

/// Restart recovery for `request_id`, or every open request. Pending requests are looked up by
/// request id before anything is submitted; submitted requests are polled; finished results are
/// imported, registered and placed from the intent journaled at submit, and acknowledged only
/// after that commit. A refused request is asked again only with `retry_failed`. The result of a
/// command still running here is left to it, and a finished regeneration to
/// [`crate::regenerate()`].
pub fn recover(
    host: &Host<'_>,
    dir: &Path,
    request_id: Option<&str>,
    retry_failed: bool,
    dry_run: bool,
) -> Result<Value> {
    let project = Project::open(dir, Access::Read)?;
    let dir = project.dir.clone();
    drop(project);
    if dry_run {
        let journal = Journal::open(&dir).read()?;
        let open: Vec<Value> = journal
            .requests
            .values()
            .filter(|e| request_id.is_none_or(|r| e.request_id == r))
            .filter(|e| {
                e.state != RequestState::Failed
                    && (!journal.imported(&e.request_id) || journal.holds(&e.request_id))
            })
            .map(|e| e.row(false, None))
            .collect();
        return Ok(json!({"dry_run": true, "would": {
            "command": format!("{}.recover", host.engine_id), "open_requests": open}}));
    }
    let engine = (host.engine)()?;
    let tools = (host.tools)()?;
    let orch = host.orchestrator(&dir, &engine, &host.sink);
    let recovered = orch.recover_results(request_id, retry_failed, |entry, records| {
        if is_running(host, &dir, &entry.request_id) {
            return Ok(Commit::Deferred(json!("running")));
        }
        if is_regeneration(entry) {
            return Ok(Commit::Deferred(json!("ready")));
        }
        commit_import(host, &dir, &tools, entry, records).map(Commit::Done)
    })?;
    let id = host.engine_id;
    let error_row =
        |rid: &str, job_id: Option<&str>, state: &str, code: String, message: String| {
            let mut row = json!({"request_id": rid, "state": state,
            "error": {"code": code, "message": message}});
            if let Some(job_id) = job_id {
                row["job_id"] = json!(job_id);
            }
            row
        };
    let rows: Vec<Value> = recovered
        .into_iter()
        .map(|(rid, outcome)| match outcome {
            Recovery::Refused(e) => error_row(&rid, None, "failed", e.wire_code(id), e.to_string()),
            Recovery::StatusUnknown { job_id, error } => error_row(
                &rid,
                Some(&job_id),
                "unknown",
                "status_failed".into(),
                error.to_string(),
            ),
            Recovery::ImportFailed { job_id, error } => error_row(
                &rid,
                Some(&job_id),
                "import_failed",
                error.wire_code(id),
                error.to_string(),
            ),
            Recovery::CommitFailed {
                job_id,
                failure: (state, e),
            } => error_row(&rid, Some(&job_id), state, e.code(id), e.to_string()),
            Recovery::Ended(job) => json!({"request_id": rid, "job_id": job.job_id,
                "state": job.status, "error": job.error}),
            Recovery::Running(job) => json!({"request_id": rid, "job_id": job.job_id,
                "state": "running", "engine_status": job.status}),
            Recovery::Imported {
                job_id,
                assets,
                done,
            } => {
                let mut row = json!({"request_id": rid, "job_id": job_id, "state": "done",
                    "imported": assets});
                if let (Some(row), Value::Object(done)) = (row.as_object_mut(), done) {
                    row.extend(done);
                }
                row
            }
            Recovery::Deferred { job_id, done } => {
                json!({"request_id": rid, "job_id": job_id, "state": done})
            }
        })
        .collect();
    Ok(json!({"recovered": rows, "dir": dir}))
}

/// Stops the wait of a running generate in this process and, when the engine can, the engine's
/// job. `params`: `{request_id, dir?}`.
pub fn cancel_request(host: &Host<'_>, params: &Value) -> Result<Value> {
    let rid = params["request_id"]
        .as_str()
        .ok_or_else(|| Error::bad("missing param: request_id"))?;
    if !valid_id(rid) {
        return Err(Error::bad("bad request_id"));
    }
    let local = host.jobs.cancel(&generate_job(rid));
    let mut engine_cancelled = Value::Null;
    let mut note: Option<String> = None;
    if let Some(dir) = params["dir"].as_str() {
        if let Ok(project) = Project::open(Path::new(dir), Access::Read) {
            let journal = Journal::open(&project.dir).read()?;
            if let Some(job_id) = journal.requests.get(rid).and_then(|e| e.job_id.as_deref()) {
                match (host.engine)() {
                    Ok(engine) => match host.quiet(&project.dir, &engine).cancel_job(job_id) {
                        JobCancel::Requested(status) => engine_cancelled = json!(status),
                        JobCancel::Unsupported => note = Some("engine lacks job.cancel".into()),
                        JobCancel::Failed(e) => note = Some(format!("engine cancel failed: {e}")),
                    },
                    Err(e) => note = Some(e.to_string()),
                }
            } else {
                note = Some(format!("request has no {} job yet", host.engine_name));
            }
        }
    }
    Ok(json!({"request_id": rid, "local_cancelled": local,
        "engine_status": engine_cancelled, "note": note}))
}
