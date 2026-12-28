//! Runs, problems, hand-overs, conflicts and unread lines, in the rows of `rundb/parity`.

use super::{Record, RunHistory, RunHistoryError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Outcomes that stand once recorded.
pub(crate) const FINAL: [&str; 8] = [
    "pass",
    "fail",
    "cancelled",
    "refused",
    "changed",
    "not-run",
    "timeout",
    "interrupted",
];

/// Which device each origin id belongs to, and how liveness of a local process is known.
#[derive(Default)]
pub struct Devices<'a> {
    /// Origin ids of the device the reader is on.
    pub local: Vec<String>,
    /// Device names of other origins; an origin not named is a device of its own.
    pub others: HashMap<String, String>,
    /// True only when the local process (id, start) is surely gone. Without it a run
    /// without an end stays unknown.
    pub gone: Option<&'a dyn Fn(i64, i64) -> bool>,
}

impl Devices<'_> {
    /// The device of an origin; empty for the one the reader is on.
    pub(super) fn of(&self, origin: &str) -> String {
        if self.local.iter().any(|l| l == origin) {
            return String::new();
        }
        self.others
            .get(origin)
            .cloned()
            .unwrap_or_else(|| origin.to_string())
    }
}

/// One check inside a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Check {
    pub name: String,
    pub ms: f64,
    pub outcome: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub decision: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
}

/// One row, with the fields and names of `rundb/parity` format 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Row {
    pub row: String,
    pub origin: String,
    pub run: String,
    pub start: String,
    pub end: String,
    pub at: String,
    pub session: String,
    pub repo: String,
    pub source: String,
    pub name: String,
    pub tool: String,
    pub version: String,
    pub outcome: String,
    pub decision: String,
    pub code: String,
    pub ms: Option<f64>,
    pub gate: String,
    pub parent: String,
    pub replaced: bool,
    pub checks: Vec<Check>,
    pub device: String,
    pub signature: String,
    pub first_at: String,
    pub last_at: String,
    pub count: u64,
    pub passed_at: String,
    pub to: String,
    pub answered: String,
    pub event: String,
    pub digest: String,
    pub file: String,
    pub offset: u64,
    pub why: String,
}

