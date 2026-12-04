//! Problems, their identity, the eight states and attribution to an edit.

use serde::{Deserialize, Serialize};

use crate::sensor_key::digest_parts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemState {
    New,
    Existing,
    Changed,
    Resolved,
    Pending,
    Stale,
    Unknown,
    Suppressed,
}

impl ProblemState {
    pub const ALL: [ProblemState; 8] = [
        Self::New,
        Self::Existing,
        Self::Changed,
        Self::Resolved,
        Self::Pending,
        Self::Stale,
        Self::Unknown,
        Self::Suppressed,
    ];

    pub fn counts_as_resolved(self) -> bool {
        self == Self::Resolved
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub tool: String,
    pub code: String,
    pub enclosing_symbol: String,
    pub message: String,
    pub path: String,
    pub line: u32,
    pub ordinal: u32,
}

pub fn normalize_message(message: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut previous_was_line = false;
    for token in message.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '`' | '\'' | '"' | ',' | '.' | ':'));
        let is_path = trimmed.contains('/') || trimmed.contains('\\');
        let ends_with_position = trimmed.rsplit(':').next().is_some_and(|tail| {
            trimmed.contains(':') && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit())
        });
        let is_number = !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit());
        let drop_number = is_number && previous_was_line;
        previous_was_line = trimmed.eq_ignore_ascii_case("line");
        if is_path || ends_with_position || drop_number {
            continue;
        }
        out.push(token);
    }
    out.join(" ")
}

impl Problem {
    pub fn fingerprint(&self) -> String {
        let ordinal = self.ordinal.to_string();
        digest_parts(&[
            &self.tool,
            &self.code,
            &self.enclosing_symbol,
            &normalize_message(&self.message),
            &ordinal,
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuppressionScope {
    Lines { first: u32, last: u32 },
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuppressionSite {
    pub path: String,
    pub marker: String,
    pub scope: SuppressionScope,
}

impl SuppressionSite {
    pub fn covers(&self, problem: &Problem) -> bool {
        if self.path != problem.path {
            return false;
        }
        match self.scope {
            SuppressionScope::File => true,
            SuppressionScope::Lines { first, last } => {
                problem.line >= first && problem.line <= last
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisStatus {
    Completed,
    Pending,
    Stale,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifiedProblem {
    pub problem: Problem,
    pub state: ProblemState,
}

pub fn classify(
    baseline: &[Problem],
    after: &[Problem],
    suppressions: &[SuppressionSite],
    status: AnalysisStatus,
) -> Vec<ClassifiedProblem> {
    let wrap = |problem: &Problem, state: ProblemState| ClassifiedProblem {
        problem: problem.clone(),
        state,
    };
    match status {
        AnalysisStatus::Pending => {
            return baseline
                .iter()
                .chain(after)
                .map(|p| wrap(p, ProblemState::Pending))
                .collect();
        }
        AnalysisStatus::Stale => {
            return baseline
                .iter()
                .chain(after)
                .map(|p| wrap(p, ProblemState::Stale))
                .collect();
        }
        AnalysisStatus::Failed => {
            return baseline
                .iter()
                .chain(after)
                .map(|p| wrap(p, ProblemState::Unknown))
                .collect();
        }
        AnalysisStatus::Completed => {}
    }
    let mut out = Vec::new();
    for problem in after {
        let fingerprint = problem.fingerprint();
        let state = match baseline.iter().find(|b| b.fingerprint() == fingerprint) {
            None => ProblemState::New,
            Some(previous)
                if previous.path == problem.path
                    && previous.line == problem.line
                    && previous.message == problem.message =>
            {
                ProblemState::Existing
            }
            Some(_) => ProblemState::Changed,
        };
        out.push(wrap(problem, state));
    }
    for problem in baseline {
        let fingerprint = problem.fingerprint();
        if after.iter().any(|a| a.fingerprint() == fingerprint) {
            continue;
        }
        let state = if suppressions.iter().any(|site| site.covers(problem)) {
            ProblemState::Suppressed
        } else {
            ProblemState::Resolved
        };
        out.push(wrap(problem, state));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribution {
    SoleChange,
    AmongSeveral,
    Unattributed,
}

pub fn attribute(changes_in_window: usize, change_touches_problem_inputs: bool) -> Attribution {
    match (change_touches_problem_inputs, changes_in_window) {
        (false, _) | (_, 0) => Attribution::Unattributed,
        (true, 1) => Attribution::SoleChange,
        (true, _) => Attribution::AmongSeveral,
    }
}

impl Attribution {
    pub fn pushed_to_editing_agent(self) -> bool {
        self == Self::SoleChange
    }

    pub fn becomes_condition(self) -> bool {
        true
    }
}
