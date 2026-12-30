//! Affected tests from `TESTS` edges plus runtime coverage (Blueprint work order 07.5).
//!
//! A test is picked when the graph holds a `TESTS` edge to a changed symbol, or when its
//! recorded coverage touches a changed symbol's lines. Coverage is one record per test, read from
//! `lcov` (`TN`, `SF`, `DA`) or from `llvm-cov export` JSON. The pick says whether it is complete.
//! It is complete only when every changed symbol is picked by some test, every known test has
//! either coverage or a `TESTS` edge, the coverage is for the commit under review, and no changed
//! file is outside the symbol graph. Anything less is reported as a gap, never hidden, so a
//! failing test the pick missed is always covered by a pick that says it is incomplete.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

/// Widest line range one coverage segment may expand to.
const MAX_SEGMENT_LINES: u32 = 100_000;

/// Why coverage could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageError {
    /// Not valid JSON.
    NotJson,
    /// JSON without the `data[].files[]` shape llvm-cov exports.
    NotLlvmCov,
}

/// The lines one test executed, by file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestCoverage {
    pub test: String,
    pub files: BTreeMap<String, BTreeSet<u32>>,
}

/// Strip a root prefix and use `/` separators, so coverage paths match the graph's.
pub fn normalize_path(path: &str, root: &str) -> String {
    let path = path.replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    match path.strip_prefix(root) {
        Some(rest) if !root.is_empty() && rest.starts_with('/') => rest[1..].to_owned(),
        _ => path,
    }
}

/// Read `lcov` text. Each `TN:` names a test; records before any `TN:` belong to
/// `default_test`. Records for one test merge.
pub fn parse_lcov(text: &str, root: &str, default_test: &str) -> Vec<TestCoverage> {
    let mut by_test: BTreeMap<String, TestCoverage> = BTreeMap::new();
    let mut test = default_test.to_owned();
    let mut file: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("TN:") {
            test = if name.is_empty() {
                default_test.to_owned()
            } else {
                name.to_owned()
            };
        } else if let Some(path) = line.strip_prefix("SF:") {
            file = Some(normalize_path(path, root));
        } else if let Some(data) = line.strip_prefix("DA:") {
            let mut parts = data.split(',');
            let line_number = parts.next().and_then(|part| part.parse::<u32>().ok());
            let hits = parts.next().and_then(|part| part.parse::<f64>().ok());
            if let (Some(path), Some(number), Some(hits)) = (&file, line_number, hits) {
                if hits > 0.0 {
                    by_test
                        .entry(test.clone())
                        .or_insert_with(|| TestCoverage {
                            test: test.clone(),
                            files: BTreeMap::new(),
                        })
                        .files
                        .entry(path.clone())
                        .or_default()
                        .insert(number);
                }
            }
        } else if line == "end_of_record" {
            file = None;
        }
    }
    by_test.into_values().collect()
}

fn segment_lines(segments: &[Value], lines: &mut BTreeSet<u32>) {
    let read = |segment: &Value| -> Option<(u32, u32, f64, bool, bool)> {
        let items = segment.as_array()?;
        Some((
            u32::try_from(items.first()?.as_u64()?).ok()?,
            u32::try_from(items.get(1)?.as_u64()?).ok()?,
            items.get(2)?.as_f64()?,
            items.get(3)?.as_bool()?,
            items.get(5).and_then(Value::as_bool).unwrap_or(false),
        ))
    };
    let parsed: Vec<_> = segments.iter().filter_map(read).collect();
    for pair in parsed.windows(2) {
        let (line, _, count, has_count, gap) = pair[0];
        let (next_line, next_column, _, _, _) = pair[1];
        if !has_count || gap || count <= 0.0 {
            continue;
        }
        let end = if next_column > 1 {
            next_line
        } else {
            next_line.saturating_sub(1)
        };
        let last = end.max(line).min(line.saturating_add(MAX_SEGMENT_LINES));
        lines.extend(line..=last);
    }
}

/// Read one test's `llvm-cov export` JSON. A segment is `[line, column, count, hasCount,
/// isRegionEntry, isGap]`; a counted, non-gap segment covers its lines up to the next segment.
pub fn parse_llvm_cov_json(
    text: &str,
    root: &str,
    test: &str,
) -> Result<TestCoverage, CoverageError> {
    let value: Value = serde_json::from_str(text).map_err(|_| CoverageError::NotJson)?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or(CoverageError::NotLlvmCov)?;
    let mut coverage = TestCoverage {
        test: test.to_owned(),
        files: BTreeMap::new(),
    };
    for export in data {
        let files = export
            .get("files")
            .and_then(Value::as_array)
            .ok_or(CoverageError::NotLlvmCov)?;
        for file in files {
            let Some(name) = file.get("filename").and_then(Value::as_str) else {
                continue;
            };
            let mut lines = BTreeSet::new();
            if let Some(segments) = file.get("segments").and_then(Value::as_array) {
                segment_lines(segments, &mut lines);
            }
            if !lines.is_empty() {
                coverage
                    .files
                    .entry(normalize_path(name, root))
                    .or_default()
                    .extend(lines);
            }
        }
    }
    Ok(coverage)
}

