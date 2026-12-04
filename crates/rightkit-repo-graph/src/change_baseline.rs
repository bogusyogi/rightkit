//! Baselines taken per change, and attribution of a new problem to the changes that caused it, with a confidence.

use serde::{Deserialize, Serialize};

use crate::diagnostic_problem::{
    attribute, classify, AnalysisStatus, Attribution, ClassifiedProblem, Problem, SuppressionSite,
};
use crate::sensor_key::digest_parts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub change_id: String,
    pub repository: String,
    pub work_id: String,
    pub session: String,
    pub agent: String,
    pub files: Vec<String>,
    pub at_ms: u64,
}

impl ChangeRecord {
    pub fn derive_id(
        repository: &str,
        session: &str,
        agent: &str,
        sequence: u64,
        at_ms: u64,
    ) -> String {
        digest_parts(&[
            "change",
            repository,
            session,
            agent,
            &sequence.to_string(),
            &at_ms.to_string(),
        ])
    }
}

/// The problems that existed in the change's inputs before the edit landed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeBaseline {
    pub change_id: String,
    pub repository: String,
    pub work_id: String,
    pub problems: Vec<Problem>,
    pub taken_at_ms: u64,
}

impl ChangeBaseline {
    pub fn lacks(&self, fingerprint: &str) -> bool {
        !self
            .problems
            .iter()
            .any(|problem| problem.fingerprint() == fingerprint)
    }
}

/// The files a problem depends on: its own file, and files reached through the graph (a shared trait, a callee).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProblemInputs {
    pub direct: Vec<String>,
    pub transitive: Vec<String>,
}

impl ProblemInputs {
    pub fn for_problem(problem: &Problem, transitive: Vec<String>) -> Self {
        Self {
            direct: vec![problem.path.clone()],
            transitive,
        }
    }

    pub fn touches_direct(&self, files: &[String]) -> bool {
        files.iter().any(|file| self.direct.contains(file))
    }

    pub fn touches(&self, files: &[String]) -> bool {
        files
            .iter()
            .any(|file| self.direct.contains(file) || self.transitive.contains(file))
    }

    pub fn all(&self) -> Vec<String> {
        let mut all = self.direct.clone();
        all.extend(self.transitive.iter().cloned());
        all.sort();
        all.dedup();
        all
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attributed {
    pub fingerprint: String,
    pub attribution: Attribution,
    pub confidence: Confidence,
    pub change_ids: Vec<String>,
    pub sessions: Vec<String>,
    pub work_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    OwnAgent { session: String },
    Shared,
}

/// A sole-change problem is pushed to its editing agent as its own only when the cause is not doubtful.
pub fn route_for(attribution: Attribution, confidence: Confidence, session: Option<&str>) -> Route {
    match (attribution, session) {
        (Attribution::SoleChange, Some(session)) if confidence != Confidence::Low => {
            Route::OwnAgent {
                session: session.to_owned(),
            }
        }
        _ => Route::Shared,
    }
}

impl Attributed {
    pub fn route(&self) -> Route {
        route_for(
            self.attribution,
            self.confidence,
            self.sessions.first().map(String::as_str),
        )
    }
}

/// Attributes a problem that is new after an analysis.
///
/// A change is a candidate when its own baseline lacked the problem, so a change made after the
/// problem appeared sees it as existing and is never blamed. A candidate is an owner when its
/// files touch the problem's inputs.
pub fn attribute_problem(
    problem: &Problem,
    inputs: &ProblemInputs,
    window: &[(ChangeRecord, ChangeBaseline)],
) -> Attributed {
    let fingerprint = problem.fingerprint();
    let candidates: Vec<&ChangeRecord> = window
        .iter()
        .filter(|(_, baseline)| baseline.lacks(&fingerprint))
        .map(|(record, _)| record)
        .collect();
    let owners: Vec<&ChangeRecord> = candidates
        .iter()
        .copied()
        .filter(|record| inputs.touches(&record.files))
        .collect();
    let attribution = attribute(owners.len(), !owners.is_empty());
    let others_in_flight = candidates.len() > owners.len();
    let confidence = match attribution {
        Attribution::SoleChange => {
            let direct = owners
                .first()
                .is_some_and(|owner| inputs.touches_direct(&owner.files));
            match (direct, others_in_flight) {
                (true, false) => Confidence::High,
                (true, true) | (false, false) => Confidence::Medium,
                (false, true) => Confidence::Low,
            }
        }
        Attribution::AmongSeveral => {
            let mut agents: Vec<&str> = owners.iter().map(|owner| owner.agent.as_str()).collect();
            agents.sort_unstable();
            agents.dedup();
            if agents.len() == 1 {
                Confidence::Medium
            } else {
                Confidence::Low
            }
        }
        Attribution::Unattributed => Confidence::Low,
    };
    let mut sessions: Vec<String> = owners.iter().map(|owner| owner.session.clone()).collect();
    sessions.sort();
    sessions.dedup();
    let mut work_ids: Vec<String> = owners.iter().map(|owner| owner.work_id.clone()).collect();
    work_ids.sort();
    work_ids.dedup();
    Attributed {
        fingerprint,
        attribution,
        confidence,
        change_ids: owners.iter().map(|owner| owner.change_id.clone()).collect(),
        sessions,
        work_ids,
    }
}

/// Classifies an analysis against one change's own baseline.
pub fn classify_against_baseline(
    baseline: &ChangeBaseline,
    after: &[Problem],
    suppressions: &[SuppressionSite],
    status: AnalysisStatus,
) -> Vec<ClassifiedProblem> {
    classify(&baseline.problems, after, suppressions, status)
}
