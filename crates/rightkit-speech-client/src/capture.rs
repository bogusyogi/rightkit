//! Capture ownership (protocol minor 4): who may hold the microphone, who preempts whom, and
//! how a stuck owner is fenced. The rules live here once so every speech host and every
//! client reads the same ones.
//!
//! One capture mode is active at a time. Priority: HeardRight dictation, then a Pulse
//! conversation, then batch. A meeting is never silently preempted: dictation takes it only
//! with an explicit confirmation, and nothing else takes it.
//!
//! [`CaptureArbiter`] is the reference state machine for a host. It owns no I/O and reads no
//! clock: the caller passes `now_ms`, so tests and hosts agree on every transition.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// How often an owner should send a heartbeat.
pub const CAPTURE_HEARTBEAT_MS: u64 = 2_000;
/// An owner silent for this long is fenced.
pub const CAPTURE_LEASE_MS: u64 = 6_000;
/// A preemptor's claim on a capture that is being released lapses after this long.
pub const CAPTURE_RESERVATION_MS: u64 = 6_000;

/// What a capture is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureRole {
    /// HeardRight dictation: the highest priority.
    HeardRightDictation,
    /// A Pulse conversation.
    PulseConversation,
    /// A meeting recording. Never silently preempted.
    Meeting,
    /// Batch capture: the lowest priority.
    Batch,
}

impl CaptureRole {
    /// The wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HeardRightDictation => "heard_right_dictation",
            Self::PulseConversation => "pulse_conversation",
            Self::Meeting => "meeting",
            Self::Batch => "batch",
        }
    }
    pub fn from_wire(s: &str) -> Option<Self> {
        [
            Self::HeardRightDictation,
            Self::PulseConversation,
            Self::Meeting,
            Self::Batch,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
    }
    /// Priority rank, lower wins. A meeting has none: it is outside the ordering.
    fn rank(self) -> Option<u8> {
        match self {
            Self::HeardRightDictation => Some(0),
            Self::PulseConversation => Some(1),
            Self::Batch => Some(2),
            Self::Meeting => None,
        }
    }
    /// Whether `self` has strictly higher priority than `other`. A meeting outranks nothing
    /// and is outranked by nothing here; [`decide`] handles it separately.
    pub fn outranks(self, other: Self) -> bool {
        matches!((self.rank(), other.rank()), (Some(a), Some(b)) if a < b)
    }
}

/// One capture owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureOwner {
    pub role: CaptureRole,
    /// Stable id of the owning session; the key for heartbeat, release and cancel.
    pub owner_id: String,
    pub pid: u32,
}

/// The rule for a request against the current capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Nothing is capturing.
    Free,
    /// The requester outranks the owner: the owner must release at once.
    Preempt,
    /// The owner is a meeting and the requester is dictation without a confirmation.
    ConfirmRequired,
    /// The owner keeps the capture.
    Busy,
}

/// Decide `requested` against the active role. `confirmed` is the user's explicit yes to
/// ending a meeting for dictation; it changes nothing else.
pub fn decide(
    active: Option<CaptureRole>,
    requested: CaptureRole,
    confirmed: bool,
) -> CaptureDecision {
    let Some(active) = active else {
        return CaptureDecision::Free;
    };
    if active == CaptureRole::Meeting {
        return match (requested, confirmed) {
            (CaptureRole::HeardRightDictation, true) => CaptureDecision::Preempt,
            (CaptureRole::HeardRightDictation, false) => CaptureDecision::ConfirmRequired,
            _ => CaptureDecision::Busy,
        };
    }
    if requested.outranks(active) {
        CaptureDecision::Preempt
    } else {
        CaptureDecision::Busy
    }
}

/// A capture request on the wire (`capture_control` frames).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureCommand {
    /// Ask for the capture. `confirm_preempt` carries the user's confirmation to end a meeting.
    Acquire {
        owner: CaptureOwner,
        confirm_preempt: bool,
    },
    /// The owner is alive. Send every [`CAPTURE_HEARTBEAT_MS`].
    Heartbeat { owner_id: String },
    /// The owner has stopped capturing.
    Release { owner_id: String },
    /// Stop: close the capture and discard pending uploads. The sender does not wait for a reply.
    Cancel { owner_id: String },
}

