//! Rules of the human request: what may be asked, what an answer may contain, what the model may
//! see, and when a receipt may wake the waiting task. Pure values, no store and no IO.

use rightkit_agent_task_contract::human_request::{
    ActionBinding, DeliveryPolicy, FieldType, FieldVisibility, HUMAN_RECEIPT_SCHEMA_VERSION,
    HUMAN_REQUEST_SCHEMA_VERSION, HUMAN_RESPONSE_SCHEMA_VERSION, HumanReceipt, HumanRequest,
    HumanRequestError, HumanResponse, InputField, MAX_INLINE_VALUE_BYTES, MAX_PURPOSE_BYTES,
    ModelField, ModelVisibleResult, ReceiptOutcome, RequestKind, RequestState, ResponseField,
    ResponseValue, Retention, Sensitivity, VersionedInputSchema, dedup_key,
    is_legal_request_transition,
};
use rightkit_agent_task_contract::principal::PersonScope;
use serde_json::json;

const CREATED_MS: u64 = 1_000;
const EXPIRES_MS: u64 = 2_000;
const BEFORE_EXPIRY_MS: u64 = 1_500;

fn field(name: &str, visibility: FieldVisibility) -> InputField {
    InputField {
        name: name.into(),
        label: name.into(),
        field_type: FieldType::Text,
        required: true,
        visibility,
        retention: Retention::UntilTaskEnd,
        choices: vec![],
    }
}

fn request(kind: RequestKind, sensitivity: Sensitivity, fields: Vec<InputField>) -> HumanRequest {
    HumanRequest {
        schema_version: HUMAN_REQUEST_SCHEMA_VERSION,
        request_id: "req-1".into(),
        revision: 1,
        tenant: "tenant-1".into(),
        subject: PersonScope::new("person-1", None),
        responder: "person-1".into(),
        agent_id: "agent-1".into(),
        task_id: "task-1".into(),
        checkpoint_id: "cp-1".into(),
        step_id: "step-1".into(),
        kind,
        purpose: "Confirm the transfer".into(),
        schema: VersionedInputSchema {
            schema_id: "schema-1".into(),
            version: 1,
            fields,
        },
        binding: ActionBinding {
            operation_digest: None,
            destination: None,
            expected_revision: None,
            resource: None,
            effect_ref: None,
        },
        policy_epoch: 1,
        created_at_ms: CREATED_MS,
        expires_at_ms: EXPIRES_MS,
        sensitivity,
        delivery: DeliveryPolicy::default(),
        dedup_key: dedup_key("task-1", "step-1", kind, 1),
        state: RequestState::Pending,
    }
}

fn response(fields: Vec<ResponseField>) -> HumanResponse {
    HumanResponse {
        schema_version: HUMAN_RESPONSE_SCHEMA_VERSION,
        request_id: "req-1".into(),
        request_revision: 1,
        idempotency_key: "idem-1".into(),
        scope: PersonScope::new("person-1", None),
        responder: "person-1".into(),
        via: rightkit_agent_task_contract::human_request::DeliveryChannel::Inbox,
        origin_device: None,
        fields,
        partial: false,
        submitted_at_ms: BEFORE_EXPIRY_MS,
    }
}

fn answer(name: &str, value: ResponseValue) -> ResponseField {
    ResponseField {
        name: name.into(),
        value,
    }
}

fn inline(value: serde_json::Value) -> ResponseValue {
    ResponseValue::Inline { value }
}

fn receipt(outcome: ReceiptOutcome, verified: bool, verifier: Option<&str>) -> HumanReceipt {
    HumanReceipt {
        schema_version: HUMAN_RECEIPT_SCHEMA_VERSION,
        receipt_id: "rcpt-1".into(),
        request_id: "req-1".into(),
        request_revision: 1,
        scope: PersonScope::new("person-1", None),
        outcome,
        verified,
        verifier: verifier.map(Into::into),
        approval_ref: None,
        handle: None,
        masked_label: None,
        granted_scope: vec![],
        evidence_ref: None,
        committed_at_ms: 1_600,
    }
}

