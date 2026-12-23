//! One subscription for the engine's live state (#178).
//!
//! The frontend used to register a `listen()` per event and then call
//! `get_jobs` separately. Any event emitted between the snapshot and the
//! listener registration was lost, which left cards stuck at an old percentage.
//! `subscribe` closes that gap: it attaches the engine receivers first, then takes
//! the snapshot, so every later event is already queued for the channel.
//!
//! Progress events are coalesced to about 10 Hz per job. A stage change, a
//! terminal stage, an error or an auth request is never held back.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rightkit_ingest_protocol::{
    EngineEvent, EngineRequest, JobEvent, JobInfo, JobKindEvent, Stage,
};
use tauri::ipc::Channel;
use tokio::sync::broadcast::error::TryRecvError;
use tokio::sync::broadcast::Receiver;

use crate::engine_supervisor::{EngineLifecycleEvent, EngineLifecycleState};
use crate::queue::Queue;

/// Longest a progress-only update waits before it is sent.
const FLUSH_INTERVAL: Duration = Duration::from_millis(100);
/// Sleep between polls of the engine receivers when nothing is queued.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Only the newest subscription forwards; an older one (a reloaded page) stops.
static CURRENT_SUBSCRIPTION: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum StreamEvent {
    JobUpdate(JobEvent),
    JobKind(JobKindEvent),
    EngineState(EngineLifecycleEvent),
    /// A receiver lagged and dropped events. `data` is a fresh full snapshot
    /// (same shape `subscribe` returns); the frontend replaces its state with it.
    Resync(SubscribeSnapshot),
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SubscribeSnapshot {
    pub jobs: Vec<JobInfo>,
    pub engine_state: EngineLifecycleState,
}

fn is_terminal(stage: Stage) -> bool {
    matches!(stage, Stage::Done | Stage::Error | Stage::Cancelled)
}

/// Collapses runs of same-stage progress updates for one job into the latest.
#[derive(Default)]
pub struct JobCoalescer {
    pending: HashMap<String, JobEvent>,
    stages: HashMap<String, Stage>,
}

impl JobCoalescer {
    /// Returns the event to send now, or `None` when it was held for `flush`.
    pub fn push(&mut self, event: JobEvent) -> Option<JobEvent> {
        let stage_changed = self.stages.get(&event.id) != Some(&event.stage);
        let urgent = stage_changed
            || is_terminal(event.stage)
            || event.error.is_some()
            || event.needs_auth.is_some();
        if is_terminal(event.stage) {
            self.stages.remove(&event.id);
        } else {
            self.stages.insert(event.id.clone(), event.stage);
        }
        if urgent {
            // The newer event supersedes whatever progress was waiting.
            self.pending.remove(&event.id);
            return Some(event);
        }
        self.pending.insert(event.id.clone(), event);
        None
    }

    /// The latest held update per job.
    pub fn flush(&mut self) -> Vec<JobEvent> {
        self.pending.drain().map(|(_, event)| event).collect()
    }
}

/// Pumps engine events to `send` until the stream is superseded, the sink
/// refuses an event (`send` returns false), or the engine channels close.
///
/// Broadcast receivers drop the oldest events when they fall behind
/// (`Lagged`). That loss used to be ignored. Now it triggers a resync:
/// 1. both receivers are re-attached at the current tail (`resubscribe`),
/// 2. only then `snapshot` is taken, so nothing falls between the two,
/// 3. held progress is discarded and a `Resync` carrying the snapshot is sent.
///
/// If `snapshot` fails the resync stays pending and is retried on the next pass.
fn forward_loop<S, P, C>(
    mut events: Receiver<EngineEvent>,
    mut lifecycle: Receiver<EngineLifecycleEvent>,
    mut send: S,
    mut snapshot: P,
    mut keep_going: C,
    poll_interval: Duration,
) where
    S: FnMut(StreamEvent) -> bool,
    P: FnMut() -> Option<SubscribeSnapshot>,
    C: FnMut() -> bool,
{
    let mut coalescer = JobCoalescer::default();
    let mut last_flush = Instant::now();
    let mut resync_pending = false;
    loop {
        if !keep_going() {
            return;
        }
        let mut idle = true;
        let mut closed = false;
        loop {
            match events.try_recv() {
                Ok(EngineEvent::JobUpdate(event)) => {
                    idle = false;
                    if let Some(now) = coalescer.push(event) {
                        if !send(StreamEvent::JobUpdate(now)) {
                            return;
                        }
                    }
                }
                Ok(EngineEvent::JobKind { id, job_kind }) => {
                    idle = false;
                    let event = JobKindEvent { id, kind: job_kind };
                    if !send(StreamEvent::JobKind(event)) {
                        return;
                    }
                }
                // Model-store events keep their own event; they are not job state.
                Ok(_) => idle = false,
                Err(TryRecvError::Lagged(_)) => {
                    idle = false;
                    resync_pending = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => {
                    closed = true;
                    break;
                }
            }
        }
        loop {
            match lifecycle.try_recv() {
                Ok(event) => {
                    idle = false;
                    if !send(StreamEvent::EngineState(event)) {
                        return;
                    }
                }
                Err(TryRecvError::Lagged(_)) => {
                    idle = false;
                    resync_pending = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => {
                    closed = true;
                    break;
                }
            }
        }
        if resync_pending && !closed {
            // Ordering matters: re-attach first, snapshot second. Anything emitted
            // after the snapshot is then queued on the fresh receivers; anything
            // before it is already inside the snapshot.
            events = events.resubscribe();
            lifecycle = lifecycle.resubscribe();
            match snapshot() {
                Some(full) => {
                    // The snapshot supersedes any progress held for coalescing.
                    coalescer = JobCoalescer::default();
                    resync_pending = false;
                    idle = false;
                    if !send(StreamEvent::Resync(full)) {
                        return;
                    }
                }
                None => eprintln!(
                    "[{}] engine stream resync snapshot failed; retrying",
                    crate::shell_config::config().log_family
                ),
            }
        }
        if closed || last_flush.elapsed() >= FLUSH_INTERVAL {
            for event in coalescer.flush() {
                if !send(StreamEvent::JobUpdate(event)) {
                    return;
                }
            }
            last_flush = Instant::now();
        }
        if closed {
            return;
        }
        if idle {
            std::thread::park_timeout(poll_interval);
        }
    }
}

/// Attach to the engine and return `{jobs, engine_state}`, then stream ordered
/// events over `on_event`. One IPC at boot instead of a snapshot plus several
/// listeners. Events that arrive during the snapshot are delivered after it;
/// if the stream ever falls behind, a `resync` event carries a fresh snapshot.
#[tauri::command]
pub async fn subscribe(
    on_event: Channel<StreamEvent>,
    queue: tauri::State<'_, Queue>,
) -> Result<SubscribeSnapshot, String> {
    let supervisor = queue.supervisor();
    // Order is load-bearing: (1) attach receivers, (2) start forwarding,
    // (3) take the snapshot. Anything emitted after (1) is queued for the
    // stream; anything before it is inside the snapshot from (3).
    let events = supervisor.subscribe();
    let lifecycle = supervisor.subscribe_lifecycle();
    let subscription = CURRENT_SUBSCRIPTION.fetch_add(1, Ordering::SeqCst) + 1;
    let resync_supervisor = supervisor.clone();
    std::thread::Builder::new()
        .name("ingest-engine-stream".into())
        .spawn(move || {
            forward_loop(
                events,
                lifecycle,
                move |event| on_event.send(event).is_ok(),
                move || {
                    // Lifecycle state first, jobs second: a state change racing
                    // the jobs call is still followed by its own event.
                    let engine_state = resync_supervisor.lifecycle_state();
                    match resync_supervisor.call::<Vec<JobInfo>>(EngineRequest::GetSnapshot) {
                        Ok(jobs) => Some(SubscribeSnapshot { jobs, engine_state }),
                        // Never send an empty list for a failed call: it would wipe the UI.
                        Err(_) => None,
                    }
                },
                move || CURRENT_SUBSCRIPTION.load(Ordering::SeqCst) == subscription,
                POLL_INTERVAL,
            )
        })
        .map_err(|e| format!("spawn engine stream: {e}"))?;
    crate::commands::run_blocking(&queue, move |queue| {
        let engine_state = queue.supervisor().lifecycle_state();
        Ok(SubscribeSnapshot {
            jobs: queue.snapshot(),
            engine_state,
        })
    })
    .await
}
