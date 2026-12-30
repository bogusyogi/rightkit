//! The embeddings gate: configuration and evaluation harness (Blueprint work order 07.6).
//!
//! The baseline arm is Blueprint's existing retrieval path. The candidate arm adds GraphRight's
//! symbol cards. Embeddings stay off unless a run of this harness passes all three conditions:
//! concept recall at 10 rises by at least five points, identifier recall does not drop, and an
//! exact path makes no model call. This module holds the configuration and the arithmetic. The
//! measurements need runs over the oracle fixtures, so none are recorded here.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The kind of query a case asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryClass {
    /// A description of behaviour, with no identifier in it.
    Concept,
    /// A symbol name or part of one.
    Identifier,
    /// A path that names a file or symbol exactly.
    ExactPath,
}

/// The gate's configuration. Embeddings are off by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateConfig {
    /// The switch the product reads. The gate never turns it on; it only says whether it may be.
    pub enabled: bool,
    /// Rank cut-off for recall.
    pub k: usize,
    /// Concept recall at `k` must rise by at least this many points.
    pub min_concept_gain_points: f64,
    /// Identifier recall at `k` may drop by at most this many points.
    pub max_identifier_drop_points: f64,
    /// Model calls an exact-path query may make.
    pub max_exact_path_model_calls: u64,
    /// Fewest cases per class before a verdict is given.
    pub min_cases_per_class: usize,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            k: 10,
            min_concept_gain_points: 5.0,
            max_identifier_drop_points: 0.0,
            max_exact_path_model_calls: 0,
            min_cases_per_class: 30,
        }
    }
}

/// One evaluation case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvalCase {
    pub id: String,
    pub class: QueryClass,
    pub query: String,
    /// Symbol ids that answer the query.
    pub relevant: BTreeSet<String>,
}

/// One arm's result for one case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub case_id: String,
    pub ranked: Vec<String>,
    pub model_calls: u64,
}

/// All runs of one arm.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arm {
    pub name: String,
    pub runs: Vec<Run>,
}

/// The recall of one arm per class, in points (0 to 100), and its model calls on exact paths.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArmScores {
    pub recall_points: BTreeMap<QueryClass, f64>,
    pub cases: BTreeMap<QueryClass, usize>,
    pub exact_path_model_calls: u64,
    /// Cases the arm has no run for; each counts as zero recall.
    pub missing_runs: usize,
}

/// Why embeddings may not be turned on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    TooFewCases(QueryClass),
    ConceptGainBelowThreshold,
    IdentifierRecallDropped,
    ExactPathCalledModel,
    MissingRuns,
}

impl Reason {
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooFewCases(_) => "too_few_cases",
            Self::ConceptGainBelowThreshold => "concept_gain_below_threshold",
            Self::IdentifierRecallDropped => "identifier_recall_dropped",
            Self::ExactPathCalledModel => "exact_path_called_model",
            Self::MissingRuns => "missing_runs",
        }
    }
}

/// The verdict of one evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct GateReport {
    pub baseline: ArmScores,
    pub candidate: ArmScores,
    pub concept_gain_points: f64,
    pub identifier_change_points: f64,
    pub failures: Vec<Reason>,
}

impl GateReport {
    /// True only when every condition holds. The product's switch stays a separate decision.
    pub fn passes(&self) -> bool {
        self.failures.is_empty()
    }
}

fn recall_at(k: usize, relevant: &BTreeSet<String>, ranked: &[String]) -> f64 {
    if relevant.is_empty() {
        return 0.0;
    }
    let hits = ranked
        .iter()
        .take(k)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|id| relevant.contains(*id))
        .count();
    hits as f64 / relevant.len() as f64
}

/// Score one arm over the cases.
pub fn score_arm(config: &GateConfig, cases: &[EvalCase], arm: &Arm) -> ArmScores {
    let runs: BTreeMap<&str, &Run> = arm
        .runs
        .iter()
        .map(|run| (run.case_id.as_str(), run))
        .collect();
    let mut sums: BTreeMap<QueryClass, f64> = BTreeMap::new();
    let mut scores = ArmScores::default();
    for case in cases {
        *scores.cases.entry(case.class).or_default() += 1;
        let recall = match runs.get(case.id.as_str()) {
            Some(run) => {
                if case.class == QueryClass::ExactPath {
                    scores.exact_path_model_calls += run.model_calls;
                }
                recall_at(config.k, &case.relevant, &run.ranked)
            }
            None => {
                scores.missing_runs += 1;
                0.0
            }
        };
        *sums.entry(case.class).or_default() += recall;
    }
    for (class, sum) in sums {
        let count = scores.cases.get(&class).copied().unwrap_or(0);
        scores
            .recall_points
            .insert(class, 100.0 * sum / count.max(1) as f64);
    }
    scores
}