// ---- creating a request -----------------------------------------------------------------------

#[test]
fn a_protected_kind_is_refused_while_the_vault_switch_is_off() {
    let r = request(
        RequestKind::PrivateInput,
        Sensitivity::Protected,
        vec![field("pin", FieldVisibility::TrustedOnly)],
    );
    assert_eq!(
        r.check_create(false),
        Err(HumanRequestError::ProtectedKindOff)
    );
    assert_eq!(r.check_create(true), Ok(()));
}

#[test]
fn a_protected_kind_below_protected_sensitivity_is_refused() {
    let r = request(
        RequestKind::CredentialSetup,
        Sensitivity::Sensitive,
        vec![field("secret", FieldVisibility::TrustedOnly)],
    );
    assert_eq!(
        r.check_create(true),
        Err(HumanRequestError::SensitivityTooLow)
    );
}

#[test]
fn a_status_only_kind_never_asks_for_a_field_the_model_may_see() {
    let r = request(
        RequestKind::EffectApproval,
        Sensitivity::Ordinary,
        vec![field("amount", FieldVisibility::AgentAllowed)],
    );
    assert_eq!(
        r.check_create(true),
        Err(HumanRequestError::ModelVisibleSecret)
    );
}

#[test]
fn the_purpose_must_be_present_and_at_most_512_bytes() {
    let mut blank = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    blank.purpose = "   ".into();
    assert_eq!(blank.check_create(true), Err(HumanRequestError::Purpose));

    let mut too_long = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    too_long.purpose = "a".repeat(MAX_PURPOSE_BYTES + 1);
    assert_eq!(too_long.check_create(true), Err(HumanRequestError::Purpose));

    let mut at_limit = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    at_limit.purpose = "a".repeat(MAX_PURPOSE_BYTES);
    assert_eq!(at_limit.check_create(true), Ok(()));
}

#[test]
fn a_request_needs_revision_one_or_more_and_an_expiry_after_its_creation() {
    let mut no_revision = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    no_revision.revision = 0;
    assert_eq!(
        no_revision.check_create(true),
        Err(HumanRequestError::Revision)
    );

    let mut expires_at_creation = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    expires_at_creation.expires_at_ms = expires_at_creation.created_at_ms;
    assert_eq!(
        expires_at_creation.check_create(true),
        Err(HumanRequestError::Expiry)
    );
}

#[test]
fn a_dedup_key_must_be_the_key_of_this_task_step_kind_and_revision() {
    let mut r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    r.dedup_key = dedup_key("another-task", "step-1", RequestKind::Question, 1);
    assert_eq!(r.check_create(true), Err(HumanRequestError::DedupKey));
}

#[test]
fn a_choice_field_needs_choices_and_field_names_must_be_unique() {
    let mut choice = field("kind", FieldVisibility::RestrictedEvidence);
    choice.field_type = FieldType::Choice;
    let r = request(RequestKind::Question, Sensitivity::Ordinary, vec![choice]);
    assert_eq!(r.check_create(true), Err(HumanRequestError::Schema));

    let dup = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![
            field("a", FieldVisibility::AgentAllowed),
            field("a", FieldVisibility::AgentAllowed),
        ],
    );
    assert_eq!(dup.check_create(true), Err(HumanRequestError::Schema));
}

#[test]
fn an_operation_digest_must_be_sha256_with_64_lowercase_hex_digits() {
    let good = format!("sha256:{}", "a".repeat(64));
    let mut r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    r.binding.operation_digest = Some(good);
    assert_eq!(r.check_create(true), Ok(()));

    for bad in [
        format!("sha256:{}", "A".repeat(64)),
        format!("sha256:{}", "a".repeat(63)),
        format!("md5:{}", "a".repeat(64)),
    ] {
        let mut r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
        r.binding.operation_digest = Some(bad.clone());
        assert_eq!(
            r.check_create(true),
            Err(HumanRequestError::Schema),
            "digest {bad:?} must be refused"
        );
    }
}

// ---- answers ----------------------------------------------------------------------------------

