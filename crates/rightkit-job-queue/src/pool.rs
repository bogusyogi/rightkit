//! A staged worker pool over [`Runner`]: parallel, admission-limited *prepare* work feeding
//! one thread-affine *compute* lane through a bounded hand-off.
//!
//! # Threading model
//!
//! - One dispatcher thread admits queued job ids in FIFO order while fewer than `limit()`
//!   jobs hold an admission slot. The limit closure is called on every admission attempt, so
//!   a raised limit is seen within one 50 ms re-check.
//! - Each admitted job runs `Runner::run` on its own thread (lock, fencing and lifecycle are
//!   the runner's). The adapter calls `prepare`, waits for its FIFO turn, then pushes the work
//!   into a `sync_channel(handoff)`. A full buffer blocks that thread, which keeps its slot
//!   until the send lands; every wait polls every 50 ms to heartbeat and check
//!   [`JobControl::abort_reason`].
//! - One lane thread creates the lane value (`new_lane`) and uses it for its whole life; only
//!   it calls `compute` and `idle`. It claims each item (an atomic) before computing, so an
//!   item a waiter already withdrew (cancelled, stalled, shutdown) is skipped, never run.
//! - After the send the thread waits for the lane's reply, heartbeating until compute starts.
//!
//! # Shutdown
//!
//! [`StagedPool::shutdown`] stops admission, then joins the dispatcher, every job thread and
//! the lane. Jobs still queued were never started and stay `queued` (recoverable). Jobs
//! buffered or waiting for a turn are withdrawn with the retryable host-handoff error: the
//! runner pauses them, refunds the attempt, and they stay recoverable. A `prepare` or
//! `compute` call already executing is never interrupted; shutdown waits for it to return
//! (plus at most one 50 ms poll). The bound is therefore the longest single `prepare` or
//! `compute` call in flight, and a handler call that never returns blocks shutdown. Shutdown
//! also makes one last attempt to store terminal writes that storage refused (see
//! [`StagedPool::shutdown_detailed`]).

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::Value;

use crate::error::{JobError, JobResult};
use crate::runner::{HandlerOutcome, JobControl, JobHandler, JobLocks, RunOutcome, Runner};
use crate::store::{Job, JobStore, SettlementShutdown};

/// How often a waiting thread heartbeats and checks for cancel, stall or shutdown.
const POLL: Duration = Duration::from_millis(50);

const PENDING: u8 = 0;
const COMPUTING: u8 = 1;
const WITHDRAWN: u8 = 2;

/// What `prepare` decided for one job.
pub enum Staged<P> {
    /// Finished without the lane; this is the job's result.
    Done(Value),
    /// Needs the lane; `P` is handed to `compute`.
    Compute(P),
    /// `prepare` already settled the job itself, or handed it to something that will: the
    /// runner writes nothing for it (see [`HandlerOutcome`]).
    Handled(HandlerOutcome),
}

/// Product code for a staged pool. `prepare` runs on many threads (up to the limit);
/// `compute` and `idle` run on the single lane thread that built the lane value.
pub trait StagedHandler: Send + Sync + 'static {
    type Prepared: Send + 'static;
    /// Not `Send`: it is created, used and dropped on the lane thread.
    type Lane: 'static;
    fn new_lane(&self) -> Self::Lane;
    fn prepare(&self, job: &Job, ctl: &JobControl) -> JobResult<Staged<Self::Prepared>>;
    fn compute(
        &self,
        lane: &mut Self::Lane,
        job: &Job,
        work: Self::Prepared,
        ctl: &JobControl,
    ) -> JobResult<Value>;
    /// What the lane calls: `compute` whose result may be a [`HandlerOutcome`] when the handler
    /// settles its own jobs. The default is `compute` with `Ok(value)` read as
    /// [`HandlerOutcome::Done`], so a handler that implements only `compute` is unchanged.
    fn compute_outcome(
        &self,
        lane: &mut Self::Lane,
        job: &Job,
        work: Self::Prepared,
        ctl: &JobControl,
    ) -> JobResult<HandlerOutcome> {
        self.compute(lane, job, work, ctl).map(HandlerOutcome::Done)
    }
    /// Called once per idle period, after `idle_after` with no work, on the lane thread.
    fn idle(&self, _lane: &mut Self::Lane) {}
    /// Whether the lane holds something worth unloading as soon as it is built (a model loaded
    /// in `new_lane`, a shared lease taken). Called once on the lane thread right after
    /// `new_lane`; when it returns `true` the idle timer is armed from then on, so a warmed
    /// lane that never runs a job still gets `idle` after `PoolConfig::idle_after`. Default
    /// `false`: a lane that has not computed is never idled, as before. Needs `idle_after`.
    fn warmed(&self, _lane: &Self::Lane) -> bool {
        false
    }
}

type LimitFn = Arc<dyn Fn() -> usize + Send + Sync>;
/// Called with the job id and the result of its `Runner::run`, after its slot is released.
pub type OutcomeFn = Arc<dyn Fn(&str, JobResult<RunOutcome>) + Send + Sync>;

/// Pool settings.
pub struct PoolConfig {
    limit: LimitFn,
    handoff: usize,
    idle_after: Option<Duration>,
    on_outcome: Option<OutcomeFn>,
}

