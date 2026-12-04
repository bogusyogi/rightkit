//! The agent task contract: typed task, authority, device and approval records.
//!
//! This crate holds serde types and pure functions. It has no runtime, no
//! journal, no IPC and no effects. Each type that is recorded or sent carries
//! a `schema_version`. Enums carry their vocabulary version as a module
//! constant, and the record that embeds them carries the record's version.
//!
//! It answers "who asked, with what authority, on which device, and what happens when the
//! outcome is unknown". The turn loop that runs a task is `rightkit-agent-engine`; its
//! protocol uses these records for authority.
//!
//! Modules
//! * `task`: task envelope, the ten statuses, legal transitions.
//! * `device`: portable device reference.
//! * `principal`: who submitted or authorized an act.
//! * `intent`: `intent.source` provenance (direct, delegated, unavailable
//!   pointer, revoked, out of scope, grant).
//! * `approval`: approval binding for consequential acts, on the approvals core's
//!   [`rightkit_approvals::Binding`].
//! * `effect`: effect classification.
//! * `voice`: voice addressed CONTROL hand-off, mapped onto a task envelope with
//!   the chat label and policy reference the caller supplies.
//! * `thread`: one thread per person, its messages and their order.
//! * `claim`: claims (holder, generation, membership revision, expiry) and the owner computer.
//! * `human_request`: the typed request a task waits on, its response, receipt and the result a model may see.
//! * `responsibility`: a standing duty with its goal, trigger, budget and quiet hours.
//! * `artifact`: a kept file or result by reference, with its scope.
//! * `task_cli` (feature `cli`): the task command line over a host trait.

pub mod act_params;
pub mod approval;
pub mod artifact;
pub mod claim;
pub mod device;
pub mod effect;
pub mod engine_source;
pub mod intent;
pub mod human_request;
pub mod principal;
pub mod relay_task;
pub mod responsibility;
pub mod task;
#[cfg(feature = "cli")]
pub mod task_cli;
pub mod thread;
pub mod voice;

pub use approval::{ApprovalBinding, ExecutorRef};
pub use artifact::{
    ArtifactError, ArtifactReader, ArtifactRef, ArtifactScope, ArtifactVisibility,
};
pub use claim::{
    Claim, ClaimBasis, ClaimEpoch, ClaimHolder, ClaimRefusal, ClaimTerm, OwnerBasis, OwnerComputer,
    mail_occurrence_id, schedule_occurrence_id,
};
pub use device::{
    DeviceOffer, DevicePlatform, DeviceRef, Locality, Mobility, Placement, PlacementError,
    PlacementRequest, ToolTarget, WaitReason,
};
pub use effect::{
    Effect, EffectClass, EffectError, EffectStart, EffectState, ObservedOutcome, Reconciler,
    effect_key, is_legal_effect_transition,
};
pub use human_request::{
    ActionBinding, DeliveryChannel, DeliveryPolicy, FieldType, FieldVisibility, HumanReceipt,
    HumanRequest, HumanRequestError, HumanResponse, InputField, ModelField, ModelVisibleResult,
    ReceiptOutcome, RequestKind, RequestState, ResponseField, ResponseValue, Retention,
    Sensitivity, VersionedInputSchema, dedup_key, is_legal_request_transition,
};
pub use intent::{
    DelegationRef, EngineTrigger, GrantOrigin, Intent, IntentSource, IntentSourceError,
    MAX_ENGINE_ID_BYTES,
};
pub use principal::{
    ConnectorAccount, ConnectorState, IdError, PersonScope, Principal, PrincipalKind, check_id,
    is_legal_connector_transition,
};
pub use responsibility::{
    QuietHours, Responsibility, ResponsibilityBudget, ResponsibilityError, ResponsibilityState,
    ResponsibilityTrigger, is_legal_responsibility_transition,
};
pub use rightkit_approvals::Binding;
pub use task::{
    AuthorityKind, AuthorityRef, DirectRequest, HandoffEnvelope, HandoffError, HandoffKind,
    HandoffState, IllegalTransition, RunProfileRef, TaskEnvelope, TaskLinks, TaskStatus,
    UtteranceRef, is_legal_transition, is_uuid_text, transition,
};
pub use thread::{
    AuthorKind, Message, MessageAuthor, Thread, ThreadError, thread_id_for,
};
pub use voice::{VoiceError, VoiceHandoff, VoiceLabels};
