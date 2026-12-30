//! One analysis of one change, turned into classified problems, conditions, closed conditions, journal events and suppression receipts.

use crate::change_baseline::{
    attribute_problem, classify_against_baseline, Attributed, ChangeBaseline, ChangeRecord,
    ProblemInputs,
};
use crate::delivery_event::{DeliveryEvent, EventDraft, EventKind};
use crate::diagnostic_problem::{AnalysisStatus, ClassifiedProblem, Problem, ProblemState};
use crate::shared_regression::{conditions_for_regression, WorkItem};
use crate::suppression_detect::{
    apply_config_edit_rule, receipts, sites_for, DetectedSuppression, ReceiptContext,
    SuppressionReceipt,
};
use crate::work_condition::{becomes_condition, CloseEvidence, Condition};

pub struct AnalysisInput<'a> {
    pub repository: &'a str,
    pub generation: u64,
    pub change: &'a ChangeRecord,
    pub baseline: &'a ChangeBaseline,
    pub window: &'a [(ChangeRecord, ChangeBaseline)],
    pub after: &'a [Problem],
    pub status: AnalysisStatus,
    pub suppressions: &'a [DetectedSuppression],
    pub work_items: &'a [WorkItem],
    pub open_conditions: &'a [Condition],
    pub reverted_changes: &'a [String],
    pub inputs_of: &'a dyn Fn(&Problem) -> ProblemInputs,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisOutcome {
    pub classified: Vec<ClassifiedProblem>,
    pub attributed: Vec<Attributed>,
    pub opened: Vec<Condition>,
    pub closed: Vec<Condition>,
    pub events: Vec<DeliveryEvent>,
    pub receipts: Vec<SuppressionReceipt>,
}

fn problem_event(
    kind: EventKind,
    input: &AnalysisInput<'_>,
    problem: &Problem,
    session: &str,
    agent: &str,
) -> DeliveryEvent {
    DeliveryEvent::from_draft(EventDraft {
        kind,
        repository: input.repository.to_owned(),
        generation: input.generation,
        origin_session: Some(session.to_owned()),
        origin_agent: Some(agent.to_owned()),
        files: vec![problem.path.clone()],
        symbols: vec![problem.enclosing_symbol.clone()],
        problem: Some(problem.clone()),
        detail: input.change.change_id.clone(),
        at_ms: input.now_ms,
    })
}

fn owner_identity<'a>(attributed: &Attributed, input: &'a AnalysisInput<'_>) -> (&'a str, &'a str) {
    let session = attributed.sessions.first();
    input
        .window
        .iter()
        .map(|(record, _)| record)
        .find(|record| Some(&record.session) == session)
        .map_or(
            (input.change.session.as_str(), input.change.agent.as_str()),
            |record| (record.session.as_str(), record.agent.as_str()),
        )
}

/// Evaluates one analysis. Only a problem new to the change's own baseline is attributed, becomes a
/// condition and is announced as added; an existing problem is never pushed. A problem that vanished
/// under a suppression is announced as suppressed and closes nothing.
pub fn evaluate(input: &AnalysisInput<'_>) -> AnalysisOutcome {
    let sites = sites_for(input.suppressions, &input.baseline.problems);
    let mut classified =
        classify_against_baseline(input.baseline, input.after, &sites, input.status);
    apply_config_edit_rule(&mut classified, input.suppressions);

    let mut attributed_all = Vec::new();
    let mut opened = Vec::new();
    let mut events = Vec::new();
    let mut closed = Vec::new();
    let mut closing: Vec<Condition> = input.open_conditions.to_vec();

    for item in &classified {
        let fingerprint = item.problem.fingerprint();
        match item.state {
            ProblemState::New if becomes_condition(item.state) => {
                let inputs = (input.inputs_of)(&item.problem);
                let attributed = attribute_problem(&item.problem, &inputs, input.window);
                let (session, agent) = owner_identity(&attributed, input);
                let event = problem_event(
                    EventKind::DiagnosticAdded,
                    input,
                    &item.problem,
                    session,
                    agent,
                )
                .with_attribution(attributed.attribution, attributed.confidence);
                events.push(event);
                opened.extend(conditions_for_regression(
                    &item.problem,
                    &attributed,
                    &inputs,
                    input.work_items,
                    input.repository,
                    input.now_ms,
                ));
                attributed_all.push(attributed);
            }
            ProblemState::Resolved => {
                events.push(problem_event(
                    EventKind::DiagnosticResolved,
                    input,
                    &item.problem,
                    &input.change.session,
                    &input.change.agent,
                ));
                let evidence = CloseEvidence::Reanalysis {
                    state: ProblemState::Resolved,
                    same_inputs: input.status == AnalysisStatus::Completed,
                };
                for condition in closing.iter_mut().filter(|c| c.fingerprint == fingerprint) {
                    if condition.apply(&evidence, input.now_ms) {
                        closed.push(condition.clone());
                    }
                }
            }
            ProblemState::Suppressed => {
                events.push(problem_event(
                    EventKind::DiagnosticSuppressed,
                    input,
                    &item.problem,
                    &input.change.session,
                    &input.change.agent,
                ));
                for condition in closing.iter_mut().filter(|c| c.fingerprint == fingerprint) {
                    condition.apply(&CloseEvidence::Suppression, input.now_ms);
                }
            }
            _ => {}
        }
    }

    if !input.reverted_changes.is_empty() {
        let evidence = CloseEvidence::Revert {
            reverted_changes: input.reverted_changes.to_vec(),
        };
        for condition in closing.iter_mut() {
            if condition.apply(&evidence, input.now_ms) {
                closed.push(condition.clone());
            }
        }
    }

    let status_kind = match input.status {
        AnalysisStatus::Pending => Some(EventKind::AnalysisPending),
        AnalysisStatus::Completed => Some(EventKind::AnalysisCompleted),
        AnalysisStatus::Stale | AnalysisStatus::Failed => None,
    };
    if let Some(kind) = status_kind {
        events.push(DeliveryEvent::from_draft(EventDraft {
            kind,
            repository: input.repository.to_owned(),
            generation: input.generation,
            origin_session: Some(input.change.session.clone()),
            origin_agent: Some(input.change.agent.clone()),
            files: input.change.files.clone(),
            symbols: Vec::new(),
            problem: None,
            detail: input.change.change_id.clone(),
            at_ms: input.now_ms,
        }));
    }

    let receipt_list = receipts(
        input.suppressions,
        &input.baseline.problems,
        &ReceiptContext {
            repository: input.repository,
            change_id: &input.change.change_id,
            session: &input.change.session,
            agent: &input.change.agent,
            at_ms: input.now_ms,
        },
    );

    AnalysisOutcome {
        classified,
        attributed: attributed_all,
        opened,
        closed,
        events,
        receipts: receipt_list,
    }
}
