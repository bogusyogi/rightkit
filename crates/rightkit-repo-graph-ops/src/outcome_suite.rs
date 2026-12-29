//! The outcome-suite harness definition (Blueprint work order 07.7). Fixtures only.
//!
//! The suite asks whether an agent using Blueprint spends fewer input tokens and fewer
//! exploration calls than one without, at equal task success. It has three arms: `control` (no
//! Blueprint), `blueprint`, and `truncate_only` (the control's tool output cut to the same size,
//! so a gain from Blueprint is not just shorter output). This module defines the fixtures (the
//! repositories, their pinned commits, the tasks and the success checks), validates a suite,
//! and summarises recorded runs with bootstrap intervals. It runs no agent and holds no
//! repository: the suite's repositories and tasks are data the Pulse chat supplies as JSON.
//! A result whose interval spans zero is reported as inconclusive.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Schema of the suite definition.
pub const SUITE_SCHEMA: &str = "BlueprintOutcomeSuiteV1";

/// An arm of the comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arm {
    Control,
    Blueprint,
    TruncateOnly,
}

/// A repository at a pinned commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuiteRepo {
    pub name: String,
    /// The commit every run checks out.
    pub commit: String,
    pub language: String,
}

/// How a run's success is decided, by a command in the checked-out repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuccessCheck {
    pub command: Vec<String>,
    pub expect_exit: i32,
}

/// One task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub repo: String,
    pub prompt: String,
    pub check: SuccessCheck,
}

/// The suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suite {
    pub schema: String,
    pub repos: Vec<SuiteRepo>,
    pub tasks: Vec<Task>,
    pub arms: Vec<Arm>,
    /// Runs of each task in each arm.
    pub replicates: u32,
    /// Seed for the order of runs and for the bootstrap.
    pub seed: u64,
}

/// Parse a suite from JSON.
pub fn parse_suite(text: &str) -> Result<Suite, String> {
    serde_json::from_str(text).map_err(|error| format!("suite JSON: {error}"))
}

/// Problems in a suite; empty means it is runnable.
pub fn validate(suite: &Suite) -> Vec<String> {
    let mut problems = Vec::new();
    if suite.schema != SUITE_SCHEMA {
        problems.push(format!("schema must be {SUITE_SCHEMA}"));
    }
    for arm in [Arm::Control, Arm::Blueprint, Arm::TruncateOnly] {
        if !suite.arms.contains(&arm) {
            problems.push(format!("arm {arm:?} is missing"));
        }
    }
    if suite.replicates == 0 {
        problems.push("replicates must be at least 1".to_owned());
    }
    let repos: BTreeSet<&str> = suite.repos.iter().map(|repo| repo.name.as_str()).collect();
    if repos.len() != suite.repos.len() {
        problems.push("repository names repeat".to_owned());
    }
    for repo in &suite.repos {
        let hex = repo.commit.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !matches!(repo.commit.len(), 40 | 64) || !hex {
            problems.push(format!("{}: commit is not a full object id", repo.name));
        }
    }
    let mut ids = BTreeSet::new();
    for task in &suite.tasks {
        if !ids.insert(task.id.as_str()) {
            problems.push(format!("task {} repeats", task.id));
        }
        if !repos.contains(task.repo.as_str()) {
            problems.push(format!(
                "task {}: repository {} is not in the suite",
                task.id, task.repo
            ));
        }
        if task.check.command.is_empty() {
            problems.push(format!("task {}: success check has no command", task.id));
        }
    }
    if suite.tasks.is_empty() {
        problems.push("the suite has no tasks".to_owned());
    }
    problems
}

/// One recorded run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub task: String,
    pub arm: Arm,
    pub replicate: u32,
    pub input_tokens: u64,
    /// Searches, listings and file reads the agent made to find its way.
    pub exploration_calls: u64,
    pub success: bool,
}

/// A bootstrap interval for a relative change, as a fraction (-0.2 is 20 percent lower).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    pub estimate: f64,
    pub low: f64,
    pub high: f64,
}

/// The reading of one comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Both measures fell with the interval below zero, and success held.
    Better,
    /// A measure rose with the interval above zero, or success fell.
    Worse,
    /// The intervals span zero, or there is too little data.
    Inconclusive,
}

/// One arm against the control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Comparison {
    pub arm: Arm,
    pub input_tokens: Interval,
    pub exploration_calls: Interval,
    /// Difference in success rate, as a fraction of runs.
    pub success_rate: Interval,
    pub verdict: Verdict,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*: deterministic for a seed.
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Per-task means for one arm: tokens, exploration calls and success rate.
fn per_task(records: &[RunRecord], arm: Arm) -> BTreeMap<&str, [f64; 3]> {
    let mut sums: BTreeMap<&str, ([f64; 3], f64)> = BTreeMap::new();
    for record in records.iter().filter(|record| record.arm == arm) {
        let entry = sums.entry(record.task.as_str()).or_default();
        entry.0[0] += record.input_tokens as f64;
        entry.0[1] += record.exploration_calls as f64;
        entry.0[2] += if record.success { 1.0 } else { 0.0 };
        entry.1 += 1.0;
    }
    sums.into_iter()
        .map(|(task, (sum, count))| (task, [sum[0] / count, sum[1] / count, sum[2] / count]))
        .collect()
}

