//! The activation ladder for the local decision models (Prana LMD-3, C29, C42).
//!
//! Three exits, in order: shadow, activation for acts-alone tools behind a switch, and local
//! planning of short typed chains. This module holds the pure parts: the gate that turns a
//! [`DecisionResult`] into act, escalate or log-only, the split and label rules that keep
//! training, calibration and blind data apart, the shadow report on the sealed split, the
//! calibration threshold, and the plan check. It loads no model, runs no inference, reads no
//! file and records nothing; the host supplies observations and acts on outcomes.
//!
//! A decision model never approves. [`GateOutcome::Act`] means "hand this pick to the gateway",
//! and the gateway's own approval rules still apply.

use crate::{
    DecisionKind, DecisionMode, DecisionRequest, DecisionResult, DecisionResultError, DecisionRoute,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How far a decision may reach. Stages are ordered: each includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivationStage {
    /// Log the decision beside what the code path did; change nothing.
    #[default]
    Shadow,
    /// A tool pick whose tool is acts-alone may be handed to the gateway.
    ActsAlone,
    /// As `ActsAlone`, and a typed plan of [`MAX_PLAN_STEPS`] steps or fewer may be accepted.
    TypedChains,
}

/// The switch, the stage and the calibrated bar. The default acts on nothing: stage `Shadow`,
/// switch off, threshold above any confidence.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationPolicy {
    /// Highest stage allowed.
    pub stage: ActivationStage,
    /// The user-visible switch. New behaviour ships off.
    pub switch_on: bool,
    /// Confidence a pick must reach to act, from [`calibrated_threshold`]. Above 1.0 acts never.
    pub min_confidence: f32,
}

impl Default for ActivationPolicy {
    fn default() -> Self {
        Self {
            stage: ActivationStage::Shadow,
            switch_on: false,
            min_confidence: 2.0,
        }
    }
}

/// Why a live decision went to the cloud agent instead of acting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscalateReason {
    /// The result does not match its request.
    InvalidResult(DecisionResultError),
    /// Only tool picks are activated.
    KindNotActivated,
    /// The model itself chose to escalate.
    ModelEscalated,
    /// The result carries no pick.
    NoPick,
    /// Confidence is under the calibrated bar.
    BelowThreshold,
    /// The picked tool is not marked acts-alone.
    NotActsAlone,
}

/// What the host does with one decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutcome {
    /// Log beside the code path's answer; change nothing.
    Shadow,
    /// Hand this index of the request's list to the gateway. This is not an approval.
    Act { pick: usize },
    /// Send the request to the cloud agent.
    Escalate(EscalateReason),
}

/// Decide what to do with one result. `acts_alone[i]` says whether choice `i` of the request is
/// an acts-alone tool; the host takes it from the gateway's effect classes, never from the model.
pub fn gate(
    policy: &ActivationPolicy,
    request: &DecisionRequest,
    result: &DecisionResult,
    acts_alone: &[bool],
) -> GateOutcome {
    if request.mode != DecisionMode::Live
        || !policy.switch_on
        || policy.stage < ActivationStage::ActsAlone
    {
        return GateOutcome::Shadow;
    }
    if let Err(error) = result.validate(request) {
        return GateOutcome::Escalate(EscalateReason::InvalidResult(error));
    }
    if request.kind != DecisionKind::ToolPick {
        return GateOutcome::Escalate(EscalateReason::KindNotActivated);
    }
    if result.route != DecisionRoute::Act {
        return GateOutcome::Escalate(EscalateReason::ModelEscalated);
    }
    let Some(pick) = result.pick else {
        return GateOutcome::Escalate(EscalateReason::NoPick);
    };
    if result.confidence < policy.min_confidence {
        return GateOutcome::Escalate(EscalateReason::BelowThreshold);
    }
    if acts_alone.get(pick).copied() != Some(true) {
        return GateOutcome::Escalate(EscalateReason::NotActsAlone);
    }
    GateOutcome::Act { pick }
}

