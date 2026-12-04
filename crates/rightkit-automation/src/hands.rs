//! Hands (Prana HND-2): the machine-wide foreground lease, the ladder runner and the action ledger.
//!
//! HND-1 (`lease`) froze the interface: [`Rung`], [`ForegroundLease`], [`StepChooser`](crate::StepChooser). This module
//! implements it. Everything here is additive: nothing is wired into `Automation::act`, and no
//! switch is turned on by default. The caller (Pulse, ENG-3) owns the switch and the wiring.
//!
//! * [`MachineForegroundLease`] is the one holder of the foreground for the whole machine. The
//!   owner's own input parks it as `TakenBack` at once; only [`ForegroundLease::resolve`] hands it
//!   on (resume, ask, abandon). An agent can never take a parked lease, and `takeover` only
//!   displaces another agent.
//! * [`HeldStep`] ties one grant to an [`OwnerInput`] reading: before each event the step calls
//!   [`HeldStep::check`], which parks the lease and answers `Error::UserInControl` when the owner
//!   touched the keyboard or mouse.
//! * [`Hands::run`] climbs the ladder from the cheapest allowed rung, takes the foreground only for
//!   a rung that needs it, never goes past the plan's top rung, and records every attempt.
//! * [`ActionLedger`] keeps a content-free record per app of what was delivered and what was
//!   verified (delivered is not verified). [`CaptureTickets`] issues the one-use id a pixel click
//!   must carry from the capture it was aimed at. [`resolve_unique`] gives the three resolution
//!   errors: not found, ambiguous, stale.
//!
//! Not here: the chooser. [`LadderPlan::chooser`] stays the seam; no chooser is installed and
//! [`Hands::run`] does not call one.

use crate::input_watch::{InputWatch, OwnerInput};
use crate::lease::{
    Candidate, ForegroundGrant, ForegroundLease, ForegroundState, LadderPlan, LeaseRequest,
    OnTakeback, Rung,
};
use crate::model::*;
use crate::verify::Verdict;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The machine-wide foreground lease.
// ---------------------------------------------------------------------------

struct Slot {
    holder: String,
    epoch: u64,
    rung: Rung,
    ttl: Option<Duration>,
    expires: Option<Instant>,
    /// True once the owner's input took the foreground back. A parked slot never lapses: the
    /// owner decides what happens to it.
    parked: bool,
}

#[derive(Default)]
struct Inner {
    epoch: u64,
    slot: Option<Slot>,
}

/// In-memory [`ForegroundLease`]: one holder for the whole machine, epoch-fenced, with an optional
/// ttl. One instance is shared by every agent in the process (`Arc<MachineForegroundLease>`).
#[derive(Default)]
pub struct MachineForegroundLease {
    inner: Mutex<Inner>,
}

impl MachineForegroundLease {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn expire(inner: &mut Inner) {
        let lapsed = inner
            .slot
            .as_ref()
            .is_some_and(|s| !s.parked && s.expires.is_some_and(|e| Instant::now() >= e));
        if lapsed {
            inner.slot = None;
        }
    }

    fn view(slot: &Option<Slot>) -> ForegroundState {
        match slot {
            None => ForegroundState::Free,
            Some(s) if s.parked => ForegroundState::TakenBack {
                holder: s.holder.clone(),
                epoch: s.epoch,
            },
            Some(s) => ForegroundState::Held {
                holder: s.holder.clone(),
                epoch: s.epoch,
                rung: s.rung,
            },
        }
    }
}

impl ForegroundLease for MachineForegroundLease {
    fn state(&self) -> ForegroundState {
        let mut g = self.lock();
        Self::expire(&mut g);
        Self::view(&g.slot)
    }