impl PoolConfig {
    /// `limit` is read on every admission attempt: the number of jobs that may be in
    /// `prepare` or waiting to hand off at once. A value of 0 is treated as 1.
    pub fn new(limit: impl Fn() -> usize + Send + Sync + 'static) -> Self {
        Self {
            limit: Arc::new(limit),
            handoff: 1,
            idle_after: None,
            on_outcome: None,
        }
    }
    /// Hand-off buffer size (default 1, minimum 1).
    pub fn handoff(mut self, n: usize) -> Self {
        self.handoff = n.max(1);
        self
    }
    /// Call `StagedHandler::idle` once the lane has had no work for `d`. Default: never.
    pub fn idle_after(mut self, d: Duration) -> Self {
        self.idle_after = Some(d);
        self
    }
    /// Observe the end of each pool-started run.
    pub fn on_outcome(mut self, f: OutcomeFn) -> Self {
        self.on_outcome = Some(f);
        self
    }
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One admission: its FIFO position and whether it still holds a slot / its turn.
struct Ticket {
    seq: u64,
    slot_held: AtomicBool,
    turn_passed: AtomicBool,
}

#[derive(Default)]
struct State {
    queue: VecDeque<String>,
    /// Ids queued or running in this pool (dedupe).
    pending: HashSet<String>,
    active: usize,
    next_seq: u64,
    /// Next sequence number allowed to send into the hand-off.
    next_turn: u64,
    passed: BTreeSet<u64>,
    /// Count of items the lane has taken off the buffer.
    drained: u64,
    tickets: HashMap<String, Arc<Ticket>>,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    stopping: AtomicBool,
    limit: LimitFn,
    on_outcome: Option<OutcomeFn>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Shared {
    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Wait until `done(state)` or 50 ms, whichever is first.
    fn park(&self, done: impl Fn(&State) -> bool) {
        let st = lk(&self.state);
        if done(&st) {
            return;
        }
        let _ = self.cv.wait_timeout(st, POLL);
    }

    fn ticket(&self, job_id: &str) -> Option<Arc<Ticket>> {
        lk(&self.state).tickets.get(job_id).cloned()
    }

    fn release_slot(&self, t: &Ticket) {
        if t.slot_held.swap(false, Ordering::SeqCst) {
            lk(&self.state).active -= 1;
            self.cv.notify_all();
        }
    }

    fn pass_turn(&self, t: &Ticket) {
        if !t.turn_passed.swap(true, Ordering::SeqCst) {
            let mut st = lk(&self.state);
            st.passed.insert(t.seq);
            loop {
                let next = st.next_turn;
                if !st.passed.remove(&next) {
                    break;
                }
                st.next_turn += 1;
            }
            drop(st);
            self.cv.notify_all();
        }
    }

    fn finish(&self, id: &str, t: &Ticket) {
        self.release_slot(t);
        self.pass_turn(t);
        let mut st = lk(&self.state);
        st.tickets.remove(id);
        st.pending.remove(id);
        drop(st);
        self.cv.notify_all();
    }
}

/// Releases a ticket's slot and turn however the run ends (error, panic, early return).
struct TicketGuard {
    shared: Arc<Shared>,
    ticket: Option<Arc<Ticket>>,
}

impl Drop for TicketGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.ticket {
            self.shared.release_slot(t);
            self.shared.pass_turn(t);
        }
    }
}

struct Item<P> {
    job: Job,
    work: P,
    ctl: Arc<JobControl>,
    claim: Arc<AtomicU8>,
    reply: mpsc::Sender<JobResult<HandlerOutcome>>,
}

// `Work` is the hot path; boxing it would add an allocation per job to shrink a rare `Stop`.
#[allow(clippy::large_enum_variant)]
enum Msg<P> {
    Work(Item<P>),
    Stop,
}

fn lane_lost() -> JobError {
    JobError::retryable("pool_lane_lost", "the compute lane is not running; retry")
}

/// The `JobHandler` the runner sees: prepare here, compute on the lane.
struct Adapter<H: StagedHandler> {
    handler: Arc<H>,
    shared: Arc<Shared>,
    tx: SyncSender<Msg<H::Prepared>>,
}

impl<H: StagedHandler> Adapter<H> {
    /// Heartbeat, then the reason to stop waiting, if any.
    fn abort(&self, ctl: &JobControl) -> Option<JobError> {
        ctl.heartbeat();
        if let Some(e) = ctl.abort_reason() {
            return Some(e);
        }
        if self.shared.stopping() {
            return Some(JobError::handoff());
        }
        None
    }

    fn wait_turn(&self, seq: u64, ctl: &JobControl) -> JobResult<()> {
        loop {
            if let Some(e) = self.abort(ctl) {
                return Err(e);
            }
            self.shared.park(|st| st.next_turn == seq);
            if lk(&self.shared.state).next_turn == seq {
                return Ok(());
            }
        }
    }
}

