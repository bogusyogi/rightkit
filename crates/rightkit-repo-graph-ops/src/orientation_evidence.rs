//! Native port of `blueprint/src/lib/orientation-evidence.mjs`.
//!
//! Forge-consumable orientation evidence: a typed record derived from an orientation receipt.
//! Blueprint emits the evidence; Forge attests it and gates signoff. Nothing here enforces
//! signoff.

use crate::api::BlueprintError;
use crate::incremental_phase2::{canonical_json, write_json_atomic};
use rightkit_fs::digest::sha256_bytes;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const ORIENTATION_EVIDENCE_KIND: &str = "blueprint_orientation";
pub const ORIENTATION_EVIDENCE_SCHEMA_VERSION: u64 = 1;

/// SHA-256 hex of the canonical (sorted-key) JSON of `value`.
pub fn sha256_hex(value: &Value) -> String {
    match value {
        Value::String(text) => sha256_bytes(text.as_bytes()),
        other => sha256_bytes(canonical_json(other).as_bytes()),
    }
}

/// Digest a candidate set for receipt and evidence binding: `sha256:` plus the hash of its
/// schema version, provider, freshness, candidate identities and omission reasons.
pub fn candidate_set_digest(candidate_set: &Value) -> String {
    let candidates: Vec<Value> = candidate_set
        .get("candidates")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|candidate| {
                    json!({
                        "id": candidate.get("id"), "sourceRef": candidate.get("sourceRef"),
                        "sourceHash": candidate.get("sourceHash"),
                        "protected": candidate.get("protected"), "exact": candidate.get("exact"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let omissions: Vec<Value> = candidate_set
        .get("omissions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|omission| json!({"id": omission.get("id"), "reason": omission.get("reason")}))
                .collect()
        })
        .unwrap_or_default();
    let payload = json!({
        "schemaVersion": candidate_set.get("schemaVersion").cloned().unwrap_or_else(|| json!(1)),
        "provider": candidate_set.get("provider").cloned().unwrap_or(Value::Null),
        "freshness": candidate_set.get("freshness").cloned().unwrap_or(Value::Null),
        "candidates": candidates,
        "omissions": omissions,
    });
    format!("sha256:{}", sha256_hex(&payload))
}

/// Build the Forge-compatible evidence record of an orientation receipt. `supports_or_refutes`
/// is `supports` (the default) or `refutes`.
pub fn build_orientation_evidence(
    receipt: &Value,
    supports_or_refutes: Option<&str>,
) -> Result<Value, BlueprintError> {
    let receipt_id = receipt
        .get("receiptId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            BlueprintError::invalid("orientation evidence requires a receipt with receiptId")
        })?;
    let overlay_revision = receipt
        .get("overlayRevision")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let manifest_digest = receipt
        .get("manifestDigest")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let content_hash = receipt
        .get("candidateSetDigest")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            receipt
                .get("contentHash")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| format!("sha256:{}", sha256_hex(&json!(receipt_id))));
    let field = |key: &str| receipt.get(key).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "schemaVersion": ORIENTATION_EVIDENCE_SCHEMA_VERSION,
        "kind": ORIENTATION_EVIDENCE_KIND,
        "locator": format!("blueprint://receipt/{receipt_id}"),
        "content_hash": content_hash,
        "invalidation_key": format!("{manifest_digest}:{overlay_revision}"),
        "trust_class": "host_attested",
        "supports_or_refutes": supports_or_refutes.unwrap_or("supports"),
        "receiptId": receipt_id,
        "generationId": field("generationId"),
        "manifestDigest": field("manifestDigest"),
        "sessionId": field("sessionId"),
        "taskId": field("taskId"),
        "repoIdentity": field("repoIdentity"),
        "issuedAt": field("issuedAt"),
        "status": receipt.get("status").cloned().unwrap_or_else(|| json!("active")),
    }))
}

/// Write the evidence of `receipt` to `out_path` (an atomic replace) and return the path and the
/// record.
pub fn write_orientation_evidence_file(
    receipt: &Value,
    out_path: &Path,
    supports_or_refutes: Option<&str>,
) -> Result<(PathBuf, Value), BlueprintError> {
    let evidence = build_orientation_evidence(receipt, supports_or_refutes)?;
    let target = if out_path.is_absolute() {
        out_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| BlueprintError::new("orientation_evidence_failed", error.to_string()))?
            .join(out_path)
    };
    write_json_atomic(&target, &evidence)
        .map_err(|error| BlueprintError::new("orientation_evidence_failed", error.message))?;
    Ok((target, evidence))
}

/// The default evidence file of a receipt under `dir`.
pub fn default_evidence_path(dir: &Path, receipt_id: &str) -> PathBuf {
    dir.join(format!("blueprint-orientation-{receipt_id}.json"))
}