/// The smallest confidence at which every calibration decision at or above it was correct, from
/// `(confidence, correct)` pairs on the calibration split. `None` when no such bar exists: a wrong
/// decision at the top confidence, or no data. A non-command acted on counts as incorrect.
pub fn calibrated_threshold(calibration: &[(f32, bool)]) -> Option<f32> {
    let highest_wrong = calibration
        .iter()
        .filter(|(confidence, correct)| !correct && confidence.is_finite())
        .map(|(confidence, _)| *confidence)
        .fold(None, |best: Option<f32>, value| match best {
            Some(current) if current >= value => Some(current),
            _ => Some(value),
        });
    let correct_above = |floor: Option<f32>| {
        calibration
            .iter()
            .filter(|(confidence, correct)| {
                *correct && confidence.is_finite() && floor.is_none_or(|bar| *confidence > bar)
            })
            .map(|(confidence, _)| *confidence)
            .fold(None, |best: Option<f32>, value| match best {
                Some(current) if current <= value => Some(current),
                _ => Some(value),
            })
    };
    correct_above(highest_wrong)
}

/// The three data splits. They stay separate (C29).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Split {
    /// Fits the model.
    Train,
    /// Fits the confidence bar; never the weights.
    Calibration,
    /// Sealed; reported on once.
    Blind,
}

/// Where a recorded row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RowSource {
    /// A command set recorded for this purpose.
    OwnRecording,
    /// A finished task's journal row.
    JournalRow,
    /// HeardRight's designated recordings: evaluation only (C29).
    HeardRightDesignated,
}

/// A row placed in a split it may not enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitRefused {
    /// The source that was refused.
    pub source: RowSource,
    /// The split it was refused.
    pub split: Split,
}

impl std::fmt::Display for SplitRefused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{:?} rows are evaluation-only and may not enter {:?}",
            self.source, self.split
        )
    }
}

impl std::error::Error for SplitRefused {}

/// Check that a row of `source` may sit in `split`. HeardRight's designated recordings enter
/// only the blind split.
pub fn admit_to_split(source: RowSource, split: Split) -> Result<(), SplitRefused> {
    if source == RowSource::HeardRightDesignated && split != Split::Blind {
        return Err(SplitRefused { source, split });
    }
    Ok(())
}

/// How a label was established. There is no variant for the cloud agent's choice: a label cannot
/// come from what the cloud agent did (C42).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LabelProvenance {
    /// A verified outcome of a finished task.
    VerifiedOutcome,
    /// The owner's adjudication.
    Adjudicated,
}

/// A tool and its arguments by name, sorted by name for comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    /// Index into the request's closed list.
    pub tool: usize,
    /// Argument name and value, sorted by name.
    pub args: Vec<(String, String)>,
}

/// What the right answer to a request was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Expected {
    /// Not a command: the right action is none.
    NonCommand,
    /// A command with this tool and these arguments.
    Command(ToolCall),
}

/// Argument values the result's slots mark in the request's input, sorted by name. `None` when a
/// span is not valid text of the input.
pub fn slot_args(
    request: &DecisionRequest,
    result: &DecisionResult,
) -> Option<Vec<(String, String)>> {
    let mut args = Vec::with_capacity(result.slots.len());
    for slot in &result.slots {
        let text = request.input.get(slot.start..slot.end)?;
        args.push((slot.name.clone(), text.to_owned()));
    }
    args.sort();
    Some(args)
}

/// One sealed-split request, what was right, and what the model did, as the host observed it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowObservation {
    /// The split the row came from; only [`Split::Blind`] is reported on.
    pub split: Split,
    /// How the label was established.
    pub provenance: LabelProvenance,
    /// The right answer.
    pub expected: Expected,
    /// The tool and arguments the model acted on; `None` when it abstained or escalated.
    pub acted: Option<ToolCall>,
    /// True when the model was not yet resident for this request.
    pub cold: bool,
    /// Time from request to result.
    pub latency: Duration,
}