#[test]
fn a_response_for_another_request_or_revision_is_refused() {
    let r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);

    let mut other_request = response(vec![]);
    other_request.request_id = "req-2".into();
    assert_eq!(
        r.check_response(&other_request, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::WrongRequest)
    );

    let mut other_revision = response(vec![]);
    other_revision.request_revision = 2;
    assert_eq!(
        r.check_response(&other_revision, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::WrongRequest)
    );
}

#[test]
fn an_inline_answer_to_a_restricted_or_trusted_field_is_refused_and_named() {
    let r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![
            field("notes", FieldVisibility::RestrictedEvidence),
            field("hidden", FieldVisibility::TrustedOnly),
        ],
    );

    let inline_notes = response(vec![
        answer("notes", inline(json!("private"))),
        answer("hidden", ResponseValue::Withheld),
    ]);
    assert_eq!(
        r.check_response(&inline_notes, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::Visibility("notes".into()))
    );

    let inline_hidden = response(vec![
        answer("notes", ResponseValue::Withheld),
        answer("hidden", inline(json!("secret"))),
    ]);
    assert_eq!(
        r.check_response(&inline_hidden, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::Visibility("hidden".into()))
    );
}

#[test]
fn withholding_a_restricted_or_trusted_field_is_accepted() {
    let r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![
            field("notes", FieldVisibility::RestrictedEvidence),
            field("hidden", FieldVisibility::TrustedOnly),
        ],
    );
    let withheld = response(vec![
        answer("notes", ResponseValue::Withheld),
        answer("hidden", ResponseValue::Withheld),
    ]);
    assert_eq!(r.check_response(&withheld, BEFORE_EXPIRY_MS), Ok(()));
}

#[test]
fn a_required_field_missing_from_a_full_answer_is_refused_but_a_partial_answer_may_leave_it_out() {
    let r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![
            field("answer", FieldVisibility::AgentAllowed),
            field("reason", FieldVisibility::AgentAllowed),
        ],
    );
    let only_one = response(vec![answer("answer", inline(json!("yes")))]);
    assert_eq!(
        r.check_response(&only_one, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::Fields)
    );

    let mut partial = only_one.clone();
    partial.partial = true;
    assert_eq!(r.check_response(&partial, BEFORE_EXPIRY_MS), Ok(()));
}

#[test]
fn an_answer_naming_a_field_the_schema_does_not_have_is_refused() {
    let r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![field("answer", FieldVisibility::AgentAllowed)],
    );
    let extra = response(vec![
        answer("answer", inline(json!("yes"))),
        answer("injected", inline(json!("x"))),
    ]);
    assert_eq!(
        r.check_response(&extra, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::Fields)
    );
}

#[test]
fn an_inline_answer_is_capped_at_16384_json_bytes() {
    let r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![field("answer", FieldVisibility::AgentAllowed)],
    );
    // A JSON string is its characters plus two quote marks.
    let at_limit = response(vec![answer(
        "answer",
        inline(json!("a".repeat(MAX_INLINE_VALUE_BYTES - 2))),
    )]);
    assert_eq!(r.check_response(&at_limit, BEFORE_EXPIRY_MS), Ok(()));

    let over = response(vec![answer(
        "answer",
        inline(json!("a".repeat(MAX_INLINE_VALUE_BYTES - 1))),
    )]);
    assert_eq!(
        r.check_response(&over, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::ValueTooLarge)
    );
}

#[test]
fn an_expired_request_or_one_no_longer_waiting_takes_no_answer() {
    let r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    let resp = response(vec![]);
    assert_eq!(
        r.check_response(&resp, EXPIRES_MS),
        Err(HumanRequestError::ExpiredRequest),
        "expiry is at the expiry instant, not after it"
    );

    let mut closed = r.clone();
    closed.state = RequestState::Satisfied;
    assert_eq!(
        closed.check_response(&resp, BEFORE_EXPIRY_MS),
        Err(HumanRequestError::NotWaiting)
    );
}

// ---- what the model may see -------------------------------------------------------------------