impl<H: StagedHandler> JobHandler for Adapter<H> {
    fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
        Err(JobError::new(
            "pool_misuse",
            "a staged pool handler needs a runner that calls run_shared",
        ))
    }

    fn run_shared(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<Value> {
        match self.run_outcome(job, ctl)? {
            HandlerOutcome::Done(v) => Ok(v),
            _ => Err(JobError::new(
                "pool_misuse",
                "a staged pool handler that settles its own jobs needs a runner that calls run_outcome",
            )),
        }
    }

    fn run_outcome(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
        let sh = &self.shared;
        let ticket = sh.ticket(&job.job_id);
        let _guard = TicketGuard {
            shared: sh.clone(),
            ticket: ticket.clone(),
        };
        if sh.stopping() {
            return Err(JobError::handoff());
        }
        let work = match self.handler.prepare(job, ctl)? {
            Staged::Done(v) => return Ok(HandlerOutcome::Done(v)),
            Staged::Handled(outcome) => return Ok(outcome),
            Staged::Compute(p) => p,
        };
        match &ticket {
            Some(t) => self.wait_turn(t.seq, ctl)?,
            None => {
                if let Some(e) = self.abort(ctl) {
                    return Err(e);
                }
            }
        }
        let claim = Arc::new(AtomicU8::new(PENDING));
        let (rtx, rrx) = mpsc::channel();
        let mut msg = Msg::Work(Item {
            job: job.clone(),
            work,
            ctl: ctl.clone(),
            claim: claim.clone(),
            reply: rtx,
        });
        loop {
            let seen = lk(&sh.state).drained;
            match self.tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Full(m)) => {
                    msg = m;
                    if let Some(e) = self.abort(ctl) {
                        return Err(e);
                    }
                    sh.park(|st| st.drained != seen);
                }
                Err(TrySendError::Disconnected(_)) => return Err(lane_lost()),
            }
        }
        if let Some(t) = &ticket {
            sh.release_slot(t);
            sh.pass_turn(t);
        }
        loop {
            match rrx.recv_timeout(POLL) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Timeout) => {
                    if claim.load(Ordering::SeqCst) == COMPUTING {
                        // Compute heartbeats through `ctl`; just wait for the result.
                        return rrx.recv().unwrap_or_else(|_| Err(lane_lost()));
                    }
                    if let Some(e) = self.abort(ctl) {
                        let withdrawn = claim
                            .compare_exchange(
                                PENDING,
                                WITHDRAWN,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            )
                            .is_ok();
                        if withdrawn {
                            return Err(e);
                        }
                        // The lane claimed it first: compute is running or about to.
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Err(lane_lost()),
            }
        }
    }
}

fn lane_main<H: StagedHandler>(
    h: Arc<H>,
    rx: Receiver<Msg<H::Prepared>>,
    shared: Arc<Shared>,
    idle_after: Option<Duration>,
) {
    let mut lane = h.new_lane();
    // A warmed lane arms the idle timer before its first job, not only after one computed.
    let mut idle_pending = catch_unwind(AssertUnwindSafe(|| h.warmed(&lane))).unwrap_or(false);
    loop {
        let msg = if idle_pending {
            match idle_after {
                Some(d) => match rx.recv_timeout(d) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => {
                        idle_pending = false;
                        let _ = catch_unwind(AssertUnwindSafe(|| h.idle(&mut lane)));
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => {
                    idle_pending = false;
                    continue;
                }
            }
        } else {
            match rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            }
        };
        {
            lk(&shared.state).drained += 1;
            shared.cv.notify_all();
        }
        let item = match msg {
            Msg::Stop => break,
            Msg::Work(item) => item,
        };
        let Item {
            job,
            work,
            ctl,
            claim,
            reply,
        } = item;
        if claim
            .compare_exchange(PENDING, COMPUTING, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            continue; // withdrawn by its waiter
        }
        ctl.heartbeat();
        let abort = if shared.stopping() {
            Some(JobError::handoff())
        } else {
            ctl.abort_reason()
        };
        let result = match abort {
            Some(e) => Err(e),
            None => catch_unwind(AssertUnwindSafe(|| {
                h.compute_outcome(&mut lane, &job, work, &ctl)
            }))
            .unwrap_or_else(|_| {
                // The lane may be inconsistent after a panic: rebuild it on this thread.
                let old = std::mem::replace(
                    &mut lane,
                    // `new_lane` may itself panic; that ends the thread and waiters see it.
                    h.new_lane(),
                );
                let _ = catch_unwind(AssertUnwindSafe(|| drop(old)));
                Err(JobError::new("panic", "staged compute panicked"))
            }),
        };
        let _ = reply.send(result);
        idle_pending = true;
    }
}

fn job_main(shared: Arc<Shared>, runner: Arc<Runner>, id: String, ticket: Arc<Ticket>) {
    let res = catch_unwind(AssertUnwindSafe(|| runner.run(&id)))
        .unwrap_or_else(|_| Err(JobError::new("panic", "pool job thread panicked")));
    shared.finish(&id, &ticket);
    if let Some(f) = &shared.on_outcome {
        let _ = catch_unwind(AssertUnwindSafe(|| f(&id, res)));
    }
}

fn reap(workers: &mut Vec<JoinHandle<()>>) {
    let mut live = Vec::with_capacity(workers.len());
    for h in workers.drain(..) {
        if h.is_finished() {
            let _ = h.join();
        } else {
            live.push(h);
        }
    }
    *workers = live;
}

