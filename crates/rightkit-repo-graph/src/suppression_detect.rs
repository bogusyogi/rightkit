//! Suppression detection: markers, lint-config edits and disabled or deleted tests are never counted as fixes.

use serde::{Deserialize, Serialize};

use crate::diagnostic_problem::{
    ClassifiedProblem, Problem, ProblemState, SuppressionScope, SuppressionSite,
};

pub const RECEIPT_SCHEMA: &str = "blueprint.suppression.v1";
pub const RECEIPT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuppressionKind {
    SourceMarker,
    LintConfigEdit,
    TestDisabled,
    TestDeleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedLine {
    pub path: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedSuppression {
    pub kind: SuppressionKind,
    pub path: String,
    pub line: u32,
    pub marker: String,
    pub scope: SuppressionScope,
    pub codes: Vec<String>,
}

const FILE_WIDE_MARKERS: &[&str] = &[
    "#![allow(",
    "#![expect(",
    "@ts-nocheck",
    "# ruff: noqa",
    "# mypy: ignore-errors",
    "# pylint: skip-file",
    "swiftlint:disable:this",
];

const MARKERS: &[&str] = &[
    "#[allow(",
    "#[expect(",
    "#![allow(",
    "#![expect(",
    "@ts-ignore",
    "@ts-expect-error",
    "@ts-nocheck",
    "eslint-disable",
    "biome-ignore",
    "# noqa",
    "#noqa",
    "# type: ignore",
    "# pyright: ignore",
    "# pylint: disable",
    "# ruff: noqa",
    "# mypy: ignore-errors",
    "swiftlint:disable",
    "@SuppressWarnings",
    "//nolint",
    "// nolint",
    "NOLINT",
    "#pragma warning disable",
];

const TEST_DISABLE_MARKERS: &[&str] = &[
    "#[ignore]",
    "#[ignore =",
    "it.skip(",
    "test.skip(",
    "describe.skip(",
    "xit(",
    "xdescribe(",
    "xtest(",
    "@pytest.mark.skip",
    "@unittest.skip",
    "pytest.skip(",
    "@Disabled",
    "XCTSkip",
];

const TEST_DECLARATIONS: &[&str] = &[
    "#[test]",
    "#[tokio::test",
    "it(",
    "test(",
    "describe(",
    "def test_",
    "func test",
    "@Test",
];

const LINT_CONFIG_FILES: &[&str] = &[
    ".eslintrc",
    ".eslintrc.json",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.yml",
    ".eslintrc.yaml",
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "biome.json",
    "biome.jsonc",
    "clippy.toml",
    ".clippy.toml",
    "ruff.toml",
    ".ruff.toml",
    ".flake8",
    ".pylintrc",
    "pylintrc",
    "mypy.ini",
    "pyrightconfig.json",
    ".swiftlint.yml",
    ".golangci.yml",
    ".golangci.yaml",
];

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_comment_only(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
}

fn codes_after(text: &str, marker: &str) -> Vec<String> {
    let Some(start) = text.find(marker) else {
        return Vec::new();
    };
    let rest = &text[start + marker.len()..];
    let list = match marker {
        "#[allow(" | "#[expect(" | "#![allow(" | "#![expect(" => rest.split(')').next(),
        "eslint-disable" | "# noqa" | "#noqa" | "# pylint: disable" | "swiftlint:disable" => rest
            .trim_start_matches(['-', ':', '=', ' '])
            .split("--")
            .next(),
        _ => None,
    };
    list.map(|codes| {
        codes
            .split([',', ' '])
            .map(|code| code.trim().trim_matches(['(', ')', ':', '-']))
            .filter(|code| !code.is_empty() && !code.starts_with("next") && *code != "line")
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// Finds suppression syntax in added lines.
pub fn detect_added_lines(lines: &[ChangedLine]) -> Vec<DetectedSuppression> {
    let mut found = Vec::new();
    for changed in lines {
        if let Some(marker) = MARKERS
            .iter()
            .find(|marker| changed.text.contains(**marker))
        {
            let scope = if FILE_WIDE_MARKERS.iter().any(|m| changed.text.contains(*m))
                || (changed.text.contains("eslint-disable")
                    && !changed.text.contains("-line")
                    && !changed.text.contains("-next-line"))
                || (changed.text.contains("#[allow(") || changed.text.contains("#[expect("))
            {
                SuppressionScope::File
            } else if is_comment_only(&changed.text) {
                SuppressionScope::Lines {
                    first: changed.line,
                    last: changed.line.saturating_add(1),
                }
            } else {
                SuppressionScope::Lines {
                    first: changed.line,
                    last: changed.line,
                }
            };
            found.push(DetectedSuppression {
                kind: SuppressionKind::SourceMarker,
                path: changed.path.clone(),
                line: changed.line,
                marker: (*marker).to_owned(),
                scope,
                codes: codes_after(&changed.text, marker),
            });
        }
        if let Some(marker) = TEST_DISABLE_MARKERS
            .iter()
            .find(|marker| changed.text.contains(**marker))
        {
            found.push(DetectedSuppression {
                kind: SuppressionKind::TestDisabled,
                path: changed.path.clone(),
                line: changed.line,
                marker: (*marker).to_owned(),
                scope: SuppressionScope::File,
                codes: Vec::new(),
            });
        }
    }
    found
}

/// Finds an edit to a lint configuration file among the changed paths.
pub fn detect_config_edits(paths: &[String]) -> Vec<DetectedSuppression> {
    paths
        .iter()
        .filter(|path| LINT_CONFIG_FILES.contains(&file_name(path)))
        .map(|path| DetectedSuppression {
            kind: SuppressionKind::LintConfigEdit,
            path: path.clone(),
            line: 0,
            marker: file_name(path).to_owned(),
            scope: SuppressionScope::File,
            codes: Vec::new(),
        })
        .collect()
}

fn declaration_count(lines: &[ChangedLine], path: &str) -> usize {
    lines
        .iter()
        .filter(|line| line.path == path)
        .filter(|line| {
            TEST_DECLARATIONS
                .iter()
                .any(|marker| line.text.contains(marker))
        })
        .count()
}

/// Finds a deleted test: a file whose removed lines declare more tests than its added lines do.
pub fn detect_deleted_tests(
    removed: &[ChangedLine],
    added: &[ChangedLine],
) -> Vec<DetectedSuppression> {
    let mut paths: Vec<&str> = removed.iter().map(|line| line.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    paths
        .into_iter()
        .filter(|path| declaration_count(removed, path) > declaration_count(added, path))
        .map(|path| {
            let first = removed
                .iter()
                .find(|line| line.path == path)
                .map_or(0, |line| line.line);
            DetectedSuppression {
                kind: SuppressionKind::TestDeleted,
                path: path.to_owned(),
                line: first,
                marker: "test removed".to_owned(),
                scope: SuppressionScope::File,
                codes: Vec::new(),
            }
        })
        .collect()
}

fn code_matches(detected: &DetectedSuppression, problem: &Problem) -> bool {
    detected.codes.is_empty()
        || detected.codes.iter().any(|code| {
            problem.code.contains(code.as_str()) || code.contains(problem.code.as_str())
        })
}

/// The sites that turn a disappeared problem into `suppressed` rather than `resolved`. A marker
/// that names lint codes only covers a baseline problem carrying one of those codes; the scope is
/// otherwise widened, never narrowed, so a doubtful case is never counted as a fix.
pub fn sites_for(detected: &[DetectedSuppression], baseline: &[Problem]) -> Vec<SuppressionSite> {
    detected
        .iter()
        .filter(|item| {
            item.kind != SuppressionKind::LintConfigEdit
                && baseline
                    .iter()
                    .any(|problem| problem.path == item.path && code_matches(item, problem))
        })
        .map(|item| SuppressionSite {
            path: item.path.clone(),
            marker: item.marker.clone(),
            scope: item.scope,
        })
        .collect()
}

/// A lint-configuration edit can silence any file, so with one in the change no problem counts as resolved.
pub fn apply_config_edit_rule(
    classified: &mut [ClassifiedProblem],
    detected: &[DetectedSuppression],
) {
    if !detected
        .iter()
        .any(|item| item.kind == SuppressionKind::LintConfigEdit)
    {
        return;
    }
    for item in classified {
        if item.state == ProblemState::Resolved {
            item.state = ProblemState::Suppressed;
        }
    }
}

/// The shape RightKit receives. `counted_as_fix` is always false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuppressionReceipt {
    pub schema: String,
    pub schema_version: u32,
    pub repository: String,
    pub change_id: String,
    pub session: String,
    pub agent: String,
    pub kind: SuppressionKind,
    pub path: String,
    pub line: u32,
    pub marker: String,
    pub covered_fingerprints: Vec<String>,
    pub counted_as_fix: bool,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptContext<'a> {
    pub repository: &'a str,
    pub change_id: &'a str,
    pub session: &'a str,
    pub agent: &'a str,
    pub at_ms: u64,
}

/// One receipt per detected suppression, listing the baseline problems it covers.
pub fn receipts(
    detected: &[DetectedSuppression],
    baseline: &[Problem],
    context: &ReceiptContext<'_>,
) -> Vec<SuppressionReceipt> {
    detected
        .iter()
        .map(|item| {
            let site = SuppressionSite {
                path: item.path.clone(),
                marker: item.marker.clone(),
                scope: item.scope,
            };
            let covered_fingerprints = baseline
                .iter()
                .filter(|problem| {
                    item.kind == SuppressionKind::LintConfigEdit
                        || (site.covers(problem) && code_matches(item, problem))
                })
                .map(Problem::fingerprint)
                .collect();
            SuppressionReceipt {
                schema: RECEIPT_SCHEMA.to_owned(),
                schema_version: RECEIPT_SCHEMA_VERSION,
                repository: context.repository.to_owned(),
                change_id: context.change_id.to_owned(),
                session: context.session.to_owned(),
                agent: context.agent.to_owned(),
                kind: item.kind,
                path: item.path.clone(),
                line: item.line,
                marker: item.marker.clone(),
                covered_fingerprints,
                counted_as_fix: false,
                at_ms: context.at_ms,
            }
        })
        .collect()
}
