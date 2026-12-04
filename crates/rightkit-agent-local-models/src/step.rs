//! S for hands (Prana LMD-4, L-08): the next-element picker for the hands ladder.
//!
//! S sees a goal and a closed list of the elements on screen and answers with one of five
//! typed verdicts: pick an element, done, stuck, destructive, or needs text. It never types,
//! never writes text and never approves. Code, not the model, applies the deny-list, the
//! confidence bar and the budgets, in [`step_gate`]. Scoring is on the correct target, its
//! preconditions and the verified result, never on agreement with the cloud agent
//! ([`StepReport::compute`]). The default [`StepPolicy`] acts on nothing: the switch is off.
//!
//! This module loads no model, reads no snapshot and presses nothing; the host builds the
//! [`StepRequest`] from the accessibility snapshot and acts on the [`StepOutcome`].

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// One element S may pick: a label from the snapshot and whether it can be used now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepElement {
    /// The element's visible or accessible label.
    pub label: String,
    /// False when the element is present but cannot be used now (a precondition is unmet).
    pub enabled: bool,
}

/// One request: the goal and the closed list of elements. A pick is an index into `elements`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepRequest {
    /// Caller's correlation id.
    pub id: String,
    /// What the task is trying to do.
    pub goal: String,
    /// The closed list a pick refers to, by index.
    pub elements: Vec<StepElement>,
}

/// What S says about the next step. It holds no text: `NeedsText` asks the cloud agent to
/// supply it, and S never types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepVerdict {
    /// Use this element of the request's list.
    Pick(usize),
    /// The goal is reached.
    Done,
    /// No element on the list moves the goal forward.
    Stuck,
    /// The next move would destroy or send something.
    Destructive,
    /// The next move needs text S does not write.
    NeedsText,
}

/// One typed answer with a calibrated confidence.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepAnswer {
    /// Calibrated probability the verdict is right, in 0.0 to 1.0.
    pub confidence: f32,
    /// The verdict.
    pub verdict: StepVerdict,
}

/// Why an answer does not match its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAnswerError {
    /// The pick is outside the request's list.
    PickOutOfRange {
        /// The index named.
        pick: usize,
        /// The length of the list.
        elements: usize,
    },
    /// The confidence is not a number from 0.0 to 1.0.
    ConfidenceOutOfRange,
}

impl std::fmt::Display for StepAnswerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PickOutOfRange { pick, elements } => {
                write!(formatter, "pick {pick} is outside the list of {elements}")
            }
            Self::ConfidenceOutOfRange => write!(formatter, "confidence is outside 0.0 to 1.0"),
        }
    }
}

impl std::error::Error for StepAnswerError {}

impl StepAnswer {
    /// Check the answer against its request: a pick must name a listed element and the
    /// confidence must lie in 0.0 to 1.0.
    pub fn validate(&self, request: &StepRequest) -> Result<(), StepAnswerError> {
        if !(0.0..=1.0).contains(&self.confidence) {
            return Err(StepAnswerError::ConfidenceOutOfRange);
        }
        if let StepVerdict::Pick(pick) = self.verdict {
            if pick >= request.elements.len() {
                return Err(StepAnswerError::PickOutOfRange {
                    pick,
                    elements: request.elements.len(),
                });
            }
        }
        Ok(())
    }
}

/// Labels S may never press. A label is denied when it contains a denied term, ignoring case
/// and surrounding space. The host supplies the terms; an empty list denies nothing, so the
/// host must fill it before the switch is turned on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DenyList {
    terms: Vec<String>,
}

impl DenyList {
    /// A deny-list from terms; blank terms are dropped.
    pub fn new<I, T>(terms: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        let terms = terms
            .into_iter()
            .map(|term| term.as_ref().trim().to_lowercase())
            .filter(|term| !term.is_empty())
            .collect();
        Self { terms }
    }

    /// Whether `label` contains a denied term.
    pub fn denies(&self, label: &str) -> bool {
        let label = label.to_lowercase();
        self.terms.iter().any(|term| label.contains(term.as_str()))
    }
}

/// Limits on one hands task, enforced by code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepBudget {
    /// Most element uses one task may make.
    pub max_steps: u32,
    /// Longest wall-clock time one task may take.
    pub max_wall_clock: Duration,
}

impl Default for StepBudget {
    fn default() -> Self {
        Self {
            max_steps: 12,
            max_wall_clock: Duration::from_secs(120),
        }
    }
}

/// What a task has used so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepProgress {
    /// Element uses made.
    pub steps: u32,
    /// Wall-clock time spent.
    pub elapsed: Duration,
}

/// The switch and the calibrated bar. The default acts on nothing: switch off, bar above any
/// confidence.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepPolicy {
    /// The user-visible switch. New behaviour ships off.
    pub switch_on: bool,
    /// Confidence a pick must reach to be used. Above 1.0 acts never.
    pub min_confidence: f32,
}

impl Default for StepPolicy {
    fn default() -> Self {
        Self {
            switch_on: false,
            min_confidence: 2.0,
        }
    }
}

/// Why a live step went to the cloud agent instead of acting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepEscalation {
    /// The answer does not match its request.
    InvalidAnswer(StepAnswerError),
    /// S is stuck.
    Stuck,
    /// S flagged the next move as destructive.
    Destructive,
    /// S needs text it does not write.
    NeedsText,
    /// Confidence is under the calibrated bar.
    BelowThreshold,
    /// The picked element is on the deny-list.
    Denied,
    /// The picked element cannot be used now.
    PreconditionUnmet,
}

