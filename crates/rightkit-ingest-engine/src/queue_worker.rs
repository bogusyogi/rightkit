use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use rightkit_ingest_protocol::{JobInfo, Stage};
use rightkit_job_queue::pool::{PoolConfig, Staged, StagedHandler, StagedPool};
use rightkit_job_queue::{
    AttemptPolicy, HandlerOutcome, Job, JobControl, JobError, JobLocks, JobResult, RunOutcome,
};
use serde_json::Value;

use super::queue_jobs::{delete_scratch, lock, JobSink, Run, Shared};
use crate::event_sink::{emit, EmitOpts};
use crate::extraction::{
    install_persist_gate, process_compute, process_fetch, ComputeWork, ExtractionError, FetchStage,
};

/// Prepared jobs waiting on the single compute lane (WS-3 bounded buffering).
/// Fetch threads park on the hand-off when this fills, so a Pro batch can't
/// materialize unbounded scratch on disk. Matches `concurrent_downloads` on
/// Pro; Free's 1 never sees backpressure beyond the in-flight job.
const COMPUTE_BUFFER: usize = 3;

/// The two stages of a job. `prepare` is the network half and runs on a pool
/// thread (Free 1 at a time, Pro 3, re-read per admission); `compute` runs on
/// the pool's single lane thread. The lane holds no speech engine: transcription
/// goes to HeardRight.
///
/// Both stages take the job's state and cancel flag from the registry
/// (`Shared`), never from the store, and end through `Shared::finish`.
struct QueueHandler {
    shared: Arc<Shared>,
}

impl StagedHandler for QueueHandler {
    type Prepared = (JobInfo, ComputeWork);
    type Lane = ();

    fn new_lane(&self) -> Self::Lane {}

    fn prepare(&self, job: &Job, _ctl: &JobControl) -> JobResult<Staged<Self::Prepared>> {
        let sh = &self.shared;
        let uuid = job.job_id.as_str();
        // The job's own cancel flag for its whole life: set by cancel and by
        // remove, shared by both stages and by the child processes.
        let Some(Run { mut info, cancel }) = sh.start_run(uuid)? else {
            // Removed before it started: nothing to run and no event.
            return Err(JobError::cancelled());
        };
        // Cancelled before the run started.
        if cancel.load(Ordering::SeqCst) {
            return sh
                .finish(uuid, Err(ExtractionError::cancelled()))
                .map(Staged::Handled);
        }

        // Recovery path: a Fetched job whose recorded artifact still validates
        // skips the fetch entirely and rejoins the compute lane.
        if info.stage == Stage::Fetched {
            if let Some(artifact) = info.prepared.clone() {
                if sh.artifact_valid(uuid, &artifact) {
                    sh.apply_progress(uuid, Stage::Fetched, 55);
                    return Ok(Staged::Compute((info, ComputeWork::Prepared(artifact))));
                }
                // Stale/mutated artifact: fall back to a full refetch.
                info.prepared = None;
                info.stage = Stage::Queued;
                sh.clear_prepared(uuid);
                sh.apply_progress(uuid, Stage::Queued, 0);
            }
        }

        let settings = lock(&sh.settings).clone();
        let auth = lock(&sh.auth).clone();
        let entitlements = lock(&sh.entitlements).clone();
        sh.emit_if_live(uuid, || {
            emit(
                &*sh.sink,
                &info.id,
                Stage::Detecting,
                1,
                Some(crate::text().jobs.stage_detecting),
                EmitOpts::default(),
            )
        });
        sh.apply_progress(uuid, Stage::Detecting, 1);

        let sink = JobSink::new(sh, uuid);
        // Panic containment (S-2026-10 incident): an uncontained panic in fetch
        // would only surface as the runner's generic failure; surface it as a
        // normal terminal error for the job.
        // Output writers refuse to persist once this token is set (job removed
        // or cancelled while fetching), as in the compute stage.
        let persist_gate = install_persist_gate(cancel.clone());
        let result = catch_unwind(AssertUnwindSafe(|| {
            process_fetch(&sink, &settings, &auth, &entitlements, &info, &cancel)
        }))
        .unwrap_or_else(|payload| {
            let msg = panic_payload_message(&payload);
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                job_id = %info.id,
                panic = %msg,
                "fetch stage panicked; marking job failed, queue continues"
            );
            Err(ExtractionError::other(
                crate::text().jobs.internal_error.replace("{error}", &msg),
            ))
        });

        drop(persist_gate);

        // Cancelled or removed while the fetch ran: release any artifact the
        // fetch just prepared (no job records it yet) and end the job.
        if cancel.load(Ordering::SeqCst) {
            if let Ok(FetchStage::Prepared(artifact)) = &result {
                delete_scratch(std::path::Path::new(&artifact.work_dir));
            }
            return sh
                .finish(uuid, Err(ExtractionError::cancelled()))
                .map(Staged::Handled);
        }