/// Evaluate the candidate arm against the baseline.
pub fn evaluate(
    config: &GateConfig,
    cases: &[EvalCase],
    baseline: &Arm,
    candidate: &Arm,
) -> GateReport {
    let base = score_arm(config, cases, baseline);
    let cand = score_arm(config, cases, candidate);
    let points = |scores: &ArmScores, class: QueryClass| {
        scores.recall_points.get(&class).copied().unwrap_or(0.0)
    };
    let concept_gain = points(&cand, QueryClass::Concept) - points(&base, QueryClass::Concept);
    let identifier_change =
        points(&cand, QueryClass::Identifier) - points(&base, QueryClass::Identifier);
    let mut failures = Vec::new();
    for class in [
        QueryClass::Concept,
        QueryClass::Identifier,
        QueryClass::ExactPath,
    ] {
        if cand.cases.get(&class).copied().unwrap_or(0) < config.min_cases_per_class {
            failures.push(Reason::TooFewCases(class));
        }
    }
    if base.missing_runs + cand.missing_runs > 0 {
        failures.push(Reason::MissingRuns);
    }
    if concept_gain < config.min_concept_gain_points {
        failures.push(Reason::ConceptGainBelowThreshold);
    }
    if identifier_change < -config.max_identifier_drop_points {
        failures.push(Reason::IdentifierRecallDropped);
    }
    if cand.exact_path_model_calls > config.max_exact_path_model_calls {
        failures.push(Reason::ExactPathCalledModel);
    }
    GateReport {
        baseline: base,
        candidate: cand,
        concept_gain_points: concept_gain,
        identifier_change_points: identifier_change,
        failures,
    }
}

/// Whether the product may run embeddings: the switch is on and the gate passed.
pub fn effective(config: &GateConfig, report: Option<&GateReport>) -> bool {
    config.enabled && report.is_some_and(GateReport::passes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> GateConfig {
        GateConfig {
            min_cases_per_class: 1,
            ..GateConfig::default()
        }
    }

    fn cases() -> Vec<EvalCase> {
        [
            ("c", QueryClass::Concept),
            ("i", QueryClass::Identifier),
            ("p", QueryClass::ExactPath),
        ]
        .into_iter()
        .map(|(id, class)| EvalCase {
            id: id.into(),
            class,
            query: id.into(),
            relevant: ["x".to_owned()].into(),
        })
        .collect()
    }

    fn arm(concept_hit: bool, calls: u64) -> Arm {
        let ranked = |hit: bool| {
            if hit {
                vec!["x".to_owned()]
            } else {
                vec!["y".to_owned()]
            }
        };
        Arm {
            name: "a".into(),
            runs: vec![
                Run {
                    case_id: "c".into(),
                    ranked: ranked(concept_hit),
                    model_calls: 0,
                },
                Run {
                    case_id: "i".into(),
                    ranked: ranked(true),
                    model_calls: 0,
                },
                Run {
                    case_id: "p".into(),
                    ranked: ranked(true),
                    model_calls: calls,
                },
            ],
        }
    }

    #[test]
    fn the_gate_passes_only_with_all_three_conditions() {
        let pass = evaluate(&config(), &cases(), &arm(false, 0), &arm(true, 0));
        assert!(pass.passes());
        assert!(!effective(&config(), Some(&pass)));
        let enabled = GateConfig {
            enabled: true,
            ..config()
        };
        assert!(effective(&enabled, Some(&pass)));

        let no_gain = evaluate(&config(), &cases(), &arm(true, 0), &arm(true, 0));
        assert_eq!(no_gain.failures, [Reason::ConceptGainBelowThreshold]);
        let called = evaluate(&config(), &cases(), &arm(false, 0), &arm(true, 1));
        assert_eq!(called.failures, [Reason::ExactPathCalledModel]);
    }

    #[test]
    fn the_default_is_off_with_the_ruled_thresholds() {
        let config = GateConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.max_exact_path_model_calls, 0);
    }
}
