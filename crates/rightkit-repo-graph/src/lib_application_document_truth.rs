//! Native port of `blueprint/src/lib/application/service.mjs`'s
//! `documentTruth` operation and `blueprint/src/graph/doc-truth-projection.mjs`.
//!
//! Ported by lane LIB5 (r5 windows closure). This is a pure, generation-bound
//! projection over claims, claim-code edges, and document-supersession rows
//! that the native store already persists (`Generation::claims`,
//! `Generation::claim_code_edges`, `Generation::document_supersession`) but
//! that the query dispatch path (`GraphGeneration`) drops on load. It reads
//! only from an already-loaded `store::Generation` and performs no I/O of its
//! own, matching `projectDocumentTruth` in the legacy module exactly:
//! grounding state derivation (direct/indirect/unsupported/contradicted/
//! ambiguous/stale), citation dedup, and per-grounding-state counts.

use crate::api::{BlueprintError, BlueprintRequest};
use crate::store::Generation;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const GROUNDING_STATES: [&str; 6] = [
    "direct",
    "indirect",
    "unsupported",
    "contradicted",
    "ambiguous",
    "stale",
];
const DETERMINISTIC_CLASSES: [&str; 3] = [
    "EXTRACTED",
    "DETERMINISTIC_EXTRACTION",
    "AUTHORITATIVE_SEMANTIC",
];