/// A changed symbol, one-based inclusive lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedSymbol {
    pub id: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// A `TESTS` edge: `test` exercises `symbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestsEdge {
    pub test: String,
    pub symbol: String,
}

/// What the pick is computed from.
#[derive(Debug, Clone)]
pub struct PickInput<'a> {
    pub changed: &'a [ChangedSymbol],
    /// Changed files that hold no symbol (configuration, assets, generated files).
    pub changed_files_without_symbols: &'a [String],
    pub tests_edges: &'a [TestsEdge],
    pub coverage: &'a [TestCoverage],
    /// Every test the graph knows.
    pub known_tests: &'a [String],
    /// True when the coverage was recorded at the commit under review.
    pub coverage_current: bool,
}

/// A test the pick names, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedTest {
    pub test: String,
    pub via_edges: Vec<String>,
    pub via_coverage: Vec<String>,
}

/// A reason the pick may be missing a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// No test is tied to this changed symbol by an edge or by coverage.
    SymbolUncovered(String),
    /// Tests with neither coverage nor a `TESTS` edge: they may exercise the change unseen.
    TestsWithoutEvidence(usize),
    CoverageNotCurrent,
    NoCoverageRecorded,
    FilesOutsideGraph(usize),
}

impl Gap {
    pub fn code(&self) -> &'static str {
        match self {
            Self::SymbolUncovered(_) => "symbol_uncovered",
            Self::TestsWithoutEvidence(_) => "tests_without_evidence",
            Self::CoverageNotCurrent => "coverage_not_current",
            Self::NoCoverageRecorded => "no_coverage_recorded",
            Self::FilesOutsideGraph(_) => "files_outside_graph",
        }
    }
}

/// The pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub tests: Vec<PickedTest>,
    pub complete: bool,
    pub gaps: Vec<Gap>,
}

impl Pick {
    pub fn to_value(&self) -> Value {
        json!({
            "kind": "affected-tests",
            "complete": self.complete,
            "tests": self.tests.iter().map(|picked| json!({
                "test": picked.test,
                "viaEdges": picked.via_edges,
                "viaCoverage": picked.via_coverage,
            })).collect::<Vec<_>>(),
            "gaps": self.gaps.iter().map(|gap| json!({
                "code": gap.code(),
                "detail": match gap {
                    Gap::SymbolUncovered(id) => json!(id),
                    Gap::TestsWithoutEvidence(count) | Gap::FilesOutsideGraph(count) => json!(count),
                    _ => Value::Null,
                },
            })).collect::<Vec<_>>(),
        })
    }
}

/// Pick the tests a change affects.
pub fn pick(input: &PickInput<'_>) -> Pick {
    let mut picked: BTreeMap<String, PickedTest> = BTreeMap::new();
    let mut covered_symbols: BTreeSet<&str> = BTreeSet::new();
    let changed_ids: BTreeSet<&str> = input.changed.iter().map(|c| c.id.as_str()).collect();
    for edge in input.tests_edges {
        if changed_ids.contains(edge.symbol.as_str()) {
            covered_symbols.insert(edge.symbol.as_str());
            let entry = picked
                .entry(edge.test.clone())
                .or_insert_with(|| PickedTest {
                    test: edge.test.clone(),
                    via_edges: Vec::new(),
                    via_coverage: Vec::new(),
                });
            if !entry.via_edges.contains(&edge.symbol) {
                entry.via_edges.push(edge.symbol.clone());
            }
        }
    }
    for record in input.coverage {
        for symbol in input.changed {
            let hit = record.files.get(&symbol.path).is_some_and(|lines| {
                let (low, high) = if symbol.start_line <= symbol.end_line {
                    (symbol.start_line, symbol.end_line)
                } else {
                    (symbol.end_line, symbol.start_line)
                };
                lines.range(low..=high).next().is_some()
            });
            if hit {
                covered_symbols.insert(symbol.id.as_str());
                let entry = picked
                    .entry(record.test.clone())
                    .or_insert_with(|| PickedTest {
                        test: record.test.clone(),
                        via_edges: Vec::new(),
                        via_coverage: Vec::new(),
                    });
                if !entry.via_coverage.contains(&symbol.id) {
                    entry.via_coverage.push(symbol.id.clone());
                }
            }
        }
    }
    let mut gaps = Vec::new();
    if input.coverage.is_empty() {
        gaps.push(Gap::NoCoverageRecorded);
    } else if !input.coverage_current {
        gaps.push(Gap::CoverageNotCurrent);
    }
    for symbol in input.changed {
        if !covered_symbols.contains(symbol.id.as_str()) {
            gaps.push(Gap::SymbolUncovered(symbol.id.clone()));
        }
    }
    let with_coverage: BTreeSet<&str> = input.coverage.iter().map(|c| c.test.as_str()).collect();
    let with_edges: BTreeSet<&str> = input.tests_edges.iter().map(|e| e.test.as_str()).collect();
    let unseen = input
        .known_tests
        .iter()
        .filter(|test| {
            !with_coverage.contains(test.as_str()) && !with_edges.contains(test.as_str())
        })
        .count();
    if unseen > 0 {
        gaps.push(Gap::TestsWithoutEvidence(unseen));
    }
    if !input.changed_files_without_symbols.is_empty() {
        gaps.push(Gap::FilesOutsideGraph(
            input.changed_files_without_symbols.len(),
        ));
    }
    Pick {
        tests: picked.into_values().collect(),
        complete: gaps.is_empty(),
        gaps,
    }
}