    fn acquire(&self, request: &LeaseRequest, rung: Rung) -> Result<ForegroundGrant> {
        if !rung.needs_foreground() {
            return Err(Error::Invalid(format!(
                "the {} rung does not take the foreground",
                rung.label()
            )));
        }
        let mut g = self.lock();
        Self::expire(&mut g);
        match &g.slot {
            Some(s) if s.parked => return Err(Error::UserInControl),
            Some(s) if s.holder != request.holder && !request.takeover => {
                return Err(Error::LeaseHeld {
                    holder: s.holder.clone(),
                    epoch: s.epoch,
                });
            }
            _ => {}
        }
        g.epoch += 1;
        let epoch = g.epoch;
        g.slot = Some(Slot {
            holder: request.holder.clone(),
            epoch,
            rung,
            ttl: request.ttl,
            expires: request.ttl.map(|t| Instant::now() + t),
            parked: false,
        });
        Ok(ForegroundGrant {
            holder: request.holder.clone(),
            epoch,
        })
    }

    fn renew(&self, epoch: u64) -> bool {
        let mut g = self.lock();
        Self::expire(&mut g);
        match g.slot.as_mut() {
            Some(s) if s.epoch == epoch && !s.parked => {
                s.expires = s.ttl.map(|t| Instant::now() + t);
                true
            }
            _ => false,
        }
    }

    fn release(&self, epoch: u64) -> bool {
        let mut g = self.lock();
        Self::expire(&mut g);
        if g.slot.as_ref().is_some_and(|s| s.epoch == epoch) {
            g.slot = None;
            true
        } else {
            false
        }
    }

    fn take_back(&self) -> bool {
        let mut g = self.lock();
        Self::expire(&mut g);
        match g.slot.as_mut() {
            Some(s) if !s.parked => {
                s.parked = true;
                s.expires = None;
                true
            }
            _ => false,
        }
    }

    fn resolve(&self, epoch: u64, outcome: OnTakeback) -> Result<ForegroundState> {
        let mut g = self.lock();
        Self::expire(&mut g);
        let current = g.slot.as_ref().map(|s| s.epoch);
        let parked = match g.slot.as_ref() {
            Some(s) if s.epoch == epoch => s.parked,
            _ => {
                return Err(Error::StaleLease {
                    presented: epoch,
                    current,
                })
            }
        };
        if !parked {
            return Err(Error::Invalid("the foreground was not taken back".into()));
        }
        match outcome {
            OnTakeback::Abandon => g.slot = None,
            OnTakeback::Resume => {
                if let Some(s) = g.slot.as_mut() {
                    s.parked = false;
                    s.expires = s.ttl.map(|t| Instant::now() + t);
                }
            }
            OnTakeback::Ask => {}
        }
        Ok(Self::view(&g.slot))
    }
}

// ---------------------------------------------------------------------------
// One held step.
// ---------------------------------------------------------------------------

/// One grant of the foreground, with the reading of the owner's own input taken when it began.
///
/// Dropping a `HeldStep` releases the lease only while it is still held. A lease the owner took
/// back stays parked until [`HeldStep::resolve`] or [`ForegroundLease::resolve`] decides it.
pub struct HeldStep {
    lease: Arc<dyn ForegroundLease>,
    grant: ForegroundGrant,
    rung: Rung,
    watch: Option<Arc<dyn InputWatch>>,
    owner: OwnerInput,
    done: bool,
}

impl HeldStep {
    /// Take the foreground for a step on `rung` and start reading the owner's input.
    pub fn begin(
        lease: Arc<dyn ForegroundLease>,
        request: &LeaseRequest,
        rung: Rung,
        watch: Option<Arc<dyn InputWatch>>,
    ) -> Result<HeldStep> {
        let grant = lease.acquire(request, rung)?;
        let owner = OwnerInput::begin(watch.clone());
        Ok(HeldStep {
            lease,
            grant,
            rung,
            watch,
            owner,
            done: false,
        })
    }

    pub fn epoch(&self) -> u64 {
        self.grant.epoch
    }

    pub fn rung(&self) -> Rung {
        self.rung
    }

