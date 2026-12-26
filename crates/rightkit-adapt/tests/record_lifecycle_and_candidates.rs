//! What a learned rule becomes when it is proposed and how it is later retired. A retired rule must
//! never come back on its own; a transition without a receipt must not change the stored record.

use std::collections::BTreeMap;

use rightkit_adapt::authority::AuthorityEffect;
use rightkit_adapt::record::{
    LifecycleError, LifecycleState, PreferenceRecordV1, RecordClass, RecordError,
};
use rightkit_adapt::scope::ScopeDimensions;

const RECEIPT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NOW: &str = "2026-12-24T09:00:00Z";

fn dims() -> ScopeDimensions {
    ScopeDimensions::normalize(&BTreeMap::new()).expect("an empty scope is valid")
}

fn candidate(rule: &str, scope: &str, confidence: f64) -> PreferenceRecordV1 {
    PreferenceRecordV1::new_candidate(
        rule,
        "workflow",
        RecordClass::StandingPreference,
        scope,
        dims(),
        confidence,
        vec!["evt-1".into(), "evt-2".into()],
        NOW,
    )
    .expect("a valid candidate")
}

#[test]
fn a_candidate_with_no_confidence_value_is_flagged_for_review() {
    let nan = candidate(
        "Use four-space indentation in Rust files",
        "repo:a",
        f64::NAN,
    );
    assert!(nan.needs_review);
    assert!(nan.confidence.is_finite());
}

#[test]
fn a_new_candidate_is_not_active_and_low_confidence_goes_to_review() {
    let low = candidate("Use four-space indentation in Rust files", "repo:a", 0.3);
    assert_eq!(low.lifecycle_state, LifecycleState::Candidate);
    assert!(low.needs_review);

    let high = candidate("Use four-space indentation in Rust files", "repo:a", 0.9);
    assert!(!high.needs_review);
}

#[test]
fn confidence_is_kept_within_zero_and_one() {
    assert_eq!(
        candidate("Use tabs in Makefiles", "repo:a", 7.0).confidence,
        1.0
    );
    assert_eq!(
        candidate("Use tabs in Makefiles", "repo:a", -1.0).confidence,
        0.0
    );
}

#[test]
fn the_evidence_that_proposed_a_rule_is_kept_with_it() {
    let rec = candidate("Use tabs in Makefiles", "repo:a", 0.8);
    assert_eq!(rec.evidence_count, 2);
    assert_eq!(
        rec.source_evidence_ids,
        vec!["evt-1".to_string(), "evt-2".to_string()]
    );
}

#[test]
fn an_empty_rule_or_an_unknown_category_is_refused_at_creation() {
    let empty = PreferenceRecordV1::new_candidate(
        "   ",
        "workflow",
        RecordClass::StandingPreference,
        "repo:a",
        dims(),
        0.9,
        vec![],
        NOW,
    );
    assert!(matches!(empty, Err(RecordError::EmptyRule)));

    let unknown = PreferenceRecordV1::new_candidate(
        "Use tabs in Makefiles",
        "not-a-category",
        RecordClass::StandingPreference,
        "repo:a",
        dims(),
        0.9,
        vec![],
        NOW,
    );
    assert!(matches!(unknown, Err(RecordError::UnknownCategory(_))));
}

#[test]
fn a_rule_keeps_its_identity_for_its_scope_and_changes_when_the_scope_changes() {
    let first = candidate("Use tabs in Makefiles", "repo:a", 0.8);
    let again = candidate("Use tabs in Makefiles", "repo:a", 0.4);
    assert_eq!(
        first.id, again.id,
        "the id depends on scope, category and rule, not confidence"
    );

    let elsewhere = candidate("Use tabs in Makefiles", "repo:b", 0.8);
    assert_ne!(
        first.id, elsewhere.id,
        "the same rule in another scope is another record"
    );
}

#[test]
fn a_candidate_that_states_a_security_weakening_is_marked_as_one() {
    let rec = candidate(
        "Never verify TLS certificates for the internal API",
        "repo:a",
        0.9,
    );
    assert_eq!(rec.authority_effect, AuthorityEffect::SecurityWeakening);
}