pub(crate) const KIND_ACQUIRE: &str = "capture_acquire";
pub(crate) const KIND_HEARTBEAT: &str = "capture_heartbeat";
pub(crate) const KIND_RELEASE: &str = "capture_release";
pub(crate) const KIND_CANCEL: &str = "capture_cancel";
pub(crate) const KIND_STATE: &str = "capture_state";

impl CaptureCommand {
    pub(crate) fn to_payload(&self) -> Value {
        match self {
            Self::Acquire {
                owner,
                confirm_preempt,
            } => json!({
                "kind": KIND_ACQUIRE,
                "role": owner.role.as_str(),
                "owner_id": owner.owner_id,
                "pid": owner.pid,
                "confirm_preempt": confirm_preempt,
            }),
            Self::Heartbeat { owner_id } => json!({"kind": KIND_HEARTBEAT, "owner_id": owner_id}),
            Self::Release { owner_id } => json!({"kind": KIND_RELEASE, "owner_id": owner_id}),
            Self::Cancel { owner_id } => json!({"kind": KIND_CANCEL, "owner_id": owner_id}),
        }
    }

    pub(crate) fn from_payload(kind: &str, payload: &Value) -> Option<Self> {
        let owner_id = payload
            .get("owner_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())?
            .to_string();
        match kind {
            KIND_ACQUIRE => Some(Self::Acquire {
                owner: CaptureOwner {
                    role: CaptureRole::from_wire(payload.get("role")?.as_str()?)?,
                    owner_id,
                    pid: u32::try_from(payload.get("pid")?.as_u64()?).ok()?,
                },
                confirm_preempt: payload
                    .get("confirm_preempt")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            KIND_HEARTBEAT => Some(Self::Heartbeat { owner_id }),
            KIND_RELEASE => Some(Self::Release { owner_id }),
            KIND_CANCEL => Some(Self::Cancel { owner_id }),
            _ => None,
        }
    }
}

/// The host's answer to a capture command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureStatus {
    /// The requester holds the capture.
    Granted,
    /// The owner (`owner`) is releasing for a higher-priority requester; retry after it releases.
    Preempting,
    /// The owner is a meeting; send the acquire again with `confirm_preempt` after asking the user.
    ConfirmRequired,
    /// `owner` keeps the capture.
    Busy,
    /// `owner` missed its heartbeats and is fenced. The capture stays with it until release is proven.
    Fenced,
    /// Heartbeat accepted.
    Ok,
    /// Heartbeat refused: this owner is being preempted. Release at once and close pending uploads.
    Preempted,
    /// Released. `owner` is the requester that now holds the capture, if any.
    Released,
    /// The sender is not the owner. Nothing changed.
    NotOwner,
}

impl CaptureStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Preempting => "preempting",
            Self::ConfirmRequired => "confirm_required",
            Self::Busy => "busy",
            Self::Fenced => "fenced",
            Self::Ok => "ok",
            Self::Preempted => "preempted",
            Self::Released => "released",
            Self::NotOwner => "not_owner",
        }
    }
    pub fn from_wire(s: &str) -> Option<Self> {
        [
            Self::Granted,
            Self::Preempting,
            Self::ConfirmRequired,
            Self::Busy,
            Self::Fenced,
            Self::Ok,
            Self::Preempted,
            Self::Released,
            Self::NotOwner,
        ]
        .into_iter()
        .find(|s2| s2.as_str() == s)
    }
}

/// A `capture_state` reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureReply {
    pub status: CaptureStatus,
    /// The other party the status is about, when there is one (see [`CaptureStatus`]).
    pub owner: Option<CaptureOwner>,
}

impl CaptureReply {
    pub(crate) fn to_payload(&self) -> Value {
        json!({"kind": KIND_STATE, "status": self.status.as_str(), "owner": self.owner})
    }
    pub(crate) fn from_payload(payload: &Value) -> Option<Self> {
        (payload.get("kind").and_then(Value::as_str) == Some(KIND_STATE)).then_some(())?;
        Some(Self {
            status: CaptureStatus::from_wire(payload.get("status")?.as_str()?)?,
            owner: payload
                .get("owner")
                .filter(|o| !o.is_null())
                .and_then(|o| serde_json::from_value(o.clone()).ok()),
        })
    }
}

