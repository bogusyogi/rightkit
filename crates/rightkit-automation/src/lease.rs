//! Control lease with epoch fencing and an acked input sequence (CodeRight
//! PTY-002 shape): a stale controller can never inject.
//!
//! * `acquire_lease` grants a lease on one app. Every grant gets a new, strictly
//!   increasing **epoch**; a takeover bumps it, so the previous holder is fenced.
//! * While a lease is active every input must carry a [`Fence`]
//!   `{epoch, seq}` (in `ActOptions::fence` / `DeliveryOptions::fence`). A wrong
//!   epoch is `StaleLease`; nothing executes.
//! * `seq` is the controller's input sequence. The host executes `seq ==
//!   acked + 1`, and only then advances **acked**. A retransmitted `seq <=
//!   acked` is answered `Replayed{acked_seq}` and is *not* executed again; a gap
//!   is `OutOfOrder{expected}`. The controller therefore resends from `acked + 1`
//!   after any reconnect without double-injecting.
//! * A refused input (policy, admission, risk) still consumes its `seq`: it was
//!   processed, the result says it was refused, and the controller moves on.
//! * Unfenced inputs to a leased app are refused (`Blocked`): fail closed.

use crate::model::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct LeaseRequest {
    /// Who is asking (a controller id, a CLI session id). Free text, not an authority.
    pub holder: String,
    /// The lease lapses after this long without renewal (`None` = until released).
    pub ttl: Option<Duration>,
    /// Replace a live lease held by someone else (their next input fails `StaleLease`).
    pub takeover: bool,
}

