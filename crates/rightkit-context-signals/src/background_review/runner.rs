use super::*;
use crate::adapt_service::AdaptFirstPartySemanticReviewProvider;
use crate::background_review_input::{
    durable_reviewed_through_seq, input_path as background_review_input_path,
    BackgroundReviewInputSnapshotV1,
};
use crate::{MemDb, MemoryStore};
use rightkit_memory_core::ProvenanceRef;
use rightkit_memory_store::{AbsorbedStore, SessionEvent as StoreSessionEvent};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Handle to the running scheduler thread; dropping it stops the thread.
pub struct BackgroundReviewRunner {
    stop: Arc<AtomicBool>,
    /// Closed by a drain (through the lifecycle) or by `Drop`, cutting the tick wait short.
    wake: crate::wake::Wake,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl BackgroundReviewRunner {
    pub fn start(root: PathBuf, control: crate::service::LifecycleControl) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let wake = control.new_wake();
        let thread_wake = wake.clone();
        let thread = std::thread::Builder::new()
            .name("membrane-background-review".into())
            .spawn(move || run_loop(&root, &control, &thread_stop, &thread_wake))
            .map_err(|error| format!("start background review: {error}"))?;
        Ok(Self {
            stop,
            wake,
            thread: Some(thread),
        })
    }
}

impl Drop for BackgroundReviewRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake.close();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                stderr_line!("membrane background review runner panicked");
            }
        }
    }
}

fn run_loop(
    root: &PathBuf,
    control: &crate::service::LifecycleControl,
    stop: &AtomicBool,
    wake: &crate::wake::Wake,
) {
    let scheduler = BackgroundReviewScheduler::from_workspace_root(root, now_unix_ms());
    let sink = JsonlBackgroundReviewObservationSink::from_workspace_root(root);
    let mut executor = ReviewExecutor::new(root);
    let now = now_unix_ms();
    scheduler.set_hub_active(true, now);
    scheduler.observe_idle(now);
    executor.tick(root, &scheduler, control, now);
    executor.tick_daily_cortex_dream(root, &scheduler, control, now);
    emit_background_observations(&scheduler, &sink);
    let mut last_tick = now;
    while !stop.load(Ordering::Acquire) && !control.shutdown_requested() {
        // Block until the next tick is due; a drain, an authority change or `Drop`
        // wakes the wait at once, so stop stays prompt without 100 ms slices.
        let due_in = (BACKGROUND_REVIEW_TICK.as_millis() as u64)
            .saturating_sub(now_unix_ms().saturating_sub(last_tick));
        wake.wait(Duration::from_millis(due_in.max(1)));
        let now = now_unix_ms();
        if now.saturating_sub(last_tick) < BACKGROUND_REVIEW_TICK.as_millis() as u64 {
            continue;
        }
        if control.background_authority_open() {
            executor.tick(root, &scheduler, control, now);
            executor.tick_daily_cortex_dream(root, &scheduler, control, now);
        } else {
            scheduler.set_hub_active(false, now);
        }
        emit_background_observations(&scheduler, &sink);
        last_tick = now;
    }
    let now = now_unix_ms();
    scheduler.set_hub_active(false, now);
    scheduler.observe_idle(now);
    emit_background_observations(&scheduler, &sink);
}

const CORTEX_DB_RELATIVE_PATH: &str = "tools/.cache/memory/cortex-engine.db";
const BACKGROUND_REVIEW_TICK: Duration = Duration::from_millis(250);
const BACKGROUND_REVIEW_OBSERVATION_PREFIX: &str = "membrane-background-review ";

/// MEM-061: deterministic read-only corpus-health cadence. Long enough that
/// the maintenance kind can never starve review kinds through the shared
/// activity/min-elapsed gates; a deferred tick is an observed scheduler
/// decision, not a retry storm.
const CORPUS_HEALTH_INTERVAL_MS: u64 = 900_000;
const REVIEW_PROVIDER_ROUTE: &str = "adapt-first-party";
const REVIEW_PROMPT_VERSION: &str = "1";

