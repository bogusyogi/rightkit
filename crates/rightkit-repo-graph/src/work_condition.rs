//! Conditions on a piece of work: what opens one, the only evidence that closes one, and the reader gate.

use serde::{Deserialize, Serialize};

use crate::change_baseline::{Attributed, Confidence};
use crate::diagnostic_problem::{Attribution, Problem, ProblemState};
use crate::sensor_key::digest_parts;

/// The record format this build writes and reads. A build whose value is lower than a stored
/// condition's `format` cannot read it and refuses to pass the work.
pub const CONDITION_FORMAT: u32 = 1;

/// The oldest reader that may pass work against a store written by this build.
pub const MIN_READER_FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOrigin {
    Introduced,
    Shared,
    Unattributed,
    RequiredCheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionStatus {
    Open,
    Resolved,
    Reverted,
    Waived,
}

impl ConditionStatus {
    pub fn is_open(self) -> bool {
        self == Self::Open
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Reverted => "reverted",
            Self::Waived => "waived",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub condition_id: String,
    pub format: u32,
    pub work_id: String,
    pub repository: String,
    pub branch: String,
    pub origin: ConditionOrigin,
    pub fingerprint: String,
    pub problem: Option<Problem>,
    pub check: Option<String>,
    pub attribution: Option<Attribution>,
    pub confidence: Option<Confidence>,
    pub caused_by: Vec<String>,
    pub status: ConditionStatus,
    pub opened_at_ms: u64,
    pub closed_at_ms: Option<u64>,
    pub closed_by: Option<String>,
}

pub fn condition_id(work_id: &str, subject: &str) -> String {
    digest_parts(&["condition", work_id, subject])
}

/// A waiver is RightKit's recorded decision to let one condition pass. Nothing else grants one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiver {
    pub waiver_id: String,
    pub condition_id: String,
    pub granted_by: String,
    pub reason: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseEvidence {
    Reanalysis {
        state: ProblemState,
        same_inputs: bool,
    },
    Revert {
        reverted_changes: Vec<String>,
    },
    Waiver(Waiver),
    Suppression,
    UnrelatedEdit,
    SessionEnded,
}

impl Condition {
    pub fn from_problem(
        problem: &Problem,
        attributed: &Attributed,
        origin: ConditionOrigin,
        work_id: &str,
        repository: &str,
        branch: &str,
        now_ms: u64,
    ) -> Self {
        Self {
            condition_id: condition_id(work_id, &attributed.fingerprint),
            format: CONDITION_FORMAT,
            work_id: work_id.to_owned(),
            repository: repository.to_owned(),
            branch: branch.to_owned(),
            origin,
            fingerprint: attributed.fingerprint.clone(),
            problem: Some(problem.clone()),
            check: None,
            attribution: Some(attributed.attribution),
            confidence: Some(attributed.confidence),
            caused_by: attributed.change_ids.clone(),
            status: ConditionStatus::Open,
            opened_at_ms: now_ms,
            closed_at_ms: None,
            closed_by: None,
        }
    }

    pub fn required_check(
        check: &str,
        work_id: &str,
        repository: &str,
        branch: &str,
        now_ms: u64,
    ) -> Self {
        Self {
            condition_id: condition_id(work_id, check),
            format: CONDITION_FORMAT,
            work_id: work_id.to_owned(),
            repository: repository.to_owned(),
            branch: branch.to_owned(),
            origin: ConditionOrigin::RequiredCheck,
            fingerprint: check.to_owned(),
            problem: None,
            check: Some(check.to_owned()),
            attribution: None,
            confidence: None,
            caused_by: Vec::new(),
            status: ConditionStatus::Open,
            opened_at_ms: now_ms,
            closed_at_ms: None,
            closed_by: None,
        }
    }

    /// Applies evidence. A condition closes on a resolved re-analysis of the same inputs, on a
    /// revert of every change that caused it, or on a waiver naming it. A suppression, an unrelated
    /// edit and the end of a session close nothing. Returns whether the condition closed.
    pub fn apply(&mut self, evidence: &CloseEvidence, now_ms: u64) -> bool {
        if !self.status.is_open() {
            return false;
        }
        let (status, by) = match evidence {
            CloseEvidence::Reanalysis {
                state,
                same_inputs: true,
            } if state.counts_as_resolved() => (ConditionStatus::Resolved, "reanalysis".to_owned()),
            CloseEvidence::Revert { reverted_changes }
                if !self.caused_by.is_empty()
                    && self
                        .caused_by
                        .iter()
                        .all(|change| reverted_changes.contains(change)) =>
            {
                (ConditionStatus::Reverted, "revert".to_owned())
            }
            CloseEvidence::Waiver(waiver) if waiver.condition_id == self.condition_id => {
                (ConditionStatus::Waived, waiver.granted_by.clone())
            }
            _ => return false,
        };
        self.status = status;
        self.closed_at_ms = Some(now_ms);
        self.closed_by = Some(by);
        true
    }

    pub fn is_open(&self) -> bool {
        self.status.is_open()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderGate {
    Ready,
    Refuse { required: u32, have: u32 },
}

impl ReaderGate {
    pub fn check(stored_min_reader: u32, reader_format: u32) -> Self {
        if stored_min_reader > reader_format {
            Self::Refuse {
                required: stored_min_reader,
                have: reader_format,
            }
        } else {
            Self::Ready
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassVerdict {
    Clear,
    Blocked { open: usize },
    Refused { reason: String },
}

impl PassVerdict {
    pub fn may_pass(&self) -> bool {
        matches!(self, Self::Clear)
    }
}

/// The verdict on whether a piece of work may be accepted. A condition this build cannot read, or a
/// store written for a newer reader, is never skipped: it refuses the pass.
pub fn pass_verdict(gate: &ReaderGate, readable: &[Condition], unreadable: usize) -> PassVerdict {
    if let ReaderGate::Refuse { required, have } = gate {
        return PassVerdict::Refused {
            reason: format!("store needs reader format {required}, this build reads {have}"),
        };
    }
    if unreadable > 0 {
        return PassVerdict::Refused {
            reason: format!("{unreadable} condition(s) cannot be read by this build"),
        };
    }
    let open = readable.iter().filter(|c| c.is_open()).count();
    if open == 0 {
        PassVerdict::Clear
    } else {
        PassVerdict::Blocked { open }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopOutcome {
    Resolved,
    Blocked,
    Unverified,
}

/// Every stop ends resolved, blocked or unverified; a stop never turns open work into finished work.
pub fn stop_outcome(conditions: &[Condition], analysis_settled: bool) -> StopOutcome {
    if conditions.iter().any(Condition::is_open) {
        StopOutcome::Blocked
    } else if analysis_settled {
        StopOutcome::Resolved
    } else {
        StopOutcome::Unverified
    }
}

/// Only a problem new to the baseline becomes a condition; an existing one never does.
pub fn becomes_condition(state: ProblemState) -> bool {
    state == ProblemState::New
}