    /// Call before every event. When the owner used the keyboard or mouse since the step began (or
    /// since the last resume), park the lease and answer `UserInControl`. Also answers
    /// `UserInControl` when the lease was taken back elsewhere, and `StaleLease` when another
    /// agent displaced this one.
    pub fn check(&self) -> Result<()> {
        if self.owner.used() {
            self.lease.take_back();
        }
        match self.lease.state() {
            ForegroundState::Held { epoch, .. } if epoch == self.grant.epoch => Ok(()),
            ForegroundState::Held { epoch, .. } => Err(Error::StaleLease {
                presented: self.grant.epoch,
                current: Some(epoch),
            }),
            ForegroundState::TakenBack { .. } => Err(Error::UserInControl),
            ForegroundState::Free => Err(Error::StaleLease {
                presented: self.grant.epoch,
                current: None,
            }),
        }
    }

    /// The step sent an event of its own: re-base the owner's input count where the platform
    /// counts those too.
    pub fn own_event_sent(&self) {
        self.owner.own_event_sent();
    }

    pub fn renew(&self) -> bool {
        self.lease.renew(self.grant.epoch)
    }

    /// Decide a taken-back lease. `Resume` re-holds it under the same epoch and re-reads the
    /// owner's input so the touch that stopped the step is not read twice; the caller re-checks
    /// the target (the freshness guard) before the next event.
    pub fn resolve(&mut self, outcome: OnTakeback) -> Result<ForegroundState> {
        let state = self.lease.resolve(self.grant.epoch, outcome)?;
        match outcome {
            OnTakeback::Resume => self.owner = OwnerInput::begin(self.watch.clone()),
            OnTakeback::Abandon => self.done = true,
            OnTakeback::Ask => {}
        }
        Ok(state)
    }

    /// Give the foreground back. False when the epoch is stale.
    pub fn finish(mut self) -> bool {
        self.done = true;
        self.lease.release(self.grant.epoch)
    }
}

impl Drop for HeldStep {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let still_held = matches!(
            self.lease.state(),
            ForegroundState::Held { epoch, .. } if epoch == self.grant.epoch
        );
        if still_held {
            self.lease.release(self.grant.epoch);
        }
    }
}

// ---------------------------------------------------------------------------
// The ladder runner.
// ---------------------------------------------------------------------------

/// What a step sees while it runs on one rung.
pub struct StepScope<'a> {
    rung: Rung,
    held: Option<&'a HeldStep>,
}

impl StepScope<'_> {
    pub fn rung(&self) -> Rung {
        self.rung
    }

    /// True when this rung holds the foreground.
    pub fn holds_foreground(&self) -> bool {
        self.held.is_some()
    }

    /// Call before every event on a rung that holds the foreground; a no-op elsewhere.
    pub fn check_owner(&self) -> Result<()> {
        match self.held {
            Some(h) => h.check(),
            None => Ok(()),
        }
    }

    pub fn own_event_sent(&self) {
        if let Some(h) = self.held {
            h.own_event_sent();
        }
    }
}

/// How one rung ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptResult {
    Done,
    /// The rung cannot express the step (`Unsupported` or `NoTier`); the ladder moved up.
    Unsupported,
    /// The owner took the foreground back.
    Interrupted,
    /// Any other error; the ladder stopped. The text is the error's display, never content.
    Failed(String),
}

/// One rung tried for one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RungAttempt {
    pub rung: Rung,
    pub result: AttemptResult,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClimbOutcome<T> {
    /// The step ran on `rung`.
    Done {
        rung: Rung,
        value: T,
    },
    /// Every rung the plan allows said unsupported.
    Exhausted,
    /// The owner used the keyboard or mouse. When the lease is parked, `epoch` names it for
    /// [`Hands::resolve`]; `None` when no foreground lease was parked.
    Interrupted {
        epoch: Option<u64>,
    },
    Failed(Error),
}

/// The result of one climb: every rung tried, in order, and how it ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Climb<T> {
    pub attempts: Vec<RungAttempt>,
    pub outcome: ClimbOutcome<T>,
}

/// Runs a step up the ladder under one foreground lease.
pub struct Hands {
    lease: Arc<dyn ForegroundLease>,
    watch: Option<Arc<dyn InputWatch>>,
    plan: LadderPlan,
    request: LeaseRequest,
}