struct ReviewExecutor {
    /// In-process deterministic first-party analyzer: a default deployment still
    /// produces governed proposals instead of silently doing nothing.
    provider: Box<dyn BackgroundSemanticReviewProvider>,
    cursor_store: BackgroundReviewCursorStore,
    proposal_sink: JsonlBackgroundReviewProposalAdmission,
    last_corpus_health_unix_ms: u64,
    last_dream_attempt_unix_ms: u64,
}

impl ReviewExecutor {
    fn new(root: &PathBuf) -> Self {
        Self {
            provider: Box::new(AdaptFirstPartySemanticReviewProvider::new()),
            cursor_store: BackgroundReviewCursorStore::default(),
            proposal_sink: JsonlBackgroundReviewProposalAdmission::from_workspace_root(root),
            last_corpus_health_unix_ms: 0,
            last_dream_attempt_unix_ms: 0,
        }
    }

    fn input_path(root: &Path) -> PathBuf {
        background_review_input_path(root)
    }

    fn tick(
        &mut self,
        root: &Path,
        scheduler: &BackgroundReviewScheduler,
        control: &crate::service::LifecycleControl,
        now: u64,
    ) {
        // The maintenance kind ticks on its own cadence regardless of whether
        // a review snapshot is pending; single-flight is per-kind so both can
        // be admitted under one scheduler.
        self.tick_corpus_health(root, scheduler, control, now);
        let provider = self.provider.as_ref();
        let input_path = Self::input_path(root);
        let snapshot = match fs::read_to_string(&input_path)
            .ok()
            .and_then(|value| serde_json::from_str::<BackgroundReviewInputSnapshotV1>(&value).ok())
        {
            Some(snapshot) => snapshot,
            None => {
                scheduler.observe_deferred(BackgroundReviewReasonV1::CursorInputUnavailable, now);
                return;
            }
        };
        if snapshot.schema_version != 1
            || snapshot.activity.validate().is_err()
            || snapshot.foreground_memory_state.validate().is_err()
        {
            scheduler.observe_deferred(BackgroundReviewReasonV1::InvalidJob, now);
            return;
        }
        // Corpus-health jobs are resident-scheduled on their own cadence; a
        // snapshot claiming that kind is not semantic-review input and must
        // never reach the semantic executor.
        if snapshot.job_kind
            == rightkit_context_protocol::background_review::BackgroundReviewJobKindV1::CorpusHealthMaintenance
        {
            scheduler.observe_deferred(BackgroundReviewReasonV1::InvalidJob, now);
            return;
        }
        // A request whose execution window already lapsed is withdrawn work,
        // not an admission: starting it would reserve token budget and burn a
        // retry attempt on a provider call that can only refuse as TimeGate.
        // Its stale activity signal is deliberately not credited either.
        if snapshot.deadline_unix_ms <= now {
            scheduler.observe_deferred(BackgroundReviewReasonV1::TimeGate, now);
            return;
        }
        let production = BackgroundReviewProducer::new(scheduler).admit(
            &snapshot.activity,
            snapshot.job_kind,
            now,
        );
        let super::BackgroundReviewProduction::Started { job, .. } = production else {
            return;
        };
        // Drain or parent-close on the control thread can revoke background
        // authority while this tick is mid-flight. Re-check before touching
        // cursor input or the provider so a revoked job ends as a HubInactive
        // cancellation rather than executing under a drained permit.
        if !control.background_authority_open() {
            scheduler.set_hub_active(false, now);
            return;
        }
        let input = match load_background_semantic_input(root, &self.cursor_store, &snapshot) {
            Ok(input) => input,
            Err(reason) => {
                let _ = scheduler.finish_with_completion(
                    &job.job_id,
                    BackgroundReviewCompletion::FailedWithReason(reason),
                    now,
                );
                return;
            }
        };
        // The request may have lapsed while cursor input loaded; cancel the
        // admitted job instead of handing a dead request to the provider.
        if snapshot.deadline_unix_ms <= now {
            scheduler.cancel(&job.job_id, now);
            return;
        }
        let (protected, read) = match MemDb::open_read_only(root.join(CORTEX_DB_RELATIVE_PATH))
            .map_err(|error| error.to_string())
            .and_then(|db| protected_memory_ids(&db))
        {
            Ok(loaded) => loaded,
            Err(_) => {
                let _ = scheduler.finish_with_completion(
                    &job.job_id,
                    BackgroundReviewCompletion::FailedWithReason(
                        BackgroundReviewReasonV1::CursorInputUnavailable,
                    ),
                    now,
                );
                return;
            }
        };
        let guarded = GuardedProposalAdmission::new(
            &self.proposal_sink,
            protected,
            read,
            review_breaker_percent(),
            review_route_id(REVIEW_PROVIDER_ROUTE, REVIEW_PROMPT_VERSION),
            ReviewRouteLedger::new(self.proposal_sink.path()),
        );
        let _execution = execute_background_semantic_review(
            crate::background_review::ExecuteBackgroundSemanticReviewArgs {
                scheduler,
                job: &job,
                input: &input,
                provider,
                proposal_sink: Some(&guarded),
                cursor_store: &self.cursor_store,
                deadline_unix_ms: snapshot.deadline_unix_ms,
                observed_at_unix_ms: now,
            },
        );
        for refusal in guarded.refusals() {
            stderr_line!(
                "{BACKGROUND_REVIEW_OBSERVATION_PREFIX}{} {refusal:?}",
                refusal.code()
            );
        }
    }

