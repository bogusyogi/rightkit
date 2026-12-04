//! Human requests: a task asks a person for information, a decision or a protected action, and waits.
//! The records are the ones R4 `14` section 3 freezes: the request, the response and the receipt, and the
//! result a model may see.
//!
//! The request is a durable task dependency, not a chat message. This crate holds the shapes and the
//! pure rules (the catalogue of kinds, the state table, field visibility, what a model may see, what
//! wakes the task). It holds no gateway, no link, no form and no vault: the ports in R4 `14` section 3
//! are the host's, and the host's trusted adapters alone mark a verified provider action.
//!
//! The four protected kinds (`private-input`, `credential-setup`, `payment-method-setup`,
//! `browser-takeover`) stay switched off until the vault passes: [`HumanRequest::check_create`] refuses them
//! while `protected_kinds_enabled` is false.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::principal::{IdError, PersonScope, check_id};
use crate::responsibility::QuietHours;

/// Version of the [`HumanRequest`] record.
pub const HUMAN_REQUEST_SCHEMA_VERSION: u32 = 1;
/// Version of the [`HumanResponse`] record.
pub const HUMAN_RESPONSE_SCHEMA_VERSION: u32 = 1;
/// Version of the [`HumanReceipt`] record.
pub const HUMAN_RECEIPT_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`RequestKind`].
pub const REQUEST_KIND_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`RequestState`].
pub const REQUEST_STATE_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`FieldVisibility`].
pub const FIELD_VISIBILITY_SCHEMA_VERSION: u32 = 1;
/// Longest purpose, in bytes.
pub const MAX_PURPOSE_BYTES: usize = 512;
/// Longest inline answer value, in bytes of JSON.
pub const MAX_INLINE_VALUE_BYTES: usize = 16_384;

/// The eleven kinds of request. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestKind {
    Question,
    StructuredInput,
    ArtifactInput,
    PrivateInput,
    CredentialSetup,
    ConnectAccount,
    PaymentMethodSetup,
    BrowserTakeover,
    PermissionGrant,
    EffectApproval,
    ManualAction,
}

impl RequestKind {
    /// The four kinds that stay switched off until the vault passes: private input, credential setup,
    /// payment-method setup and browser takeover.
    pub const fn is_protected(self) -> bool {
        matches!(
            self,
            RequestKind::PrivateInput
                | RequestKind::CredentialSetup
                | RequestKind::PaymentMethodSetup
                | RequestKind::BrowserTakeover
        )
    }

    /// Kinds whose answer is never a value a model may see: it is a status, a handle or a receipt.
    pub const fn answer_is_status_only(self) -> bool {
        matches!(
            self,
            RequestKind::PrivateInput
                | RequestKind::CredentialSetup
                | RequestKind::PaymentMethodSetup
                | RequestKind::BrowserTakeover
                | RequestKind::ConnectAccount
                | RequestKind::PermissionGrant
                | RequestKind::EffectApproval
        )
    }

    /// Kinds only a trusted completion adapter can satisfy, because a provider, the vault or the
    /// approval authority has to confirm it. A person's word alone does not.
    pub const fn needs_verification(self) -> bool {
        matches!(
            self,
            RequestKind::CredentialSetup
                | RequestKind::ConnectAccount
                | RequestKind::PaymentMethodSetup
                | RequestKind::BrowserTakeover
                | RequestKind::PermissionGrant
                | RequestKind::EffectApproval
        )
    }
}

/// Whether a field's value may reach the model. Snake-case on the wire, as R4 `14` writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldVisibility {
    /// The model may see the value.
    AgentAllowed,
    /// Kept as evidence. The model sees a reference at most, never the value.
    RestrictedEvidence,
    /// Goes to a trusted service (the vault, a provider form). The model sees only that it was done.
    TrustedOnly,
}

/// How sensitive the whole request is. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sensitivity {
    /// Ordinary information; native chat or voice is enough when authenticated.
    Ordinary,
    /// Personal or domain-sensitive; needs the authenticated view.
    Sensitive,
    /// Credentials, payment, takeover; needs step-up and the trusted view.
    Protected,
}

/// What a field holds, for validation. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldType {
    Text,
    Number,
    Boolean,
    Date,
    DateTime,
    Choice,
    File,
}

/// How long an answer to a field is kept. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Retention {
    /// Used once and not kept.
    DiscardAfterUse,
    /// Kept until the task ends.
    UntilTaskEnd,
    /// Kept in the evidence store the person chose.
    Evidence,
    /// Offered to memory as a fact; remembered only when the person says so.
    OfferToMemory,
}

