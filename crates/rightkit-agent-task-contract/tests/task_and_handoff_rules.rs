//! Rules of the task status table and of a handoff between computers: which transitions are legal,
//! which statuses are final, who may answer a handoff, and when an owner move takes effect.

use rightkit_agent_task_contract::claim::OwnerBasis;
use rightkit_agent_task_contract::device::{DevicePlatform, DeviceRef, PlacementError, ToolTarget};
use rightkit_agent_task_contract::principal::PersonScope;
use rightkit_agent_task_contract::task::{
    is_legal_transition, transition, HandoffEnvelope, HandoffError, HandoffKind, HandoffState,
    IllegalTransition, TaskStatus,
};

const ALL: [TaskStatus; 10] = [
    TaskStatus::Accepted,
    TaskStatus::Leased,
    TaskStatus::Running,
    TaskStatus::WaitingUser,
    TaskStatus::WaitingDevice,
    TaskStatus::CancelRequested,
    TaskStatus::Succeeded,
    TaskStatus::Failed,
    TaskStatus::Cancelled,
    TaskStatus::Uncertain,
];

fn device(id: &str) -> DeviceRef {
    DeviceRef {
        schema_version: 1,
        device_id: id.into(),
        platform: DevicePlatform::Mac,
        display_name: None,
    }
}

fn handoff(kind: HandoffKind, to_device: &str) -> HandoffEnvelope {
    HandoffEnvelope {
        schema_version: 1,
        handoff_id: "handoff-1".into(),
        kind,
        task_id: "task-1".into(),
        scope: PersonScope::new("person-1", None),
        from_agent: "agent-1".into(),
        to_agent: None,
        from_device: device("mac-a"),
        to_device: device(to_device),
        run_profile: None,
        context_refs: vec![],
        artifact_refs: vec![],
        result_scope: vec![],
        effect_keys: vec![],
        claim_generation: 3,
        membership_revision: 5,
        state: HandoffState::Offered,
        created_at_ms: 1_000,
        expires_at_ms: 5_000,
        answered_at_ms: None,
    }
}

// ---- task statuses ----------------------------------------------------------------------------

#[test]
fn succeeded_failed_and_cancelled_are_final_and_nothing_leaves_them() {
    for from in [
        TaskStatus::Succeeded,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
    ] {
        assert!(from.is_terminal(), "{from:?} is final");
        for to in ALL {
            assert!(
                !is_legal_transition(from, to),
                "{from:?} -> {to:?} must be refused"
            );
        }
    }
}

#[test]
fn the_other_statuses_are_not_final() {
    for status in ALL {
        let terminal = matches!(
            status,
            TaskStatus::Succeeded | TaskStatus::Failed | TaskStatus::Cancelled
        );
        assert_eq!(status.is_terminal(), terminal, "{status:?}");
    }
}

#[test]
fn a_task_must_be_leased_before_it_runs() {
    assert!(!is_legal_transition(
        TaskStatus::Accepted,
        TaskStatus::Running
    ));
    assert!(is_legal_transition(
        TaskStatus::Accepted,
        TaskStatus::Leased
    ));
    assert!(is_legal_transition(TaskStatus::Leased, TaskStatus::Running));
}

#[test]
fn a_cancel_request_is_not_final_and_cannot_resume_the_work() {
    assert!(!TaskStatus::CancelRequested.is_terminal());
    assert!(!is_legal_transition(
        TaskStatus::CancelRequested,
        TaskStatus::Running
    ));
    assert!(!is_legal_transition(
        TaskStatus::CancelRequested,
        TaskStatus::Leased
    ));
    assert!(is_legal_transition(
        TaskStatus::CancelRequested,
        TaskStatus::Cancelled
    ));
}

#[test]
fn an_uncertain_outcome_cannot_be_handed_back_to_a_new_lease() {
    assert!(!TaskStatus::Uncertain.is_terminal());
    assert!(!is_legal_transition(
        TaskStatus::Uncertain,
        TaskStatus::Leased
    ));
    assert!(!is_legal_transition(
        TaskStatus::Uncertain,
        TaskStatus::WaitingDevice
    ));
    assert!(is_legal_transition(
        TaskStatus::Uncertain,
        TaskStatus::Running
    ));
}

