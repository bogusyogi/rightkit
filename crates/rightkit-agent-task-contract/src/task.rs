//! Task envelope, the ten statuses and the legal transitions between them.
//! Covers the status list, at-least-once delivery, `cancel-requested` (not terminal),
//! `uncertain` after an unknown outcome and the approval recheck before execution.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::device::DeviceRef;
use super::intent::{INTENT_SCHEMA_VERSION, Intent, IntentSource};
use super::principal::{PRINCIPAL_SCHEMA_VERSION, Principal, PrincipalKind};

/// Version of the [`TaskEnvelope`] record. Version 2 added `kind`; version 1 envelopes still parse
/// (`kind` defaults to empty) but the engine's submit refuses any version other than this one.
pub const TASK_ENVELOPE_SCHEMA_VERSION: u32 = 2;
/// Vocabulary version for [`TaskStatus`] and its transition table.
pub const TASK_STATUS_SCHEMA_VERSION: u32 = 1;
/// Version of the [`UtteranceRef`] record.
pub const UTTERANCE_REF_SCHEMA_VERSION: u32 = 1;
/// Version of the [`AuthorityRef`] record.
pub const AUTHORITY_REF_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`AuthorityKind`].
pub const AUTHORITY_KIND_SCHEMA_VERSION: u32 = 1;

/// Task envelope. Binds stable IDs, the addressed utterance and generation,
/// origin, least-privilege context references, the authority reference,
/// target device, idempotency key, deadline, policy, owner epoch, checkpoint
/// and output references.
///
/// Context and output fields hold references, not content. Transcript copies
/// do not belong in daemon logs (task contract).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEnvelope {
    pub schema_version: u32,
    /// Stable task ID. `ACCEPTANCE` commits this ID, with the utterance dedupe mapping.
    pub task_id: String,
    /// The job kind the engine runs (for example `storage.snapshot`). Empty when the submitter
    /// names none; the engine refuses an empty kind at submit. Added in version 2; a version 1
    /// record without it parses with an empty kind.
    #[serde(default)]
    pub kind: String,
    pub conversation_id: String,
    pub utterance: UtteranceRef,
    /// Who submitted the task.
    pub origin: Principal,
    /// Least-privilege context references, one per granted item.
    pub context_refs: Vec<String>,
    /// Authority reference. `None` when `intent` alone authorizes the act.
    pub authority: Option<AuthorityRef>,
    /// Provenance of the authority (`intent.source`).
    pub intent: Intent,
    /// Device the task names. Never moved silently to another device.
    pub target_device: DeviceRef,
    /// Stable submission key. A retry with the same key resolves to the original task.
    pub idempotency_key: String,
    /// Epoch milliseconds. `None` means no deadline.
    pub deadline_ms: Option<u64>,
    /// Policy reference applied to this task.
    pub policy_ref: String,
    /// Fencing epoch of the current owner. Output from an older epoch is rejected.
    pub owner_epoch: u64,
    pub status: TaskStatus,
    /// Resume point: an acknowledged event cursor or checkpoint reference.
    pub checkpoint_ref: Option<String>,
    /// References to outputs. Content travels separately, redacted.
    pub output_refs: Vec<String>,
}

/// What a new task of this computer says; [`NewTask::envelope`] fixes the rest.
pub(crate) struct NewTask {
    pub kind: String,
    pub conversation_id: String,
    pub utterance_id: String,
    pub origin: Principal,
    pub source: IntentSource,
    pub target_device: DeviceRef,
    pub idempotency_key: String,
    pub policy_ref: String,
}

impl NewTask {
    /// The envelope in state `accepted`, first generation, with an empty task id (the journal
    /// assigns it).
    pub(crate) fn envelope(self) -> TaskEnvelope {
        TaskEnvelope {
            schema_version: TASK_ENVELOPE_SCHEMA_VERSION,
            task_id: String::new(),
            kind: self.kind,
            conversation_id: self.conversation_id,
            utterance: UtteranceRef {
                schema_version: UTTERANCE_REF_SCHEMA_VERSION,
                utterance_id: self.utterance_id,
                generation: 1,
            },
            origin: self.origin,
            context_refs: Vec::new(),
            authority: None,
            intent: Intent {
                schema_version: INTENT_SCHEMA_VERSION,
                source: self.source,
            },
            target_device: self.target_device,
            idempotency_key: self.idempotency_key,
            deadline_ms: None,
            policy_ref: self.policy_ref,
            owner_epoch: 0,
            status: TaskStatus::Accepted,
            checkpoint_ref: None,
            output_refs: Vec::new(),
        }
    }
}