/// One field of a request's input schema. The label is a trusted template or escaped validated text, never HTML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputField {
    pub name: String,
    pub label: String,
    pub field_type: FieldType,
    pub required: bool,
    pub visibility: FieldVisibility,
    pub retention: Retention,
    /// The allowed values of a `choice` field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// The versioned schema of the answer. Registered by the operation that asks; never written by a model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionedInputSchema {
    pub schema_id: String,
    pub version: u32,
    pub fields: Vec<InputField>,
}

/// What the answer is bound to: the exact operation, so a changed amount or recipient voids it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionBinding {
    /// `sha256:<hex>` of the immutable operation, when the request is about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_digest: Option<String>,
    /// Destination or account (recipient, provider account, repository remote).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// Revision of the thing acted on that the answer expects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The approved effect (an `Effect::effect_key`), when the request approves one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_ref: Option<String>,
}

/// Where a request may be shown. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeliveryChannel {
    /// The Needs You inbox. Always available.
    Inbox,
    Push,
    Chat,
    Email,
    Web,
}

/// How and how often to reach the person. Reminders are bounded and the person controls them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryPolicy {
    pub channels: Vec<DeliveryChannel>,
    pub reminder_interval_ms: Option<u64>,
    pub max_reminders: u32,
    pub quiet_hours: Option<QuietHours>,
}

impl Default for DeliveryPolicy {
    fn default() -> Self {
        Self {
            channels: vec![DeliveryChannel::Inbox],
            reminder_interval_ms: None,
            max_reminders: 0,
            quiet_hours: None,
        }
    }
}

/// Where a request stands. Snake-case on the wire, as R4 `14` section 4 writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Proposed,
    Validated,
    Pending,
    Presented,
    InProgress,
    ResponseReceived,
    Validating,
    Satisfied,
    Denied,
    Cancelled,
    Expired,
    Revoked,
    NeedsReview,
}

impl RequestState {
    /// `satisfied`, `denied`, `cancelled`, `expired` and `revoked` end the request. A request that
    /// expired is recovered by a new request or revision, never by reopening this one.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            RequestState::Satisfied
                | RequestState::Denied
                | RequestState::Cancelled
                | RequestState::Expired
                | RequestState::Revoked
        )
    }

    /// States in which the task is waiting and no model runs.
    pub const fn is_waiting(self) -> bool {
        matches!(
            self,
            RequestState::Pending
                | RequestState::Presented
                | RequestState::InProgress
                | RequestState::ResponseReceived
                | RequestState::Validating
                | RequestState::NeedsReview
        )
    }
}

/// Whether a request may move from `from` to `to`. Partial answers return to `pending`; viewing a
/// link never satisfies a request, so there is no edge from `presented` to `satisfied`.
pub const fn is_legal_request_transition(from: RequestState, to: RequestState) -> bool {
    use RequestState::*;
    matches!(
        (from, to),
        (Proposed, Validated | Cancelled)
            | (Validated, Pending | Cancelled)
            | (
                Pending,
                Presented
                    | InProgress
                    | ResponseReceived
                    | Denied
                    | Cancelled
                    | Expired
                    | Revoked
                    | NeedsReview
            )
            | (
                Presented,
                InProgress
                    | ResponseReceived
                    | Pending
                    | Denied
                    | Cancelled
                    | Expired
                    | Revoked
                    | NeedsReview
            )
            | (
                InProgress,
                ResponseReceived | Pending | Denied | Cancelled | Expired | Revoked | NeedsReview
            )
            | (
                ResponseReceived,
                Validating | Pending | Denied | Cancelled | Expired | Revoked | NeedsReview
            )
            | (
                Validating,
                Satisfied | Pending | Denied | Cancelled | Expired | Revoked | NeedsReview
            )
            | (
                NeedsReview,
                Pending | Denied | Cancelled | Expired | Revoked
            )
    )
}

/// The stable dedup key of a request: task, step, kind and revision.
pub fn dedup_key(task_id: &str, step_id: &str, kind: RequestKind, revision: u64) -> String {
    let kind_text = serde_json::to_string(&kind).unwrap_or_default();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"rightkit.human-request.v1\0");
    for part in [task_id, step_id, kind_text.as_str()] {
        bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
        bytes.extend_from_slice(part.as_bytes());
    }
    bytes.extend_from_slice(&revision.to_be_bytes());
    format!(
        "hrq_{}",
        rightkit_crypto::hex_encode(&rightkit_crypto::sha256(&bytes))
    )
}