impl Hands {
    pub fn new(lease: Arc<dyn ForegroundLease>, plan: LadderPlan, request: LeaseRequest) -> Self {
        Hands {
            lease,
            watch: None,
            plan,
            request,
        }
    }

    /// Watch the owner's own input during held steps. Without a watch the owner's input is never
    /// detected here (an unknown count is not claimed to be input).
    pub fn input_watch(mut self, watch: Arc<dyn InputWatch>) -> Self {
        self.watch = Some(watch);
        self
    }

    pub fn plan(&self) -> &LadderPlan {
        &self.plan
    }

    /// Who holds the foreground now (what the overlay shows).
    pub fn state(&self) -> ForegroundState {
        self.lease.state()
    }

    /// Decide a parked lease: `Resume` re-holds it, `Ask` leaves it parked, `Abandon` frees it.
    pub fn resolve(&self, epoch: u64, outcome: OnTakeback) -> Result<ForegroundState> {
        self.lease.resolve(epoch, outcome)
    }

    /// Try `step` on each allowed rung, cheapest first. The step returns `Unsupported` or `NoTier`
    /// to move up; any other error stops the climb. A rung that needs the foreground takes the
    /// lease first and gives it back when the step ends, unless the owner took it back, in which
    /// case it stays parked and the climb is `Interrupted`. After `Resume`, call `run` again.
    pub fn run<T>(&self, mut step: impl FnMut(&StepScope<'_>) -> Result<T>) -> Climb<T> {
        let mut attempts: Vec<RungAttempt> = Vec::new();
        for rung in self.plan.rungs() {
            let held = if rung.needs_foreground() {
                match HeldStep::begin(self.lease.clone(), &self.request, rung, self.watch.clone()) {
                    Ok(h) => Some(h),
                    Err(Error::UserInControl) => {
                        attempts.push(RungAttempt {
                            rung,
                            result: AttemptResult::Interrupted,
                        });
                        return Climb {
                            attempts,
                            outcome: ClimbOutcome::Interrupted {
                                epoch: self.parked_epoch(),
                            },
                        };
                    }
                    Err(e) => {
                        attempts.push(RungAttempt {
                            rung,
                            result: AttemptResult::Failed(e.to_string()),
                        });
                        return Climb {
                            attempts,
                            outcome: ClimbOutcome::Failed(e),
                        };
                    }
                }
            } else {
                None
            };
            let scope = StepScope {
                rung,
                held: held.as_ref(),
            };
            let result = match scope.check_owner() {
                Ok(()) => step(&scope),
                Err(e) => Err(e),
            };
            match result {
                Ok(value) => {
                    attempts.push(RungAttempt {
                        rung,
                        result: AttemptResult::Done,
                    });
                    if let Some(h) = held {
                        h.finish();
                    }
                    return Climb {
                        attempts,
                        outcome: ClimbOutcome::Done { rung, value },
                    };
                }
                Err(Error::Unsupported(_)) | Err(Error::NoTier(_)) => {
                    attempts.push(RungAttempt {
                        rung,
                        result: AttemptResult::Unsupported,
                    });
                    if let Some(h) = held {
                        h.finish();
                    }
                }
                Err(Error::UserInControl) => {
                    if held.is_some() {
                        self.lease.take_back();
                    }
                    attempts.push(RungAttempt {
                        rung,
                        result: AttemptResult::Interrupted,
                    });
                    return Climb {
                        attempts,
                        outcome: ClimbOutcome::Interrupted {
                            epoch: self.parked_epoch(),
                        },
                    };
                }
                Err(e) => {
                    attempts.push(RungAttempt {
                        rung,
                        result: AttemptResult::Failed(e.to_string()),
                    });
                    if let Some(h) = held {
                        h.finish();
                    }
                    return Climb {
                        attempts,
                        outcome: ClimbOutcome::Failed(e),
                    };
                }
            }
        }
        Climb {
            attempts,
            outcome: ClimbOutcome::Exhausted,
        }
    }

    fn parked_epoch(&self) -> Option<u64> {
        match self.lease.state() {
            ForegroundState::TakenBack { epoch, .. } => Some(epoch),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// The action ledger.
// ---------------------------------------------------------------------------

/// What a ledger entry proves. Delivered is not verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerState {
    /// Nothing was sent (refused or failed before delivery).
    Refused,
    /// Sent, and no before-and-after comparison was made (or it was unmeasured).
    Delivered,
    /// Sent, and the observation changed.
    Verified,
    /// Sent, and nothing the caller can see changed.
    NoEffect,
}

impl LedgerState {
    pub fn label(self) -> &'static str {
        match self {
            LedgerState::Refused => "refused",
            LedgerState::Delivered => "delivered",
            LedgerState::Verified => "verified",
            LedgerState::NoEffect => "no_effect",
        }
    }
}

/// One action on one app. Content-free: a verb label, never typed text or a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    /// Assigned by [`ActionLedger::record`]; strictly increasing across the ledger.
    pub seq: u64,
    pub pid: i32,
    pub rung: Rung,
    pub action: String,
    pub delivered: bool,
    pub verdict: Option<Verdict>,
    pub error: Option<String>,
}

const ACTION_LABEL_MAX: usize = 64;

impl LedgerEntry {
    /// An action that was sent.
    pub fn delivered(pid: i32, rung: Rung, action: &str) -> Self {
        LedgerEntry {
            seq: 0,
            pid,
            rung,
            action: action.chars().take(ACTION_LABEL_MAX).collect(),
            delivered: true,
            verdict: None,
            error: None,
        }
    }