#[test]
fn a_satisfied_question_shows_the_model_only_its_agent_allowed_fields() {
    let mut r = request(
        RequestKind::Question,
        Sensitivity::Ordinary,
        vec![
            field("answer", FieldVisibility::AgentAllowed),
            field("notes", FieldVisibility::RestrictedEvidence),
            field("hidden", FieldVisibility::TrustedOnly),
            field("file", FieldVisibility::AgentAllowed),
        ],
    );
    r.state = RequestState::Satisfied;
    let resp = response(vec![
        answer("answer", inline(json!("yes"))),
        answer("notes", inline(json!("private note"))),
        answer("hidden", ResponseValue::Withheld),
        answer(
            "file",
            ResponseValue::Reference {
                reference: "file-7".into(),
            },
        ),
    ]);

    assert_eq!(
        r.model_view(Some(&resp), None),
        ModelVisibleResult::Provided {
            values: vec![
                ModelField {
                    name: "answer".into(),
                    value: Some(json!("yes")),
                    reference: None,
                },
                ModelField {
                    name: "file".into(),
                    value: None,
                    reference: Some("file-7".into()),
                },
            ],
        }
    );
}

#[test]
fn a_status_only_answer_never_reaches_the_model_as_a_value() {
    let mut r = request(
        RequestKind::EffectApproval,
        Sensitivity::Ordinary,
        vec![field("amount", FieldVisibility::TrustedOnly)],
    );
    r.state = RequestState::Satisfied;
    let resp = response(vec![answer("amount", inline(json!("4200")))]);
    assert_eq!(
        r.model_view(Some(&resp), None),
        ModelVisibleResult::NeedsReview
    );
}

#[test]
fn the_model_sees_the_terminal_or_waiting_state_and_no_values_before_then() {
    let cases = [
        (RequestState::Pending, ModelVisibleResult::Pending),
        (RequestState::Denied, ModelVisibleResult::Denied),
        (RequestState::Expired, ModelVisibleResult::Expired),
        (RequestState::Cancelled, ModelVisibleResult::Cancelled),
        (RequestState::Revoked, ModelVisibleResult::Cancelled),
        (RequestState::NeedsReview, ModelVisibleResult::NeedsReview),
    ];
    for (state, expected) in cases {
        let mut r = request(
            RequestKind::Question,
            Sensitivity::Ordinary,
            vec![field("answer", FieldVisibility::AgentAllowed)],
        );
        r.state = state;
        let resp = response(vec![answer("answer", inline(json!("yes")))]);
        assert_eq!(r.model_view(Some(&resp), None), expected, "state {state:?}");
    }
}

#[test]
fn a_verified_receipt_for_this_request_is_what_the_model_sees() {
    let mut r = request(RequestKind::EffectApproval, Sensitivity::Ordinary, vec![]);
    r.state = RequestState::Satisfied;
    let verified = receipt(ReceiptOutcome::Verified, true, Some("adapter-1"));
    assert_eq!(
        r.model_view(None, Some(&verified)),
        ModelVisibleResult::Verified {
            receipt_ref: "rcpt-1".into()
        }
    );
}

// ---- transitions ------------------------------------------------------------------------------

#[test]
fn only_the_listed_request_transitions_are_legal() {
    use RequestState::*;
    assert!(is_legal_request_transition(Proposed, Validated));
    assert!(is_legal_request_transition(Pending, Presented));
    assert!(is_legal_request_transition(Validating, Satisfied));

    assert!(
        !is_legal_request_transition(Proposed, Pending),
        "must be validated first"
    );
    assert!(
        !is_legal_request_transition(Satisfied, Pending),
        "satisfied is final"
    );
    assert!(
        !is_legal_request_transition(Denied, Pending),
        "denied is final"
    );
    assert!(
        !is_legal_request_transition(Expired, Pending),
        "expired is final"
    );
}

#[test]
fn a_refused_transition_leaves_the_request_where_it_was() {
    let mut r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    r.state = RequestState::Denied;
    assert_eq!(
        r.transition(RequestState::Pending),
        Err(HumanRequestError::Transition {
            from: RequestState::Denied,
            to: RequestState::Pending,
        })
    );
    assert_eq!(r.state, RequestState::Denied);
}