/// R4 `14` section 3: the one request record. Tenant, subject and task come from the authenticated
/// context, never from a model's text; a model may propose a kind, the missing input, a purpose and a
/// safe explanation, and the gateway fills the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanRequest {
    pub schema_version: u32,
    pub request_id: String,
    pub revision: u64,
    pub tenant: String,
    /// Whose request it is: the person and household ids.
    pub subject: PersonScope,
    /// The principal that may answer (a person id, or a paired-device subject acting for them).
    pub responder: String,
    /// The agent that asks.
    pub agent_id: String,
    pub task_id: String,
    pub checkpoint_id: String,
    pub step_id: String,
    pub kind: RequestKind,
    pub purpose: String,
    pub schema: VersionedInputSchema,
    pub binding: ActionBinding,
    pub policy_epoch: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub sensitivity: Sensitivity,
    pub delivery: DeliveryPolicy,
    pub dedup_key: String,
    pub state: RequestState,
}

/// Why a request, response or receipt is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum HumanRequestError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("purpose must be 1 to 512 bytes")]
    Purpose,
    #[error("revision must be at least 1")]
    Revision,
    #[error("the request expires at or before it was created")]
    Expiry,
    #[error("dedup_key is not the key of this task, step, kind and revision")]
    DedupKey,
    #[error("this kind is switched off until the vault passes")]
    ProtectedKindOff,
    #[error("a protected kind must carry protected sensitivity")]
    SensitivityTooLow,
    #[error(
        "the schema has a field with an empty name, a duplicate name, or a choice field without choices"
    )]
    Schema,
    #[error("a status-only kind must not ask for a field the model may see")]
    ModelVisibleSecret,
    #[error("illegal request transition from {from:?} to {to:?}")]
    Transition {
        from: RequestState,
        to: RequestState,
    },
    #[error("the response is for another request or revision")]
    WrongRequest,
    #[error("the response names a field the schema does not have, or misses a required one")]
    Fields,
    #[error(
        "field {0} may not be sent in this form: a trusted_only field carries no value and a restricted_evidence field only a reference"
    )]
    Visibility(String),
    #[error("an inline value is larger than 16384 bytes")]
    ValueTooLarge,
    #[error("the request has expired")]
    ExpiredRequest,
    #[error("the request is not waiting for an answer")]
    NotWaiting,
    #[error("the receipt is for another request or revision")]
    WrongReceipt,
    #[error("only a trusted adapter may issue a verified receipt")]
    UnverifiedReceipt,
}

impl HumanRequest {
    /// Checks a request before it is written. `protected_kinds_enabled` is the host's switch for the four
    /// protected kinds; it is off until the vault passes.
    pub fn check_create(&self, protected_kinds_enabled: bool) -> Result<(), HumanRequestError> {
        check_id("request_id", &self.request_id)?;
        check_id("tenant", &self.tenant)?;
        check_id("responder", &self.responder)?;
        check_id("agent_id", &self.agent_id)?;
        check_id("task_id", &self.task_id)?;
        check_id("checkpoint_id", &self.checkpoint_id)?;
        check_id("step_id", &self.step_id)?;
        check_id("schema_id", &self.schema.schema_id)?;
        self.subject.validate()?;
        if self.purpose.trim().is_empty() || self.purpose.len() > MAX_PURPOSE_BYTES {
            return Err(HumanRequestError::Purpose);
        }
        if self.revision == 0 {
            return Err(HumanRequestError::Revision);
        }
        if self.expires_at_ms <= self.created_at_ms {
            return Err(HumanRequestError::Expiry);
        }
        if self.dedup_key != dedup_key(&self.task_id, &self.step_id, self.kind, self.revision) {
            return Err(HumanRequestError::DedupKey);
        }
        if self.kind.is_protected() {
            if !protected_kinds_enabled {
                return Err(HumanRequestError::ProtectedKindOff);
            }
            if self.sensitivity != Sensitivity::Protected {
                return Err(HumanRequestError::SensitivityTooLow);
            }
        }
        let mut names: Vec<&str> = Vec::new();
        for field in &self.schema.fields {
            if field.name.trim().is_empty()
                || names.contains(&field.name.as_str())
                || (field.field_type == FieldType::Choice && field.choices.is_empty())
            {
                return Err(HumanRequestError::Schema);
            }
            names.push(&field.name);
            if self.kind.answer_is_status_only()
                && field.visibility == FieldVisibility::AgentAllowed
            {
                return Err(HumanRequestError::ModelVisibleSecret);
            }
        }
        if let Some(digest) = &self.binding.operation_digest {
            let ok = digest.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
            if !ok {
                return Err(HumanRequestError::Schema);
            }
        }
        Ok(())
    }