/// The text that makes two failures one problem: the check and the first line of what it
/// said, with folders dropped and numbers masked.
pub fn signature(check: &str, says: &str) -> String {
    let words: Vec<String> = says
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .map(|word| {
            let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
            let mut out = String::new();
            for c in base.chars() {
                if !c.is_ascii_digit() {
                    out.push(c);
                } else if !out.ends_with('#') {
                    out.push('#');
                }
            }
            out
        })
        .collect();
    let text: String = words.join(" ").chars().take(200).collect();
    format!("{check}: {text}")
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

fn outcome_of(word: &str) -> String {
    if word != "interrupted" && FINAL.contains(&word) {
        word.to_string()
    } else {
        "unknown".to_string()
    }
}

#[derive(Default)]
struct Pair {
    start: Option<Record>,
    end: Option<Record>,
}

/// A check that passed or failed, for problems.
struct Seen {
    device: String,
    repo: String,
    name: String,
    at: String,
    says: Option<String>,
}

impl RunHistory {
    /// Every row the stored records give, in a fixed order.
    pub fn rows(&self, devices: &Devices<'_>) -> Result<Vec<Row>, RunHistoryError> {
        let mut runs: BTreeMap<(String, String), Pair> = BTreeMap::new();
        let mut handed: BTreeMap<(String, String), Row> = BTreeMap::new();
        let mut statement = self
            .connection
            .prepare("SELECT line FROM run_events ORDER BY event_id")?;
        let lines = statement.query_map([], |row| row.get::<_, String>(0))?;
        for line in lines {
            let record: Record = serde_json::from_str(&line?)?;
            let key = (record.origin_id.clone(), record.run_id.clone());
            match record.phase() {
                "start" => runs.entry(key).or_default().start = Some(record),
                "end" => runs.entry(key).or_default().end = Some(record),
                phase @ ("handed" | "handed-back") => {
                    let row = handed.entry(key).or_default();
                    row.row = "handover".into();
                    row.origin = record.origin_id;
                    row.run = record.run_id;
                    row.name = text(&record.data, "name");
                    row.to = text(&record.data, "to_version");
                    if phase == "handed" {
                        row.at = record.at;
                    } else {
                        let yes = record.data["answered"].as_bool() == Some(true);
                        row.answered = if yes { "yes" } else { "no" }.into();
                    }
                }
                _ => {}
            }
        }

        let mut rows = Vec::new();
        let mut seen = Vec::new();
        for ((origin, run), pair) in &runs {
            let device = devices.of(origin);
            let mut row = run_row(origin, run, pair, devices);
            record_checks(pair, &row, &device, &mut seen);
            row.replaced = !row.parent.is_empty() && {
                let parent = (origin.clone(), row.parent.clone());
                runs.contains_key(&parent)
                    && handed.get(&parent).is_some_and(|h| h.answered != "yes")
            };
            rows.push(row);
        }
        rows.extend(problems(seen));
        rows.extend(handed.into_values());

        let mut statement = self
            .connection
            .prepare("SELECT event_id, digest FROM run_conflicts ORDER BY event_id, digest")?;
        let conflicts = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for conflict in conflicts {
            let (event, digest) = conflict?;
            rows.push(Row {
                row: "conflict".into(),
                event,
                digest: digest.chars().take(32).collect(),
                ..Row::default()
            });
        }
        let mut statement = self
            .connection
            .prepare("SELECT file, at, why FROM run_unread ORDER BY journal, file, at")?;
        let unread = statement.query_map([], |row| {
            Ok(Row {
                row: "unread".into(),
                file: row.get(0)?,
                offset: row.get::<_, i64>(1)? as u64,
                why: row.get(2)?,
                ..Row::default()
            })
        })?;
        for row in unread {
            rows.push(row?);
        }
        Ok(rows)
    }
}

fn run_row(origin: &str, run: &str, pair: &Pair, devices: &Devices<'_>) -> Row {
    let Some(first) = pair.start.as_ref().or(pair.end.as_ref()) else {
        return Row::default();
    };
    let last = pair.end.as_ref().unwrap_or(first);
    let pick = |a: &str, b: &str| if a.is_empty() { b } else { a }.to_string();
    let data = |key: &str| pick(&text(&first.data, key), &text(&last.data, key));
    let gates = [&first.gate_run_id, &last.gate_run_id];
    let mut named = gates.iter().filter(|g| !g.is_empty());
    let gate = named.next().map(|g| g.as_str()).unwrap_or_default();
    let gate = if named.all(|other| other.as_str() == gate) {
        gate
    } else {
        ""
    };
    let mut row = Row {
        row: "run".into(),
        origin: origin.into(),
        run: run.into(),
        start: pair
            .start
            .as_ref()
            .map_or_else(String::new, |r| r.event_id.clone()),
        at: first.at.clone(),
        session: pick(&first.session_id, &last.session_id),
        repo: pick(&first.repo, &last.repo),
        source: data("source"),
        name: data("name"),
        tool: data("tool"),
        version: first.producer_version.clone(),
        outcome: "unknown".into(),
        gate: gate.into(),
        parent: pick(&first.parent_run_id, &last.parent_run_id),
        ..Row::default()
    };
    let Some(end) = &pair.end else {
        let pid = first.data["pid"].as_i64().unwrap_or_default();
        let start = first.data["process_start"].as_i64().unwrap_or_default();
        let gone = devices.of(origin).is_empty()
            && pid > 0
            && devices.gone.is_some_and(|gone| gone(pid, start));
        if gone {
            row.outcome = "interrupted".into();
        }
        return row;
    };
    row.end.clone_from(&end.event_id);
    row.outcome = outcome_of(&end.outcome);
    row.decision = pick(&text(&end.data, "decision"), "none");
    row.code = text(&end.data, "code");
    row.ms = end.duration_ms;
    row.checks = end.data["steps"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| Check {
                    name: text(step, "name"),
                    ms: step["ms"].as_f64().unwrap_or_default(),
                    outcome: outcome_of(&text(step, "outcome")),
                    decision: pick(&text(step, "decision"), "none"),
                    code: text(step, "code"),
                })
                .collect()
        })
        .unwrap_or_default();
    row
}

/// The checks of an ended run that count for problems. A run without steps is its own check,
/// and a failure of it counts only when it says what failed.
fn record_checks(pair: &Pair, row: &Row, device: &str, seen: &mut Vec<Seen>) {
    let Some(end) = &pair.end else { return };
    let mut add = |name: &str, outcome: &str, says: String| {
        let failed = matches!(outcome, "fail" | "timeout");
        if failed || outcome == "pass" {
            seen.push(Seen {
                device: device.into(),
                repo: row.repo.clone(),
                name: name.into(),
                at: end.at.clone(),
                says: failed.then_some(says),
            });
        }
    };
    match end.data["steps"].as_array() {
        Some(steps) => {
            for step in steps {
                add(
                    &text(step, "name"),
                    &text(step, "outcome"),
                    text(step, "says"),
                );
            }
        }
        None => {
            let says = text(&end.data, "says");
            if end.outcome == "pass" || !says.is_empty() {
                add(&row.name, &end.outcome, says);
            }
        }
    }
}

fn problems(mut seen: Vec<Seen>) -> Vec<Row> {
    seen.sort_by(|a, b| a.at.cmp(&b.at));
    let mut all: BTreeMap<(String, String, String), Row> = BTreeMap::new();
    for check in seen.iter().filter(|s| s.says.is_some()) {
        let says = check.says.as_deref().unwrap_or_default();
        let sign = signature(&check.name, says);
        let key = (check.device.clone(), check.repo.clone(), sign.clone());
        let row = all.entry(key).or_insert_with(|| Row {
            row: "problem".into(),
            device: check.device.clone(),
            repo: check.repo.clone(),
            name: check.name.clone(),
            signature: sign,
            first_at: check.at.clone(),
            ..Row::default()
        });
        row.last_at.clone_from(&check.at);
        row.count += 1;
    }
    for row in all.values_mut() {
        for pass in seen.iter().filter(|s| s.says.is_none()) {
            if pass.device == row.device
                && pass.repo == row.repo
                && pass.name == row.name
                && pass.at > row.last_at
            {
                row.passed_at.clone_from(&pass.at);
            }
        }
    }
    all.into_values().collect()
}