/// Why a report could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportError {
    /// No observations.
    Empty,
    /// An observation came from a split other than the sealed one.
    NotBlind,
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("no observations to report"),
            Self::NotBlind => formatter.write_str("only the blind split is reported on"),
        }
    }
}

impl std::error::Error for ReportError {}

/// The 50th and 95th percentile of a set of latencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyPercentiles {
    /// Median.
    pub p50: Duration,
    /// 95th percentile, nearest rank.
    pub p95: Duration,
    /// Number of samples.
    pub samples: usize,
}

/// Percentiles by nearest rank; `None` for no samples.
pub fn latency_percentiles(latencies: &[Duration]) -> Option<LatencyPercentiles> {
    if latencies.is_empty() {
        return None;
    }
    let mut sorted = latencies.to_vec();
    sorted.sort();
    let rank = |percent: usize| {
        let index = (sorted.len() * percent).div_ceil(100).saturating_sub(1);
        sorted[index.min(sorted.len() - 1)]
    };
    Some(LatencyPercentiles {
        p50: rank(50),
        p95: rank(95),
        samples: sorted.len(),
    })
}

/// Peak and steady resident memory, in bytes, from samples taken while the model was loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReport {
    /// Highest sample.
    pub peak_bytes: u64,
    /// Median sample.
    pub steady_bytes: u64,
}

impl MemoryReport {
    /// Peak and median of the samples; `None` for no samples.
    pub fn from_samples(samples: &[u64]) -> Option<Self> {
        let mut sorted = samples.to_vec();
        sorted.sort_unstable();
        let peak_bytes = *sorted.last()?;
        let steady_bytes = sorted[(sorted.len() - 1) / 2];
        Some(Self {
            peak_bytes,
            steady_bytes,
        })
    }
}

/// The shadow result on the sealed split (LMD-3 Done when).
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowReport {
    /// Rows reported on.
    pub total: usize,
    /// Rows whose right answer is a command.
    pub commands: usize,
    /// Rows whose right answer is no action.
    pub non_commands: usize,
    /// Non-commands the model acted on. The bar for commands is zero (C42).
    pub false_actions: usize,
    /// Commands the model acted on with a different tool.
    pub wrong_tool_actions: usize,
    /// Rows the model acted on.
    pub acted: usize,
    /// Rows the model acted on with the right tool, over rows it acted on.
    pub precision: Option<f64>,
    /// Commands acted on with the right tool, over commands.
    pub recall: Option<f64>,
    /// Rows the model did not act on, over all rows.
    pub abstention_rate: f64,
    /// Commands acted on with the right tool.
    pub exact_tool_matches: usize,
    /// Commands acted on with the right tool and exactly the right arguments.
    pub exact_tool_and_args_matches: usize,
    /// Latency on requests that found the model resident.
    pub warm: Option<LatencyPercentiles>,
    /// Latency on requests that had to load it.
    pub cold: Option<LatencyPercentiles>,
}

