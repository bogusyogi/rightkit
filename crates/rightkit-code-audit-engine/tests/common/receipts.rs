//! Explicit host receipts for integration fixtures. These helpers model a
//! successful fixture transport/reviewer; they are called only by tests whose
//! scenario includes those events.
//!
//! A fixture disposition is the string `"upheld"` or `"unresolved"`.

use crate::budget::record_budget_usage;
use crate::negative::negative_review;
use rightkit_code_audit_engine::native_providers::reasoning::{
    delivery_chunk_manifest,
    ingest::{mint_runtime_delivery, mint_runtime_verification},
    ReasoningInvocation,
};
use rightkit_evidence_contracts::{canonical_digest, canonical_json_bytes};
use serde_json::{json, Value};
use std::path::Path;

pub fn deliver(run: &Path, request: &ReasoningInvocation) {
    let proof = json!({
        "schemaVersion": 1,
        "kind": "legion-evidence-delivery",
        "source": "host-transport",
        "receiptId": format!("fixture-host:{}", request.request_id),
        "requestId": request.request_id,
        "packetDigest": canonical_digest(&request.packet).unwrap(),
        "deliveredPacketBytes": canonical_json_bytes(&request.packet).unwrap().len(),
        "complete": true,
        "truncated": false,
        "chunks": delivery_chunk_manifest(request).unwrap(),
    });
    mint_runtime_delivery(run, request, &proof).unwrap();
}

pub fn verify(run: &Path, request: &ReasoningInvocation, result: &mut Value, disposition: &str) {
    let originals = result["findings"].as_array().cloned().unwrap_or_default();
    let withdrawn = result["withdrawn"].as_array().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for (index, original) in originals.iter().enumerate() {
        let id = original["id"].as_str().expect("fixture finding ID");
        let (verdict, status) = match disposition {
            "upheld" => ("upheld", "verified"),
            "unresolved" => ("unresolved", "unverified"),
            other => panic!("unknown fixture disposition {other:?}"),
        };
        result["findings"][index]["verifyStatus"] = json!(status);
        if request.provider_id == "reasoning.correctness"
            || original["lens"].as_str() == Some("correctness")
        {
            result["findings"][index]["verificationMethod"] = json!("adversarial-skeptic-pass");
        }
        rows.push(verification_row(request, id, original, verdict, None));
    }
    for original in &withdrawn {
        let id = original["id"].as_str().expect("fixture withdrawal ID");
        let author_finding = json!({"id": id});
        rows.push(verification_row(
            request,
            id,
            &author_finding,
            "contradicted",
            original.get("disproof"),
        ));
    }
    let mut proof = json!({
        "schemaVersion": 1,
        "kind": "legion-runtime-verification",
        "requestId": request.request_id,
        "packetDigest": canonical_digest(&request.packet).unwrap(),
        "findings": rows,
    });
    if originals.is_empty() && withdrawn.is_empty() {
        let plan: Value =
            serde_json::from_slice(&std::fs::read(run.join("plan.json")).unwrap()).unwrap();
        let root = Path::new(
            plan["repository"]
                .as_str()
                .expect("fixture repository root"),
        );
        proof["negativeReview"] = negative_review(request, result, root);
        if disposition == "unresolved" {
            proof["negativeReview"]["verdict"] = json!("unresolved");
            proof["negativeReview"]["reason"] =
                json!("explicit simulated fixture reviewer left negative claim unresolved");
        }
    }
    record_budget_usage(
        run,
        request,
        "fixture-verifier",
        canonical_json_bytes(&proof).unwrap().len() as u64,
    );
    mint_runtime_verification(run, request, &proof).unwrap();
}

pub fn authenticate(
    run: &Path,
    request: &ReasoningInvocation,
    result: &mut Value,
    disposition: &str,
) {
    record_budget_usage(
        run,
        request,
        "fixture-lens",
        canonical_json_bytes(&request.packet).unwrap().len() as u64 + 256,
    );
    deliver(run, request);
    verify(run, request, result, disposition);
}

fn verification_row(
    request: &ReasoningInvocation,
    id: &str,
    author_finding: &Value,
    verdict: &str,
    contradiction: Option<&Value>,
) -> Value {
    let index = id
        .bytes()
        .fold(0u64, |value, byte| value.wrapping_add(byte as u64));
    let mut row = json!({
        "findingId": id,
        "findingDigest": canonical_digest(author_finding).unwrap(),
        "authorFinding": author_finding,
        "verdict": verdict,
        "author": {
            "contextId": format!("fixture-author:{}:{id}", request.request_id),
            "processId": 10_000 + index * 2,
            "processCreated": true,
            "responseDigest": format!("fixture-author-response:{id}"),
        },
        "reviewer": {
            "contextId": format!("fixture-reviewer:{}:{id}", request.request_id),
            "processId": 10_001 + index * 2,
            "processCreated": true,
            "responseDigest": format!("fixture-reviewer-response:{id}"),
        },
        "reason": "explicit fixture host disposition",
        "evidence": [],
        "contradictionAnchorsVerified": false,
    });
    if let Some(anchor) = contradiction {
        row["evidence"] = json!([anchor]);
        row["contradictionAnchorsVerified"] = json!(true);
    }
    row
}