#[test]
fn an_answered_request_walks_to_satisfied_only_through_validation() {
    let mut r = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    for next in [
        RequestState::ResponseReceived,
        RequestState::Validating,
        RequestState::Satisfied,
    ] {
        assert_eq!(r.transition(next), Ok(()));
    }
    assert_eq!(r.state, RequestState::Satisfied);
    assert!(r.state.is_terminal());
}

// ---- receipts and waking the task -------------------------------------------------------------

#[test]
fn a_verified_receipt_needs_a_named_verifier_and_a_wrong_request_is_refused() {
    let r = request(RequestKind::EffectApproval, Sensitivity::Ordinary, vec![]);

    assert_eq!(
        r.check_receipt(&receipt(ReceiptOutcome::Verified, true, None)),
        Err(HumanRequestError::UnverifiedReceipt)
    );
    assert_eq!(
        r.check_receipt(&receipt(ReceiptOutcome::Verified, false, None)),
        Err(HumanRequestError::UnverifiedReceipt),
        "the verified outcome without the verified flag is refused"
    );
    assert_eq!(
        r.check_receipt(&receipt(ReceiptOutcome::Verified, true, Some("adapter-1"))),
        Ok(())
    );

    let mut other = receipt(ReceiptOutcome::Provided, false, None);
    other.request_id = "req-9".into();
    assert_eq!(
        r.check_receipt(&other),
        Err(HumanRequestError::WrongReceipt)
    );
}

#[test]
fn an_unverified_confirmation_wakes_a_question_but_not_an_effect_or_a_verifying_kind() {
    let mut question = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    question.state = RequestState::Satisfied;
    assert!(question.wakes_task(&receipt(ReceiptOutcome::Provided, false, None)));

    let mut effect = request(RequestKind::EffectApproval, Sensitivity::Ordinary, vec![]);
    effect.state = RequestState::Satisfied;
    assert!(!effect.wakes_task(&receipt(ReceiptOutcome::Provided, false, None)));
    assert!(effect.wakes_task(&receipt(ReceiptOutcome::Verified, true, Some("adapter-1"))));

    let mut bound_effect = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    bound_effect.state = RequestState::Satisfied;
    bound_effect.binding.effect_ref = Some("effect-1".into());
    assert!(!bound_effect.wakes_task(&receipt(ReceiptOutcome::Provided, false, None)));
}

#[test]
fn a_receipt_for_another_revision_never_wakes_the_task() {
    let mut question = request(RequestKind::Question, Sensitivity::Ordinary, vec![]);
    question.state = RequestState::Satisfied;
    let mut stale = receipt(ReceiptOutcome::Provided, false, None);
    stale.request_revision = 2;
    assert!(!question.wakes_task(&stale));
}

// ---- dedup key --------------------------------------------------------------------------------

#[test]
fn the_dedup_key_is_stable_and_changes_with_each_of_its_parts() {
    let base = dedup_key("task-a", "step-a", RequestKind::Question, 1);
    assert!(base.starts_with("hrq_"));
    assert_eq!(
        base,
        dedup_key("task-a", "step-a", RequestKind::Question, 1)
    );
    assert_ne!(
        base,
        dedup_key("task-a", "step-a", RequestKind::Question, 2)
    );
    assert_ne!(
        base,
        dedup_key("task-a", "step-a", RequestKind::PrivateInput, 1)
    );
    assert_ne!(
        base,
        dedup_key("task-b", "step-a", RequestKind::Question, 1)
    );
    assert_ne!(
        base,
        dedup_key("task-a", "step-b", RequestKind::Question, 1)
    );
}

#[test]
fn the_dedup_key_separates_its_parts_so_shifting_a_boundary_changes_it() {
    assert_ne!(
        dedup_key("ab", "c", RequestKind::Question, 1),
        dedup_key("a", "bc", RequestKind::Question, 1)
    );
}
