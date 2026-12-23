//! `adapt recall <query>` selects by its query, through the command body the CLI sends.

use rightkit_adapt::proposal::{
    adjudicate_manifest, build_pending_manifest, verify_user_taste_review, SemanticAdjudicationV1,
    SemanticDecisionV1, USER_TASTE_REVIEW_CONTRACT,
};
use rightkit_context_runtime::adapt_service::{admit_verified_taste_manifest, operator_response};
use rightkit_context_runtime::MemoryStore;
use serde_json::{json, Value};

const AT: &str = "2026-09-08T00:00:00Z";

fn user_said(sequence: u64, text: &str) -> rightkit_agent_transcript::TranscriptEventV1 {
    serde_json::from_value(json!({
        "eventId":format!("user-{sequence}"),"rowIndex":sequence,"byteStart":0,
        "byteEnd":text.len(),"blockIndex":0,"sequence":sequence,"kind":"user_message",
        "role":"user","text":text,"classification":"successful_readonly",
        "class":"successful_readonly","projection":"default","host":"pi",
        "sessionId":"session-1","transcriptId":"transcript-1","parserDigest":"parser-1",
        "synthetic":false,"meta":false,"privateReasoningOmitted":false,
        "redacted":false,"flags":{}
    }))
    .unwrap()
}

/// Admit the rules as active Taste records through the local user review.
fn admit(store: &MemoryStore, rules: &[&str]) {
    let events: Vec<_> = (1u64..)
        .zip(rules)
        .map(|(sequence, rule)| user_said(sequence, rule))
        .collect();
    let candidates = rightkit_adapt::taste::extract_candidates_with_source(
        &events,
        "global",
        &"a".repeat(64),
    );
    assert_eq!(candidates.len(), rules.len());
    let gate1 = store.taste_gate1_review_context().unwrap();
    let pending = build_pending_manifest(
        &candidates,
        store.installation_id(),
        gate1.canonical_pool_sha256(),
        AT,
        &gate1,
    )
    .unwrap();
    let review = SemanticAdjudicationV1 {
        contract_version: USER_TASTE_REVIEW_CONTRACT.into(),
        independent: true,
        issuer_id: String::new(),
        key_id: String::new(),
        installation_id: pending.installation_id.clone(),
        validator_receipt_id: "review-1".into(),
        pending_manifest_sha256: pending.manifest_sha256.clone(),
        canonical_pool_sha256: pending.canonical_pool_sha256.clone(),
        validated_at: AT.into(),
        decisions: pending
            .records
            .iter()
            .map(|record| SemanticDecisionV1 {
                id: record.id.clone(),
                verdict: "valid".into(),
                reason: "said by the user".into(),
            })
            .collect(),
        signature_hex: String::new(),
    };
    let verified = verify_user_taste_review(&pending, review).unwrap();
    let manifest = adjudicate_manifest(&pending, &verified).unwrap();
    admit_verified_taste_manifest(store, &manifest, None).unwrap();
}

#[test]
fn recall_returns_the_record_that_fits_the_query_and_not_the_other() {
    let store = MemoryStore::new();
    admit(
        &store,
        &[
            "Always run focused tests.",
            "Always use metric units in reports.",
        ],
    );

    // k = 1: the filter has to run before the record budget for either query to find its record.
    for (query, wanted) in [("which units?", "metric units"), ("TESTS", "focused tests")] {
        let body = json!({"command":"recall","query":query,"k":1,"scope":"global","dimensions":[]});
        let (status, answer) = operator_response(&store, &body.to_string());
        assert_eq!(status, 200, "{answer}");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let records = answer["records"].as_array().unwrap();
        assert_eq!(records.len(), 1, "{answer}");
        assert!(
            records[0]["rule"].as_str().unwrap().contains(wanted),
            "{answer}"
        );
        let decisions = answer["decisions"].as_array().unwrap();
        assert_eq!(decisions.len(), 2, "{answer}");
        assert!(
            decisions
                .iter()
                .any(|decision| decision["applicability_reason"] == "query_nonmatch"),
            "{answer}"
        );
    }
}