    /// An action that was refused or failed before anything was sent.
    pub fn refused(pid: i32, rung: Rung, action: &str, error: &Error) -> Self {
        LedgerEntry {
            delivered: false,
            error: Some(error.to_string()),
            ..LedgerEntry::delivered(pid, rung, action)
        }
    }

    /// Attach the before-and-after verdict (`Automation::act_verified`).
    pub fn verified(mut self, verdict: Verdict) -> Self {
        self.verdict = Some(verdict);
        self
    }

    pub fn state(&self) -> LedgerState {
        if !self.delivered {
            return LedgerState::Refused;
        }
        match self.verdict {
            Some(Verdict::Effect) => LedgerState::Verified,
            Some(Verdict::NoEffect) => LedgerState::NoEffect,
            Some(Verdict::Unmeasured) | None => LedgerState::Delivered,
        }
    }
}

#[derive(Default)]
struct LedgerInner {
    seq: u64,
    apps: HashMap<i32, VecDeque<LedgerEntry>>,
}

/// A bounded action ledger per app (per pid), in memory.
pub struct ActionLedger {
    per_app: usize,
    inner: Mutex<LedgerInner>,
}

impl ActionLedger {
    /// Keep the last `per_app` entries for each app (at least one).
    pub fn new(per_app: usize) -> Self {
        ActionLedger {
            per_app: per_app.max(1),
            inner: Mutex::new(LedgerInner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, LedgerInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Append an entry and return its sequence number.
    pub fn record(&self, mut entry: LedgerEntry) -> u64 {
        let mut g = self.lock();
        g.seq += 1;
        entry.seq = g.seq;
        let seq = entry.seq;
        let list = g.apps.entry(entry.pid).or_default();
        list.push_back(entry);
        while list.len() > self.per_app {
            list.pop_front();
        }
        seq
    }

    /// The entries for one app, oldest first.
    pub fn entries(&self, pid: i32) -> Vec<LedgerEntry> {
        self.lock()
            .apps
            .get(&pid)
            .map(|l| l.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn last(&self, pid: i32) -> Option<LedgerEntry> {
        self.lock().apps.get(&pid).and_then(|l| l.back().cloned())
    }

    /// Drop an app's entries (the app exited).
    pub fn forget(&self, pid: i32) {
        self.lock().apps.remove(&pid);
    }
}

impl Default for ActionLedger {
    fn default() -> Self {
        ActionLedger::new(256)
    }
}

// ---------------------------------------------------------------------------
// One-use capture ids and the three resolution errors.
// ---------------------------------------------------------------------------

/// The one-use id of a capture. A click at a pixel carries it, so it can only land on the capture it
/// was aimed at. A counter, not a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureTicket {
    pub id: String,
    pub pid: i32,
}

#[derive(Default)]
struct TicketInner {
    next: u64,
    open: VecDeque<(u64, i32)>,
}

const TICKET_PREFIX: &str = "cap-";

/// Issues and redeems [`CaptureTicket`]s. At most `cap` stay open; the oldest is evicted first.
pub struct CaptureTickets {
    cap: usize,
    inner: Mutex<TicketInner>,
}

impl CaptureTickets {
    pub fn new(cap: usize) -> Self {
        CaptureTickets {
            cap: cap.max(1),
            inner: Mutex::new(TicketInner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, TicketInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Issue the id for a capture of `pid`'s window.
    pub fn issue(&self, pid: i32) -> CaptureTicket {
        let mut g = self.lock();
        g.next += 1;
        let n = g.next;
        g.open.push_back((n, pid));
        while g.open.len() > self.cap {
            g.open.pop_front();
        }
        CaptureTicket {
            id: format!("{TICKET_PREFIX}{n}"),
            pid,
        }
    }

    /// Spend a ticket for a click on `pid`. `UnknownSnapshot` when it was never issued, is spent or
    /// was evicted; `Invalid` (and the ticket is kept) when it belongs to another app.
    pub fn redeem(&self, id: &str, pid: i32) -> Result<()> {
        let unknown = || Error::UnknownSnapshot(id.to_string());
        let n: u64 = id
            .strip_prefix(TICKET_PREFIX)
            .and_then(|s| s.parse().ok())
            .ok_or_else(unknown)?;
        let mut g = self.lock();
        let at = g
            .open
            .iter()
            .position(|(open, _)| *open == n)
            .ok_or_else(unknown)?;
        if g.open[at].1 != pid {
            return Err(Error::Invalid("the capture belongs to another app".into()));
        }
        g.open.remove(at);
        Ok(())
    }
}

impl Default for CaptureTickets {
    fn default() -> Self {
        CaptureTickets::new(64)
    }
}

/// Why a name did not resolve to exactly one element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    /// No element matches.
    NotFound,
    /// More than one element matches; the caller must name one by id.
    Ambiguous { matches: usize },
    /// The snapshot the id came from was replaced.
    Stale,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::NotFound => write!(f, "no element matches"),
            ResolveError::Ambiguous { matches } => {
                write!(f, "{matches} elements match; name one by id")
            }
            ResolveError::Stale => write!(f, "the snapshot was replaced"),
        }
    }
}

impl From<ResolveError> for Error {
    fn from(e: ResolveError) -> Self {
        match e {
            ResolveError::NotFound => Error::NotFound(e.to_string()),
            ResolveError::Ambiguous { .. } => Error::Invalid(e.to_string()),
            ResolveError::Stale => Error::UnknownSnapshot(e.to_string()),
        }
    }
}

/// Find the one candidate whose label equals `label` (ASCII case-insensitive, trimmed) and, when
/// given, whose role equals `role`. Never picks among several: that is `Ambiguous`.
pub fn resolve_unique<'a>(
    candidates: &'a [Candidate],
    role: Option<&str>,
    label: &str,
) -> std::result::Result<&'a Candidate, ResolveError> {
    let want = label.trim();
    let mut found: Option<&Candidate> = None;
    let mut matches = 0usize;
    for c in candidates {
        let same_label = c.label.trim().eq_ignore_ascii_case(want);
        let same_role = role.is_none_or(|r| c.role.eq_ignore_ascii_case(r));
        if same_label && same_role {
            matches += 1;
            found.get_or_insert(c);
        }
    }
    match (matches, found) {
        (1, Some(c)) => Ok(c),
        (0, _) | (_, None) => Err(ResolveError::NotFound),
        (n, _) => Err(ResolveError::Ambiguous { matches: n }),
    }
}
