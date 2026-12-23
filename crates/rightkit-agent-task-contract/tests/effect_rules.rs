//! Rules of a consequential act on the outside world: its stable key, the owner rule for unattended
//! irreversible work, the "no double asking" hold on an unknown outcome, and the state table.

use rightkit_agent_task_contract::effect::{
    effect_key, Effect, EffectClass, EffectError, EffectStart, EffectState, ObservedOutcome,
    EFFECT_KEY_PREFIX,
};
use rightkit_agent_task_contract::principal::PersonScope;

const DIGEST_OK: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

fn start(claim_generation: u64, unattended: bool) -> EffectStart {
    EffectStart {
        claim_generation,
        owner: None,
        unattended,
        now_ms: 1_000,
    }
}

fn effect(class: EffectClass, unattended: bool) -> Effect {
    Effect::intended(
        "task-1",
        "send-invoice",
        PersonScope::new("person-1", None),
        class,
        DIGEST_OK.into(),
        start(7, unattended),
    )
}

#[test]
fn an_effect_key_is_stable_prefixed_and_separates_task_from_operation() {
    let key = effect_key("task-1", "send-invoice");
    assert!(key.starts_with(EFFECT_KEY_PREFIX));
    assert_eq!(key, effect_key("task-1", "send-invoice"));
    assert_ne!(key, effect_key("task-1", "send-receipt"));
    assert_ne!(key, effect_key("task-2", "send-invoice"));
    assert_ne!(
        effect_key("ab", "c"),
        effect_key("a", "bc"),
        "moving a boundary must change the key"
    );
}

#[test]
fn only_reversible_work_is_not_irreversible() {
    assert!(!EffectClass::Reversible.is_irreversible());
    assert!(EffectClass::IrreversibleDestruction.is_irreversible());
    assert!(EffectClass::Spend.is_irreversible());
    assert!(EffectClass::Publication.is_irreversible());
}

#[test]
fn unattended_irreversible_work_needs_an_owner_computer() {
    let spend = effect(EffectClass::Spend, true);
    assert_eq!(spend.validate(), Err(EffectError::OwnerRequired));

    // Attended work, or reversible work, needs no owner.
    assert_eq!(effect(EffectClass::Spend, false).validate(), Ok(()));
    assert_eq!(effect(EffectClass::Reversible, true).validate(), Ok(()));
}

#[test]
fn a_digest_must_be_sha256_with_64_lowercase_hex_digits() {
    let mut e = effect(EffectClass::Reversible, false);
    e.digest = "sha256:ABCDEF".into();
    assert_eq!(e.validate(), Err(EffectError::Digest));
}

#[test]
fn an_effect_whose_key_no_longer_matches_its_task_and_operation_is_refused() {
    let mut e = effect(EffectClass::Reversible, false);
    e.operation = "send-receipt".into();
    assert_eq!(e.validate(), Err(EffectError::KeyMismatch));
}

#[test]
fn a_reconciled_effect_carries_an_observation_and_no_other_state_does() {
    let mut done_with_observation = effect(EffectClass::Reversible, false);
    done_with_observation.state = EffectState::Done;
    done_with_observation.observed = Some(ObservedOutcome::Happened);
    assert_eq!(
        done_with_observation.validate(),
        Err(EffectError::ObservedMismatch)
    );

    let mut reconciled_without = effect(EffectClass::Reversible, false);
    reconciled_without.state = EffectState::Reconciled;
    assert_eq!(
        reconciled_without.validate(),
        Err(EffectError::ObservedMismatch)
    );
}

#[test]
fn an_intended_or_uncertain_effect_blocks_a_retry_so_the_act_is_not_asked_twice() {
    let mut e = effect(EffectClass::Spend, false);
    assert_eq!(e.check_retry(), Err(EffectError::Held));

    e.advance(EffectState::Uncertain, 7, None, 2_000).unwrap();
    assert_eq!(e.check_retry(), Err(EffectError::Held));

    e.advance(EffectState::Done, 7, Some("invoice-99".into()), 3_000)
        .unwrap();
    assert_eq!(e.check_retry(), Ok(()), "a settled effect is not held");
}

#[test]
fn a_write_under_another_claim_generation_is_refused_and_changes_nothing() {
    let mut e = effect(EffectClass::Reversible, false);
    assert_eq!(
        e.advance(EffectState::Done, 6, None, 2_000),
        Err(EffectError::StaleGeneration)
    );
    assert_eq!(e.state, EffectState::Intended);
    assert_eq!(e.updated_at_ms, 1_000);
}

#[test]
fn settled_effects_do_not_move_again_and_intended_cannot_skip_to_reconciled() {
    let mut e = effect(EffectClass::Reversible, false);
    e.advance(EffectState::Failed, 7, None, 2_000).unwrap();
    assert_eq!(
        e.advance(EffectState::Done, 7, None, 3_000),
        Err(EffectError::Transition {
            from: EffectState::Failed,
            to: EffectState::Done,
        })
    );
    assert_eq!(e.state, EffectState::Failed);

    let mut fresh = effect(EffectClass::Reversible, false);
    assert_eq!(
        fresh.advance(EffectState::Reconciled, 7, None, 2_000),
        Err(EffectError::Transition {
            from: EffectState::Intended,
            to: EffectState::Reconciled,
        }),
        "only the reconciler writes reconciled"
    );
}

#[test]
fn an_unknown_observation_keeps_the_effect_uncertain_and_held() {
    let mut e = effect(EffectClass::Publication, false);
    e.advance(EffectState::Uncertain, 7, None, 2_000).unwrap();

    assert_eq!(e.reconcile(ObservedOutcome::Unknown, None, 2_500), Ok(()));
    assert_eq!(e.state, EffectState::Uncertain);
    assert_eq!(e.observed, None);
    assert_eq!(e.check_retry(), Err(EffectError::Held));
}

#[test]
fn an_observed_outcome_settles_an_uncertain_effect_and_records_what_was_seen() {
    let mut e = effect(EffectClass::Publication, false);
    e.advance(EffectState::Uncertain, 7, None, 2_000).unwrap();

    e.reconcile(ObservedOutcome::NotHappened, Some("post-42".into()), 2_500)
        .unwrap();
    assert_eq!(e.state, EffectState::Reconciled);
    assert_eq!(e.observed, Some(ObservedOutcome::NotHappened));
    assert_eq!(e.outside_ref.as_deref(), Some("post-42"));
    assert_eq!(e.validate(), Ok(()));
}

#[test]
fn reconciling_an_effect_that_is_not_uncertain_is_refused() {
    let mut e = effect(EffectClass::Reversible, false);
    assert_eq!(
        e.reconcile(ObservedOutcome::Happened, None, 2_000),
        Err(EffectError::Transition {
            from: EffectState::Intended,
            to: EffectState::Reconciled,
        })
    );
    assert_eq!(e.state, EffectState::Intended);
    assert_eq!(e.observed, None);
}