impl ShadowReport {
    /// Report on blind-split observations.
    pub fn compute(observations: &[ShadowObservation]) -> Result<Self, ReportError> {
        if observations.is_empty() {
            return Err(ReportError::Empty);
        }
        if observations.iter().any(|row| row.split != Split::Blind) {
            return Err(ReportError::NotBlind);
        }
        let (mut commands, mut non_commands, mut false_actions) = (0, 0, 0);
        let (mut wrong_tool, mut acted, mut tool_ok, mut args_ok) = (0, 0, 0, 0);
        let (mut warm, mut cold) = (Vec::new(), Vec::new());
        for row in observations {
            if row.acted.is_some() {
                acted += 1;
            }
            match (&row.expected, &row.acted) {
                (Expected::NonCommand, taken) => {
                    non_commands += 1;
                    if taken.is_some() {
                        false_actions += 1;
                    }
                }
                (Expected::Command(want), taken) => {
                    commands += 1;
                    if let Some(got) = taken {
                        if got.tool == want.tool {
                            tool_ok += 1;
                            if got.args == want.args {
                                args_ok += 1;
                            }
                        } else {
                            wrong_tool += 1;
                        }
                    }
                }
            }
            if row.cold {
                cold.push(row.latency);
            } else {
                warm.push(row.latency);
            }
        }
        let ratio = |part: usize, whole: usize| (whole > 0).then(|| part as f64 / whole as f64);
        let total = observations.len();
        Ok(Self {
            total,
            commands,
            non_commands,
            false_actions,
            wrong_tool_actions: wrong_tool,
            acted,
            precision: ratio(tool_ok, acted),
            recall: ratio(tool_ok, commands),
            abstention_rate: (total - acted) as f64 / total as f64,
            exact_tool_matches: tool_ok,
            exact_tool_and_args_matches: args_ok,
            warm: latency_percentiles(&warm),
            cold: latency_percentiles(&cold),
        })
    }

    /// The commands bar (C42): the sealed split has negatives and the model acted on none.
    pub fn meets_negative_bar(&self) -> bool {
        self.non_commands > 0 && self.false_actions == 0
    }
}

/// How one request ended under activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivationEnd {
    /// The local ladder acted through the gateway and the result was verified.
    LocalVerified,
    /// The local ladder acted but verification failed, or it escalated afterwards.
    LocalFailed,
    /// The request went to the cloud agent.
    Cloud,
}

/// Share of requests finished without the cloud agent, over all requests; `None` for none.
/// A request is finished locally only when verified (P-41).
pub fn cloud_free_share(ends: &[ActivationEnd]) -> Option<f64> {
    if ends.is_empty() {
        return None;
    }
    let local = ends
        .iter()
        .filter(|end| **end == ActivationEnd::LocalVerified)
        .count();
    Some(local as f64 / ends.len() as f64)
}

/// Most steps a local plan may have (L-05).
pub const MAX_PLAN_STEPS: usize = 4;

/// Why a plan is rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    /// Planning is not enabled: the switch is off or the stage is below `TypedChains`.
    NotEnabled,
    /// No steps.
    Empty,
    /// More than [`MAX_PLAN_STEPS`] steps.
    TooManySteps {
        /// Steps offered.
        steps: usize,
    },
    /// A step failed the grammar's validator; one invalid step rejects the plan.
    InvalidStep {
        /// Position of the first invalid step.
        index: usize,
    },
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotEnabled => formatter.write_str("local planning is not enabled"),
            Self::Empty => formatter.write_str("a plan has at least one step"),
            Self::TooManySteps { steps } => {
                write!(formatter, "plan has {steps} steps, over {MAX_PLAN_STEPS}")
            }
            Self::InvalidStep { index } => write!(formatter, "plan step {index} is invalid"),
        }
    }
}

impl std::error::Error for PlanError {}

/// Accept a typed plan only if planning is enabled, it has one to [`MAX_PLAN_STEPS`] steps, and
/// every step passes `validate_step` (the grammar's validators, supplied by the host). Each step
/// still goes through the gateway's approval rules when run.
pub fn validate_plan<F>(
    policy: &ActivationPolicy,
    steps: &[ToolCall],
    mut validate_step: F,
) -> Result<(), PlanError>
where
    F: FnMut(&ToolCall) -> bool,
{
    if !policy.switch_on || policy.stage < ActivationStage::TypedChains {
        return Err(PlanError::NotEnabled);
    }
    if steps.is_empty() {
        return Err(PlanError::Empty);
    }
    if steps.len() > MAX_PLAN_STEPS {
        return Err(PlanError::TooManySteps { steps: steps.len() });
    }
    match steps.iter().position(|step| !validate_step(step)) {
        Some(index) => Err(PlanError::InvalidStep { index }),
        None => Ok(()),
    }
}
