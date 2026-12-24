//! The claim review: a span that covers only part of a number neither states nor binds it.

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;

use rightkit_channel_memory::{
    claim_review, parse, ClaimReviewOutput, ClaimReviewRequest, NewReview, Proof, ProofAnnotation,
    ProofRow, ProofStore, ReviewError, ReviewRow, Scope, TextSpan,
};

const PROOF: &str = "proof.receipt-launch-week";

/// One stored, approved proof and nothing else.
struct Bank {
    record: String,
    stored: Cell<u32>,
}

impl ProofStore for Bank {
    fn require_scope(&self, _: &Scope) -> Result<(), ReviewError> {
        Ok(())
    }
    fn latest_memory_document(&self, _: &Scope) -> Result<Option<String>, ReviewError> {
        Ok(None)
    }
    fn proof_record(&self, _: &Scope, id: &str) -> Result<Option<String>, ReviewError> {
        Ok((id == PROOF).then(|| self.record.clone()))
    }
    fn exists_in_other_scope(&self, _: &Scope, _: &str) -> Result<bool, ReviewError> {
        Ok(false)
    }
    fn proof_rows(&self, _: &Scope) -> Result<Vec<ProofRow>, ReviewError> {
        Ok(vec![ProofRow {
            proof_id: PROOF.into(),
            status: "approved".into(),
            record_json: self.record.clone(),
        }])
    }
    fn retired_claims(&self, _: &Scope) -> Result<Vec<(String, String)>, ReviewError> {
        Ok(Vec::new())
    }
    fn keep_retired_claim(&self, _: &Scope, _: &str, _: &str) -> Result<(), ReviewError> {
        Ok(())
    }
    fn is_marked_expired(&self, _: &Scope, _: &str) -> Result<bool, ReviewError> {
        Ok(false)
    }
    fn mark_expired(&self, _: &Scope, _: &str, _: &str) -> Result<(), ReviewError> {
        Ok(())
    }
    fn expired_count(&self, _: &Scope) -> Result<u64, ReviewError> {
        Ok(0)
    }
    fn has_open_conflict(&self, _: &Scope, _: &str) -> Result<bool, ReviewError> {
        Ok(false)
    }
    fn review_epoch(&self, _: &Scope, _: &str) -> Result<u32, ReviewError> {
        Ok(0)
    }
    fn set_review_epoch(&self, _: &Scope, _: &str, _: u32) -> Result<(), ReviewError> {
        Ok(())
    }
    fn insert_review(&self, _: &Scope, _: &NewReview<'_>) -> Result<i64, ReviewError> {
        self.stored.set(self.stored.get() + 1);
        Ok(i64::from(self.stored.get()))
    }
    fn reviews(&self, _: &Scope, _: &str) -> Result<Vec<ReviewRow>, ReviewError> {
        Ok(Vec::new())
    }
}

fn fixture_proof() -> (Scope, Proof) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../contracts/fixtures/channel-memory/valid/proof-bank-rev2.json");
    let memory = parse(&fs::read_to_string(path).expect("read fixture")).expect("valid fixture");
    let proof = memory
        .approved_proofs()
        .find(|p| p.id == PROOF)
        .expect("approved proof in fixture")
        .clone();
    (memory.scope, proof)
}

/// Reviews `text` with one annotation of the fixture's claim over `start..end`.
fn review(text: &str, start: usize, end: usize) -> ClaimReviewOutput {
    let (scope, proof) = fixture_proof();
    let claim = &proof.permitted_claims[0];
    let annotation = ProofAnnotation {
        claim_id: claim.claim_id.clone(),
        proof_id: proof.id.clone(),
        proof_revision: proof.revision,
        value: "1,240".into(),
        units: claim.units.as_str().into(),
        subject: claim.subject.clone(),
        period: claim.period.clone(),
        span: TextSpan { start, end },
        claim_text: None,
    };
    let bank = Bank {
        record: serde_json::to_string(&proof).expect("record"),
        stored: Cell::new(0),
    };
    claim_review(
        &bank,
        &["percent"],
        &ClaimReviewRequest {
            scope: &scope,
            brief_id: "brief",
            epoch: 0,
            text,
            annotations: &[annotation],
            now: Some("2026-10-11T00:00:00Z"),
        },
    )
    .expect("review")
}

fn codes(output: &ClaimReviewOutput) -> Vec<&str> {
    output.findings.iter().map(|f| f.code.as_str()).collect()
}

#[test]
fn a_span_over_part_of_a_number_blocks_the_review() {
    // `1,240` inside `$21,240`: the slice reads as the proven number, the text does not.
    let part = review("Made $21,240 in launch week.", 7, 12);
    assert_eq!(part.disposition, "blocked");
    assert_eq!(
        codes(&part),
        ["E_TEXT_ANNOTATION_MISMATCH", "E_UNBOUND_NUMBER"]
    );

    // A wide span over two numbers states neither; a span cut short binds nothing.
    let two = review("Made $1,240 of 1,500.", 5, 20);
    assert_eq!(codes(&two), ["E_TEXT_ANNOTATION_MISMATCH"]);
    let cut = review("Made $1,240 in launch week.", 5, 9);
    assert_eq!(
        codes(&cut),
        ["E_TEXT_ANNOTATION_MISMATCH", "E_UNBOUND_NUMBER"]
    );

    let whole = review("Made $1,240 in launch week.", 5, 11);
    assert_eq!(whole.disposition, "pass", "{:?}", whole.findings);
}