    /// Moves to `to` after the table allows it.
    pub fn transition(&mut self, to: RequestState) -> Result<(), HumanRequestError> {
        if !is_legal_request_transition(self.state, to) {
            return Err(HumanRequestError::Transition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        Ok(())
    }

    /// A new revision after the situation changed (a recipient, amount, scope or provider state): the
    /// old forms and approvals are void, the state returns to `proposed` and the dedup key changes.
    pub fn revised(&self, now_ms: u64, expires_at_ms: u64) -> HumanRequest {
        let revision = self.revision + 1;
        HumanRequest {
            revision,
            created_at_ms: now_ms,
            expires_at_ms,
            state: RequestState::Proposed,
            dedup_key: dedup_key(&self.task_id, &self.step_id, self.kind, revision),
            ..self.clone()
        }
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Whether the task's wait on this request may end with `receipt`: the request is `satisfied` at this
    /// revision and, for a kind or an effect that needs independent verification, the receipt is a
    /// verified one. A person's unverified confirmation may satisfy a question, never an effect that
    /// needs verification.
    pub fn wakes_task(&self, receipt: &HumanReceipt) -> bool {
        if self.state != RequestState::Satisfied
            || receipt.request_id != self.request_id
            || receipt.request_revision != self.revision
        {
            return false;
        }
        match receipt.outcome {
            ReceiptOutcome::Verified => receipt.verified,
            ReceiptOutcome::Provided => {
                !(self.kind.needs_verification() || self.binding.effect_ref.is_some())
            }
            _ => false,
        }
    }

    /// Checks a response against the request: same request and revision, not expired, request waiting,
    /// only schema fields, every required field present unless this is a partial answer, and no value
    /// in a field that may not carry one.
    pub fn check_response(
        &self,
        response: &HumanResponse,
        now_ms: u64,
    ) -> Result<(), HumanRequestError> {
        if response.request_id != self.request_id || response.request_revision != self.revision {
            return Err(HumanRequestError::WrongRequest);
        }
        check_id("idempotency_key", &response.idempotency_key)?;
        response.scope.validate()?;
        if self.is_expired(now_ms) {
            return Err(HumanRequestError::ExpiredRequest);
        }
        if !self.state.is_waiting() {
            return Err(HumanRequestError::NotWaiting);
        }
        for given in &response.fields {
            let Some(field) = self.schema.fields.iter().find(|f| f.name == given.name) else {
                return Err(HumanRequestError::Fields);
            };
            match (&given.value, field.visibility) {
                (ResponseValue::Withheld, _) => {}
                (ResponseValue::Reference { reference }, _) => check_id("reference", reference)?,
                (ResponseValue::Inline { value }, FieldVisibility::AgentAllowed) => {
                    let size = serde_json::to_vec(value)
                        .map(|v| v.len())
                        .unwrap_or(usize::MAX);
                    if size > MAX_INLINE_VALUE_BYTES {
                        return Err(HumanRequestError::ValueTooLarge);
                    }
                }
                (ResponseValue::Inline { .. }, _) => {
                    return Err(HumanRequestError::Visibility(given.name.clone()));
                }
            }
        }
        if !response.partial {
            for field in self.schema.fields.iter().filter(|f| f.required) {
                if !response.fields.iter().any(|g| g.name == field.name) {
                    return Err(HumanRequestError::Fields);
                }
            }
        }
        Ok(())
    }

    /// Checks a receipt against the request: same request and revision, and a verified one only from a
    /// trusted adapter named in `verifier`.
    pub fn check_receipt(&self, receipt: &HumanReceipt) -> Result<(), HumanRequestError> {
        if receipt.request_id != self.request_id || receipt.request_revision != self.revision {
            return Err(HumanRequestError::WrongReceipt);
        }
        check_id("receipt_id", &receipt.receipt_id)?;
        if receipt.verified {
            match &receipt.verifier {
                Some(verifier) => check_id("verifier", verifier)?,
                None => return Err(HumanRequestError::UnverifiedReceipt),
            }
        }
        if receipt.outcome == ReceiptOutcome::Verified && !receipt.verified {
            return Err(HumanRequestError::UnverifiedReceipt);
        }
        Ok(())
    }

    /// What the model may see of this request's outcome. Never a secret, a bearer link or a value of a
    /// field that is not `agent_allowed`; a status-only kind yields a status, a handle or a receipt
    /// reference, never a value.
    pub fn model_view(
        &self,
        response: Option<&HumanResponse>,
        receipt: Option<&HumanReceipt>,
    ) -> ModelVisibleResult {
        match self.state {
            RequestState::Denied => return ModelVisibleResult::Denied,
            RequestState::Expired => return ModelVisibleResult::Expired,
            RequestState::Cancelled | RequestState::Revoked => {
                return ModelVisibleResult::Cancelled;
            }
            RequestState::NeedsReview => return ModelVisibleResult::NeedsReview,
            RequestState::Satisfied => {}
            _ => return ModelVisibleResult::Pending,
        }
        if let Some(receipt) = receipt
            && receipt.request_id == self.request_id
            && receipt.request_revision == self.revision
            && receipt.verified
        {
            return ModelVisibleResult::Verified {
                receipt_ref: receipt.receipt_id.clone(),
            };
        }
        if self.kind.answer_is_status_only() {
            return ModelVisibleResult::NeedsReview;
        }
        let Some(response) = response else {
            return ModelVisibleResult::Pending;
        };
        let values = response
            .fields
            .iter()
            .filter(|given| {
                self.schema
                    .fields
                    .iter()
                    .any(|f| f.name == given.name && f.visibility == FieldVisibility::AgentAllowed)
            })
            .filter_map(|given| match &given.value {
                ResponseValue::Inline { value } => Some(ModelField {
                    name: given.name.clone(),
                    value: Some(value.clone()),
                    reference: None,
                }),
                ResponseValue::Reference { reference } => Some(ModelField {
                    name: given.name.clone(),
                    value: None,
                    reference: Some(reference.clone()),
                }),
                ResponseValue::Withheld => None,
            })
            .collect();
        ModelVisibleResult::Provided { values }
    }
}

/// One answered field. Kebab-case tag on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "kebab-case")]
pub enum ResponseValue {
    /// The value itself. Only a field that is `agent_allowed` may carry one.
    Inline { value: Value },
    /// A reference: an artifact, a vault handle, an evidence record.
    Reference { reference: String },
    /// The field was answered but its value stays with the trusted service.
    Withheld,
}

/// One field of a response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseField {
    pub name: String,
    pub value: ResponseValue,
}

/// A person's answer, bound to the request and its revision. Matching is by authenticated request
/// correlation, never "the most recent chat" or a bare "yes".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanResponse {
    pub schema_version: u32,
    pub request_id: String,
    pub request_revision: u64,
    /// Submitting the same key twice records one response.
    pub idempotency_key: String,
    pub scope: PersonScope,
    /// The principal that answered, as the gateway authenticated it.
    pub responder: String,
    /// The channel and computer the answer came from.
    pub via: DeliveryChannel,
    pub origin_device: Option<String>,
    pub fields: Vec<ResponseField>,
    /// A partial answer leaves the request pending.
    #[serde(default)]
    pub partial: bool,
    pub submitted_at_ms: u64,
}

/// How a request ended, as the receipt records it. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptOutcome {
    /// Answered by the person; not independently verified.
    Provided,
    /// A trusted adapter verified the provider action, the account state or the approval.
    Verified,
    Denied,
    Expired,
    Cancelled,
    NeedsReview,
}