/// The addressed utterance and its generation, used for dedupe and cancel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceRef {
    pub schema_version: u32,
    pub utterance_id: String,
    pub generation: u64,
}

/// Reference to what authorizes the act beyond the intent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityRef {
    pub schema_version: u32,
    pub kind: AuthorityKind,
    /// Approval, grant or policy ID.
    pub reference: String,
    /// Revision of that record. Rechecked after waits and before execution.
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthorityKind {
    /// A specific approval binding (see `approval::ApprovalBinding`).
    Approval,
    /// A local grant the owner set, unexpired.
    Grant,
    /// Standing policy.
    StandingPolicy,
    /// Existing workspace authorization, for example a repository the owner
    /// already authorized for commit and push.
    WorkspaceAuthorization,
}

/// The ten statuses. Serialized in kebab-case, which matches the design strings exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Accepted,
    Leased,
    Running,
    WaitingUser,
    WaitingDevice,
    CancelRequested,
    Succeeded,
    Failed,
    Cancelled,
    /// Outcome unknown. Query the receipt and app state; never repeat the effect blindly.
    Uncertain,
}

impl TaskStatus {
    /// Terminal statuses: `succeeded`, `failed`, `cancelled`. `cancel-requested`
    /// and `uncertain` are not terminal. `cancelled` means no further effect can occur.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Succeeded | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }
}

/// A transition the table does not allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("illegal task transition from {from:?} to {to:?}")]
pub struct IllegalTransition {
    pub from: TaskStatus,
    pub to: TaskStatus,
}

/// Whether `from` may move to `to`. Pure table; no runtime state.
///
/// Notes on the table:
/// * `waiting-device` is reached only before an effect can start (`accepted`,
///   `leased`). A running task that loses its device goes to `uncertain`, so
///   an effect that may already have happened is never re-leased.
/// * Re-lease after `waiting-device` takes a new `owner_epoch`. The runtime
///   enforces that; this table does not.
/// * `cancel-requested` may end in `succeeded` (completion can win the race).
/// * `uncertain` resolves to `running` when a receipt shows execution still
///   in progress, or to a terminal status after a receipt query.
pub const fn is_legal_transition(from: TaskStatus, to: TaskStatus) -> bool {
    use TaskStatus::*;
    matches!(
        (from, to),
        (
            Accepted,
            Leased | WaitingDevice | CancelRequested | Cancelled | Failed
        ) | (WaitingDevice, Leased | CancelRequested | Cancelled | Failed)
            | (
                Leased,
                Running | WaitingDevice | WaitingUser | CancelRequested | Cancelled | Failed
            )
            | (
                Running,
                WaitingUser | CancelRequested | Succeeded | Failed | Uncertain
            )
            | (WaitingUser, Running | CancelRequested | Cancelled | Failed)
            | (CancelRequested, Cancelled | Succeeded | Failed | Uncertain)
            | (
                Uncertain,
                Running | Succeeded | Failed | Cancelled | CancelRequested
            )
    )
}

/// Checked transition: returns `to` when the table allows it.
pub fn transition(from: TaskStatus, to: TaskStatus) -> Result<TaskStatus, IllegalTransition> {
    if is_legal_transition(from, to) {
        Ok(to)
    } else {
        Err(IllegalTransition { from, to })
    }
}

/// Version of the [`TaskLinks`] record.
pub const TASK_LINKS_SCHEMA_VERSION: u32 = 1;
/// Version of the [`RunProfileRef`] record.
pub const RUN_PROFILE_REF_SCHEMA_VERSION: u32 = 1;
/// Version of the [`HandoffEnvelope`] record.
pub const HANDOFF_ENVELOPE_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`HandoffKind`] and [`HandoffState`].
pub const HANDOFF_VOCABULARY_SCHEMA_VERSION: u32 = 1;

/// A run profile by id and revision: the identity file, tool list, routines and private memory
/// namespace a run uses, under the same hard rules. A specialist is a run profile, not a separate
/// process and not a separate agent in the circle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunProfileRef {
    pub schema_version: u32,
    pub run_profile_id: String,
    pub revision: u64,
}