fn dispatch(shared: Arc<Shared>, runner: Arc<Runner>) {
    loop {
        {
            let mut st = lk(&shared.state);
            while st.queue.is_empty() && !shared.stopping() {
                st = shared.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if shared.stopping() {
                return;
            }
        }
        // Called outside the state lock so the closure may do anything.
        let limit = (shared.limit)().max(1);
        let admitted = {
            let mut st = lk(&shared.state);
            if shared.stopping() {
                return;
            }
            if st.active < limit && !st.queue.is_empty() {
                let id = st.queue.pop_front().expect("queue checked non-empty");
                let seq = st.next_seq;
                st.next_seq += 1;
                st.active += 1;
                let ticket = Arc::new(Ticket {
                    seq,
                    slot_held: AtomicBool::new(true),
                    turn_passed: AtomicBool::new(false),
                });
                st.tickets.insert(id.clone(), ticket.clone());
                Some((id, ticket))
            } else {
                // Woken by a release or enqueue, or after 50 ms to re-read the limit.
                let _ = shared.cv.wait_timeout(st, POLL);
                None
            }
        };
        let Some((id, ticket)) = admitted else {
            continue;
        };
        let (s2, r2, id2, t2) = (shared.clone(), runner.clone(), id.clone(), ticket.clone());
        match std::thread::Builder::new()
            .name(format!("rk-pool-{id}"))
            .spawn(move || job_main(s2, r2, id2, t2))
        {
            Ok(h) => {
                let mut w = lk(&shared.workers);
                reap(&mut w);
                w.push(h);
            }
            Err(e) => {
                // Never started: the job stays queued in the store, so it is recoverable.
                shared.finish(&id, &ticket);
                if let Some(f) = &shared.on_outcome {
                    let _ = catch_unwind(AssertUnwindSafe(|| f(&id, Err(JobError::from(e)))));
                }
            }
        }
    }
}

/// A running staged pool. Dropping it shuts it down.
pub struct StagedPool {
    runner: Arc<Runner>,
    shared: Arc<Shared>,
    dispatcher: Option<JoinHandle<()>>,
    lane: Option<JoinHandle<()>>,
    stop_lane: Option<Box<dyn FnOnce() + Send>>,
}

impl StagedPool {
    /// Build the runner around the pool's adapter (`configure` may set stall timeout, sink,
    /// attempts and so on; it must not replace the handler) and start the dispatcher and lane.
    pub fn start<H: StagedHandler>(
        store: Arc<JobStore>,
        locks: JobLocks,
        handler: Arc<H>,
        cfg: PoolConfig,
        configure: impl FnOnce(Runner) -> Runner,
    ) -> JobResult<StagedPool> {
        let (tx, rx) = mpsc::sync_channel::<Msg<H::Prepared>>(cfg.handoff.max(1));
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            stopping: AtomicBool::new(false),
            limit: cfg.limit,
            on_outcome: cfg.on_outcome,
            workers: Mutex::new(Vec::new()),
        });
        let adapter = Arc::new(Adapter {
            handler: handler.clone(),
            shared: shared.clone(),
            tx: tx.clone(),
        });
        let runner = Arc::new(configure(Runner::new(store, locks, adapter)));
        let lane = {
            let (h, s, idle) = (handler, shared.clone(), cfg.idle_after);
            std::thread::Builder::new()
                .name("rk-pool-lane".into())
                .spawn(move || lane_main(h, rx, s, idle))
                .map_err(JobError::from)?
        };
        let mut pool = StagedPool {
            runner: runner.clone(),
            shared: shared.clone(),
            dispatcher: None,
            lane: Some(lane),
            stop_lane: Some(Box::new(move || {
                let _ = tx.send(Msg::Stop);
            })),
        };
        // On failure `pool` drops and stops the lane.
        pool.dispatcher = Some(
            std::thread::Builder::new()
                .name("rk-pool-dispatch".into())
                .spawn(move || dispatch(shared, runner))
                .map_err(JobError::from)?,
        );
        Ok(pool)
    }

    /// Queue one job for admission. Queued ids run in call order; an id already queued or
    /// running in this pool is ignored. Errors if the job does not exist or the pool stopped.
    pub fn enqueue(&self, job_id: &str) -> JobResult<()> {
        self.runner.store().get(job_id)?;
        self.enqueue_all(&[job_id.to_string()]).map(|_| ())
    }

    /// Enqueue every recoverable job, oldest first, and return the ids newly queued.
    pub fn resume_recoverable(&self) -> JobResult<Vec<String>> {
        let ids = self.runner.recoverable_ids()?;
        self.enqueue_all(&ids)
    }

    fn enqueue_all(&self, ids: &[String]) -> JobResult<Vec<String>> {
        if self.shared.stopping() {
            return Err(JobError::new(
                "pool_stopped",
                "the staged pool is shut down",
            ));
        }
        let mut st = lk(&self.shared.state);
        let mut out = Vec::new();
        for id in ids {
            if st.pending.insert(id.clone()) {
                st.queue.push_back(id.clone());
                out.push(id.clone());
            }
        }
        drop(st);
        self.shared.cv.notify_all();
        Ok(out)
    }

    /// The pool's runner. Running a job on it directly (not through `enqueue`) bypasses
    /// admission and ordering but still uses the lane.
    pub fn runner(&self) -> &Arc<Runner> {
        &self.runner
    }

    /// Stop admission, withdraw buffered work (left recoverable), and join every thread the
    /// pool started. Waits for any `prepare` or `compute` call already running; see the
    /// module docs for the bound. Ends with one attempt to store terminal writes that storage
    /// refused; [`StagedPool::shutdown_detailed`] reports what could not be stored.
    pub fn shutdown(mut self) {
        self.stop();
    }

    /// [`StagedPool::shutdown`] that returns what the last flush found: the jobs whose handler
    /// finished but whose terminal state is not stored ("finished, unsettled"). A job that is
    /// `durable` in the report is applied by the next open of the store; any other is lost with
    /// the process and reads as unfinished at the next open.
    pub fn shutdown_detailed(mut self) -> SettlementShutdown {
        self.stop();
        self.runner.store().shutdown_detailed()
    }

    fn stop(&mut self) {
        {
            let _g = lk(&self.shared.state);
            self.shared.stopping.store(true, Ordering::SeqCst);
            self.shared.cv.notify_all();
        }
        if let Some(h) = self.dispatcher.take() {
            let _ = h.join();
        }
        let workers = std::mem::take(&mut *lk(&self.shared.workers));
        for h in workers {
            let _ = h.join();
        }
        if let Some(stop) = self.stop_lane.take() {
            stop();
        }
        if let Some(h) = self.lane.take() {
            let _ = h.join();
        }
        // Nothing runs now: give held terminal writes one more chance.
        let _ = self.runner.store().flush_pending_settlements();
    }
}