    /// MEM-061/062: deterministic read-only corpus-health maintenance, the
    /// committed second live consumer proving the scheduler is generic over
    /// job kinds rather than review-specific. Admitted through the same
    /// single-flight/authority gates; its interval reservation prevents a
    /// deferred decision from becoming a retry storm, and the same drain,
    /// parent-close, and mid-tick revocation paths cancel it.
    fn tick_corpus_health(
        &mut self,
        root: &Path,
        scheduler: &BackgroundReviewScheduler,
        control: &crate::service::LifecycleControl,
        now: u64,
    ) {
        if now.saturating_sub(self.last_corpus_health_unix_ms) < CORPUS_HEALTH_INTERVAL_MS {
            return;
        }
        self.last_corpus_health_unix_ms = now;
        if !control.background_authority_open() {
            return;
        }
        // Interval bucket makes the job id deterministic and unique per run;
        // replaying an already-completed id is refused by the terminal-id
        // gate, so identity and dedup stay honest.
        let job = rightkit_context_protocol::background_review::BackgroundReviewJobV1 {
            schema_version:
                rightkit_context_protocol::background_review::BackgroundReviewJobV1::SCHEMA_VERSION,
            job_id: format!("corpus-health-{}", now / CORPUS_HEALTH_INTERVAL_MS),
            kind: rightkit_context_protocol::background_review::BackgroundReviewJobKindV1::CorpusHealthMaintenance,
            turn_id: "corpus-health".to_owned(),
            input_tokens: 0,
            requested_at_unix_ms: now,
        };
        let super::BackgroundReviewDecision::Started { .. } = scheduler.start(job.clone(), now)
        else {
            return;
        };
        // Authority may drain between admission and execution; a revoked job
        // must end as a HubInactive cancellation, never run under a dead
        // permit.
        if !control.background_authority_open() {
            scheduler.set_hub_active(false, now);
            return;
        }
        let completion = match run_corpus_health_check(root) {
            Ok(()) => BackgroundReviewCompletion::Completed,
            Err(reason) => BackgroundReviewCompletion::FailedWithReason(reason),
        };
        let _ = scheduler.finish_with_completion(&job.job_id, completion, now);
    }