/// The record of how a request ended. Secrets go to the trusted service and the receipt carries
/// references only: a handle, a masked label, granted scopes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanReceipt {
    pub schema_version: u32,
    pub receipt_id: String,
    pub request_id: String,
    pub request_revision: u64,
    pub scope: PersonScope,
    pub outcome: ReceiptOutcome,
    /// True only when a trusted adapter verified it. A click, a view or a provider redirect is not proof.
    pub verified: bool,
    /// The adapter that verified it (a component name), when `verified`.
    pub verifier: Option<String>,
    /// Approval id for an `effect-approval`; a decision, not a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_ref: Option<String>,
    /// Handle of the connected account, the vault entry or the payment token reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// A masked label that is safe to show (the last digits of a card).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_label: Option<String>,
    /// The scope actually granted.
    #[serde(default)]
    pub granted_scope: Vec<String>,
    /// Evidence record, when independent evidence exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_ref: Option<String>,
    pub committed_at_ms: u64,
}

/// One field a model may see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelField {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// The result a model may see, and no more: `Pending | Provided | Verified | Denied | Expired |
/// Cancelled | NeedsReview`. No raw secret and no bearer link are ever in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ModelVisibleResult {
    Pending,
    Provided { values: Vec<ModelField> },
    Verified { receipt_ref: String },
    Denied,
    Expired,
    Cancelled,
    NeedsReview,
}