impl Drop for StagedPool {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `StagedPool`: admission limit, bounded hand-off, one thread-affine lane, FIFO order,
/// cancellation while buffered, heartbeats while waiting, and shutdown. Coordination is by
/// channels: a recording handler reports every `prepare`, `compute` and `idle` call as an event,
/// and gates (channels of permits) hold prepare or compute open. Jobs live in a temporary store.
#[cfg(test)]
mod restored_pool_tests {
    #![cfg(feature = "store")]
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, ThreadId};
    use std::time::{Duration, Instant};

    use crate::{
        Job, JobControl, JobLocks, JobResult, JobStore, NewJob, PoolConfig, RunOutcome, Runner,
        Staged, StagedHandler, StagedPool, CANCELLED, COMPLETE,
    };
    use serde_json::{json, Value};

    const WAIT: Duration = Duration::from_secs(30);

    #[derive(Debug, Clone, PartialEq)]
    enum Ev {
        NewLane(ThreadId),
        Prepare(String),
        Compute(String, ThreadId),
        Idle(ThreadId),
    }

    /// Not `Send`: proves the pool never moves the lane between threads.
    struct Lane {
        id: ThreadId,
        _pin: Rc<()>,
    }

    struct Rec {
        ev: Mutex<Sender<Ev>>,
        prep_gate: Mutex<Receiver<()>>,
        prep_gated: AtomicBool,
        gate: Mutex<Receiver<()>>,
        gated: AtomicBool,
        in_prepare: AtomicUsize,
        max_prepare: AtomicUsize,
        warm: AtomicBool,
    }

    struct Chans {
        ev: Receiver<Ev>,
        gate: Sender<()>,
        prep: Sender<()>,
    }

    fn rec(gated: bool, prep_gated: bool) -> (Arc<Rec>, Chans) {
        let (ev_tx, ev_rx) = mpsc::channel();
        let (gate_tx, gate_rx) = mpsc::channel();
        let (prep_tx, prep_rx) = mpsc::channel();
        let r = Arc::new(Rec {
            ev: Mutex::new(ev_tx),
            prep_gate: Mutex::new(prep_rx),
            prep_gated: AtomicBool::new(prep_gated),
            gate: Mutex::new(gate_rx),
            gated: AtomicBool::new(gated),
            in_prepare: AtomicUsize::new(0),
            max_prepare: AtomicUsize::new(0),
            warm: AtomicBool::new(false),
        });
        (
            r,
            Chans {
                ev: ev_rx,
                gate: gate_tx,
                prep: prep_tx,
            },
        )
    }

    impl Rec {
        fn send(&self, e: Ev) {
            let _ = self.ev.lock().unwrap().send(e);
        }
    }

    /// Wait for one permit, heartbeating so a stall timeout never fires while a test holds a gate.
    fn permit(rx: &Mutex<Receiver<()>>, ctl: &JobControl) {
        let deadline = Instant::now() + WAIT;
        loop {
            let r = rx.lock().unwrap().recv_timeout(Duration::from_millis(20));
            match r {
                Ok(()) => return,
                Err(_) => {
                    ctl.heartbeat();
                    assert!(Instant::now() < deadline, "gate never opened");
                }
            }
        }
    }

    impl StagedHandler for Rec {
        type Prepared = String;
        type Lane = Lane;

        fn new_lane(&self) -> Lane {
            let id = thread::current().id();
            self.send(Ev::NewLane(id));
            Lane {
                id,
                _pin: Rc::new(()),
            }
        }

        fn prepare(&self, job: &Job, ctl: &JobControl) -> JobResult<Staged<String>> {
            let n = self.in_prepare.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_prepare.fetch_max(n, Ordering::SeqCst);
            self.send(Ev::Prepare(job.job_id.clone()));
            if self.prep_gated.load(Ordering::SeqCst) {
                permit(&self.prep_gate, ctl);
            }
            if let Some(ms) = job.request["delay_ms"].as_u64() {
                thread::sleep(Duration::from_millis(ms));
                ctl.heartbeat();
            }
            self.in_prepare.fetch_sub(1, Ordering::SeqCst);
            if job.request["done"] == json!(true) {
                Ok(Staged::Done(json!({"done": true})))
            } else {
                Ok(Staged::Compute(job.job_id.clone()))
            }
        }

        fn compute(
            &self,
            lane: &mut Lane,
            _job: &Job,
            work: String,
            ctl: &JobControl,
        ) -> JobResult<Value> {
            assert_eq!(
                thread::current().id(),
                lane.id,
                "compute left the lane thread"
            );
            self.send(Ev::Compute(work.clone(), lane.id));
            if self.gated.load(Ordering::SeqCst) {
                permit(&self.gate, ctl);
            }
            Ok(json!({"id": work}))
        }

        fn idle(&self, lane: &mut Lane) {
            assert_eq!(thread::current().id(), lane.id, "idle left the lane thread");
            self.send(Ev::Idle(lane.id));
        }

        fn warmed(&self, lane: &Lane) -> bool {
            assert_eq!(
                thread::current().id(),
                lane.id,
                "warmed left the lane thread"
            );
            self.warm.load(Ordering::SeqCst)
        }
    }

    type Outcome = (String, JobResult<RunOutcome>);

    struct Outs {
        rx: Receiver<Outcome>,
        got: HashMap<String, JobResult<RunOutcome>>,
    }