/// What is recorded about a task beside its envelope: whose it is, where it came from, where it runs,
/// which thread message opened it and the profile and owner it runs under. Kept apart from
/// [`TaskEnvelope`] so the envelope's wire form is unchanged for every host that builds one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskLinks {
    pub schema_version: u32,
    pub task_id: String,
    pub scope: crate::principal::PersonScope,
    /// Id of the computer the task was submitted on.
    pub origin_device: String,
    /// Id of the computer running it now, once a claim is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// The thread message that opened or continued the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_profile: Option<RunProfileRef>,
    /// The one owner computer, for unattended work that cannot be undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::claim::OwnerComputer>,
}

impl TaskLinks {
    pub fn validate(&self) -> Result<(), crate::principal::IdError> {
        use crate::principal::check_id;
        check_id("task_id", &self.task_id)?;
        check_id("origin_device", &self.origin_device)?;
        self.scope.validate()?;
        for (name, value) in [
            ("runner", &self.runner),
            ("thread_id", &self.thread_id),
            ("message_id", &self.message_id),
        ] {
            if let Some(value) = value {
                check_id(name, value)?;
            }
        }
        if let Some(profile) = &self.run_profile {
            check_id("run_profile_id", &profile.run_profile_id)?;
        }
        if let Some(owner) = &self.owner {
            owner.validate()?;
        }
        Ok(())
    }
}

/// What a handoff hands over. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffKind {
    /// A delegation from one agent to another with a scoped result.
    Delegation,
    /// Unattended work moves to a new owner computer. There is no automatic failover: this is the only way.
    OwnerMove,
}

/// Where a handoff stands. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffState {
    Offered,
    Acknowledged,
    Declined,
    Expired,
}

/// Why a handoff is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum HandoffError {
    #[error("{0}")]
    Id(#[from] crate::principal::IdError),
    #[error("a handoff must expire after it was created")]
    Expiry,
    #[error("an owner move names a different computer to move to")]
    SameDevice,
    #[error("only the receiving computer may answer a handoff")]
    NotReceiver,
    #[error("the handoff is not offered, or has expired")]
    NotOffered,
}

/// The envelope that carries work from one agent or one owner computer to another. It holds
/// references, never content, and names the effects it carries so the receiver knows which are held.
/// The new owner acknowledges before anything moves; until then the old owner stays the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffEnvelope {
    pub schema_version: u32,
    pub handoff_id: String,
    pub kind: HandoffKind,
    pub task_id: String,
    pub scope: crate::principal::PersonScope,
    pub from_agent: String,
    /// The receiving agent, for a delegation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_agent: Option<String>,
    pub from_device: DeviceRef,
    pub to_device: DeviceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_profile: Option<RunProfileRef>,
    /// Least-privilege context references; the receiver gets nothing else.
    #[serde(default)]
    pub context_refs: Vec<String>,
    /// Artifact references (ids) the receiver may read.
    #[serde(default)]
    pub artifact_refs: Vec<String>,
    /// What the result may carry back (scope tokens).
    #[serde(default)]
    pub result_scope: Vec<String>,
    /// Effect keys already written for this task, so the receiver holds the uncertain ones and repeats none.
    #[serde(default)]
    pub effect_keys: Vec<String>,
    /// The claim generation the sender held. The receiver takes a higher one.
    pub claim_generation: u64,
    pub membership_revision: u64,
    pub state: HandoffState,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at_ms: Option<u64>,
}

impl HandoffEnvelope {
    pub fn validate(&self) -> Result<(), HandoffError> {
        use crate::principal::check_id;
        check_id("handoff_id", &self.handoff_id)?;
        check_id("task_id", &self.task_id)?;
        check_id("from_agent", &self.from_agent)?;
        check_id("from_device", &self.from_device.device_id)?;
        check_id("to_device", &self.to_device.device_id)?;
        self.scope.validate()?;
        if let Some(agent) = &self.to_agent {
            check_id("to_agent", agent)?;
        }
        if self.expires_at_ms <= self.created_at_ms {
            return Err(HandoffError::Expiry);
        }
        if self.kind == HandoffKind::OwnerMove
            && self.from_device.device_id == self.to_device.device_id
        {
            return Err(HandoffError::SameDevice);
        }
        Ok(())
    }

    fn answerable(&self, by_device_id: &str, now_ms: u64) -> Result<(), HandoffError> {
        if by_device_id != self.to_device.device_id {
            return Err(HandoffError::NotReceiver);
        }
        if self.state != HandoffState::Offered || now_ms >= self.expires_at_ms {
            return Err(HandoffError::NotOffered);
        }
        Ok(())
    }