impl LeaseRequest {
    pub fn new(holder: &str) -> Self {
        LeaseRequest {
            holder: holder.into(),
            ttl: None,
            takeover: false,
        }
    }
    pub fn ttl(mut self, d: Duration) -> Self {
        self.ttl = Some(d);
        self
    }
    pub fn takeover(mut self) -> Self {
        self.takeover = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub pid: i32,
    pub holder: String,
    pub epoch: u64,
}

impl Lease {
    /// Fence for the controller's `seq`-th input (the first input is `seq` 1).
    pub fn fence(&self, seq: u64) -> Fence {
        Fence {
            epoch: self.epoch,
            seq,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fence {
    pub epoch: u64,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseStatus {
    pub pid: i32,
    pub holder: String,
    pub epoch: u64,
    /// Highest input sequence the host has processed. Resend from `acked_seq + 1`.
    pub acked_seq: u64,
    pub expires_in_ms: Option<u64>,
}

struct State {
    holder: String,
    epoch: u64,
    acked: u64,
    in_flight: bool,
    expires: Option<Instant>,
    ttl: Option<Duration>,
}

#[derive(Default)]
pub(crate) struct Leases {
    epoch: AtomicU64,
    map: Mutex<HashMap<i32, State>>,
}

/// What `admit` decided for one input.
pub(crate) enum Admitted {
    Unleased,
    Fenced { epoch: u64, seq: u64 },
}

impl Leases {
    fn live(map: &mut HashMap<i32, State>, pid: i32) -> Option<&mut State> {
        if map
            .get(&pid)
            .is_some_and(|s| s.expires.is_some_and(|e| Instant::now() >= e))
        {
            map.remove(&pid);
        }
        map.get_mut(&pid)
    }

    /// Grant; the second value is the displaced holder, if any.
    pub fn acquire(&self, pid: i32, req: &LeaseRequest) -> Result<(Lease, Option<(String, u64)>)> {
        let mut map = self.map.lock().unwrap();
        let displaced = match Self::live(&mut map, pid) {
            Some(s) if !req.takeover && s.holder != req.holder => {
                return Err(Error::LeaseHeld {
                    holder: s.holder.clone(),
                    epoch: s.epoch,
                });
            }
            Some(s) => Some((s.holder.clone(), s.epoch)),
            None => None,
        };
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        map.insert(
            pid,
            State {
                holder: req.holder.clone(),
                epoch,
                acked: 0,
                in_flight: false,
                expires: req.ttl.map(|t| Instant::now() + t),
                ttl: req.ttl,
            },
        );
        Ok((
            Lease {
                pid,
                holder: req.holder.clone(),
                epoch,
            },
            displaced,
        ))
    }

    pub fn release(&self, pid: i32, epoch: u64) -> bool {
        let mut map = self.map.lock().unwrap();
        if Self::live(&mut map, pid).is_some_and(|s| s.epoch == epoch) {
            map.remove(&pid);
            true
        } else {
            false
        }
    }

    /// Extend a ttl lease. False when the epoch is stale.
    pub fn renew(&self, pid: i32, epoch: u64) -> bool {
        let mut map = self.map.lock().unwrap();
        match Self::live(&mut map, pid) {
            Some(s) if s.epoch == epoch => {
                s.expires = s.ttl.map(|t| Instant::now() + t);
                true
            }
            _ => false,
        }
    }

    pub fn status(&self, pid: i32) -> Option<LeaseStatus> {
        let mut map = self.map.lock().unwrap();
        Self::live(&mut map, pid).map(|s| LeaseStatus {
            pid,
            holder: s.holder.clone(),
            epoch: s.epoch,
            acked_seq: s.acked,
            expires_in_ms: s
                .expires
                .map(|e| e.saturating_duration_since(Instant::now()).as_millis() as u64),
        })
    }

    pub fn all_pids(&self) -> Vec<i32> {
        self.map.lock().unwrap().keys().copied().collect()
    }

    pub fn drop_pid(&self, pid: i32) {
        self.map.lock().unwrap().remove(&pid);
    }

    pub fn admit(&self, pid: i32, fence: Option<Fence>) -> Result<Admitted> {
        let mut map = self.map.lock().unwrap();
        let st = Self::live(&mut map, pid);
        match (st, fence) {
            (None, None) => Ok(Admitted::Unleased),
            (None, Some(f)) => Err(Error::StaleLease {
                presented: f.epoch,
                current: None,
            }),
            (Some(s), None) => Err(Error::Blocked(format!(
                "pid {pid} is leased by {} (epoch {}); present a fence",
                s.holder, s.epoch
            ))),
            (Some(s), Some(f)) => {
                if f.epoch != s.epoch {
                    return Err(Error::StaleLease {
                        presented: f.epoch,
                        current: Some(s.epoch),
                    });
                }
                if f.seq <= s.acked {
                    return Err(Error::Replayed { acked_seq: s.acked });
                }
                if f.seq != s.acked + 1 {
                    return Err(Error::OutOfOrder {
                        expected: s.acked + 1,
                        got: f.seq,
                    });
                }
                if s.in_flight {
                    return Err(Error::Invalid(
                        "another input from this lease is still executing".into(),
                    ));
                }
                s.in_flight = true;
                Ok(Admitted::Fenced {
                    epoch: s.epoch,
                    seq: f.seq,
                })
            }
        }
    }

    /// The input was processed (done or refused): advance the ack. A takeover
    /// during execution leaves the new holder's state untouched.
    pub fn ack(&self, pid: i32, epoch: u64, seq: u64) {
        let mut map = self.map.lock().unwrap();
        if let Some(s) = map.get_mut(&pid) {
            if s.epoch == epoch {
                s.acked = s.acked.max(seq);
                s.in_flight = false;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hands ladder, foreground lease and step-chooser seam (Prana HND-1).
//
// Interface only. Nothing in this section runs an effect or is wired into `act`; the
// implementation lands with HND-2. Additive: the per-pid fence above is unchanged.
// ---------------------------------------------------------------------------

/// One rung of the hands ladder, cheapest and least intrusive first. Ordering is the ladder
/// order: `Api < Browser < Accessibility < Screen`. A step never goes up a rung unless the plan
/// allows it, and the rung that ran is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rung {
    /// The app's own API or in-app control channel.
    Api,
    /// A browser driven through its own automation surface (`rightkit-browser`, not this crate).
    Browser,
    /// Accessibility: AX / UIA actions on a named element.
    Accessibility,
    /// The screen: addressed or foreground input at a point. Only this rung takes the foreground.
    Screen,
}

/// The ladder from first to last.
pub const LADDER: [Rung; 4] = [Rung::Api, Rung::Browser, Rung::Accessibility, Rung::Screen];

impl Rung {
    pub fn label(self) -> &'static str {
        match self {
            Rung::Api => "api",
            Rung::Browser => "browser",
            Rung::Accessibility => "accessibility",
            Rung::Screen => "screen",
        }
    }

    /// The next rung up, or `None` at the top.
    pub fn next(self) -> Option<Rung> {
        match self {
            Rung::Api => Some(Rung::Browser),
            Rung::Browser => Some(Rung::Accessibility),
            Rung::Accessibility => Some(Rung::Screen),
            Rung::Screen => None,
        }
    }

    /// The engine tiers this rung is carried out by in this crate. `Browser` has none here: its
    /// effects run in `rightkit-browser` and are reported against this rung by the caller.
    pub fn tiers(self) -> &'static [Tier] {
        match self {
            Rung::Api => &[Tier::InApp],
            Rung::Browser => &[],
            Rung::Accessibility => &[Tier::Semantic],
            Rung::Screen => &[Tier::Targeted, Tier::Foreground],
        }
    }

    /// True when acting on this rung moves the owner's pointer or keyboard focus, so the
    /// foreground lease must be held first.
    pub fn needs_foreground(self) -> bool {
        matches!(self, Rung::Screen)
    }
}

/// How far up the ladder a task may go: the rungs from `Api` up to and including `max`.
#[derive(Clone)]
pub struct LadderPlan {
    pub max: Rung,
    /// The step chooser. `None` (the default) means no chooser is installed.
    pub chooser: Option<Arc<dyn StepChooser>>,
}

impl LadderPlan {
    pub fn up_to(max: Rung) -> Self {
        LadderPlan { max, chooser: None }
    }
    pub fn chooser(mut self, chooser: Arc<dyn StepChooser>) -> Self {
        self.chooser = Some(chooser);
        self
    }
    /// The rungs this plan may use, in ladder order.
    pub fn rungs(&self) -> impl Iterator<Item = Rung> + '_ {
        LADDER.iter().copied().take_while(move |r| *r <= self.max)
    }
    pub fn allows(&self, rung: Rung) -> bool {
        rung <= self.max
    }
}

/// Who holds the one foreground, as the overlay shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForegroundState {
    /// Nobody: the owner has it and no agent step is using it.
    Free,
    /// An agent holds it. `rung` is the rung of the step it is running.
    Held {
        holder: String,
        epoch: u64,
        rung: Rung,
    },
    /// The owner used the keyboard or mouse during a held step. The step is stopped and the
    /// lease stays parked until [`ForegroundLease::resolve`] says what happens next.
    TakenBack { holder: String, epoch: u64 },
}

/// What happens to a step the owner interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnTakeback {
    /// Re-check the target (freshness guard), then carry on from the same step.
    Resume,
    /// Ask the owner before doing anything more.
    Ask,
    /// Drop the lease; the task stops.
    Abandon,
}

/// A granted foreground lease. The epoch fences a stale holder, as for [`Lease`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundGrant {
    pub holder: String,
    pub epoch: u64,
}

/// One holder of the foreground for the whole machine (not per app). The owner's own input takes
/// it back at once and always wins: an agent can never take it from the owner, and
/// `LeaseRequest::takeover` only displaces another agent. Implemented in HND-2.
pub trait ForegroundLease: Send + Sync {
    /// Who holds the foreground now (the overlay reads this).
    fn state(&self) -> ForegroundState;