    impl Outs {
        fn wait(&mut self, id: &str) -> RunOutcome {
            loop {
                if let Some(r) = self.got.remove(id) {
                    return r.unwrap();
                }
                let (k, r) = self.rx.recv_timeout(WAIT).expect("no outcome in time");
                self.got.insert(k, r);
            }
        }
        fn finished(&mut self, id: &str) -> Job {
            match self.wait(id) {
                RunOutcome::Finished(j) => j,
                other => panic!("{id}: expected Finished, got {other:?}"),
            }
        }
    }

    struct Env {
        dir: tempfile::TempDir,
        store: Arc<JobStore>,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(JobStore::open(dir.path().join("j.db")).unwrap());
        Env { dir, store }
    }

    fn submit(store: &JobStore, request: Value) -> String {
        store
            .submit(&NewJob {
                request_id: None,
                kind: "staged".into(),
                request,
            })
            .unwrap()
            .0
            .job_id
    }

    fn start_pool(
        env: &Env,
        rec: &Arc<Rec>,
        limit: impl Fn() -> usize + Send + Sync + 'static,
        tweak: impl FnOnce(PoolConfig) -> PoolConfig,
        configure: impl FnOnce(Runner) -> Runner,
    ) -> (StagedPool, Outs) {
        let (otx, orx) = mpsc::channel::<Outcome>();
        let otx = Mutex::new(otx);
        let cfg = tweak(PoolConfig::new(limit).on_outcome(Arc::new(
            move |id: &str, r: JobResult<RunOutcome>| {
                let _ = otx.lock().unwrap().send((id.to_string(), r));
            },
        )));
        let pool = StagedPool::start(
            env.store.clone(),
            JobLocks::new(env.dir.path().join("locks")),
            rec.clone(),
            cfg,
            configure,
        )
        .unwrap();
        (
            pool,
            Outs {
                rx: orx,
                got: HashMap::new(),
            },
        )
    }

