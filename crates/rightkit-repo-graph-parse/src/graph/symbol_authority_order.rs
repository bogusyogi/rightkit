//! Categorical symbol authority order.
//!
//! Port of the ordering semantics of `blueprint/src/graph/symbol-authority-order.mjs`. A bounded
//! selection of symbols must use the same categorical authority as the later graph ranking:
//! sorting by confidence first would discard compiler facts before the comparator ever saw them.
//! The legacy module registered SQL functions; this crate selects over the loaded generation, so
//! the same two keys are functions of a node's first evidence entry. The categorical key always
//! precedes the confidence tie-break at every selection site.

use crate::evidence_authority::{
    semantic_authority_rank_for_fact, FACT_PROVENANCE_HEURISTIC_BRIDGE,
};
use crate::model::GraphNode;
use serde_json::{json, Value};
use std::cmp::Ordering;

fn fact_of(node: &GraphNode) -> Value {
    match node.evidence.first() {
        Some(fact) if fact.is_object() => fact.clone(),
        _ => json!({}),
    }
}

/// The categorical authority rank of a symbol's fact; lower is stronger.
pub fn symbol_authority_rank(node: &GraphNode) -> i64 {
    semantic_authority_rank_for_fact(&fact_of(node))
}

/// The secondary key: the symbol's confidence when it is untagged legacy data or heuristic
/// evidence, and -1 otherwise. It never supplies authority and never outranks a categorical fact.
pub fn symbol_confidence_tiebreak(node: &GraphNode) -> f64 {
    let fact = fact_of(node);
    let confidence = match fact.get("confidence").and_then(Value::as_f64) {
        Some(value) if value.is_finite() && (0.0..=1.0).contains(&value) => value,
        _ => return -1.0,
    };
    let absent = |key: &str| fact.get(key).is_none_or(Value::is_null);
    let legacy = [
        "provenance",
        "precisionTier",
        "provider",
        "sourceProvider",
        "confidenceTier",
        "resolved",
    ]
    .iter()
    .all(|key| absent(key));
    let heuristic = semantic_authority_rank_for_fact(&fact)
        == semantic_authority_rank_for_fact(
            &json!({"provenance": FACT_PROVENANCE_HEURISTIC_BRIDGE}),
        );
    if legacy || heuristic {
        confidence
    } else {
        -1.0
    }
}

/// Authority rank ascending, then path, then id: the order of a bounded symbol selection.
pub fn compare_symbol_authority(left: &GraphNode, right: &GraphNode) -> Ordering {
    symbol_authority_rank(left)
        .cmp(&symbol_authority_rank(right))
        .then_with(|| left.path.cmp(&right.path))
        .then_with(|| left.id.cmp(&right.id))
}

/// The same order without the path key, as the qualified-name lane uses.
pub fn compare_symbol_authority_by_id(left: &GraphNode, right: &GraphNode) -> Ordering {
    symbol_authority_rank(left)
        .cmp(&symbol_authority_rank(right))
        .then_with(|| left.id.cmp(&right.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, evidence: Value) -> GraphNode {
        GraphNode {
            id: id.to_owned(),
            kind: "symbol".to_owned(),
            path: Some("a.rs".to_owned()),
            name: Some("a".to_owned()),
            generation_id: String::new(),
            evidence: vec![evidence],
        }
    }

    #[test]
    fn compiler_facts_precede_exact_ast_facts() {
        let compiler = node(
            "b",
            json!({"precisionTier": "COMPILER", "provider": "scip-python"}),
        );
        let ast = node("a", json!({"confidenceTier": "EXACT_RESOLUTION"}));
        assert_eq!(compare_symbol_authority(&compiler, &ast), Ordering::Less);
    }

    #[test]
    fn tagged_facts_have_no_confidence_tiebreak() {
        let tagged = node(
            "a",
            json!({"confidenceTier": "EXACT_RESOLUTION", "confidence": 0.9}),
        );
        let legacy = node("b", json!({"confidence": 0.9}));
        assert_eq!(symbol_confidence_tiebreak(&tagged), -1.0);
        assert_eq!(symbol_confidence_tiebreak(&legacy), 0.9);
    }
}