    /// Take the foreground for a step on `rung`. `Error::LeaseHeld` when another agent holds it,
    /// `Error::UserInControl` while the owner has it (taken back and not yet resolved).
    fn acquire(&self, request: &LeaseRequest, rung: Rung) -> Result<ForegroundGrant>;

    /// Extend a ttl lease. False when the epoch is stale.
    fn renew(&self, epoch: u64) -> bool;

    /// Give the foreground back. False when the epoch is stale.
    fn release(&self, epoch: u64) -> bool;

    /// The owner's input arrived: park the lease as `TakenBack`. Called from the input-watch
    /// side, never by the agent. Returns false when nothing was held.
    fn take_back(&self) -> bool;

    /// Decide a `TakenBack` lease. `Resume` re-holds it under the same epoch, `Abandon` releases
    /// it, `Ask` leaves it parked until the owner answers. `Error::StaleLease` on a wrong epoch.
    fn resolve(&self, epoch: u64, outcome: OnTakeback) -> Result<ForegroundState>;
}

/// One element a step may act on, taken from the current accessibility snapshot. The chooser
/// sees only these fields; it never sees values, text content or secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The snapshot's stable element id.
    pub id: String,
    pub role: String,
    pub label: String,
}

/// What the chooser is asked about: the goal, the rung and the closed list.
#[derive(Debug, Clone)]
pub struct StepContext<'a> {
    pub goal: &'a str,
    pub rung: Rung,
    /// Steps already taken for this goal.
    pub step: u32,
    /// The only elements a pick may name, already filtered by the deny list.
    pub candidates: &'a [Candidate],
}

/// The chooser's answer. It never types, approves or presses a denied label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepVerdict {
    /// Act on this candidate id.
    Pick {
        id: String,
    },
    Done,
    Stuck,
    /// The step would destroy or send something: code stops and asks the owner.
    Destructive,
    /// The step needs text the chooser may not supply: code asks for it.
    NeedsText,
}

impl StepVerdict {
    /// Close the list: a pick that names no candidate becomes `Stuck`. Code calls this on every
    /// verdict before acting, then applies the deny list, thresholds and budgets itself.
    pub fn checked(self, candidates: &[Candidate]) -> StepVerdict {
        let unknown =
            matches!(&self, StepVerdict::Pick { id } if !candidates.iter().any(|c| c.id == *id));
        if unknown {
            StepVerdict::Stuck
        } else {
            self
        }
    }
}

/// The seam where a trained step chooser plugs in later. None is installed by default.
pub trait StepChooser: Send + Sync {
    fn choose(&self, context: &StepContext<'_>) -> StepVerdict;
}
