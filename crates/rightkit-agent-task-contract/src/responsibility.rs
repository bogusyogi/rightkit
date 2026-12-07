//! Responsibility record: a standing duty an agent is accountable for, with the goal, the success
//! condition, what triggers it, its budget, quiet hours and where it stands.
//!
//! A responsibility is not a second scheduler. Its trigger names an engine rule (`rule_id` at
//! `rule_revision`), so a run it starts carries `IntentSource::Engine` with the same pair; the rule store
//! and the occurrence keys stay with the engine.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::claim::OwnerComputer;
use crate::principal::{IdError, PersonScope, check_id};

/// Version of the [`Responsibility`] record.
pub const RESPONSIBILITY_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ResponsibilityState`].
pub const RESPONSIBILITY_STATE_SCHEMA_VERSION: u32 = 1;
/// Longest goal or success condition, in bytes.
pub const MAX_RESPONSIBILITY_TEXT_BYTES: usize = 2048;
/// Minutes in a day, the bound of a quiet-hours minute.
pub const MINUTES_PER_DAY: u16 = 1440;

/// What starts a run. Kebab-case tag on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ResponsibilityTrigger {
    /// A schedule rule the engine holds.
    Schedule { rule_id: String, rule_revision: u64 },
    /// A signal rule (a mail, a check's finding) the engine holds.
    Signal { rule_id: String, rule_revision: u64 },
    /// Only when the person or the accountable agent starts it.
    Manual,
}

/// What a responsibility may spend. Every field is a ceiling; `None` means the host's default applies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponsibilityBudget {
    pub runs_per_day: Option<u32>,
    pub seconds_per_run: Option<u64>,
    pub calls_per_run: Option<u64>,
    /// Money ceiling in minor units of `currency`. A spend still needs its own approval or mandate.
    pub spend_minor_units: Option<u64>,
    pub currency: Option<String>,
}

/// Hours in which nothing is started and nobody is notified, in the person's own time zone. The window
/// may cross midnight (`start_minute` greater than `end_minute`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    /// Minutes after local midnight, `0..1440`.
    pub start_minute: u16,
    /// Minutes after local midnight, `0..1440`. Equal to `start_minute` means the whole day.
    pub end_minute: u16,
    /// IANA time zone name.
    pub timezone: String,
}

impl QuietHours {
    pub fn validate(&self) -> Result<(), ResponsibilityError> {
        if self.start_minute >= MINUTES_PER_DAY || self.end_minute >= MINUTES_PER_DAY {
            return Err(ResponsibilityError::QuietMinutes);
        }
        check_id("timezone", &self.timezone)?;
        Ok(())
    }

    /// Whether the local minute of day `minute` (`0..1440`) is quiet.
    pub fn contains(&self, minute: u16) -> bool {
        if self.start_minute == self.end_minute {
            true
        } else if self.start_minute < self.end_minute {
            minute >= self.start_minute && minute < self.end_minute
        } else {
            minute >= self.start_minute || minute < self.end_minute
        }
    }
}

/// Where a responsibility stands. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResponsibilityState {
    /// Written, not yet accepted by the person.
    Proposed,
    /// Running on its trigger.
    Active,
    /// Held by the person or by a budget stop. Nothing starts.
    Paused,
    /// The success condition was met. Final.
    Fulfilled,
    /// Withdrawn. Final.
    Retired,
}

impl ResponsibilityState {
    pub const fn is_final(self) -> bool {
        matches!(
            self,
            ResponsibilityState::Fulfilled | ResponsibilityState::Retired
        )
    }
}

/// Whether a responsibility may move from `from` to `to`.
pub const fn is_legal_responsibility_transition(
    from: ResponsibilityState,
    to: ResponsibilityState,
) -> bool {
    use ResponsibilityState::*;
    matches!(
        (from, to),
        (Proposed, Active | Retired)
            | (Active, Paused | Fulfilled | Retired)
            | (Paused, Active | Retired)
    )
}

/// Why a responsibility record is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ResponsibilityError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("goal and success_condition must be 1 to 2048 bytes")]
    Text,
    #[error("quiet-hours minutes must be below 1440")]
    QuietMinutes,
    #[error("a trigger rule_revision must be at least 1")]
    Revision,
    #[error("a spend ceiling needs a currency")]
    Currency,
    #[error("illegal responsibility transition from {from:?} to {to:?}")]
    Transition {
        from: ResponsibilityState,
        to: ResponsibilityState,
    },
}

/// A standing duty. `revision` rises on every change, so a run can be tied to the exact record it started under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responsibility {
    pub schema_version: u32,
    pub responsibility_id: String,
    pub revision: u64,
    pub scope: PersonScope,
    /// The one agent accountable for it (a primary agent or a specialist).
    pub accountable_agent: String,
    pub goal: String,
    /// How the agent and the person tell it is done.
    pub success_condition: String,
    pub trigger: ResponsibilityTrigger,
    pub budget: ResponsibilityBudget,
    pub quiet_hours: Option<QuietHours>,
    pub state: ResponsibilityState,
    /// The one owner computer, when the duty includes unattended work that cannot be undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerComputer>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl Responsibility {
    pub fn validate(&self) -> Result<(), ResponsibilityError> {
        check_id("responsibility_id", &self.responsibility_id)?;
        check_id("accountable_agent", &self.accountable_agent)?;
        self.scope.validate()?;
        for text in [&self.goal, &self.success_condition] {
            if text.trim().is_empty() || text.len() > MAX_RESPONSIBILITY_TEXT_BYTES {
                return Err(ResponsibilityError::Text);
            }
        }
        match &self.trigger {
            ResponsibilityTrigger::Schedule {
                rule_id,
                rule_revision,
            }
            | ResponsibilityTrigger::Signal {
                rule_id,
                rule_revision,
            } => {
                check_id("rule_id", rule_id)?;
                if *rule_revision == 0 {
                    return Err(ResponsibilityError::Revision);
                }
            }
            ResponsibilityTrigger::Manual => {}
        }
        if self.budget.spend_minor_units.is_some() {
            match &self.budget.currency {
                Some(currency) => check_id("currency", currency)?,
                None => return Err(ResponsibilityError::Currency),
            }
        }
        if let Some(quiet) = &self.quiet_hours {
            quiet.validate()?;
        }
        if let Some(owner) = &self.owner {
            owner.validate()?;
        }
        Ok(())
    }

    /// Moves to `to` after the table allows it and raises the revision.
    pub fn transition(
        &mut self,
        to: ResponsibilityState,
        now_ms: u64,
    ) -> Result<(), ResponsibilityError> {
        if !is_legal_responsibility_transition(self.state, to) {
            return Err(ResponsibilityError::Transition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        self.revision += 1;
        self.updated_at_ms = now_ms;
        Ok(())
    }

    /// Whether a run may start at the local minute of day `minute`: active and outside quiet hours.
    pub fn may_start(&self, minute: u16) -> bool {
        self.state == ResponsibilityState::Active
            && !self
                .quiet_hours
                .as_ref()
                .is_some_and(|q| q.contains(minute))
    }
}

/// Version of the [`WorkLinks`] record.
pub const WORK_LINKS_SCHEMA_VERSION: u32 = 1;

/// Version of the [`DurableWait`] record.
pub const DURABLE_WAIT_SCHEMA_VERSION: u32 = 1;

/// Most entity ids, blocking edges, cancel conditions or check arguments one record carries.
pub const MAX_WORK_LINKS: usize = 64;

/// The piece of work a [`WorkLinks`] or [`DurableWait`] belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum WorkRef {
    Task(String),
    Duty(String),
}

impl WorkRef {
    pub fn id(&self) -> &str {
        match self {
            WorkRef::Task(id) | WorkRef::Duty(id) => id,
        }
    }
}

/// What created a piece of work (R11 A7; `01` section 8). Required, so "why is this here" always
/// has an answer and the work can be retired when its origin changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkOrigin {
    pub kind: WorkOriginKind,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkOriginKind {
    /// A Push receipt: the decision the owner made.
    PushReceipt,
    /// An approved standing instruction (rule) at its revision.
    Rule,
    /// A thread message.
    Message,
    /// Another piece of work it was split from.
    Work,
}

/// A typed check that decides "done" in code, beside the text success condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRef {
    pub check_id: String,
    #[serde(default)]
    pub args: serde_json::Map<String, serde_json::Value>,
    /// What the check runs against, for example a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// When the work is due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkDue {
    pub due_at_ms: i64,
    /// For a recurring duty, the period this occurrence belongs to (for example `2026-11`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_key: Option<String>,
    /// The time zone the due date is set in, when a jurisdiction sets it; it does not move when
    /// the owner travels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

/// How progress is known (`02` section 6). No model invents a percentage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "basis", rename_all = "snake_case")]
pub enum ProgressBasis {
    Measured {
        remaining: u32,
        initial: u32,
    },
    Checklist {
        done_weight: u32,
        total_weight: u32,
    },
    WeightedLeaves {
        done_weight: u32,
        total_weight: u32,
    },
    /// Shown as an estimate; never decides completion.
    ManualEstimate {
        percent: u8,
    },
    Unknown,
}

impl ProgressBasis {
    /// The percentage to show, or `None` for unknown. Never 100 until `final_check_passed`.
    pub fn percent(&self, final_check_passed: bool) -> Option<u8> {
        let ratio = |done: u32, total: u32| {
            (total > 0).then(|| ((u64::from(done.min(total)) * 100) / u64::from(total)) as u8)
        };
        let raw = match *self {
            ProgressBasis::Measured { remaining, initial } => {
                ratio(initial.saturating_sub(remaining), initial)
            }
            ProgressBasis::Checklist {
                done_weight,
                total_weight,
            }
            | ProgressBasis::WeightedLeaves {
                done_weight,
                total_weight,
            } => ratio(done_weight, total_weight),
            ProgressBasis::ManualEstimate { percent } => Some(percent.min(100)),
            ProgressBasis::Unknown => None,
        }?;
        Some(if final_check_passed { raw } else { raw.min(99) })
    }
}

/// The links R11 A7 adds to a task or duty, kept as their own record keyed by the work so no
/// frozen record changes. Where it is stored is the host's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkLinks {
    pub schema_version: u32,
    pub work: WorkRef,
    pub origin: WorkOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<WorkDue>,
    /// The Membrane entity ids the work is about.
    #[serde(default)]
    pub entity_ids: Vec<String>,
    #[serde(default = "unknown_progress")]
    pub progress: ProgressBasis,
    /// Work this work waits for: durable "B waits for A" across days.
    #[serde(default)]
    pub blocked_by: Vec<WorkRef>,
}

fn unknown_progress() -> ProgressBasis {
    ProgressBasis::Unknown
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WorkLinkError {
    #[error(transparent)]
    Id(#[from] IdError),
    #[error("schema version {0} is not one this build reads")]
    SchemaVersion(u32),
    #[error("{0} holds more than {MAX_WORK_LINKS} entries")]
    TooMany(&'static str),
    #[error("work cannot block itself")]
    SelfBlocked,
    #[error("the earliest time is after the latest time")]
    WindowInverted,
    #[error("a manual estimate is a percentage from 0 to 100")]
    EstimateOutOfRange,
}

fn check_check(check: &CheckRef) -> Result<(), WorkLinkError> {
    check_id("check_id", &check.check_id)?;
    if check.args.len() > MAX_WORK_LINKS {
        return Err(WorkLinkError::TooMany("check args"));
    }
    if let Some(target) = &check.target {
        check_id("check target", target)?;
    }
    Ok(())
}

impl WorkLinks {
    pub fn validate(&self) -> Result<(), WorkLinkError> {
        if self.schema_version != WORK_LINKS_SCHEMA_VERSION {
            return Err(WorkLinkError::SchemaVersion(self.schema_version));
        }
        check_id("work id", self.work.id())?;
        check_id("origin id", &self.origin.id)?;
        if let Some(check) = &self.check {
            check_check(check)?;
        }
        if let Some(period) = self.due.as_ref().and_then(|d| d.period_key.as_deref()) {
            check_id("period_key", period)?;
        }
        if self.entity_ids.len() > MAX_WORK_LINKS {
            return Err(WorkLinkError::TooMany("entity_ids"));
        }
        if self.blocked_by.len() > MAX_WORK_LINKS {
            return Err(WorkLinkError::TooMany("blocked_by"));
        }
        for id in &self.entity_ids {
            check_id("entity id", id)?;
        }
        for blocker in &self.blocked_by {
            check_id("blocked_by id", blocker.id())?;
            if *blocker == self.work {
                return Err(WorkLinkError::SelfBlocked);
            }
        }
        if let ProgressBasis::ManualEstimate { percent } = self.progress
            && percent > 100
        {
            return Err(WorkLinkError::EstimateOutOfRange);
        }
        Ok(())
    }
}

/// A condition that ends a wait without acting (R11 A21).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case")]
pub enum CancelCondition {
    /// The origin was withdrawn or revised.
    OriginChanged,
    /// The entity reached this state (for example an order `cancelled`).
    EntityState { entity_id: String, state: String },
    /// The owner cancelled it.
    Owner,
}

/// A durable wait on a task or duty (R11 A21; intent-and-work `06`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurableWait {
    pub schema_version: u32,
    pub work: WorkRef,
    /// Not before this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_ms: Option<i64>,
    /// No use after this time: a signal after it ends the wait as expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_ms: Option<i64>,
    #[serde(default)]
    pub cancel_when: Vec<CancelCondition>,
    /// How code knows the work is already done.
    pub satisfied_by: CheckRef,
    /// The last event assessed and the next check, so a restart loses nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_check_ms: Option<i64>,
}

/// What a wait says at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitDecision {
    /// Before the earliest time; nothing is checked.
    NotYet,
    /// Inside the window and the check has not passed.
    Waiting,
    /// The check passed inside the window. The host re-validates the claim's generation, any
    /// revocation and the authority the work started under before anything acts.
    ResumeAfterRevalidation,
    /// Past the latest time; ended with that reason, and no obsolete alert is replayed.
    Expired,
    /// A cancel condition matched.
    Cancelled,
}

impl DurableWait {
    pub fn validate(&self) -> Result<(), WorkLinkError> {
        if self.schema_version != DURABLE_WAIT_SCHEMA_VERSION {
            return Err(WorkLinkError::SchemaVersion(self.schema_version));
        }
        check_id("work id", self.work.id())?;
        if let (Some(earliest), Some(latest)) = (self.earliest_ms, self.latest_ms)
            && earliest > latest
        {
            return Err(WorkLinkError::WindowInverted);
        }
        if self.cancel_when.len() > MAX_WORK_LINKS {
            return Err(WorkLinkError::TooMany("cancel_when"));
        }
        for condition in &self.cancel_when {
            if let CancelCondition::EntityState { entity_id, state } = condition {
                check_id("cancel entity id", entity_id)?;
                check_id("cancel state", state)?;
            }
        }
        check_check(&self.satisfied_by)?;
        Ok(())
    }

    /// Decides the wait at `now_ms`. `cancelled` is whether a cancel condition matched, and
    /// `check_passed` is the satisfaction check's result when it was run. Cancellation wins,
    /// then expiry, so a signal after the latest time never resumes the work.
    pub fn decide(&self, now_ms: i64, cancelled: bool, check_passed: bool) -> WaitDecision {
        if cancelled {
            WaitDecision::Cancelled
        } else if self.latest_ms.is_some_and(|latest| now_ms > latest) {
            WaitDecision::Expired
        } else if self.earliest_ms.is_some_and(|earliest| now_ms < earliest) {
            WaitDecision::NotYet
        } else if check_passed {
            WaitDecision::ResumeAfterRevalidation
        } else {
            WaitDecision::Waiting
        }
    }
}

/// What one evaluation of a rule or duty concluded (R11 A14; intent-and-work `01` section 8).
/// Staying quiet is a recorded outcome, never an absence of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvaluationOutcome {
    /// The condition holds and the moment is right: the action runs.
    Act,
    /// The condition does not hold yet: the rule stays armed.
    Wait,
    /// Not enough evidence to tell: a check or a read of the source runs, and nothing is raised.
    LookForMore,
    /// The world already matches: the occurrence ends done.
    Satisfied,
    /// The decision was reversed or its subject is gone: the duty and rule are retired.
    NoLongerValid,
}

/// One evaluation, with the evidence it read (ids only) and the revision it judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub work: WorkRef,
    pub revision: u32,
    pub outcome: EvaluationOutcome,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    pub at_ms: i64,
}

/// Whether finished delegated work needs an independent check before it shows done (R11 A25):
/// only when no typed check decides it and it cannot be undone.
pub const fn needs_independent_check(has_typed_check: bool, reversible: bool) -> bool {
    !has_typed_check && !reversible
}

/// Acceptance terms fixed before the work started, by digest, and who did the work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceTerms {
    pub work: WorkRef,
    /// sha256 of the terms text, recorded when the work was handed out.
    pub terms_digest: String,
    pub fixed_at_ms: i64,
    /// The agent that does the work. It never grades it.
    pub doer: String,
}

/// The second pass's verdict, made in a clean context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndependentReview {
    pub work: WorkRef,
    pub terms_digest: String,
    pub reviewer: String,
    /// The reviewer's context held the terms and the result only.
    pub clean_context: bool,
    pub accepted: bool,
    pub at_ms: i64,
}

/// Why a review cannot let the work show done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ReviewRefusal {
    #[error("the review is for other work")]
    OtherWork,
    #[error("the review judged different terms from those fixed at the start")]
    TermsChanged,
    #[error("the terms were fixed after the review")]
    TermsAfterReview,
    #[error("the agent that did the work cannot grade it")]
    SelfGraded,
    #[error("the review did not run in a clean context")]
    NotClean,
    #[error("the review did not accept the result")]
    Rejected,
}

impl IndependentReview {
    /// Whether this review lets the work under `terms` show done.
    pub fn admits(&self, terms: &AcceptanceTerms) -> Result<(), ReviewRefusal> {
        if self.work != terms.work {
            return Err(ReviewRefusal::OtherWork);
        }
        if self.terms_digest != terms.terms_digest {
            return Err(ReviewRefusal::TermsChanged);
        }
        if terms.fixed_at_ms > self.at_ms {
            return Err(ReviewRefusal::TermsAfterReview);
        }
        if self.reviewer.trim().is_empty() || self.reviewer == terms.doer {
            return Err(ReviewRefusal::SelfGraded);
        }
        if !self.clean_context {
            return Err(ReviewRefusal::NotClean);
        }
        if !self.accepted {
            return Err(ReviewRefusal::Rejected);
        }
        Ok(())
    }
}

/// How long one period of a recurring duty is (R11 A8; intent-and-work `03` section 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeriodKind {
    /// `YYYY-MM`.
    Monthly,
    /// `YYYY-Qn`.
    Quarterly,
    /// `YYYY`.
    Yearly,
}

/// One business period: the year and its first month. A tax period, not the month of filing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Period {
    pub kind: PeriodKind,
    pub year: i32,
    /// 1 to 12: the period's first month.
    pub first_month: u8,
}

impl Period {
    /// The period that contains `year`-`month`.
    pub fn containing(kind: PeriodKind, year: i32, month: u8) -> Option<Period> {
        if !(1..=12).contains(&month) {
            return None;
        }
        let first_month = match kind {
            PeriodKind::Monthly => month,
            PeriodKind::Quarterly => (month - 1) / 3 * 3 + 1,
            PeriodKind::Yearly => 1,
        };
        Some(Period {
            kind,
            year,
            first_month,
        })
    }

    /// The period key: `2026-11`, `2026-Q4` or `2026`.
    pub fn key(&self) -> String {
        match self.kind {
            PeriodKind::Monthly => format!("{:04}-{:02}", self.year, self.first_month),
            PeriodKind::Quarterly => {
                format!("{:04}-Q{}", self.year, (self.first_month - 1) / 3 + 1)
            }
            PeriodKind::Yearly => format!("{:04}", self.year),
        }
    }

    /// Reads a key back; `None` for one that is not of this kind.
    pub fn parse(kind: PeriodKind, key: &str) -> Option<Period> {
        let year = |text: &str| -> Option<i32> {
            (text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| text.parse().ok())
                .flatten()
        };
        match kind {
            PeriodKind::Monthly => {
                let (y, m) = key.split_once('-')?;
                let month: u8 = (m.len() == 2).then(|| m.parse().ok()).flatten()?;
                Period::containing(kind, year(y)?, month).filter(|p| p.first_month == month)
            }
            PeriodKind::Quarterly => {
                let (y, q) = key.split_once("-Q")?;
                let quarter: u8 = (q.len() == 1).then(|| q.parse().ok()).flatten()?;
                (1..=4)
                    .contains(&quarter)
                    .then(|| Period::containing(kind, year(y)?, (quarter - 1) * 3 + 1))
                    .flatten()
            }
            PeriodKind::Yearly => Period::containing(kind, year(key)?, 1),
        }
    }

    fn months(&self) -> u8 {
        match self.kind {
            PeriodKind::Monthly => 1,
            PeriodKind::Quarterly => 3,
            PeriodKind::Yearly => 12,
        }
    }

    /// The period after this one.
    pub fn next(&self) -> Period {
        let (year, month) = add_months(self.year, self.first_month, self.months());
        Period {
            kind: self.kind,
            year,
            first_month: month,
        }
    }

    /// The year and month of the period's last month.
    pub fn last_month(&self) -> (i32, u8) {
        add_months(self.year, self.first_month, self.months() - 1)
    }
}

fn add_months(year: i32, month: u8, add: u8) -> (i32, u8) {
    let zero_based = i32::from(month) - 1 + i32::from(add);
    (
        year + zero_based.div_euclid(12),
        (zero_based.rem_euclid(12) + 1) as u8,
    )
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Every period owed after the watermark (the last period created), up to and including the
/// period that contains today (`today_year`, `today_month`). With no watermark only the current
/// period is owed. One catch-up run creates one occurrence per period, so none is skipped.
pub fn periods_owed(
    kind: PeriodKind,
    watermark: Option<&str>,
    today_year: i32,
    today_month: u8,
) -> Vec<Period> {
    let Some(current) = Period::containing(kind, today_year, today_month) else {
        return Vec::new();
    };
    let mut next = match watermark.and_then(|key| Period::parse(kind, key)) {
        Some(last) => last.next(),
        None => current,
    };
    let mut owed = Vec::new();
    while next <= current && owed.len() < 1200 {
        owed.push(next);
        next = next.next();
    }
    owed
}

/// A due-date rule: the given day of the month that falls `months_after_period_end` after the
/// period's last month, in a jurisdiction's time zone (R11 A8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DueRule {
    pub months_after_period_end: u8,
    pub day: u8,
    pub time_zone: String,
    /// Where the rule comes from (a statute, a notification, a portal guide). Without one the
    /// date is never shown as known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub version: u32,
}

/// A resolved due date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DueResolution {
    /// `YYYY-MM-DD` in `time_zone`, from a rule with a source.
    Verified {
        date: String,
        time_zone: String,
        source: String,
        version: u32,
    },
    /// No verified source: shown as "due date unverified", never a made-up date.
    Unverified,
}

impl DueRule {
    pub fn resolve(&self, period: &Period) -> DueResolution {
        let Some(source) = self.source.as_ref().filter(|s| !s.trim().is_empty()) else {
            return DueResolution::Unverified;
        };
        if self.day == 0 {
            return DueResolution::Unverified;
        }
        let (end_year, end_month) = period.last_month();
        let (year, month) = add_months(end_year, end_month, self.months_after_period_end);
        let day = self.day.min(days_in_month(year, month));
        DueResolution::Verified {
            date: format!("{year:04}-{month:02}-{day:02}"),
            time_zone: self.time_zone.clone(),
            source: source.clone(),
            version: self.version,
        }
    }
}

/// What has been accepted as evidence for one period, with filing and payment kept apart.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodEvidence {
    pub period_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filing_ack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment_receipt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nil_liability: Option<String>,
}

impl PeriodEvidence {
    /// Done only with a filing acknowledgment and either a payment receipt or nil-liability
    /// evidence. Payment does not prove filing, filing does not prove payment, and a reminder's
    /// acknowledgment is not evidence.
    pub fn complete(&self) -> bool {
        self.filing_ack.is_some()
            && (self.payment_receipt.is_some() || self.nil_liability.is_some())
    }
}