        match result {
            Err(err) => sh.finish(uuid, Err(err)).map(Staged::Handled),
            Ok(FetchStage::Terminal(kind)) => {
                if let Some(kind) = kind {
                    sh.apply_kind(uuid, &info.id, kind);
                }
                sh.finish(uuid, Ok(())).map(Staged::Handled)
            }
            Ok(FetchStage::Prepared(artifact)) => {
                // Record the artifact BEFORE the compute hand-off: the registry
                // owns it from here, and the stored row is the record a restart
                // validates against.
                // The checkpoint is best effort: a failed write stays owed and is
                // retried, and the work is handed off from memory.
                if !sh.record_prepared(uuid, &artifact) {
                    // Cancelled or removed since the fetch ended: nobody else
                    // owns the directory, and nothing is handed off.
                    delete_scratch(std::path::Path::new(&artifact.work_dir));
                    return sh
                        .finish(uuid, Err(ExtractionError::cancelled()))
                        .map(Staged::Handled);
                }
                sh.emit_if_live(uuid, || {
                    emit(
                        &*sh.sink,
                        &info.id,
                        Stage::Fetched,
                        55,
                        Some(crate::text().jobs.stage_fetched),
                        EmitOpts::default(),
                    )
                });
                info.stage = Stage::Fetched;
                info.prepared = Some(artifact.clone());
                Ok(Staged::Compute((info, ComputeWork::Prepared(artifact))))
            }
            Ok(FetchStage::Passthrough(kind)) => {
                if let Some(kind) = kind {
                    // The fallback decision already named the new kind:
                    // persist and announce it now.
                    sh.apply_kind(uuid, &info.id, kind);
                    info.kind = kind;
                }
                // Passthrough jobs also consume the single compute lane.
                Ok(Staged::Compute((info, ComputeWork::Whole)))
            }
        }
    }

    fn compute(
        &self,
        _lane: &mut Self::Lane,
        _job: &Job,
        _work: Self::Prepared,
        _ctl: &JobControl,
    ) -> JobResult<Value> {
        // Every outcome is settled through the registry (`compute_outcome`).
        Err(JobError::new(
            "pool_misuse",
            "the queue handler settles its own jobs; the pool must call compute_outcome",
        ))
    }

    fn compute_outcome(
        &self,
        _lane: &mut Self::Lane,
        job: &Job,
        work: Self::Prepared,
        _ctl: &JobControl,
    ) -> JobResult<HandlerOutcome> {
        let sh = &self.shared;
        let uuid = job.job_id.as_str();
        let (info, work) = work;
        let Some(Run { cancel, .. }) = sh.start_run(uuid)? else {
            // Removed while buffered: release the scratch the work item still
            // carries; no event.
            if let ComputeWork::Prepared(artifact) = &work {
                delete_scratch(std::path::Path::new(&artifact.work_dir));
            }
            return Err(JobError::cancelled());
        };
        // Cancelled while buffered: ends Cancelled without computing, and
        // releases the prepared scratch the job still owns.
        if cancel.load(Ordering::SeqCst) {
            return sh.finish(uuid, Err(ExtractionError::cancelled()));
        }
        let settings = lock(&sh.settings).clone();
        let auth = lock(&sh.auth).clone();
        let entitlements = lock(&sh.entitlements).clone();
        let sink = JobSink::new(sh, uuid);
        // Output writers refuse to persist once this token is set (job removed
        // or cancelled while computing).
        let persist_gate = install_persist_gate(cancel.clone());
        let result = catch_unwind(AssertUnwindSafe(|| {
            process_compute(&sink, &settings, &auth, &entitlements, &info, work, &cancel)
        }))
        .unwrap_or_else(|payload| {
            let msg = panic_payload_message(&payload);
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                job_id = %info.id,
                panic = %msg,
                "compute stage panicked; marking job failed, worker continues"
            );
            Err(ExtractionError::other(
                crate::text().jobs.internal_error.replace("{error}", &msg),
            ))
        });
        drop(persist_gate);
        if let Ok(Some(kind)) = &result {
            sh.apply_kind(uuid, &info.id, *kind);
        }
        sh.finish(uuid, result.map(|_| ()))
    }
}

/// Start the pool: admission limit re-read per admission, FIFO, and a bounded
/// hand-off to one compute lane. The runner counts no attempts (a job recovered
/// after a crash runs again) and emits no store events (the shell hears about
/// jobs through the engine event sink).
pub(super) fn start_pool(shared: &Arc<Shared>, locks: JobLocks) -> JobResult<StagedPool> {
    let entitlements = shared.entitlements.clone();
    let outcome = shared.clone();
    let cfg = PoolConfig::new(move || lock(&entitlements).concurrent_downloads.max(1) as usize)
        .handoff(COMPUTE_BUFFER);
    let cfg = cfg.on_outcome(Arc::new(move |id: &str, result: JobResult<RunOutcome>| {
        outcome.on_outcome(id, result)
    }));
    StagedPool::start(
        shared.store.clone(),
        locks,
        Arc::new(QueueHandler {
            shared: shared.clone(),
        }),
        cfg,
        |runner| {
            runner
                .with_gate(shared.gate.clone())
                .with_attempt_policy(AttemptPolicy::ByHandler)
                .with_implicit_events(false)
                // The runner never holds an outcome of its own: the registry
                // settles every job through `settle_terminal`, and a bare FAILED
                // held by the runner could outlive a cancel across a crash.
                .with_settle_later(false)
        },
    )
}

fn panic_payload_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        return (*s).to_string();
    }
    if let Some(s) = payload.downcast_ref::<String>() {
        return s.clone();
    }
    "non-string panic payload".to_string()
}