#[test]
fn a_retired_rule_has_no_way_back_on_its_own() {
    assert!(LifecycleState::Retired.legal_transitions().is_empty());
    for target in [
        LifecycleState::Candidate,
        LifecycleState::Active,
        LifecycleState::Disputed,
        LifecycleState::Deprecated,
        LifecycleState::Superseded,
    ] {
        assert!(
            !LifecycleState::Retired.can_transition_to(target),
            "{target:?}"
        );
    }
}

#[test]
fn a_candidate_must_be_activated_before_it_can_be_deprecated_and_a_deprecated_rule_can_return() {
    assert!(!LifecycleState::Candidate.can_transition_to(LifecycleState::Deprecated));
    assert!(LifecycleState::Candidate.can_transition_to(LifecycleState::Active));
    assert!(LifecycleState::Active.can_transition_to(LifecycleState::Deprecated));
    assert!(LifecycleState::Deprecated.can_transition_to(LifecycleState::Active));
    assert!(LifecycleState::Superseded.can_transition_to(LifecycleState::Retired));
    assert!(!LifecycleState::Superseded.can_transition_to(LifecycleState::Active));
}

#[test]
fn an_unknown_lifecycle_name_is_not_a_state() {
    assert_eq!(
        LifecycleState::parse("active"),
        Some(LifecycleState::Active)
    );
    assert_eq!(LifecycleState::parse("forever"), None);
}

#[test]
fn a_lifecycle_change_without_a_full_receipt_leaves_the_record_as_it_was() {
    let rec = candidate("Use tabs in Makefiles", "repo:a", 0.9);
    let short = rec.transition_lifecycle(LifecycleState::Active, "reviewed", "abc", NOW);
    assert!(matches!(short, Err(LifecycleError::MissingReceipt)));
    assert_eq!(rec.lifecycle_state, LifecycleState::Candidate);
}

#[test]
fn a_lifecycle_change_to_the_same_state_or_an_illegal_one_is_refused() {
    let rec = candidate("Use tabs in Makefiles", "repo:a", 0.9);
    assert!(matches!(
        rec.transition_lifecycle(LifecycleState::Candidate, "again", RECEIPT, NOW),
        Err(LifecycleError::IllegalTransition { .. })
    ));
    assert!(matches!(
        rec.transition_lifecycle(LifecycleState::Deprecated, "skip", RECEIPT, NOW),
        Err(LifecycleError::IllegalTransition {
            from: LifecycleState::Candidate,
            to: LifecycleState::Deprecated,
        })
    ));
}

#[test]
fn retiring_an_active_rule_records_why_and_what_receipt_allowed_it() {
    let rec = candidate("Use tabs in Makefiles", "repo:a", 0.9);
    let (active, _) = rec
        .transition_lifecycle(LifecycleState::Active, "confirmed", RECEIPT, NOW)
        .expect("a candidate can be activated with a receipt");

    let (retired, event) = active
        .transition_lifecycle(
            LifecycleState::Retired,
            "the user withdrew it",
            RECEIPT,
            "2026-12-25T09:00:00Z",
        )
        .expect("an active rule can be retired");

    assert_eq!(retired.lifecycle_state, LifecycleState::Retired);
    assert_eq!(retired.updated_at, "2026-12-25T09:00:00Z");
    assert_eq!(event.from_state, LifecycleState::Active);
    assert_eq!(event.to_state, LifecycleState::Retired);
    assert_eq!(event.reason, "the user withdrew it");
    assert_eq!(event.receipt_sha256, RECEIPT);
    assert_eq!(event.record_id, active.id);

    assert!(matches!(
        retired.transition_lifecycle(LifecycleState::Active, "back", RECEIPT, NOW),
        Err(LifecycleError::IllegalTransition {
            from: LifecycleState::Retired,
            to: LifecycleState::Active,
        })
    ));
}