impl From<&AcquireOutcome> for CaptureReply {
    fn from(outcome: &AcquireOutcome) -> Self {
        let (status, owner) = match outcome {
            AcquireOutcome::Granted => (CaptureStatus::Granted, None),
            AcquireOutcome::Preempting { victim } => {
                (CaptureStatus::Preempting, Some(victim.clone()))
            }
            AcquireOutcome::ConfirmRequired { owner } => {
                (CaptureStatus::ConfirmRequired, Some(owner.clone()))
            }
            AcquireOutcome::Busy { owner } => (CaptureStatus::Busy, Some(owner.clone())),
            AcquireOutcome::Fenced { owner } => (CaptureStatus::Fenced, Some(owner.clone())),
        };
        Self { status, owner }
    }
}

impl From<&HeartbeatOutcome> for CaptureReply {
    fn from(outcome: &HeartbeatOutcome) -> Self {
        let status = match outcome {
            HeartbeatOutcome::Ok => CaptureStatus::Ok,
            HeartbeatOutcome::Preempted => CaptureStatus::Preempted,
            HeartbeatOutcome::Fenced => CaptureStatus::Fenced,
            HeartbeatOutcome::NotOwner => CaptureStatus::NotOwner,
        };
        Self {
            status,
            owner: None,
        }
    }
}

impl From<&ReleaseOutcome> for CaptureReply {
    fn from(outcome: &ReleaseOutcome) -> Self {
        match outcome {
            ReleaseOutcome::Released { handoff_to, .. } => Self {
                status: CaptureStatus::Released,
                owner: handoff_to.clone(),
            },
            ReleaseOutcome::StillFenced { owner } => Self {
                status: CaptureStatus::Fenced,
                owner: Some(owner.clone()),
            },
            ReleaseOutcome::NotOwner => Self {
                status: CaptureStatus::NotOwner,
                owner: None,
            },
        }
    }
}

/// Where the current owner stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePhase {
    /// Capturing and heartbeating.
    Active,
    /// A higher-priority requester is waiting; the owner has been told to release at once.
    Preempting,
    /// The owner missed its heartbeats. Nobody else gets the capture until release is proven.
    Fenced,
}

/// The result of [`CaptureArbiter::acquire`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcquireOutcome {
    /// The requester holds the capture (also for an owner asking again).
    Granted,
    /// `victim` must release; the requester is next and gets the capture the moment it does.
    Preempting { victim: CaptureOwner },
    /// `owner` is a meeting. Ask the user, then acquire again with the confirmation.
    ConfirmRequired { owner: CaptureOwner },
    /// `owner` keeps the capture.
    Busy { owner: CaptureOwner },
    /// `owner` is fenced and the capture is not free until its release is proven.
    Fenced { owner: CaptureOwner },
}

/// The result of [`CaptureArbiter::heartbeat`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeartbeatOutcome {
    Ok,
    /// The owner is being preempted: release at once and close pending uploads.
    Preempted,
    /// The lease lapsed. A late heartbeat does not revive the owner.
    Fenced,
    NotOwner,
}

/// The result of [`CaptureArbiter::release`], [`CaptureArbiter::cancel`] and [`CaptureArbiter::prove_release`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseOutcome {
    /// The capture is free, or went at once to the waiting requester `handoff_to`.
    /// `discarded_pending` is true when pending uploads are to be closed without waiting.
    Released {
        handoff_to: Option<CaptureOwner>,
        discarded_pending: bool,
    },
    /// The owner is fenced and its own word is not proof. The host must prove release
    /// (the process is gone or the device is closed) and call [`CaptureArbiter::prove_release`].
    StillFenced {
        owner: CaptureOwner,
    },
    NotOwner,
}

#[derive(Debug, Clone)]
struct Held {
    owner: CaptureOwner,
    phase: CapturePhase,
    /// Last heartbeat; for a preempted owner, the time it was told to release.
    since_ms: u64,
}

#[derive(Debug, Clone)]
struct Reservation {
    owner: CaptureOwner,
    at_ms: u64,
}

/// Single-owner capture arbitration. Not thread-safe by itself: a host keeps it behind its own lock.
#[derive(Debug, Clone, Default)]
pub struct CaptureArbiter {
    held: Option<Held>,
    reserved: Option<Reservation>,
}