/// Execute the `documentTruth` operation against an already-loaded
/// generation. Mirrors `service.documentTruth` minus the freshness-session
/// wrapping, which the native one-shot dispatch (`engine.rs`) already
/// provides uniformly for every query-shaped operation.
pub fn execute_document_truth(
    generation: &Generation,
    request: &BlueprintRequest,
) -> Result<Value, BlueprintError> {
    let generation_id = generation.generation_id().unwrap_or("").to_owned();
    let freshness = request
        .input
        .get("freshness")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let limit = request
        .input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(200) as usize;
    let claim_id_filter = request.input.get("claimId").and_then(Value::as_str);
    let kind_filter = request.input.get("kind").and_then(Value::as_str);

    let claims = generation.claims.clone().unwrap_or_default();
    let edges = generation.claim_code_edges.clone().unwrap_or_default();
    let supersedes = generation.document_supersession.clone().unwrap_or_default();

    // Join claim_code_edges onto their claim by claimId, matching the SQL
    // join `listClaimSlice` performs in the legacy store layer.
    let mut edges_by_claim: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for edge in &edges {
        if let Some(claim_id) = edge.get("claimId").and_then(Value::as_str) {
            if let Some(kind) = kind_filter {
                if edge.get("kind").and_then(Value::as_str) != Some(kind) {
                    continue;
                }
            }
            edges_by_claim
                .entry(claim_id.to_owned())
                .or_default()
                .push(edge);
        }
    }

    let mut grounded = Vec::new();
    let mut counts: BTreeMap<&str, u64> =
        GROUNDING_STATES.iter().map(|state| (*state, 0)).collect();
    let mut returned_claims: Vec<Value> = Vec::new();
    let mut stale_claims: Vec<Value> = Vec::new();
    let mut matching_claims = 0usize;
    let mut stale_total = 0u64;
    for claim in claims.iter() {
        let claim_id = claim.get("id").and_then(Value::as_str).unwrap_or("");
        if let Some(want) = claim_id_filter {
            if claim_id != want {
                continue;
            }
        }
        let claim_edges = edges_by_claim.get(claim_id).cloned().unwrap_or_default();
        let state = grounding_state(&claim_edges, &freshness);
        *counts.entry(state).or_insert(0) += 1;
        matching_claims += 1;
        let stale_status = claim.get("status").and_then(Value::as_str) == Some("stale");
        if stale_status || state == "contradicted" || state == "stale" {
            stale_total += 1;
        }
        if stale_status && stale_claims.len() < limit {
            stale_claims.push(json!({
                "claimId": claim.get("id").cloned().unwrap_or(Value::Null),
                "source": claim.get("source").cloned().unwrap_or(Value::Null),
                "line": claim.get("line").cloned().unwrap_or(Value::Null),
                "text": claim.get("text").cloned().unwrap_or(Value::Null),
            }));
        }
        if grounded.len() >= limit {
            continue;
        }
        returned_claims.push(claim.clone());

        let mut citations = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut observed = Vec::new();
        for edge in &claim_edges {
            let edge_citations = citations_for(edge);
            for citation in &edge_citations {
                let key = citation.to_string();
                if seen.insert(key) {
                    citations.push(citation.clone());
                }
            }
            observed.push(json!({
                "kind": edge.get("kind").cloned().unwrap_or(Value::Null),
                "source": edge.get("source").cloned().unwrap_or(Value::Null),
                "target": edge.get("target").cloned().unwrap_or(Value::Null),
                "reason": edge.get("reason").cloned().unwrap_or(Value::Null),
                "provenance": edge.get("confidenceClass").cloned().unwrap_or(Value::Null),
                "confidence": public_confidence(edge),
                "evidence": edge_citations,
            }));
        }
        let all_null = !observed.is_empty()
            && observed
                .iter()
                .all(|row| row.get("confidence").map(Value::is_null).unwrap_or(true));
        let confidence = if all_null {
            Value::Null
        } else {
            Value::Array(
                observed
                    .iter()
                    .filter_map(|row| row.get("confidence").cloned())
                    .filter(|value| !value.is_null())
                    .collect(),
            )
        };
        let mismatch = match state {
            "contradicted" => {
                json!({"present": true, "reason": "declared_intent_conflicts_with_observed_code"})
            }
            "ambiguous" => json!({"present": true, "reason": "conflicting_grounding_evidence"}),
            _ => json!({"present": false, "reason": Value::Null}),
        };

        grounded.push(json!({
            "claimId": claim.get("id").cloned().unwrap_or(Value::Null),
            "declared": {
                "documentId": claim.get("documentId").cloned().unwrap_or(Value::Null),
                "source": claim.get("source").cloned().unwrap_or(Value::Null),
                "line": claim.get("line").cloned().unwrap_or(Value::Null),
                "status": claim.get("status").cloned().unwrap_or(Value::String("unknown".into())),
                "sourceHash": claim.get("sha1").cloned().unwrap_or(Value::Null),
            },
            "grounding": state,
            "observed": observed,
            "mismatch": mismatch,
            "citations": citations,
            "confidence": confidence,
            "invalidation": {
                "generationId": generation_id,
                "freshness": freshness,
                "stale": state == "stale",
            },
        }));
    }

    let counts_value: Map<String, Value> = GROUNDING_STATES
        .iter()
        .map(|state| {
            (
                state.to_string(),
                Value::from(*counts.get(state).unwrap_or(&0)),
            )
        })
        .collect();

    let mut missing_total = 0usize;
    let mut missing_references: Vec<Value> = Vec::new();
    for edge in &edges {
        if edge.get("kind").and_then(Value::as_str) != Some("missing_reference") {
            continue;
        }
        if let Some(want) = claim_id_filter {
            if edge.get("claimId").and_then(Value::as_str) != Some(want) {
                continue;
            }
        }
        missing_total += 1;
        if missing_references.len() < limit {
            missing_references.push(json!({
                "claimId": edge.get("claimId").cloned().unwrap_or(Value::Null),
                "source": edge.pointer("/evidence/docRef/path").cloned().unwrap_or(Value::Null),
                "line": edge.pointer("/evidence/docRef/line").cloned().unwrap_or(Value::Null),
                "path": edge.pointer("/evidence/codeRef/path").cloned().unwrap_or(Value::Null),
                "reason": edge.get("reason").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let invalid_markers: Vec<Value> = supersedes
        .iter()
        .filter(|row| row.get("sourceKind").and_then(Value::as_str) == Some("invalid_marker"))
        .take(limit)
        .cloned()
        .collect();
    let count = |state: &str| counts.get(state).copied().unwrap_or(0);
    let summary = json!({
        "claims": matching_claims,
        "matched": count("direct") + count("indirect"),
        "stale": stale_total,
        "missing": missing_total,
        "unsupported": count("unsupported"),
        "ambiguous": count("ambiguous"),
    });
    let truncated = matching_claims > returned_claims.len();
    let omissions = if truncated {
        json!([{
            "reason": "limit",
            "limit": limit,
            "omitted": matching_claims - returned_claims.len(),
        }])
    } else {
        json!([])
    };

    Ok(json!({
        "schemaVersion": 1,
        "generationId": generation_id,
        "claims": returned_claims,
        "grounding": grounded,
        "groundingCounts": Value::Object(counts_value),
        "summary": summary,
        "missingReferences": missing_references,
        "staleClaims": stale_claims,
        "invalidSupersessionMarkers": invalid_markers,
        "supersedes": supersedes,
        "omissions": omissions,
        "truncated": truncated,
    }))
}

fn public_confidence(edge: &Value) -> Value {
    let class = edge
        .get("confidenceClass")
        .and_then(Value::as_str)
        .unwrap_or("");
    if DETERMINISTIC_CLASSES.contains(&class) {
        Value::Null
    } else {
        edge.get("confidence").cloned().unwrap_or(Value::Null)
    }
}

/// The first present of a nested `evidence` pointer (what the store loads) and a flat field
/// (the legacy row shape).
fn evidence_field(edge: &Value, pointer: &str, flat: &str) -> Value {
    edge.pointer(pointer)
        .filter(|value| !value.is_null())
        .or_else(|| edge.get(flat))
        .cloned()
        .unwrap_or(Value::Null)
}

fn citations_for(edge: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(path) = evidence_field(edge, "/evidence/docRef/path", "evidenceDocPath").as_str() {
        out.push(json!({
            "kind": "document",
            "path": path,
            "line": evidence_field(edge, "/evidence/docRef/line", "evidenceDocLine"),
            "contentHash": evidence_field(edge, "/evidence/docRef/sha1", "evidenceDocSha1"),
        }));
    }
    if let Some(path) = evidence_field(edge, "/evidence/codeRef/path", "evidenceCodePath").as_str()
    {
        out.push(json!({
            "kind": "code",
            "path": path,
            "nodeId": evidence_field(edge, "/evidence/codeNode/id", "evidenceCodeNodeId"),
            "contentHash": evidence_field(
                edge,
                "/evidence/codeNode/contentHash",
                "evidenceCodeContentHash",
            ),
        }));
    }
    out
}

fn grounding_state(edges: &[&Value], freshness: &str) -> &'static str {
    if freshness != "unknown" && freshness != "fresh" {
        return "stale";
    }
    let mut has_supports = false;
    let mut has_contradicts = false;
    let mut has_supersedes = false;
    for edge in edges {
        match edge.get("kind").and_then(Value::as_str) {
            Some("supports") => has_supports = true,
            Some("contradicts") => has_contradicts = true,
            Some("supersedes") => has_supersedes = true,
            _ => {}
        }
    }
    if has_supports && has_contradicts {
        return "ambiguous";
    }
    if has_contradicts {
        return "contradicted";
    }
    if has_supports {
        return "direct";
    }
    if has_supersedes {
        return "indirect";
    }
    "unsupported"
}
