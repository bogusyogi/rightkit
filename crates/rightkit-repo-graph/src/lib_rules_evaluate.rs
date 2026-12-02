//! Native Rust port of `blueprint/src/lib/rules/evaluate.mjs`.
//!
//! Lane LIB3 (r5 closure): no prior native equivalent found (grep of
//! `evaluateRules`/`pathMatches` across membrane-blueprint/src and
//! membrane-runtime/src produced no match; the shared provenance tag
//! `FACT_PROVENANCE_RULE_RESOLVED` already exists in `evidence_authority.rs`
//! and is reused here rather than redefined). Ported behavior: deterministic
//! local rule evaluation over graph edges — each match becomes a finding
//! carrying a stable fingerprint, cited evidence, and an explicit
//! `authority: "declaration"` tag; findings are never treated as graph
//! writes.

use crate::evidence_authority::FACT_PROVENANCE_RULE_RESOLVED;
use crate::lib_rules_parser::Rule;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub kind: String,
    pub confidence_tier: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RuleFinding {
    pub rule_id: String,
    pub rule_version: String,
    pub state: String,
    pub severity: String,
    pub fingerprint: String,
    pub source: String,
    pub target: String,
    pub evidence_path: Vec<String>,
    pub generation_id: Option<String>,
    pub confidence_tier: Option<String>,
    pub message: String,
    pub remediation: String,
    pub authority: &'static str,
    pub provenance: &'static str,
}

/// Mirrors `pathMatches(pattern, path)`: `**` matches any depth, `*` matches
/// within a path segment, `None`/empty pattern matches everything.
pub fn path_matches(pattern: Option<&str>, path: &str) -> bool {
    let Some(pattern) = pattern else { return true };
    if pattern.is_empty() {
        return true;
    }
    if pattern == path {
        return true;
    }
    let mut regex_src = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    regex_src.push_str(".*");
                } else {
                    regex_src.push_str("[^/]*");
                }
            }
            c if ".+^${}()|[]\\".contains(c) => {
                regex_src.push('\\');
                regex_src.push(c);
            }
            c => regex_src.push(c),
        }
    }
    regex_src.push('$');
    regex::Regex::new(&regex_src)
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

/// Mirrors `evaluateRules({ rules, edges, nodes, providerVersions, generationId })`, with the
/// exceptions each rule carries applied at the current time: a finding a valid exception covers
/// keeps its place with `state: "suppressed"` instead of `"violation"`.
pub fn evaluate_rules(
    rules: &[Rule],
    edges: &[GraphEdge],
    provider_versions: &HashMap<String, String>,
    generation_id: Option<&str>,
) -> Vec<RuleFinding> {
    let now_ms = crate::iso_time::parse_iso_ms(&crate::iso_time::iso_now()).unwrap_or(0);
    evaluate_rules_with_exceptions(rules, edges, provider_versions, generation_id, &[], now_ms)
}

/// [`evaluate_rules`] at `now_ms` with `extra_exceptions` beside the ones each rule carries.
pub fn evaluate_rules_with_exceptions(
    rules: &[Rule],
    edges: &[GraphEdge],
    provider_versions: &HashMap<String, String>,
    generation_id: Option<&str>,
    extra_exceptions: &[serde_json::Value],
    now_ms: i64,
) -> Vec<RuleFinding> {
    let mut findings = Vec::new();
    for rule in rules {
        let rule_version = provider_versions
            .get(&rule.id)
            .cloned()
            .unwrap_or_else(|| "1.0.0".to_string());
        for edge in edges {
            let from_matches = path_matches(rule.from.path.as_deref(), &edge.source);
            let to_path = rule.disallow.to.as_ref().and_then(|t| t.path.as_deref());
            let to_matches = path_matches(to_path, &edge.target);
            let kind_matches = match &rule.disallow.edge_kinds {
                Some(kinds) if !kinds.is_empty() => kinds.contains(&edge.kind),
                _ => true,
            };
            if !from_matches || !to_matches || !kind_matches {
                continue;
            }
            let edge_kind_version = provider_versions
                .get(&edge.kind)
                .cloned()
                .unwrap_or_default();
            let fingerprint = rightkit_fs::digest::sha256_bytes(
                format!(
                    "{}:{}:{}:{}:{}:{}",
                    rule.id, rule_version, edge.source, edge.kind, edge.target, edge_kind_version
                )
                .as_bytes(),
            )[..16]
                .to_string();
            let suppressed = crate::lib_rules_exceptions::suppressed_by_exception(
                &rule.id,
                &edge.source,
                &rule.exceptions,
                now_ms,
            ) || crate::lib_rules_exceptions::suppressed_by_exception(
                &rule.id,
                &edge.source,
                extra_exceptions,
                now_ms,
            );
            findings.push(RuleFinding {
                rule_id: rule.id.clone(),
                rule_version: rule_version.clone(),
                state: if suppressed {
                    "suppressed"
                } else {
                    "violation"
                }
                .to_string(),
                severity: rule.severity.clone(),
                fingerprint,
                source: edge.source.clone(),
                target: edge.target.clone(),
                evidence_path: vec![edge.source.clone(), edge.target.clone()],
                generation_id: generation_id.map(|s| s.to_string()),
                confidence_tier: edge.confidence_tier.clone(),
                message: format!(
                    "rule {} violated by {} -> {} ({})",
                    rule.id, edge.source, edge.target, edge.kind
                ),
                remediation: rule.rationale.clone().unwrap_or_default(),
                authority: "declaration",
                provenance: FACT_PROVENANCE_RULE_RESOLVED,
            });
        }
    }
    findings
}