/// The result of checking a pick against the tests that actually failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissCheck {
    /// Failing tests the pick did not name.
    pub missed: Vec<String>,
    pub declared_incomplete: bool,
}

impl MissCheck {
    /// The acceptance rule: no failing test is missed, or the pick says it is incomplete.
    pub fn holds(&self) -> bool {
        self.missed.is_empty() || self.declared_incomplete
    }
}

/// Check a pick against the failing tests of a run.
pub fn check_no_miss(failing: &[String], pick: &Pick) -> MissCheck {
    let named: BTreeSet<&str> = pick
        .tests
        .iter()
        .map(|picked| picked.test.as_str())
        .collect();
    MissCheck {
        missed: failing
            .iter()
            .filter(|test| !named.contains(test.as_str()))
            .cloned()
            .collect(),
        declared_incomplete: !pick.complete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol() -> ChangedSymbol {
        ChangedSymbol {
            id: "sym:f".into(),
            path: "src/a.rs".into(),
            start_line: 10,
            end_line: 20,
        }
    }

    #[test]
    fn lcov_records_merge_per_test() {
        let text = "TN:t1\nSF:/r/src/a.rs\nDA:12,3\nDA:30,0\nend_of_record\n";
        let coverage = parse_lcov(text, "/r", "default");
        assert_eq!(coverage.len(), 1);
        assert_eq!(coverage[0].test, "t1");
        assert!(coverage[0].files["src/a.rs"].contains(&12));
        assert!(!coverage[0].files["src/a.rs"].contains(&30));
    }

    #[test]
    fn llvm_cov_segments_cover_counted_lines() {
        let text = r#"{"data":[{"files":[{"filename":"/r/src/a.rs","segments":[[10,1,4,true,true,false],[14,1,0,false,false,false]]}]}]}"#;
        let coverage = parse_llvm_cov_json(text, "/r", "t2").expect("parses");
        let lines = &coverage.files["src/a.rs"];
        assert!(lines.contains(&10) && lines.contains(&13) && !lines.contains(&14));
        assert_eq!(
            parse_llvm_cov_json("{}", "/r", "t").unwrap_err(),
            CoverageError::NotLlvmCov
        );
    }

    #[test]
    fn a_pick_is_complete_only_with_every_symbol_covered() {
        let edges = [TestsEdge {
            test: "t1".into(),
            symbol: "sym:f".into(),
        }];
        let coverage = [TestCoverage {
            test: "t1".into(),
            files: [("src/a.rs".to_owned(), [12u32].into())].into(),
        }];
        let known = ["t1".to_owned()];
        let changed = [symbol()];
        let input = PickInput {
            changed: &changed,
            changed_files_without_symbols: &[],
            tests_edges: &edges,
            coverage: &coverage,
            known_tests: &known,
            coverage_current: true,
        };
        let complete = pick(&input);
        assert!(complete.complete);
        assert_eq!(complete.tests[0].via_edges, ["sym:f"]);
        assert_eq!(complete.tests[0].via_coverage, ["sym:f"]);

        let stale = pick(&PickInput {
            coverage_current: false,
            ..input.clone()
        });
        assert!(!stale.complete);
        let miss = check_no_miss(&["t9".to_owned()], &stale);
        assert_eq!(miss.missed, ["t9"]);
        assert!(miss.holds());
        assert!(!check_no_miss(&["t9".to_owned()], &complete).holds());
    }
}
