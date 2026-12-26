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
/// Pause between snapshot attempts while the engine is down.
const RESYNC_RETRY: Duration = Duration::from_millis(500);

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
/// If `snapshot` fails the resync stays pending and is retried after `resync_retry`.
fn forward_loop<S, P, C>(
    mut events: Receiver<EngineEvent>,
    mut lifecycle: Receiver<EngineLifecycleEvent>,
    mut send: S,
    mut snapshot: P,
    mut keep_going: C,
    poll_interval: Duration,
    resync_retry: Duration,
) where
    S: FnMut(StreamEvent) -> bool,
    P: FnMut() -> Option<SubscribeSnapshot>,
    C: FnMut() -> bool,
{
    let mut coalescer = JobCoalescer::default();
    let mut last_flush = Instant::now();
    let mut resync_pending = false;
    let mut next_resync_attempt = Instant::now();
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
        if resync_pending && !closed && Instant::now() >= next_resync_attempt {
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
                None => {
                    next_resync_attempt = Instant::now() + resync_retry;
                    eprintln!(
                        "[{}] engine stream resync snapshot failed; retrying",
                        crate::shell_config::config().log_family
                    );
                }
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
                RESYNC_RETRY,
            )
        })
        .map_err(|e| format!("spawn engine stream: {e}"))?;
    crate::commands::run_blocking(&queue, move |queue| -> Result<SubscribeSnapshot, String> {
        let engine_state = queue.supervisor().lifecycle_state();
        Ok(SubscribeSnapshot {
            jobs: queue.snapshot()?,
            engine_state,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, stage: Stage, pct: u8) -> JobEvent {
        JobEvent {
            id: id.to_string(),
            stage,
            pct,
            msg: None,
            error: None,
            error_kind: None,
            needs_auth: None,
        }
    }

    #[test]
    fn same_stage_progress_collapses_to_the_latest() {
        let mut c = JobCoalescer::default();
        // First event of a job is a stage change: sent at once.
        assert!(c.push(event("a", Stage::Downloading, 1)).is_some());
        assert!(c.push(event("a", Stage::Downloading, 2)).is_none());
        assert!(c.push(event("a", Stage::Downloading, 3)).is_none());
        let flushed = c.flush();
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].pct, 3);
        assert!(c.flush().is_empty());
    }

    #[test]
    fn stage_change_is_sent_at_once_and_drops_held_progress() {
        let mut c = JobCoalescer::default();
        c.push(event("a", Stage::Downloading, 10));
        assert!(c.push(event("a", Stage::Downloading, 50)).is_none());
        let sent = c
            .push(event("a", Stage::Transcribing, 0))
            .expect("stage change");
        assert_eq!(sent.stage, Stage::Transcribing);
        assert!(
            c.flush().is_empty(),
            "older progress must not follow the newer stage"
        );
    }

    #[test]
    fn terminal_and_error_events_are_never_held() {
        let mut c = JobCoalescer::default();
        c.push(event("a", Stage::Downloading, 10));
        assert!(c.push(event("a", Stage::Downloading, 90)).is_none());
        let done = c.push(event("a", Stage::Done, 100)).expect("terminal");
        assert_eq!(done.stage, Stage::Done);
        assert!(c.flush().is_empty());
        let mut failing = event("b", Stage::Downloading, 5);
        c.push(failing.clone());
        failing.pct = 6;
        failing.error = Some("boom".into());
        assert!(c.push(failing).is_some());
    }

    #[test]
    fn jobs_coalesce_independently_and_a_rerun_is_urgent_again() {
        let mut c = JobCoalescer::default();
        c.push(event("a", Stage::Downloading, 1));
        c.push(event("b", Stage::Downloading, 1));
        c.push(event("a", Stage::Downloading, 2));
        c.push(event("b", Stage::Downloading, 2));
        let mut flushed = c.flush();
        flushed.sort_by(|x, y| x.id.cmp(&y.id));
        assert_eq!(
            flushed.iter().map(|e| e.pct).collect::<Vec<_>>(),
            vec![2, 2]
        );
        // After a terminal stage the same id starts over as a stage change.
        c.push(event("a", Stage::Done, 100));
        assert!(c.push(event("a", Stage::Downloading, 1)).is_some());
    }

    #[test]
    fn lagged_receiver_triggers_a_resync_snapshot() {
        crate::test_support::install_for_tests();
        let (tx, rx) = tokio::sync::broadcast::channel::<EngineEvent>(2);
        let (life_tx, life_rx) = tokio::sync::broadcast::channel::<EngineLifecycleEvent>(2);
        // Five events into a two-slot channel: the receiver is guaranteed to lag.
        for pct in 0..5u8 {
            tx.send(EngineEvent::JobUpdate(event("a", Stage::Downloading, pct)))
                .expect("receiver alive");
        }
        let sent = std::cell::RefCell::new(Vec::<StreamEvent>::new());
        let snapshots = std::cell::Cell::new(0u32);
        let passes = std::cell::Cell::new(0u32);
        forward_loop(
            rx,
            life_rx,
            |e| {
                sent.borrow_mut().push(e);
                true
            },
            || {
                snapshots.set(snapshots.get() + 1);
                Some(SubscribeSnapshot {
                    jobs: Vec::new(),
                    engine_state: EngineLifecycleState::Down,
                })
            },
            || {
                passes.set(passes.get() + 1);
                passes.get() <= 2
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        drop((tx, life_tx));
        assert_eq!(snapshots.get(), 1, "exactly one snapshot per lag");
        let sent = sent.into_inner();
        let resyncs = sent
            .iter()
            .filter(|e| matches!(e, StreamEvent::Resync(_)))
            .count();
        assert_eq!(
            resyncs, 1,
            "a lag must produce one resync snapshot: {sent:?}"
        );
    }

    #[test]
    fn failed_resync_snapshot_is_retried_not_sent_empty() {
        crate::test_support::install_for_tests();
        let (tx, rx) = tokio::sync::broadcast::channel::<EngineEvent>(1);
        let (life_tx, life_rx) = tokio::sync::broadcast::channel::<EngineLifecycleEvent>(1);
        for pct in 0..3u8 {
            tx.send(EngineEvent::JobUpdate(event("a", Stage::Downloading, pct)))
                .expect("receiver alive");
        }
        let sent = std::cell::RefCell::new(Vec::<StreamEvent>::new());
        let attempts = std::cell::Cell::new(0u32);
        let passes = std::cell::Cell::new(0u32);
        forward_loop(
            rx,
            life_rx,
            |e| {
                sent.borrow_mut().push(e);
                true
            },
            || {
                attempts.set(attempts.get() + 1);
                if attempts.get() == 1 {
                    None
                } else {
                    Some(SubscribeSnapshot {
                        jobs: Vec::new(),
                        engine_state: EngineLifecycleState::Down,
                    })
                }
            },
            || {
                passes.set(passes.get() + 1);
                passes.get() <= 3
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        drop((tx, life_tx));
        assert_eq!(attempts.get(), 2);
        let sent = sent.into_inner();
        assert_eq!(
            sent.iter()
                .filter(|e| matches!(e, StreamEvent::Resync(_)))
                .count(),
            1
        );
    }

    #[test]
    fn a_down_engine_is_not_asked_for_a_snapshot_on_every_pass() {
        crate::test_support::install_for_tests();
        let (tx, rx) = tokio::sync::broadcast::channel::<EngineEvent>(1);
        let (life_tx, life_rx) = tokio::sync::broadcast::channel::<EngineLifecycleEvent>(1);
        for pct in 0..3u8 {
            tx.send(EngineEvent::JobUpdate(event("a", Stage::Downloading, pct)))
                .expect("receiver alive");
        }
        let attempts = std::cell::Cell::new(0u32);
        let passes = std::cell::Cell::new(0u32);
        forward_loop(
            rx,
            life_rx,
            |_| true,
            || {
                attempts.set(attempts.get() + 1);
                None
            },
            || {
                passes.set(passes.get() + 1);
                passes.get() <= 50
            },
            Duration::ZERO,
            Duration::from_secs(3600),
        );
        drop((tx, life_tx));
        assert_eq!(
            attempts.get(),
            1,
            "a failed snapshot waits before the next try"
        );
    }
}