    /// A limit closure that reads a shared number, so a test can change it mid-run.
    fn reads(a: &Arc<AtomicUsize>) -> impl Fn() -> usize + Send + Sync + 'static {
        let a = a.clone();
        move || a.load(Ordering::SeqCst)
    }

    /// Next event matching `f`, discarding others.
    fn expect(ev: &Receiver<Ev>, f: impl Fn(&Ev) -> bool) -> Ev {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match ev.recv_timeout(left) {
                Ok(e) if f(&e) => return e,
                Ok(_) => {}
                Err(_) => panic!("expected event never arrived"),
            }
        }
    }

    fn prepared(id: &str) -> impl Fn(&Ev) -> bool + '_ {
        move |e| matches!(e, Ev::Prepare(p) if p == id)
    }

    fn computing(id: &str) -> impl Fn(&Ev) -> bool + '_ {
        move |e| matches!(e, Ev::Compute(p, _) if p == id)
    }

    /// Wait until every pattern has been seen, in any order (events from different threads race).
    fn expect_all(ev: &Receiver<Ev>, pats: &[(bool, &str)]) {
        // (true, id) = a compute of id; (false, id) = a prepare of id.
        let mut seen = vec![false; pats.len()];
        let deadline = Instant::now() + WAIT;
        while !seen.iter().all(|s| *s) {
            let left = deadline.saturating_duration_since(Instant::now());
            let e = ev
                .recv_timeout(left)
                .expect("expected events never arrived");
            for (i, (is_compute, id)) in pats.iter().enumerate() {
                let hit = if *is_compute {
                    computing(id)(&e)
                } else {
                    prepared(id)(&e)
                };
                seen[i] |= hit;
            }
        }
    }

    fn silent_for(ev: &Receiver<Ev>, d: Duration) {
        match ev.recv_timeout(d) {
            Err(RecvTimeoutError::Timeout) => {}
            other => panic!("expected silence, got {other:?}"),
        }
    }

    fn release(tx: &Sender<()>, n: usize) {
        for _ in 0..n {
            tx.send(()).unwrap();
        }
    }

    #[test]
    fn limit_one_never_overlaps() {
        let env = env();
        let (r, _ch) = rec(false, false);
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        let (pool, mut outs) = start_pool(
            &env,
            &r,
            move || {
                c2.fetch_add(1, Ordering::SeqCst);
                1
            },
            |c| c.handoff(1),
            |x| x,
        );
        let ids: Vec<String> = (0..6)
            .map(|_| submit(&env.store, json!({"delay_ms": 2})))
            .collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        assert_eq!(
            r.max_prepare.load(Ordering::SeqCst),
            1,
            "prepare calls overlapped"
        );
        assert!(
            calls.load(Ordering::SeqCst) >= ids.len(),
            "the limit closure is called on every admission"
        );
        pool.shutdown();
    }

    #[test]
    fn done_from_prepare_skips_the_lane() {
        let env = env();
        let (r, ch) = rec(false, false);
        let (pool, mut outs) = start_pool(&env, &r, || 2, |c| c, |x| x);
        let id = submit(&env.store, json!({"done": true}));
        pool.enqueue(&id).unwrap();
        let j = outs.finished(&id);
        assert_eq!(j.status, COMPLETE);
        assert_eq!(j.result, Some(json!({"done": true})));
        pool.shutdown();
        let seen: Vec<Ev> = ch.ev.try_iter().collect();
        assert!(
            !seen.iter().any(|e| matches!(e, Ev::Compute(..))),
            "{seen:?}"
        );
    }

    #[test]
    fn raised_limit_seen_next_admission() {
        let env = env();
        let (r, ch) = rec(false, true);
        let limit = Arc::new(AtomicUsize::new(1));
        let (pool, mut outs) = start_pool(&env, &r, reads(&limit), |c| c, |x| x);
        let a = submit(&env.store, json!({}));
        let b = submit(&env.store, json!({}));
        pool.enqueue(&a).unwrap();
        pool.enqueue(&b).unwrap();
        expect(&ch.ev, prepared(&a));
        // `a` holds the only slot (its prepare is gated), so `b` is not admitted.
        silent_for(&ch.ev, Duration::from_millis(300));
        limit.store(2, Ordering::SeqCst);
        // No new enqueue and no slot release: only the closure's new value can admit `b`.
        expect(&ch.ev, prepared(&b));
        release(&ch.prep, 2);
        assert_eq!(outs.finished(&a).status, COMPLETE);
        assert_eq!(outs.finished(&b).status, COMPLETE);
        pool.shutdown();
    }

    #[test]
    fn full_handoff_blocks_prepare() {
        let env = env();
        let (r, ch) = rec(true, false);
        let (pool, mut outs) = start_pool(&env, &r, || 1, |c| c.handoff(1), |x| x);
        let ids: Vec<String> = (0..4).map(|_| submit(&env.store, json!({}))).collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        // 0 is in the lane (gated); 1 fills the buffer and frees its slot; 2 is admitted
        // and its send blocks on the full buffer, so it keeps the only slot.
        expect_all(
            &ch.ev,
            &[
                (true, ids[0].as_str()),
                (false, ids[1].as_str()),
                (false, ids[2].as_str()),
            ],
        );
        // 3 cannot be admitted: no further prepare starts while 2 is blocked.
        silent_for(&ch.ev, Duration::from_millis(400));
        release(&ch.gate, 4);
        expect(&ch.ev, prepared(&ids[3]));
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        pool.shutdown();
    }

    #[test]
    fn compute_runs_on_one_thread() {
        let env = env();
        let (r, ch) = rec(false, false);
        let (pool, mut outs) = start_pool(&env, &r, || 3, |c| c.handoff(2), |x| x);
        let ids: Vec<String> = (0..8)
            .map(|_| submit(&env.store, json!({"delay_ms": 1})))
            .collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        pool.shutdown();
        let events: Vec<Ev> = ch.ev.try_iter().collect();
        let lanes: Vec<ThreadId> = events
            .iter()
            .filter_map(|e| match e {
                Ev::NewLane(t) => Some(*t),
                _ => None,
            })
            .collect();
        assert_eq!(lanes.len(), 1, "one lane value for the pool's life");
        assert_ne!(lanes[0], thread::current().id());
        let computes: Vec<ThreadId> = events
            .iter()
            .filter_map(|e| match e {
                Ev::Compute(_, t) => Some(*t),
                _ => None,
            })
            .collect();
        assert_eq!(computes.len(), ids.len());
        assert!(computes.iter().all(|t| *t == lanes[0]));
    }

    #[test]
    fn idle_fires_once_not_between_back_to_back() {
        let env = env();
        let (r, ch) = rec(true, false);
        let (pool, mut outs) = start_pool(
            &env,
            &r,
            || 1,
            |c| c.handoff(1).idle_after(Duration::from_millis(200)),
            |x| x,
        );
        let ids: Vec<String> = (0..3).map(|_| submit(&env.store, json!({}))).collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        // 0 is in the lane (gated), 1 is buffered (2 was admitted only after 1's send landed).
        expect_all(&ch.ev, &[(true, ids[0].as_str()), (false, ids[2].as_str())]);
        release(&ch.gate, 3);
        // Everything up to the first idle call: 1 and 2 run, and nothing idles between them.
        let mut before_idle = Vec::new();
        loop {
            match ch.ev.recv_timeout(WAIT).expect("idle never fired") {
                Ev::Idle(_) => break,
                e @ Ev::Compute(..) => before_idle.push(e),
                _ => {}
            }
        }
        assert!(computing(&ids[1])(&before_idle[0]) && computing(&ids[2])(&before_idle[1]));
        assert_eq!(before_idle.len(), 2, "{before_idle:?}");
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        // Once per idle period: no second call while the lane stays idle.
        silent_for(&ch.ev, Duration::from_millis(800));
        // New work starts a new period, which idles once more.
        let again = submit(&env.store, json!({}));
        pool.enqueue(&again).unwrap();
        release(&ch.gate, 1);
        expect(&ch.ev, computing(&again));
        expect(&ch.ev, |e| matches!(e, Ev::Idle(_)));
        pool.shutdown();
    }

    #[test]
    fn warmed_lane_idles_without_any_job() {
        let env = env();
        let (r, ch) = rec(false, false);
        r.warm.store(true, Ordering::SeqCst);
        let (pool, _outs) = start_pool(
            &env,
            &r,
            || 1,
            |c| c.idle_after(Duration::from_millis(200)),
            |x| x,
        );
        // No job is ever submitted: the lane still idles, once per period.
        expect(&ch.ev, |e| matches!(e, Ev::Idle(_)));
        silent_for(&ch.ev, Duration::from_millis(800));
        pool.shutdown();
    }

    #[test]
    fn unwarmed_unused_lane_never_idles() {
        let env = env();
        let (r, ch) = rec(false, false);
        let (pool, _outs) = start_pool(
            &env,
            &r,
            || 1,
            |c| c.idle_after(Duration::from_millis(100)),
            |x| x,
        );
        expect(&ch.ev, |e| matches!(e, Ev::NewLane(_)));
        silent_for(&ch.ev, Duration::from_millis(800));
        pool.shutdown();
    }

    fn compute_order(ev: &Receiver<Ev>, n: usize) -> Vec<String> {
        let mut out = Vec::new();
        while out.len() < n {
            if let Ev::Compute(id, _) = expect(ev, |e| matches!(e, Ev::Compute(..))) {
                out.push(id);
            }
        }
        out
    }

    #[test]
    fn recovered_order_equals_submission_order() {
        let env = env();
        // Earlier jobs prepare slowest, so without ordering they would reach the lane last.
        let ids: Vec<String> = [80, 60, 40, 20, 0]
            .iter()
            .map(|ms| submit(&env.store, json!({"delay_ms": ms})))
            .collect();
        let (r, ch) = rec(false, false);
        let (pool, mut outs) = start_pool(&env, &r, || 3, |c| c.handoff(1), |x| x);
        let queued = pool.resume_recoverable().unwrap();
        assert_eq!(queued, ids);
        assert_eq!(compute_order(&ch.ev, ids.len()), ids);
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        pool.shutdown();
    }

    #[test]
    fn live_order_is_fifo() {
        let env = env();
        let (r, ch) = rec(false, false);
        let (pool, mut outs) = start_pool(&env, &r, || 3, |c| c.handoff(1), |x| x);
        let ids: Vec<String> = [80, 60, 40, 20, 0]
            .iter()
            .map(|ms| submit(&env.store, json!({"delay_ms": ms})))
            .collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        assert_eq!(compute_order(&ch.ev, ids.len()), ids);
        for id in &ids {
            assert_eq!(outs.finished(id).status, COMPLETE);
        }
        pool.shutdown();
    }

    #[test]
    fn cancel_while_buffered_ends_cancelled() {
        let env = env();
        let (r, ch) = rec(true, false);
        let (pool, mut outs) = start_pool(&env, &r, || 1, |c| c.handoff(1), |x| x);
        let ids: Vec<String> = (0..3).map(|_| submit(&env.store, json!({}))).collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        // With limit 1, job 2 being admitted proves job 1's send landed: it is buffered.
        expect_all(&ch.ev, &[(true, ids[0].as_str()), (false, ids[2].as_str())]);
        env.store.cancel(&ids[1]).unwrap();
        let j = outs.finished(&ids[1]);
        assert_eq!(j.status, CANCELLED);
        // Job 0 is still computing, so the cancelled job ended without reaching the lane.
        release(&ch.gate, 2);
        assert_eq!(outs.finished(&ids[0]).status, COMPLETE);
        assert_eq!(outs.finished(&ids[2]).status, COMPLETE);
        pool.shutdown();
        let computed: Vec<Ev> = ch.ev.try_iter().filter(computing(&ids[1])).collect();
        assert!(
            computed.is_empty(),
            "cancelled job was computed: {computed:?}"
        );
        assert_eq!(env.store.get(&ids[1]).unwrap().status, CANCELLED);
    }

    #[test]
    fn stall_timeout_does_not_trip_while_waiting() {
        let env = env();
        let (r, ch) = rec(true, false);
        let (pool, mut outs) = start_pool(
            &env,
            &r,
            || 2,
            |c| c.handoff(1),
            |x| x.with_stall_timeout(Duration::from_millis(400)),
        );
        let a = submit(&env.store, json!({}));
        let b = submit(&env.store, json!({}));
        pool.enqueue(&a).unwrap();
        pool.enqueue(&b).unwrap();
        expect_all(&ch.ev, &[(true, a.as_str()), (false, b.as_str())]);
        // `b` now waits for the busy lane for four stall timeouts; only its heartbeats keep it alive.
        silent_for(&ch.ev, Duration::from_millis(1600));
        release(&ch.gate, 2);
        for id in [&a, &b] {
            let j = outs.finished(id);
            assert_eq!(j.status, COMPLETE, "{id}: {:?}", j.error);
        }
        pool.shutdown();
    }

    #[test]
    fn shutdown_joins_and_leaves_buffered_jobs_recoverable() {
        let env = env();
        let (r, ch) = rec(true, false);
        let (pool, mut outs) = start_pool(&env, &r, || 1, |c| c.handoff(1), |x| x);
        let ids: Vec<String> = (0..4).map(|_| submit(&env.store, json!({}))).collect();
        for id in &ids {
            pool.enqueue(id).unwrap();
        }
        // 1 is buffered, 2 is blocked sending, 3 is still queued.
        expect_all(&ch.ev, &[(true, ids[0].as_str()), (false, ids[2].as_str())]);
        // Shutdown waits for the compute in flight, so open the gate once it has begun.
        let t = thread::spawn(move || pool.shutdown());
        // Let shutdown raise `stopping` before the compute ends: otherwise the lane may take the
        // buffered job, which would then wait on a gate nobody opens and fail.
        silent_for(&ch.ev, Duration::from_millis(500));
        release(&ch.gate, 1);
        t.join().unwrap();
        assert_eq!(outs.finished(&ids[0]).status, COMPLETE);
        for id in &ids[1..] {
            let j = env.store.get(id).unwrap();
            assert!(
                !j.is_terminal(),
                "{id} must stay recoverable, is {}",
                j.status
            );
        }
        let (r2, ch2) = rec(false, false);
        let (pool2, mut outs2) = start_pool(&env, &r2, || 1, |c| c.handoff(1), |x| x);
        let queued = pool2.resume_recoverable().unwrap();
        assert_eq!(queued, ids[1..].to_vec());
        assert_eq!(compute_order(&ch2.ev, 3), ids[1..].to_vec());
        for id in &ids[1..] {
            assert_eq!(outs2.finished(id).status, COMPLETE);
        }
        pool2.shutdown();
    }
}