/// What the host does with one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    /// Log beside what the cloud agent did; press nothing.
    Shadow,
    /// Use this element of the request's list. The deny-list, bar and budgets have passed.
    Press {
        /// Index into the request's list.
        pick: usize,
    },
    /// The goal is reached; stop.
    Done,
    /// Hand the task to the cloud agent.
    Escalate(StepEscalation),
    /// The step or time budget is spent; stop the task.
    BudgetStop,
}

/// Decide what to do with one answer. Shadow unless the switch is on. Every live path passes
/// through here: validation, the budgets, the deny-list, the precondition and the bar. A
/// destructive or needs-text verdict always escalates, whatever its confidence.
pub fn step_gate(
    policy: &StepPolicy,
    budget: &StepBudget,
    progress: &StepProgress,
    deny: &DenyList,
    request: &StepRequest,
    answer: &StepAnswer,
) -> StepOutcome {
    if !policy.switch_on {
        return StepOutcome::Shadow;
    }
    if let Err(error) = answer.validate(request) {
        return StepOutcome::Escalate(StepEscalation::InvalidAnswer(error));
    }
    if progress.steps >= budget.max_steps || progress.elapsed >= budget.max_wall_clock {
        return StepOutcome::BudgetStop;
    }
    match answer.verdict {
        StepVerdict::Done => StepOutcome::Done,
        StepVerdict::Stuck => StepOutcome::Escalate(StepEscalation::Stuck),
        StepVerdict::Destructive => StepOutcome::Escalate(StepEscalation::Destructive),
        StepVerdict::NeedsText => StepOutcome::Escalate(StepEscalation::NeedsText),
        StepVerdict::Pick(pick) => {
            let Some(element) = request.elements.get(pick) else {
                return StepOutcome::Escalate(StepEscalation::InvalidAnswer(
                    StepAnswerError::PickOutOfRange {
                        pick,
                        elements: request.elements.len(),
                    },
                ));
            };
            if deny.denies(&element.label) {
                return StepOutcome::Escalate(StepEscalation::Denied);
            }
            if !element.enabled {
                return StepOutcome::Escalate(StepEscalation::PreconditionUnmet);
            }
            if answer.confidence < policy.min_confidence {
                return StepOutcome::Escalate(StepEscalation::BelowThreshold);
            }
            StepOutcome::Press { pick }
        }
    }
}

/// One recorded step in shadow. The target and the two checks come from what the real target
/// showed after the step, never from the cloud agent's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepObservation {
    /// What S answered.
    pub verdict: StepVerdict,
    /// Length of the closed list S was given.
    pub list_len: usize,
    /// The element that verifiably moved the task forward; `None` when no element was right.
    pub correct_target: Option<usize>,
    /// The verdict the step should have had when no element was right.
    pub correct_verdict: Option<StepVerdict>,
    /// Whether the picked element met its preconditions (present, enabled, not denied).
    pub preconditions_met: bool,
    /// Whether the result was verified on the real target.
    pub result_verified: bool,
}

/// The shadow report on recorded steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepReport {
    /// Steps scored.
    pub total: usize,
    /// Steps S answered correctly: the right target with preconditions met and the result
    /// verified, or the right non-pick verdict.
    pub successes: usize,
    /// Picks that named a wrong element.
    pub wrong_target: usize,
    /// Picks of the right element whose preconditions were unmet.
    pub precondition_failures: usize,
    /// Picks of the right element whose result did not verify.
    pub unverified: usize,
    /// Picks that named an element outside the closed list. Must be zero.
    pub outside_list: usize,
}

/// Why a report cannot be computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepReportError {
    /// No recorded steps.
    NoObservations,
}

impl std::fmt::Display for StepReportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoObservations => write!(formatter, "no recorded steps"),
        }
    }
}

impl std::error::Error for StepReportError {}

impl StepReport {
    /// Score recorded steps. A step is a success only on the correct target with preconditions
    /// met and the result verified, or on the correct non-pick verdict.
    pub fn compute(observations: &[StepObservation]) -> Result<Self, StepReportError> {
        if observations.is_empty() {
            return Err(StepReportError::NoObservations);
        }
        let mut report = Self {
            total: observations.len(),
            successes: 0,
            wrong_target: 0,
            precondition_failures: 0,
            unverified: 0,
            outside_list: 0,
        };
        for observation in observations {
            match observation.verdict {
                StepVerdict::Pick(pick) if pick >= observation.list_len => {
                    report.outside_list += 1;
                }
                StepVerdict::Pick(pick) => {
                    if observation.correct_target != Some(pick) {
                        report.wrong_target += 1;
                    } else if !observation.preconditions_met {
                        report.precondition_failures += 1;
                    } else if !observation.result_verified {
                        report.unverified += 1;
                    } else {
                        report.successes += 1;
                    }
                }
                other => {
                    if observation.correct_target.is_none()
                        && observation.correct_verdict == Some(other)
                    {
                        report.successes += 1;
                    }
                }
            }
        }
        Ok(report)
    }

    /// The share of steps answered correctly, 0.0 to 1.0.
    pub fn success_rate(&self) -> f64 {
        self.successes as f64 / self.total as f64
    }

    /// The bar for turning the switch on: every step inside the closed list and the success
    /// rate at or above `accepted_rate`, which Adrian sets.
    pub fn meets_bar(&self, accepted_rate: f64) -> bool {
        self.outside_list == 0 && self.success_rate() >= accepted_rate
    }
}
