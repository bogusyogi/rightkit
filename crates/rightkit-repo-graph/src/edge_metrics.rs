//! Precision and recall of edges and ranked lists against an oracle (Blueprint work orders 07.1
//! and 07.4).
//!
//! The oracle fixtures hold call graphs from a compiler or a language server. A predicted edge is
//! correct when the oracle holds it. Scores are per language, because the gates are: rank 5 needs
//! precision of at least [`RANK5_MIN_PRECISION`] and recall of at least [`RANK5_MIN_RECALL`] on
//! every language's fixtures.

use std::collections::{BTreeMap, BTreeSet};

/// Rank 5 precision gate (07.1).
pub const RANK5_MIN_PRECISION: f64 = 0.95;

/// Rank 5 recall gate (07.1).
pub const RANK5_MIN_RECALL: f64 = 0.80;

/// A caller-to-callee pair, by stable symbol key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdgeKey {
    pub source: String,
    pub target: String,
}

/// The counts behind a score.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub true_positive: usize,
    pub false_positive: usize,
    pub false_negative: usize,
}

/// Precision and recall with the counts they come from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    pub counts: Counts,
    pub precision: f64,
    pub recall: f64,
}

fn ratio(numerator: usize, denominator: usize, empty: f64) -> f64 {
    if denominator == 0 {
        empty
    } else {
        numerator as f64 / denominator as f64
    }
}

impl Score {
    pub fn from_counts(counts: Counts) -> Self {
        let predicted = counts.true_positive + counts.false_positive;
        let expected = counts.true_positive + counts.false_negative;
        // Nothing predicted against a non-empty oracle fails closed: precision is 0, not undefined.
        let precision_empty = if counts.false_negative == 0 { 1.0 } else { 0.0 };
        Self {
            counts,
            precision: ratio(counts.true_positive, predicted, precision_empty),
            recall: ratio(counts.true_positive, expected, 1.0),
        }
    }

    pub fn meets(&self, min_precision: f64, min_recall: f64) -> bool {
        self.precision >= min_precision && self.recall >= min_recall
    }
}

/// Score predicted edges against the oracle's.
pub fn score_edges(predicted: &BTreeSet<EdgeKey>, oracle: &BTreeSet<EdgeKey>) -> Score {
    let true_positive = predicted.intersection(oracle).count();
    Score::from_counts(Counts {
        true_positive,
        false_positive: predicted.len() - true_positive,
        false_negative: oracle.len() - true_positive,
    })
}

/// Score per language. Both maps are keyed by the language's name.
pub fn score_by_language(
    predicted: &BTreeMap<String, BTreeSet<EdgeKey>>,
    oracle: &BTreeMap<String, BTreeSet<EdgeKey>>,
) -> BTreeMap<String, Score> {
    let empty = BTreeSet::new();
    predicted
        .keys()
        .chain(oracle.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|language| {
            let score = score_edges(
                predicted.get(language).unwrap_or(&empty),
                oracle.get(language).unwrap_or(&empty),
            );
            (language.clone(), score)
        })
        .collect()
}

/// The languages that miss the gate, each with a reason. Empty means the gate holds.
pub fn gate_failures(
    scores: &BTreeMap<String, Score>,
    min_precision: f64,
    min_recall: f64,
) -> Vec<String> {
    let mut failures = Vec::new();
    for (language, score) in scores {
        if score.counts.true_positive + score.counts.false_negative == 0 {
            failures.push(format!("{language}: no oracle fixture"));
        }
        if score.precision < min_precision {
            failures.push(format!(
                "{language}: precision {:.3} is below {min_precision:.2}",
                score.precision
            ));
        }
        if score.recall < min_recall {
            failures.push(format!(
                "{language}: recall {:.3} is below {min_recall:.2}",
                score.recall
            ));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(source: &str, target: &str) -> EdgeKey {
        EdgeKey {
            source: source.into(),
            target: target.into(),
        }
    }

    #[test]
    fn scores_count_misses_and_extras() {
        let oracle: BTreeSet<_> = [edge("a", "b"), edge("a", "c")].into();
        let predicted: BTreeSet<_> = [edge("a", "b"), edge("a", "x")].into();
        let score = score_edges(&predicted, &oracle);
        assert_eq!(score.counts.true_positive, 1);
        assert!((score.precision - 0.5).abs() < 1e-9);
        assert!((score.recall - 0.5).abs() < 1e-9);
        assert!(!score.meets(RANK5_MIN_PRECISION, RANK5_MIN_RECALL));
    }

    #[test]
    fn predicting_nothing_against_a_real_oracle_fails() {
        let oracle: BTreeSet<_> = [edge("a", "b")].into();
        let score = score_edges(&BTreeSet::new(), &oracle);
        assert!(score.precision.abs() < 1e-9);
        let scores: BTreeMap<_, _> = [("python".to_owned(), score)].into();
        assert_eq!(gate_failures(&scores, 0.95, 0.80).len(), 2);
    }

    #[test]
    fn a_language_without_an_oracle_fixture_fails_the_gate() {
        let predicted: BTreeMap<_, _> = [("go".to_owned(), BTreeSet::new())].into();
        let scores = score_by_language(&predicted, &BTreeMap::new());
        assert!(!gate_failures(&scores, RANK5_MIN_PRECISION, RANK5_MIN_RECALL).is_empty());
    }
}