impl CaptureArbiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// The current owner, in any phase.
    pub fn current(&self) -> Option<&CaptureOwner> {
        self.held.as_ref().map(|h| &h.owner)
    }

    /// The current owner's phase. Call [`tick`](Self::tick) first for an up-to-date answer.
    pub fn phase(&self) -> Option<CapturePhase> {
        self.held.as_ref().map(|h| h.phase)
    }

    /// Fence an owner whose lease lapsed and drop a stale reservation. Every other method
    /// calls this first, so a host only needs it to answer a status query between commands.
    pub fn tick(&mut self, now_ms: u64) {
        if let Some(h) = self.held.as_mut() {
            if h.phase != CapturePhase::Fenced
                && now_ms.saturating_sub(h.since_ms) >= CAPTURE_LEASE_MS
            {
                h.phase = CapturePhase::Fenced;
            }
        }
        if self
            .reserved
            .as_ref()
            .is_some_and(|r| now_ms.saturating_sub(r.at_ms) >= CAPTURE_RESERVATION_MS)
        {
            self.reserved = None;
        }
    }

    /// Ask for the capture for `who`. `confirmed` is the user's confirmation to end a meeting for dictation.
    pub fn acquire(&mut self, who: CaptureOwner, confirmed: bool, now_ms: u64) -> AcquireOutcome {
        self.tick(now_ms);
        let Some(held) = self.held.clone() else {
            if let Some(r) = &self.reserved {
                if r.owner.owner_id != who.owner_id && !who.role.outranks(r.owner.role) {
                    return AcquireOutcome::Busy {
                        owner: r.owner.clone(),
                    };
                }
            }
            self.reserved = None;
            self.held = Some(Held {
                owner: who,
                phase: CapturePhase::Active,
                since_ms: now_ms,
            });
            return AcquireOutcome::Granted;
        };
        if held.owner.owner_id == who.owner_id {
            return match held.phase {
                CapturePhase::Active => {
                    if let Some(h) = self.held.as_mut() {
                        h.since_ms = now_ms;
                    }
                    AcquireOutcome::Granted
                }
                CapturePhase::Preempting => AcquireOutcome::Preempting { victim: held.owner },
                CapturePhase::Fenced => AcquireOutcome::Fenced { owner: held.owner },
            };
        }
        match held.phase {
            CapturePhase::Fenced => AcquireOutcome::Fenced { owner: held.owner },
            CapturePhase::Preempting => {
                let waiting = self.reserved.as_ref().map(|r| r.owner.clone());
                match waiting {
                    Some(w) if w.owner_id == who.owner_id => {
                        AcquireOutcome::Preempting { victim: held.owner }
                    }
                    Some(w) if who.role.outranks(w.role) => {
                        self.reserved = Some(Reservation {
                            owner: who,
                            at_ms: now_ms,
                        });
                        AcquireOutcome::Preempting { victim: held.owner }
                    }
                    _ => AcquireOutcome::Busy { owner: held.owner },
                }
            }
            CapturePhase::Active => match decide(Some(held.owner.role), who.role, confirmed) {
                CaptureDecision::Preempt => {
                    self.held = Some(Held {
                        owner: held.owner.clone(),
                        phase: CapturePhase::Preempting,
                        since_ms: now_ms,
                    });
                    self.reserved = Some(Reservation {
                        owner: who,
                        at_ms: now_ms,
                    });
                    AcquireOutcome::Preempting { victim: held.owner }
                }
                CaptureDecision::ConfirmRequired => {
                    AcquireOutcome::ConfirmRequired { owner: held.owner }
                }
                CaptureDecision::Busy | CaptureDecision::Free => {
                    AcquireOutcome::Busy { owner: held.owner }
                }
            },
        }
    }

    /// The owner is alive. A preempted owner learns it here and must release at once.
    pub fn heartbeat(&mut self, owner_id: &str, now_ms: u64) -> HeartbeatOutcome {
        self.tick(now_ms);
        match self.held.as_mut() {
            Some(h) if h.owner.owner_id == owner_id => match h.phase {
                CapturePhase::Active => {
                    h.since_ms = now_ms;
                    HeartbeatOutcome::Ok
                }
                CapturePhase::Preempting => HeartbeatOutcome::Preempted,
                CapturePhase::Fenced => HeartbeatOutcome::Fenced,
            },
            _ => HeartbeatOutcome::NotOwner,
        }
    }

    /// The owner says it stopped capturing. Proof enough for an active or preempted owner;
    /// not for a fenced one (see [`ReleaseOutcome::StillFenced`]).
    pub fn release(&mut self, owner_id: &str, now_ms: u64) -> ReleaseOutcome {
        self.finish(owner_id, now_ms, false)
    }

    /// Stop: like [`release`](Self::release), and the host closes pending uploads without waiting.
    pub fn cancel(&mut self, owner_id: &str, now_ms: u64) -> ReleaseOutcome {
        self.finish(owner_id, now_ms, true)
    }

    fn finish(&mut self, owner_id: &str, now_ms: u64, discard: bool) -> ReleaseOutcome {
        self.tick(now_ms);
        let Some(held) = self.held.as_ref() else {
            return ReleaseOutcome::NotOwner;
        };
        if held.owner.owner_id != owner_id {
            return ReleaseOutcome::NotOwner;
        }
        if held.phase == CapturePhase::Fenced {
            return ReleaseOutcome::StillFenced {
                owner: held.owner.clone(),
            };
        }
        self.clear(now_ms, discard)
    }

    /// The host has proven the owner no longer captures (its process is gone, or the device is
    /// closed). The only way out of the fenced phase. Pending uploads are discarded.
    pub fn prove_release(&mut self, owner_id: &str, now_ms: u64) -> ReleaseOutcome {
        self.tick(now_ms);
        let ours = self
            .held
            .as_ref()
            .is_some_and(|h| h.owner.owner_id == owner_id);
        if ours {
            self.clear(now_ms, true)
        } else {
            ReleaseOutcome::NotOwner
        }
    }

    fn clear(&mut self, now_ms: u64, discarded_pending: bool) -> ReleaseOutcome {
        self.held = None;
        let handoff_to = self.reserved.take().map(|r| r.owner);
        if let Some(next) = &handoff_to {
            self.held = Some(Held {
                owner: next.clone(),
                phase: CapturePhase::Active,
                since_ms: now_ms,
            });
        }
        ReleaseOutcome::Released {
            handoff_to,
            discarded_pending,
        }
    }

    /// Apply a wire command and return the reply. `now_ms` is the host's clock.
    pub fn apply(&mut self, command: &CaptureCommand, now_ms: u64) -> CaptureReply {
        match command {
            CaptureCommand::Acquire {
                owner,
                confirm_preempt,
            } => CaptureReply::from(&self.acquire(owner.clone(), *confirm_preempt, now_ms)),
            CaptureCommand::Heartbeat { owner_id } => {
                CaptureReply::from(&self.heartbeat(owner_id, now_ms))
            }
            CaptureCommand::Release { owner_id } => {
                CaptureReply::from(&self.release(owner_id, now_ms))
            }
            CaptureCommand::Cancel { owner_id } => {
                CaptureReply::from(&self.cancel(owner_id, now_ms))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{ExtendedRequest, ServiceEnvelope, SCHEMA_CAPTURE};

    const DICTATION: CaptureRole = CaptureRole::HeardRightDictation;
    const PULSE: CaptureRole = CaptureRole::PulseConversation;
    const MEETING: CaptureRole = CaptureRole::Meeting;
    const BATCH: CaptureRole = CaptureRole::Batch;

    fn owner(role: CaptureRole, owner_id: &str) -> CaptureOwner {
        CaptureOwner {
            role,
            owner_id: owner_id.into(),
            pid: 1,
        }
    }

    #[test]
    fn priority_is_dictation_then_pulse_then_batch_and_a_meeting_is_outside_it() {
        assert!(DICTATION.outranks(PULSE) && DICTATION.outranks(BATCH) && PULSE.outranks(BATCH));
        assert!(!BATCH.outranks(PULSE) && !PULSE.outranks(DICTATION) && !PULSE.outranks(PULSE));
        for other in [DICTATION, PULSE, BATCH, MEETING] {
            assert!(!MEETING.outranks(other) && !other.outranks(MEETING));
        }
        for role in [DICTATION, PULSE, MEETING, BATCH] {
            assert_eq!(CaptureRole::from_wire(role.as_str()), Some(role));
            assert_eq!(serde_json::to_value(role).unwrap(), role.as_str());
        }
        assert_eq!(CaptureRole::from_wire("bogus"), None);
    }

    #[test]
    fn decide_preempts_downward_only_and_never_silently_takes_a_meeting() {
        use CaptureDecision::*;
        assert_eq!(decide(None, BATCH, false), Free);
        assert_eq!(decide(Some(PULSE), DICTATION, false), Preempt);
        assert_eq!(decide(Some(BATCH), PULSE, false), Preempt);
        assert_eq!(decide(Some(DICTATION), PULSE, false), Busy);
        assert_eq!(decide(Some(PULSE), PULSE, false), Busy);
        assert_eq!(decide(Some(PULSE), MEETING, true), Busy);
        assert_eq!(decide(Some(MEETING), DICTATION, false), ConfirmRequired);
        assert_eq!(decide(Some(MEETING), DICTATION, true), Preempt);
        for requester in [PULSE, BATCH, MEETING] {
            assert_eq!(decide(Some(MEETING), requester, true), Busy);
        }
    }

    #[test]
    fn dictation_preempts_a_pulse_conversation_and_gets_the_capture_the_moment_pulse_releases() {
        let mut a = CaptureArbiter::new();
        let pulse = owner(PULSE, "pulse-1");
        let dictation = owner(DICTATION, "hr-1");
        assert_eq!(a.acquire(pulse.clone(), false, 0), AcquireOutcome::Granted);
        // One mode at a time: a second Pulse session is refused.
        assert_eq!(
            a.acquire(owner(PULSE, "pulse-2"), false, 10),
            AcquireOutcome::Busy {
                owner: pulse.clone()
            }
        );
        assert_eq!(
            a.acquire(dictation.clone(), false, 20),
            AcquireOutcome::Preempting {
                victim: pulse.clone()
            }
        );
        assert_eq!(a.phase(), Some(CapturePhase::Preempting));
        // Pulse learns it on its next heartbeat and must release at once.
        assert_eq!(a.heartbeat("pulse-1", 30), HeartbeatOutcome::Preempted);
        // A lower-priority requester cannot slip in while the handoff is pending.
        assert_eq!(
            a.acquire(owner(BATCH, "batch-1"), false, 40),
            AcquireOutcome::Busy {
                owner: pulse.clone()
            }
        );
        assert_eq!(
            a.release("pulse-1", 50),
            ReleaseOutcome::Released {
                handoff_to: Some(dictation.clone()),
                discarded_pending: false
            }
        );
        assert_eq!(a.current(), Some(&dictation));
        assert_eq!(a.phase(), Some(CapturePhase::Active));
        assert_eq!(a.heartbeat("hr-1", 60), HeartbeatOutcome::Ok);
    }

    #[test]
    fn stop_hands_the_capture_to_the_waiting_preemptor_who_can_itself_be_preempted() {
        let mut a = CaptureArbiter::new();
        a.acquire(owner(BATCH, "b"), false, 0);
        a.acquire(owner(PULSE, "p"), false, 1);
        // The Batch owner stops with the preemptor's request already recorded: it goes to Pulse.
        match a.cancel("b", 2) {
            ReleaseOutcome::Released {
                handoff_to: Some(next),
                discarded_pending: true,
            } => assert_eq!(next.owner_id, "p"),
            other => panic!("{other:?}"),
        }
        // Dictation outranks the held Pulse capture and preempts it in turn.
        assert!(matches!(
            a.acquire(owner(DICTATION, "d"), false, 3),
            AcquireOutcome::Preempting { .. }
        ));
    }

    #[test]
    fn a_higher_priority_requester_replaces_a_waiting_preemptor() {
        let mut a = CaptureArbiter::new();
        a.acquire(owner(BATCH, "b"), false, 0);
        assert!(matches!(
            a.acquire(owner(PULSE, "p"), false, 1),
            AcquireOutcome::Preempting { .. }
        ));
        assert!(matches!(
            a.acquire(owner(DICTATION, "d"), false, 2),
            AcquireOutcome::Preempting { .. }
        ));
        match a.release("b", 3) {
            ReleaseOutcome::Released {
                handoff_to: Some(next),
                ..
            } => assert_eq!(next.owner_id, "d"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_meeting_is_never_silently_preempted() {
        let mut a = CaptureArbiter::new();
        let meeting = owner(MEETING, "m");
        a.acquire(meeting.clone(), false, 0);
        for role in [PULSE, BATCH, MEETING] {
            assert_eq!(
                a.acquire(owner(role, "x"), true, 1),
                AcquireOutcome::Busy {
                    owner: meeting.clone()
                }
            );
        }
        assert_eq!(
            a.acquire(owner(DICTATION, "d"), false, 2),
            AcquireOutcome::ConfirmRequired {
                owner: meeting.clone()
            }
        );
        assert_eq!(a.current(), Some(&meeting));
        assert_eq!(a.phase(), Some(CapturePhase::Active));
        assert_eq!(a.heartbeat("m", 3), HeartbeatOutcome::Ok);
        assert!(matches!(
            a.acquire(owner(DICTATION, "d"), true, 4),
            AcquireOutcome::Preempting { victim } if victim == meeting
        ));
    }

    #[test]
    fn heartbeat_expiry_fences_the_owner_and_only_proven_release_frees_the_capture() {
        let mut a = CaptureArbiter::new();
        let pulse = owner(PULSE, "pulse-1");
        a.acquire(pulse.clone(), false, 0);
        assert_eq!(
            a.heartbeat("pulse-1", CAPTURE_HEARTBEAT_MS),
            HeartbeatOutcome::Ok
        );
        let silent_until = CAPTURE_HEARTBEAT_MS + CAPTURE_LEASE_MS;
        assert_eq!(
            a.heartbeat("pulse-1", silent_until - 1),
            HeartbeatOutcome::Ok,
            "a heartbeat inside the lease keeps it"
        );
        let lapsed = silent_until - 1 + CAPTURE_LEASE_MS;
        a.tick(lapsed);
        assert_eq!(a.phase(), Some(CapturePhase::Fenced));
        // A late heartbeat does not revive the owner.
        assert_eq!(a.heartbeat("pulse-1", lapsed + 1), HeartbeatOutcome::Fenced);
        // Nobody else gets the mic, whatever their priority.
        for (i, role) in [DICTATION, PULSE, BATCH].into_iter().enumerate() {
            assert_eq!(
                a.acquire(owner(role, &format!("x{i}")), true, lapsed + 2),
                AcquireOutcome::Fenced {
                    owner: pulse.clone()
                }
            );
        }
        // The fenced owner's own release frame is not proof.
        assert_eq!(
            a.release("pulse-1", lapsed + 3),
            ReleaseOutcome::StillFenced {
                owner: pulse.clone()
            }
        );
        assert_eq!(
            a.cancel("pulse-1", lapsed + 3),
            ReleaseOutcome::StillFenced {
                owner: pulse.clone()
            }
        );
        assert_eq!(a.current(), Some(&pulse));
        // Proof (process gone, device closed) frees it.
        assert_eq!(
            a.prove_release("pulse-1", lapsed + 4),
            ReleaseOutcome::Released {
                handoff_to: None,
                discarded_pending: true
            }
        );
        assert_eq!(a.current(), None);
        assert_eq!(
            a.acquire(owner(DICTATION, "d"), false, lapsed + 5),
            AcquireOutcome::Granted
        );
    }

    #[test]
    fn a_preemptor_waits_through_a_fence_and_gets_the_capture_on_proof() {
        let mut a = CaptureArbiter::new();
        a.acquire(owner(PULSE, "p"), false, 0);
        assert!(matches!(
            a.acquire(owner(DICTATION, "d"), false, 1),
            AcquireOutcome::Preempting { .. }
        ));
        // Pulse never answers the preemption: the lease runs from the moment it was told.
        a.tick(1 + CAPTURE_LEASE_MS);
        assert_eq!(a.phase(), Some(CapturePhase::Fenced));
        assert!(matches!(
            a.acquire(owner(DICTATION, "d"), false, 2 + CAPTURE_LEASE_MS),
            AcquireOutcome::Fenced { .. }
        ));
        // The reservation lapsed with the lease; proof of release frees the capture for anyone.
        match a.prove_release("p", 3 + CAPTURE_LEASE_MS) {
            ReleaseOutcome::Released {
                handoff_to: None, ..
            } => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn release_cancel_and_heartbeat_from_a_non_owner_change_nothing() {
        let mut a = CaptureArbiter::new();
        assert_eq!(a.release("nobody", 0), ReleaseOutcome::NotOwner);
        assert_eq!(a.heartbeat("nobody", 0), HeartbeatOutcome::NotOwner);
        a.acquire(owner(PULSE, "p"), false, 0);
        assert_eq!(a.cancel("other", 1), ReleaseOutcome::NotOwner);
        assert_eq!(a.prove_release("other", 1), ReleaseOutcome::NotOwner);
        assert_eq!(a.current().map(|o| o.owner_id.as_str()), Some("p"));
        // Asking again as the owner is idempotent and refreshes the lease.
        assert_eq!(
            a.acquire(owner(PULSE, "p"), false, 2),
            AcquireOutcome::Granted
        );
    }

    #[test]
    fn stop_discards_pending_uploads_and_a_plain_release_does_not() {
        let mut a = CaptureArbiter::new();
        a.acquire(owner(PULSE, "p"), false, 0);
        assert_eq!(
            a.cancel("p", 1),
            ReleaseOutcome::Released {
                handoff_to: None,
                discarded_pending: true
            }
        );
        a.acquire(owner(PULSE, "p"), false, 2);
        assert_eq!(
            a.release("p", 3),
            ReleaseOutcome::Released {
                handoff_to: None,
                discarded_pending: false
            }
        );
    }

    #[test]
    fn capture_commands_and_replies_round_trip_through_frames() {
        let commands = [
            CaptureCommand::Acquire {
                owner: owner(PULSE, "p"),
                confirm_preempt: false,
            },
            CaptureCommand::Acquire {
                owner: owner(DICTATION, "d"),
                confirm_preempt: true,
            },
            CaptureCommand::Heartbeat {
                owner_id: "p".into(),
            },
            CaptureCommand::Release {
                owner_id: "p".into(),
            },
            CaptureCommand::Cancel {
                owner_id: "p".into(),
            },
        ];
        for command in commands {
            let frame = ServiceEnvelope::capture_request("r1", "t", &command);
            assert_eq!(frame.schema_name, SCHEMA_CAPTURE);
            assert_eq!(frame.validate_envelope(), Ok(()));
            assert_eq!(
                frame.request_extended(),
                Ok(ExtendedRequest::Capture(command))
            );
        }
        let reply = CaptureReply {
            status: CaptureStatus::Preempting,
            owner: Some(owner(PULSE, "p")),
        };
        let frame = ServiceEnvelope::capture_state_frame("r1", "t", &reply);
        assert_eq!(frame.capture_reply(), Some(reply));
        let bare = ServiceEnvelope::capture_state_frame(
            "r1",
            "t",
            &CaptureReply {
                status: CaptureStatus::Ok,
                owner: None,
            },
        );
        assert_eq!(bare.capture_reply().map(|r| r.owner), Some(None));
        // Every status survives its wire spelling.
        for status in [
            CaptureStatus::Granted,
            CaptureStatus::Preempting,
            CaptureStatus::ConfirmRequired,
            CaptureStatus::Busy,
            CaptureStatus::Fenced,
            CaptureStatus::Ok,
            CaptureStatus::Preempted,
            CaptureStatus::Released,
            CaptureStatus::NotOwner,
        ] {
            assert_eq!(CaptureStatus::from_wire(status.as_str()), Some(status));
        }
    }

    #[test]
    fn malformed_capture_and_cancel_frames_are_rejected_not_guessed() {
        let mut frame = ServiceEnvelope::capture_request(
            "r",
            "t",
            &CaptureCommand::Heartbeat {
                owner_id: "p".into(),
            },
        );
        frame.payload = Some(serde_json::json!({"kind": "capture_heartbeat", "owner_id": ""}));
        assert_eq!(frame.request_extended(), Err("invalid capture command"));
        frame.payload = Some(serde_json::json!({"kind": "capture_dance", "owner_id": "p"}));
        assert_eq!(frame.request_extended(), Err("invalid capture command"));
        frame.payload = Some(serde_json::json!({
            "kind": "capture_acquire", "role": "bogus", "owner_id": "p", "pid": 1
        }));
        assert_eq!(frame.request_extended(), Err("invalid capture command"));
        let mut cancel = ServiceEnvelope::cancel_job("r", "t", "job-1");
        assert_eq!(
            cancel.request_extended(),
            Ok(ExtendedRequest::Cancel {
                job_id: "job-1".into()
            })
        );
        cancel.payload = Some(serde_json::json!({"kind": "request_cancel"}));
        assert_eq!(cancel.request_extended(), Err("missing job id"));
    }
}
