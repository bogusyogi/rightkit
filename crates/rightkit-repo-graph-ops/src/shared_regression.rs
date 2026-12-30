//! Shared and unattributed regressions become a condition on every piece of work whose inputs they touch.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::change_baseline::{Attributed, ProblemInputs, Route};
use crate::diagnostic_problem::{Attribution, Problem};
use crate::work_condition::{Condition, ConditionOrigin};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkItem {
    pub work_id: String,
    pub repository: String,
    pub branch: String,
    pub inputs: Vec<String>,
}

impl WorkItem {
    pub fn touched_by(&self, inputs: &ProblemInputs) -> bool {
        let own: HashSet<&str> = self.inputs.iter().map(String::as_str).collect();
        inputs.all().iter().any(|file| own.contains(file.as_str()))
    }
}

pub fn touching_work<'a>(items: &'a [WorkItem], inputs: &ProblemInputs) -> Vec<&'a WorkItem> {
    items
        .iter()
        .filter(|item| item.touched_by(inputs))
        .collect()
}

/// The conditions a new regression opens.
///
/// A regression with one clear owner is a condition on that owner's work. A shared or
/// unattributed regression is a condition on every work item whose inputs it touches, so a
/// regression no single agent can be blamed for still blocks acceptance until it is resolved or
/// waived.
pub fn conditions_for_regression(
    problem: &Problem,
    attributed: &Attributed,
    inputs: &ProblemInputs,
    items: &[WorkItem],
    repository: &str,
    now_ms: u64,
) -> Vec<Condition> {
    match attributed.route() {
        Route::OwnAgent { .. } => attributed
            .work_ids
            .iter()
            .map(|work_id| {
                let branch = items
                    .iter()
                    .find(|item| &item.work_id == work_id)
                    .map(|item| item.branch.as_str())
                    .unwrap_or_default();
                Condition::from_problem(
                    problem,
                    attributed,
                    ConditionOrigin::Introduced,
                    work_id,
                    repository,
                    branch,
                    now_ms,
                )
            })
            .collect(),
        Route::Shared => {
            let origin = if attributed.attribution == Attribution::Unattributed {
                ConditionOrigin::Unattributed
            } else {
                ConditionOrigin::Shared
            };
            touching_work(items, inputs)
                .into_iter()
                .map(|item| {
                    Condition::from_problem(
                        problem,
                        attributed,
                        origin,
                        &item.work_id,
                        &item.repository,
                        &item.branch,
                        now_ms,
                    )
                })
                .collect()
        }
    }
}