fn relative(treatment: &[[f64; 3]], control: &[[f64; 3]], index: usize, absolute: bool) -> f64 {
    let mean =
        |rows: &[[f64; 3]]| rows.iter().map(|row| row[index]).sum::<f64>() / rows.len() as f64;
    let (t, c) = (mean(treatment), mean(control));
    if absolute {
        t - c
    } else if c == 0.0 {
        0.0
    } else {
        (t - c) / c
    }
}

fn interval(
    pairs: &[([f64; 3], [f64; 3])],
    index: usize,
    absolute: bool,
    iterations: u32,
    seed: u64,
) -> Interval {
    let treatment: Vec<[f64; 3]> = pairs.iter().map(|pair| pair.0).collect();
    let control: Vec<[f64; 3]> = pairs.iter().map(|pair| pair.1).collect();
    let estimate = relative(&treatment, &control, index, absolute);
    let mut rng = Rng(seed | 1);
    let mut draws = Vec::with_capacity(iterations as usize);
    for _ in 0..iterations {
        let mut t = Vec::with_capacity(pairs.len());
        let mut c = Vec::with_capacity(pairs.len());
        for _ in 0..pairs.len() {
            let pick = (rng.next() % pairs.len() as u64) as usize;
            t.push(treatment[pick]);
            c.push(control[pick]);
        }
        draws.push(relative(&t, &c, index, absolute));
    }
    draws.sort_by(|a, b| a.total_cmp(b));
    let at = |fraction: f64| draws[((draws.len() - 1) as f64 * fraction).round() as usize];
    Interval {
        estimate,
        low: at(0.025),
        high: at(0.975),
    }
}

/// Fewest paired tasks a verdict needs.
pub const MIN_PAIRED_TASKS: usize = 5;

/// Compare each non-control arm with the control over tasks both ran, with percentile bootstrap
/// intervals (95 percent) resampling tasks. `success_margin` is the success-rate drop tolerated
/// as "equal".
pub fn summarize(
    records: &[RunRecord],
    iterations: u32,
    seed: u64,
    success_margin: f64,
) -> Vec<Comparison> {
    let control = per_task(records, Arm::Control);
    let mut comparisons = Vec::new();
    for arm in [Arm::Blueprint, Arm::TruncateOnly] {
        let treated = per_task(records, arm);
        let pairs: Vec<([f64; 3], [f64; 3])> = treated
            .iter()
            .filter_map(|(task, row)| control.get(task).map(|other| (*row, *other)))
            .collect();
        if pairs.len() < MIN_PAIRED_TASKS || iterations == 0 {
            let empty = Interval {
                estimate: 0.0,
                low: f64::NEG_INFINITY,
                high: f64::INFINITY,
            };
            comparisons.push(Comparison {
                arm,
                input_tokens: empty,
                exploration_calls: empty,
                success_rate: empty,
                verdict: Verdict::Inconclusive,
            });
            continue;
        }
        let tokens = interval(&pairs, 0, false, iterations, seed);
        let calls = interval(&pairs, 1, false, iterations, seed.wrapping_add(1));
        let success = interval(&pairs, 2, true, iterations, seed.wrapping_add(2));
        let success_held = success.low >= -success_margin;
        let verdict = if tokens.high < 0.0 && calls.high < 0.0 && success_held {
            Verdict::Better
        } else if tokens.low > 0.0 || calls.low > 0.0 || success.high < -success_margin {
            Verdict::Worse
        } else {
            Verdict::Inconclusive
        };
        comparisons.push(Comparison {
            arm,
            input_tokens: tokens,
            exploration_calls: calls,
            success_rate: success,
            verdict,
        });
    }
    comparisons
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suite() -> Suite {
        Suite {
            schema: SUITE_SCHEMA.into(),
            repos: vec![SuiteRepo {
                name: "r".into(),
                commit: "a".repeat(40),
                language: "rust".into(),
            }],
            tasks: vec![Task {
                id: "t1".into(),
                repo: "r".into(),
                prompt: "find the callers".into(),
                check: SuccessCheck {
                    command: vec!["true".into()],
                    expect_exit: 0,
                },
            }],
            arms: vec![Arm::Control, Arm::Blueprint, Arm::TruncateOnly],
            replicates: 3,
            seed: 7,
        }
    }

    #[test]
    fn a_complete_suite_validates_and_a_broken_one_names_its_faults() {
        assert!(validate(&suite()).is_empty());
        let mut broken = suite();
        broken.arms.pop();
        broken.tasks[0].repo = "missing".into();
        broken.repos[0].commit = "main".into();
        assert_eq!(validate(&broken).len(), 3);
    }

    fn records(blueprint_tokens: u64) -> Vec<RunRecord> {
        let mut rows = Vec::new();
        for task in 0..8 {
            for (arm, tokens, calls) in [
                (Arm::Control, 1000 + task * 10, 20),
                (Arm::Blueprint, blueprint_tokens + task * 10, 8),
            ] {
                rows.push(RunRecord {
                    task: format!("t{task}"),
                    arm,
                    replicate: 0,
                    input_tokens: tokens,
                    exploration_calls: calls,
                    success: true,
                });
            }
        }
        rows
    }

    #[test]
    fn a_clear_gain_is_better_and_no_gain_is_inconclusive() {
        let better = summarize(&records(500), 200, 1, 0.0);
        assert_eq!(better[0].verdict, Verdict::Better);
        assert_eq!(better[1].verdict, Verdict::Inconclusive);
        let flat = summarize(&records(1000), 200, 1, 0.0);
        assert_ne!(flat[0].verdict, Verdict::Better);
    }
}
