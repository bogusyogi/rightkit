//! Restart recovery and the request list: what was journaled, what the engine says of it, and
//! finishing the import and placement a stopped host left open.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use rightkit_media_gen_client::{
    Commit, ImportRecord, JobCancel, JobRecord, Journal, MediaKind, Orchestrator, ProcessRunner,
    Recovery, RequestEntry, RequestState,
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

/// Intent mode of a request whose placement failed and was reported: the asset is kept and never
/// placed unasked.
const SPENT: &str = "spent";

pub(crate) fn spend_placement(orch: &Orchestrator<ProcessRunner>, request_id: &str) {
    // The placement's own failure is what the caller must see.
    let _ = orch.journal().update(|d| {
        if let Some(entry) = d.requests.get_mut(request_id) {
            entry.place = Some(json!({"mode": SPENT}));
        }
        Ok(())
    });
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
    let intent = entry.place.as_ref();
    let spent = intent.is_some_and(|p| p["mode"] == SPENT);
    let mut project = Project::open(dir, Access::Write).map_err(|e| import_failed(e.into()))?;
    if let Some(imported) = generated.filter(|_| !spent) {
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
    let placed = match intent.filter(|_| !spent) {
        Some(intent) => place_recovered(host, &mut project, tools, first, entry.kind, intent)
            .map_err(|e| ("place_failed", e))?,
        None => Vec::new(),
    };
    Ok(json!({"sources": sources, "placed": placed}))
}

/// Commits one recovered result. A placement that fails is reported once and not tried again.
fn commit_recovered(
    orch: &Orchestrator<ProcessRunner>,
    host: &Host<'_>,
    dir: &Path,
    tools: &MediaTools,
    entry: &RequestEntry,
    records: &[ImportRecord],
) -> std::result::Result<Value, CommitFailure> {
    // A finished regeneration nobody applied (stopped, or refused by its checks). Its files are
    // in the project, so it is acknowledged; regenerating the shot again uses this result without
    // another purchase.
    if is_regeneration(entry) {
        let held = orch
            .journal()
            .read()
            .map_err(|e| ("import_failed", Error::from(e)))?
            .holds(&entry.request_id);
        return Ok(if held {
            json!({"state": "import_failed", "error": {"code": "regeneration_not_applied",
                "message": "the regenerated shot was not applied; regenerate the shot again"}})
        } else {
            json!({})
        });
    }
    commit_import(host, dir, tools, entry, records).inspect_err(|(state, _)| {
        if *state == "place_failed" {
            spend_placement(orch, &entry.request_id);
        }
    })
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
/// command still running here is left to it. A finished regeneration that was not applied is
/// reported once and acknowledged.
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
        let retry: Vec<Value> = if retry_failed {
            journal
                .requests
                .values()
                .filter(|e| {
                    e.state == RequestState::Failed && request_id.is_none_or(|r| e.request_id == r)
                })
                .map(|e| e.row(false, None))
                .collect()
        } else {
            Vec::new()
        };
        return Ok(json!({"dry_run": true, "would": {
            "command": format!("{}.recover", host.engine_id),
            "open_requests": open,
            "retry_requests": retry,
        }}));
    }
    let engine = (host.engine)()?;
    let tools = (host.tools)()?;
    let orch = host.orchestrator(&dir, &engine, &host.sink);
    let recovered = orch.recover_results(request_id, retry_failed, |entry, records| {
        if is_running(host, &dir, &entry.request_id) {
            return Ok(Commit::Deferred(json!("running")));
        }
        commit_recovered(&orch, host, &dir, &tools, entry, records).map(Commit::Done)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Defaults, Sink};
    use rightkit_job_queue::InlineCancelRegistry;
    use rightkit_timeline::Fps;
    use rightkit_video_project::place::Tracks;
    use std::path::PathBuf;
    use std::time::Duration;

    // A placement retried on a later library open would splice B-roll nobody asked for then.
    #[test]
    fn a_failed_placement_is_not_tried_again() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        Project::init(&dir, None, Fps::new(30, 1).unwrap()).unwrap();
        let tools = MediaTools {
            ffmpeg: PathBuf::from("absent"),
            ffprobe: PathBuf::from("absent"),
        };
        let engine = || -> Result<PathBuf> { Ok(PathBuf::from("absent")) };
        let media = || -> Result<MediaTools> { Ok(tools.clone()) };
        let jobs = InlineCancelRegistry::new();
        let sink: Sink = Arc::new(|_| {});
        let host = Host {
            consumer: "host",
            engine_id: "engine",
            engine_name: "Engine",
            engine: &engine,
            tools: &media,
            tracks: Tracks {
                video: "V1",
                narration: "A1",
                music: "M1",
            },
            title_track: "T1",
            defaults: Defaults {
                still_s: 3.0,
                duck_db: 12.0,
                gain_db: 24.0,
                poll_ms: 10,
                wait_timeout: Duration::from_secs(1),
                max_shots: 1,
            },
            jobs: &jobs,
            sink,
        };
        let orch = host.quiet(&dir, Path::new("absent"));
        let entry = RequestEntry {
            request_id: "r".into(),
            kind: MediaKind::Image,
            provider: "p".into(),
            model: "m".into(),
            prompt: "x".into(),
            params: json!({}),
            state: RequestState::Submitted,
            job_id: Some("job-1".into()),
            error: None,
            created_at: 0,
            // B-roll with no start fails before any media is read.
            place: Some(json!({"mode": "broll"})),
        };
        orch.journal()
            .update(|d| {
                d.requests.insert("r".into(), entry.clone());
                Ok(())
            })
            .unwrap();
        let records = [ImportRecord {
            request_id: Some("r".into()),
            job_id: "job-1".into(),
            asset_id: "a".into(),
            media_path: dir.join("media/a.png"),
            media_rel: "media/a.png".into(),
            sha256: "0".repeat(64),
            blake3: "0".repeat(64),
            bytes: 1,
            kind: Some(MediaKind::Image),
            mime: "image/png".into(),
            media: Value::Null,
            needs_probe: false,
            provider: "p".into(),
            model: "m".into(),
            imported_at: 0,
            est_usd: None,
            actual_usd: None,
            acked: false,
        }];
        let (state, _) =
            commit_recovered(&orch, &host, &dir, &tools, &entry, &records).unwrap_err();
        assert_eq!(state, "place_failed");
        let next = orch.request("r").unwrap();
        let done = commit_recovered(&orch, &host, &dir, &tools, &next, &records).unwrap();
        assert_eq!(done["placed"], json!([]));
    }
}