    /// Run Cortex's deterministic durable-memory consolidation once per UTC
    /// day through the same scheduler and lifecycle gates as other background
    /// work. A durable day marker prevents a resident restart from repeating a
    /// completed dream; failures remain retryable after a bounded delay.
    fn tick_daily_cortex_dream(
        &mut self,
        root: &Path,
        scheduler: &BackgroundReviewScheduler,
        control: &crate::service::LifecycleControl,
        now: u64,
    ) {
        if !control.background_authority_open()
            || now.saturating_sub(self.last_dream_attempt_unix_ms) < 60_000
        {
            return;
        }
        let today = utc_date(now);
        let marker = root.join(".membrane/cortex-dream-last-date");
        if fs::read_to_string(&marker)
            .ok()
            .is_some_and(|value| value.trim() == today)
        {
            return;
        }
        self.last_dream_attempt_unix_ms = now;
        let job = rightkit_context_protocol::background_review::BackgroundReviewJobV1 {
            schema_version:
                rightkit_context_protocol::background_review::BackgroundReviewJobV1::SCHEMA_VERSION,
            job_id: format!("cortex-dream-{today}"),
            kind:
                rightkit_context_protocol::background_review::BackgroundReviewJobKindV1::CortexSemanticDream,
            turn_id: format!("daily-{today}"),
            input_tokens: 0,
            requested_at_unix_ms: now,
        };
        let super::BackgroundReviewDecision::Started { .. } = scheduler.start(job.clone(), now)
        else {
            return;
        };
        if !control.background_authority_open() {
            scheduler.set_hub_active(false, now);
            return;
        }
        let database_path = crate::qa_env::cortex_db()
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .unwrap_or_else(|| root.join(CORTEX_DB_RELATIVE_PATH));
        let result = MemDb::open(&database_path)
            .map_err(|error| error.to_string())
            .and_then(MemoryStore::try_open)
            .and_then(|store| store.dream_now(&today));
        match result {
            Ok(status) => {
                if let Some(parent) = marker.parent() {
                    fs::create_dir_all(parent).unwrap_or_default();
                }
                let persisted = fs::OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&marker)
                    .and_then(|mut file| {
                        file.write_all(today.as_bytes())?;
                        file.sync_data()
                    });
                if let Err(error) = persisted {
                    stderr_line!("membrane cortex-dream date marker failed: {error}");
                    let _ = scheduler.finish_with_completion(
                        &job.job_id,
                        BackgroundReviewCompletion::Failed,
                        now,
                    );
                    return;
                }
                stderr_line!(
                    "membrane cortex-dream completed date={today} consolidated={}",
                    status.consolidated_count
                );
                let _ = scheduler.finish_with_completion(
                    &job.job_id,
                    BackgroundReviewCompletion::Completed,
                    now,
                );
            }
            Err(error) => {
                stderr_line!("membrane cortex-dream failed date={today}: {error}");
                let _ = scheduler.finish_with_completion(
                    &job.job_id,
                    BackgroundReviewCompletion::Failed,
                    now,
                );
            }
        }
    }
}