#[test]
fn transition_returns_the_new_status_or_the_refused_pair_unchanged() {
    assert_eq!(
        transition(TaskStatus::Leased, TaskStatus::Running),
        Ok(TaskStatus::Running)
    );
    assert_eq!(
        transition(TaskStatus::Accepted, TaskStatus::Succeeded),
        Err(IllegalTransition {
            from: TaskStatus::Accepted,
            to: TaskStatus::Succeeded,
        })
    );
}

// ---- handoffs ---------------------------------------------------------------------------------

#[test]
fn only_the_receiving_computer_may_answer_a_handoff() {
    let mut h = handoff(HandoffKind::Delegation, "mac-b");
    assert_eq!(
        h.acknowledge("mac-a", 2_000),
        Err(HandoffError::NotReceiver)
    );
    assert_eq!(
        h.state,
        HandoffState::Offered,
        "a refused answer changes nothing"
    );
    assert_eq!(h.answered_at_ms, None);

    assert_eq!(h.acknowledge("mac-b", 2_000), Ok(()));
    assert_eq!(h.state, HandoffState::Acknowledged);
    assert_eq!(h.answered_at_ms, Some(2_000));
}

#[test]
fn a_handoff_is_answered_once_and_not_after_it_expires() {
    let mut once = handoff(HandoffKind::Delegation, "mac-b");
    once.decline("mac-b", 2_000).unwrap();
    assert_eq!(once.state, HandoffState::Declined);
    assert_eq!(
        once.acknowledge("mac-b", 2_100),
        Err(HandoffError::NotOffered),
        "a declined handoff cannot be accepted later"
    );

    let mut late = handoff(HandoffKind::Delegation, "mac-b");
    assert_eq!(
        late.acknowledge("mac-b", 5_000),
        Err(HandoffError::NotOffered),
        "expiry is at the expiry instant"
    );
    assert_eq!(late.state, HandoffState::Offered);
}

#[test]
fn an_owner_move_gives_the_new_owner_only_once_it_is_acknowledged() {
    let mut h = handoff(HandoffKind::OwnerMove, "mac-b");
    assert_eq!(h.new_owner(), None, "an offer does not move ownership");

    h.acknowledge("mac-b", 2_000).unwrap();
    let owner = h
        .new_owner()
        .expect("acknowledged owner move names an owner");
    assert_eq!(owner.device_id, "mac-b");
    assert_eq!(owner.basis, OwnerBasis::Handoff);
    assert_eq!(owner.membership_revision, 5);
    assert_eq!(owner.handoff_id.as_deref(), Some("handoff-1"));
    assert_eq!(owner.recorded_at_ms, 2_000);
}

#[test]
fn a_delegation_never_moves_ownership() {
    let mut h = handoff(HandoffKind::Delegation, "mac-b");
    h.acknowledge("mac-b", 2_000).unwrap();
    assert_eq!(h.new_owner(), None);
}

#[test]
fn an_owner_move_to_the_same_computer_is_refused_and_an_empty_window_is_refused() {
    let same = handoff(HandoffKind::OwnerMove, "mac-a");
    assert_eq!(same.validate(), Err(HandoffError::SameDevice));

    let mut no_window = handoff(HandoffKind::Delegation, "mac-b");
    no_window.expires_at_ms = no_window.created_at_ms;
    assert_eq!(no_window.validate(), Err(HandoffError::Expiry));

    assert_eq!(handoff(HandoffKind::OwnerMove, "mac-b").validate(), Ok(()));
}

// ---- tool targets -----------------------------------------------------------------------------

#[test]
fn a_tool_target_is_hands_only_and_a_target_that_starts_model_runs_is_refused() {
    assert_eq!(ToolTarget::new(device("mac-b")).validate(), Ok(()));

    let runs_models = ToolTarget {
        schema_version: 1,
        device: device("mac-b"),
        hands_only: false,
    };
    assert_eq!(runs_models.validate(), Err(PlacementError::NotHandsOnly));
}