    /// The receiving computer acknowledges. Only it can, only while the handoff is offered and unexpired.
    pub fn acknowledge(&mut self, by_device_id: &str, now_ms: u64) -> Result<(), HandoffError> {
        self.answerable(by_device_id, now_ms)?;
        self.state = HandoffState::Acknowledged;
        self.answered_at_ms = Some(now_ms);
        Ok(())
    }

    /// The receiving computer declines.
    pub fn decline(&mut self, by_device_id: &str, now_ms: u64) -> Result<(), HandoffError> {
        self.answerable(by_device_id, now_ms)?;
        self.state = HandoffState::Declined;
        self.answered_at_ms = Some(now_ms);
        Ok(())
    }

    /// The owner computer an acknowledged `owner-move` makes; `None` for anything else.
    pub fn new_owner(&self) -> Option<crate::claim::OwnerComputer> {
        if self.kind != HandoffKind::OwnerMove || self.state != HandoffState::Acknowledged {
            return None;
        }
        Some(crate::claim::OwnerComputer {
            schema_version: crate::claim::OWNER_COMPUTER_SCHEMA_VERSION,
            device_id: self.to_device.device_id.clone(),
            basis: crate::claim::OwnerBasis::Handoff,
            membership_revision: self.membership_revision,
            recorded_at_ms: self.answered_at_ms.unwrap_or(self.created_at_ms),
            handoff_id: Some(self.handoff_id.clone()),
        })
    }
}

/// A person's typed request from one computer, to be turned into a task envelope.
///
/// This is the one place the envelope of a direct request is built, so every host builds it the same
/// way: the origin is the owner on the named computer, the intent is `direct` with the prompt as the
/// quote, the task targets that computer and its idempotency key is `key_prefix` plus the lowercase
/// request id (a retry with the same id resolves to the same task).
#[derive(Clone, Debug)]
pub struct DirectRequest<'a> {
    /// The job kind (`agent.request`).
    pub kind: &'a str,
    /// Prefix of the idempotency key (`prana-hub:`).
    pub key_prefix: &'a str,
    /// The request id: a UUID in text form.
    pub request_id: &'a str,
    /// The chat label the intent names (`pulse-hub:ask`).
    pub chat: &'a str,
    pub prompt: &'a str,
    pub policy_ref: &'a str,
    /// The subject of the owner principal.
    pub owner_subject: &'a str,
    /// The computer the request came from and runs on.
    pub device: DeviceRef,
}

/// Whether `text` is a UUID in text form (8-4-4-4-12 hexadecimal digits).
pub fn is_uuid_text(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

impl DirectRequest<'_> {
    /// The idempotency key, after the request id is checked.
    pub fn key(&self) -> crate::act_params::AcceptResult<String> {
        if !is_uuid_text(self.request_id) {
            return Err(crate::act_params::AcceptError::bad_input(
                "requestId must be a UUID",
            ));
        }
        Ok(format!(
            "{}{}",
            self.key_prefix,
            self.request_id.to_ascii_lowercase()
        ))
    }

    /// The task envelope in state `accepted` with an empty task id (the journal assigns it).
    /// The prompt is trimmed and must be 1 to `MAX_REQUEST_BYTES` bytes.
    pub fn into_envelope(self) -> crate::act_params::AcceptResult<TaskEnvelope> {
        let max = crate::act_params::MAX_REQUEST_BYTES;
        let prompt = self.prompt.trim();
        if prompt.is_empty() || prompt.len() > max {
            return Err(crate::act_params::AcceptError::bad_input(format!(
                "the question must be 1 to {max} bytes"
            )));
        }
        let key = self.key()?;
        let device_id = self.device.device_id.clone();
        Ok(NewTask {
            kind: self.kind.to_string(),
            conversation_id: key.clone(),
            utterance_id: key.clone(),
            origin: Principal {
                schema_version: PRINCIPAL_SCHEMA_VERSION,
                kind: PrincipalKind::Owner,
                subject: self.owner_subject.to_string(),
                connection: Some(device_id.clone()),
            },
            source: IntentSource::Direct {
                chat: self.chat.to_string(),
                device: device_id,
                message_id: key.clone(),
                quote: prompt.to_string(),
            },
            target_device: self.device,
            idempotency_key: key,
            policy_ref: self.policy_ref.to_string(),
        }
        .envelope())
    }
}