fn utc_date(unix_ms: u64) -> String {
    let days = (unix_ms / 86_400_000) as i64;
    let (year, month, day) = rightkit_time::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Read-only corpus probe behind the CorpusHealthMaintenance kind: open the
/// store without migrations or outbox effects, require rightkit-db's open-time
/// `quick_check` to pass. Any miss is a typed failure on the job receipt, never a
/// fabricated pass and never a write.
fn run_corpus_health_check(root: &Path) -> Result<(), BackgroundReviewReasonV1> {
    let database_path = crate::qa_env::cortex_db()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(|| root.join(CORTEX_DB_RELATIVE_PATH));
    if !database_path.is_file() {
        return Err(BackgroundReviewReasonV1::CursorInputUnavailable);
    }
    rightkit_db::DbOptions {
        integrity: rightkit_db::IntegrityCheck::Quick,
        ..rightkit_db::DbOptions::new(&database_path)
    }
    .open_read_only()
    .map(|_| ())
    .map_err(|_| BackgroundReviewReasonV1::Failed)
}

fn load_background_semantic_input(
    root: &Path,
    cursor_store: &BackgroundReviewCursorStore,
    snapshot: &BackgroundReviewInputSnapshotV1,
) -> Result<BackgroundSemanticReviewInputV1, BackgroundReviewReasonV1> {
    let session_id = &snapshot.activity.session_id;
    // The resident publishes the database it actually opened; the
    // workspace-relative default is only a fallback for a root-shaped install.
    let database_path = crate::qa_env::cortex_db()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(|| root.join(CORTEX_DB_RELATIVE_PATH));
    if !database_path.is_file() {
        return Err(BackgroundReviewReasonV1::CursorInputUnavailable);
    }
    let db = MemDb::open(&database_path)
        .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
    // Crash safety across resident restarts: the in-memory review cursor starts
    // empty, so seed it once from what Cortex durably knows it already
    // reviewed. `set_initial` never moves a cursor this process already owns.
    if let Some(reviewed_through) = durable_reviewed_through_seq(&db, session_id) {
        cursor_store.set_initial(rightkit_memory_core::EventCursor {
            session_id: session_id.clone(),
            last_seq: reviewed_through,
        })?;
    }
    let cursor = cursor_store.get(session_id)?;
    let store =
        AbsorbedStore::new(db).map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
    let high_water = store
        .cursor(session_id)
        .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
    let end_seq = high_water
        .last_seq
        .min(cursor.last_seq.saturating_add(256))
        .saturating_add(1);
    let stored_events = if end_seq > cursor.last_seq.saturating_add(1) {
        store
            .events_range(session_id, cursor.last_seq.saturating_add(1), end_seq)
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?
    } else {
        Vec::new()
    };
    // The baseline is read-only context from before the background cursor.
    // Bound it so selection remains deterministic and cannot turn a review
    // tick into an unbounded historical read.
    let baseline_start = cursor.last_seq.saturating_sub(256).saturating_add(1);
    let reviewed_baseline = if cursor.last_seq >= baseline_start {
        store
            .events_range(
                session_id,
                baseline_start,
                cursor.last_seq.saturating_add(1),
            )
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?
    } else {
        Vec::new()
    };
    let events = stored_events
        .into_iter()
        .map(store_event_to_core)
        .collect::<Vec<_>>();
    let reviewed_baseline = reviewed_baseline
        .into_iter()
        .map(store_event_to_core)
        .collect::<Vec<_>>();
    Ok(BackgroundSemanticReviewInputV1 {
        task_id: snapshot.task_id.clone(),
        cursor,
        events,
        reviewed_baseline,
        foreground_memory_state: match &snapshot.foreground_memory_state {
            BackgroundReviewForegroundMemoryStateV1::Unavailable => {
                rightkit_memory_core::review::ForegroundMemoryStateV1::Unavailable
            }
            BackgroundReviewForegroundMemoryStateV1::AvailableNoEmission => {
                rightkit_memory_core::review::ForegroundMemoryStateV1::AvailableNoEmission
            }
            BackgroundReviewForegroundMemoryStateV1::AvailableEmission { range } => {
                rightkit_memory_core::review::ForegroundMemoryStateV1::AvailableEmission(
                    rightkit_memory_core::review::ForegroundMemoryEmissionV1 {
                        emission_id: format!(
                            "background-signal-{}-{}",
                            range.start_seq, range.end_seq
                        ),
                        session_id: session_id.clone(),
                        start_seq: range.start_seq,
                        end_seq: range.end_seq,
                    },
                )
            }
        },
    })
}

fn store_event_to_core(event: StoreSessionEvent) -> SessionEvent {
    SessionEvent {
        schema_version: event.schema_version,
        session_id: event.session_id,
        seq: event.seq,
        event_id: event.event_id,
        event_type: event.event_type,
        payload: event.payload,
        scope_id: event.scope_id,
        authority: event.authority,
        influence_class: event.influence_class,
        lifecycle: event.lifecycle,
        retention: event.retention,
        provenance: event
            .provenance
            .into_iter()
            .map(|item| ProvenanceRef {
                source: item.source,
                source_event_ids: item.source_event_ids,
                producer: item.producer,
            })
            .collect(),
        occurred_at_ms: event.occurred_at_ms,
        recorded_at_ms: event.recorded_at_ms,
        content_hash: event.content_hash,
    }
}

fn emit_background_observations(
    scheduler: &BackgroundReviewScheduler,
    sink: &JsonlBackgroundReviewObservationSink,
) {
    // A persistent sink failure repeats on every tick. Reporting it each time
    // buried the log in thousands of identical lines that said nothing about
    // the cause; report the reason, and only when it changes.
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    match scheduler.persist_observations(sink) {
        Ok(_) => {
            if let Ok(mut last) = LAST.lock() {
                *last = None;
            }
        }
        Err(error) => {
            let reason = format!("{error}");
            let repeated = LAST
                .lock()
                .map(|mut last| {
                    let same = last.as_deref() == Some(reason.as_str());
                    if !same {
                        *last = Some(reason.clone());
                    }
                    same
                })
                .unwrap_or(false);
            if !repeated {
                stderr_line!(
                    "{BACKGROUND_REVIEW_OBSERVATION_PREFIX}sink_unavailable {} ({})",
                    reason,
                    sink.path().display()
                );
            }
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
