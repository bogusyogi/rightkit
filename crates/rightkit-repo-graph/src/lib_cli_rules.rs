//! Native Rust dispatch for the CLI `rules` verb
//! (`blueprint/scripts/cli/commands.mjs:458` case `"rules"`).
//!
//! Lane V3 (r5 closure). The legacy `rules` verb reads
//! `<repoRoot>/blueprint.rules.yml`, parses it with
//! `blueprint/src/lib/rules/parser.mjs`'s `parseRules` (already ported at
//! [`crate::lib_rules_parser::parse_rules`]), and for every subcommand
//! (`check`, `baseline`, `explain`) reports the parsed rule inventory —
//! legacy never wires graph evaluation into this CLI verb (evaluation is a
//! separate programmatic path via
//! [`crate::lib_rules_evaluate::evaluate_rules`]), so this port matches
//! that exact scope: file discovery, parsing, and the same three
//! deterministic inventory payload shapes, with the same `rules_missing`
//! typed error when `blueprint.rules.yml` is absent.

use crate::api::BlueprintError;
use crate::lib_rules_evaluate::GraphEdge as RuleEdge;
use crate::lib_rules_parser::parse_rules;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum RulesCliError {
    /// Mirrors `machineError("rules_missing", ...)` + `EXIT.USAGE`.
    RulesMissing,
    /// Mirrors `machineError("usage", "blueprint rules <sub> is not a known subcommand")`.
    UnknownSubcommand(String),
}

/// Mirrors the `case "rules"` dispatch body for every known subcommand
/// (`check` is the default when none is given, matching
/// `args._[0] ?? args.subcommand ?? "check"`). Returns `Err` for an unknown
/// subcommand, mirroring the legacy `usage` machine error.
pub fn run(repo_root: &Path, subcommand: Option<&str>) -> Result<Value, RulesCliError> {
    let subcommand = subcommand.unwrap_or("check");
    let rules_path = repo_root.join("blueprint.rules.yml");
    if !rules_path.exists() {
        return Err(RulesCliError::RulesMissing);
    }
    let source = fs::read_to_string(&rules_path).map_err(|_| RulesCliError::RulesMissing)?;
    let parsed = parse_rules(&source);

    match subcommand {
        "check" => Ok(serde_json::json!({
            "schemaVersion": 1,
            "ruleCount": parsed.rules.len(),
            "rules": parsed.rules.iter().map(|r| serde_json::json!({"id": r.id, "severity": r.severity})).collect::<Vec<_>>(),
        })),
        "baseline" | "explain" => Ok(serde_json::json!({
            "schemaVersion": 1,
            "command": subcommand,
            "ruleCount": parsed.rules.len(),
        })),
        other => Err(RulesCliError::UnknownSubcommand(other.to_string())),
    }
}

fn node_path(generation: &crate::graph::GraphGeneration) -> HashMap<&str, &str> {
    generation
        .nodes
        .iter()
        .map(|node| {
            (
                node.id.as_str(),
                node.path.as_deref().unwrap_or(node.id.as_str()),
            )
        })
        .collect()
}

/// `rules baseline [name]`: evaluate `blueprint.rules.yml` over the current generation's edges
/// (each end by its file path) and capture the fingerprints of the violations as the named
/// baseline (`default` when no name is given) in the repository's `rules-baselines` directory.
/// A finding a valid rule exception suppresses is not captured. Answers the baseline summary
/// with `ruleCount`, `suppressedCount` and the directory. Needs a built graph; a missing one
/// answers the store's own error.
pub fn capture_baseline(repo_root: &Path, name: Option<&str>) -> Result<Value, BlueprintError> {
    let rules_path = repo_root.join("blueprint.rules.yml");
    let source = fs::read_to_string(&rules_path).map_err(|_| {
        let error = RulesCliError::RulesMissing;
        BlueprintError::new(error.code(), error.message())
    })?;
    let parsed = parse_rules(&source);
    let (generation, _) =
        crate::engine::load_current_shared(&crate::graph_dir::graph_db_path(repo_root))?;
    let paths = node_path(&generation);
    let edges: Vec<RuleEdge> = generation
        .edges
        .iter()
        .filter_map(|edge| {
            let target = edge.target.as_deref()?;
            Some(RuleEdge {
                source: paths
                    .get(edge.source.as_str())
                    .copied()
                    .unwrap_or(edge.source.as_str())
                    .to_string(),
                target: paths.get(target).copied().unwrap_or(target).to_string(),
                kind: edge.kind.clone(),
                confidence_tier: edge
                    .evidence
                    .first()
                    .and_then(|evidence| evidence.get("confidenceTier"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect();
    let findings = crate::lib_rules_evaluate::evaluate_rules(
        &parsed.rules,
        &edges,
        &HashMap::new(),
        Some(&generation.generation_id),
    );
    let suppressed = findings
        .iter()
        .filter(|finding| finding.state == "suppressed")
        .count();
    let captured: Vec<Value> = findings
        .iter()
        .filter(|finding| finding.state != "suppressed")
        .map(crate::lib_rules_baseline::rule_finding_value)
        .collect();
    let dir = crate::lib_rules_baseline::baselines_dir(repo_root);
    let baseline = crate::lib_rules_baseline::capture_named_baseline(
        &dir,
        name.unwrap_or("default"),
        &generation.generation_id,
        &captured,
        None,
    )?;
    Ok(serde_json::json!({
        "schemaVersion": 1,
        "command": "baseline",
        "ruleCount": parsed.rules.len(),
        "suppressedCount": suppressed,
        "baseline": baseline,
        "directory": dir.to_string_lossy(),
    }))
}

impl RulesCliError {
    pub fn code(&self) -> &'static str {
        match self {
            RulesCliError::RulesMissing => "rules_missing",
            RulesCliError::UnknownSubcommand(_) => "usage",
        }
    }
    pub fn message(&self) -> String {
        match self {
            RulesCliError::RulesMissing => {
                "blueprint.rules.yml not found in repository root".to_string()
            }
            RulesCliError::UnknownSubcommand(sub) => {
                format!("blueprint rules {sub} is not a known subcommand")
            }
        }
    }
}
