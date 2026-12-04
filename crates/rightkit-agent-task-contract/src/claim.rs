//! Claims and the owner computer: who may run a task, against which circle membership revision and
//! which generation, and which one computer owns unattended work that cannot be undone.
//!
//! Pure records and rules, no runtime. The store that records a claim durably before work starts, the
//! sync round that confirms it and the journal that fences output are the host's. What is frozen here is
//! the shape and the decisions that follow from it.
//!
//! * A claim on a task this computer originated is confirmed at once ([`ClaimBasis::Originated`]). A claim
//!   on background work is confirmed when every present agent computer acknowledged it
//!   ([`ClaimBasis::Acknowledged`]) or one sync round showed no competitor ([`ClaimBasis::SyncRound`]).
//! * Ties go to the always-on computer, then the lower device id ([`Claim::beats`]).
//! * An unconfirmed claim permits no effect that is not reversible ([`Claim::permits`]).
//! * Expiry does not prove the holder stopped. A returning holder is refused by generation
//!   ([`ClaimRefusal::StaleGeneration`]) and, at the effect, by the effect key.
//! * Competing claims collide on one record through the occurrence id ([`schedule_occurrence_id`],
//!   [`mail_occurrence_id`]).
//! * Unattended work that cannot be undone has one owner computer ([`OwnerComputer`]): the always-on
//!   computer when there is one, otherwise the one the person named. There is no automatic failover; a
//!   move is a handoff the new owner acknowledges (`task::HandoffEnvelope`).

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::device::DeviceRef;
use crate::effect::EffectClass;
use crate::principal::{IdError, PersonScope, check_id};

/// Version of the [`Claim`] record.
pub const CLAIM_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ClaimBasis`].
pub const CLAIM_BASIS_SCHEMA_VERSION: u32 = 1;
/// Version of the [`OwnerComputer`] record.
pub const OWNER_COMPUTER_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`OwnerBasis`].
pub const OWNER_BASIS_SCHEMA_VERSION: u32 = 1;

/// How a claim became confirmed. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClaimBasis {
    /// Not confirmed yet.
    Unconfirmed,
    /// The task originated on the holder: confirmed at once.
    Originated,
    /// Every present agent computer acknowledged the claim.
    Acknowledged,
    /// One sync round showed no competitor.
    SyncRound,
}

/// A computer's claim to run one task (or one occurrence of a schedule or a mail).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub schema_version: u32,
    pub task_id: String,
    /// Occurrence id (see [`schedule_occurrence_id`], [`mail_occurrence_id`]) when the work is background
    /// work, so two computers claiming the same occurrence write the same record. `None` for a typed request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence_id: Option<String>,
    pub scope: PersonScope,
    /// The computer that holds the claim.
    pub holder_device_id: String,
    /// The holder is the always-on computer.
    pub holder_always_on: bool,
    /// Fencing generation. Output and effects from an older generation are refused.
    pub generation: u64,
    /// The one circle membership revision the claim was granted against.
    pub membership_revision: u64,
    pub granted_at_ms: u64,
    pub expires_at_ms: u64,
    pub confirmed: bool,
    pub basis: ClaimBasis,
}

/// What the claim is checked against at the moment of use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimEpoch {
    pub generation: u64,
    pub membership_revision: u64,
    pub now_ms: u64,
}

/// Why a claim does not permit an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ClaimRefusal {
    #[error("the claim is from an older generation")]
    StaleGeneration,
    #[error("the claim was granted against another membership revision")]
    StaleMembership,
    #[error("the claim has expired")]
    Expired,
    #[error("the claim is not confirmed, and this effect cannot be undone")]
    Unconfirmed,
}

/// The computer that holds a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimHolder {
    /// The holder's device id.
    pub device_id: String,
    /// Whether the holder is the always-on computer, which wins ties.
    pub always_on: bool,
}

/// The generation, membership revision and lifetime a claim is granted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimTerm {
    /// The claim generation; a later generation fences an earlier one.
    pub generation: u64,
    /// The circle membership revision the claim was granted at.
    pub membership_revision: u64,
    /// When the claim is granted, in Unix milliseconds.
    pub now_ms: u64,
    /// How long the claim lasts, in milliseconds.
    pub ttl_ms: u64,
}

impl Claim {
    pub fn validate(&self) -> Result<(), IdError> {
        check_id("task_id", &self.task_id)?;
        check_id("holder_device_id", &self.holder_device_id)?;
        if let Some(occurrence) = &self.occurrence_id {
            check_id("occurrence_id", occurrence)?;
        }
        self.scope.validate()
    }

    /// A claim on a task the holder originated, confirmed at once.
    pub fn originated(
        task_id: impl Into<String>,
        scope: PersonScope,
        holder: ClaimHolder,
        term: ClaimTerm,
    ) -> Self {
        Self {
            schema_version: CLAIM_SCHEMA_VERSION,
            task_id: task_id.into(),
            occurrence_id: None,
            scope,
            holder_device_id: holder.device_id,
            holder_always_on: holder.always_on,
            generation: term.generation,
            membership_revision: term.membership_revision,
            granted_at_ms: term.now_ms,
            expires_at_ms: term.now_ms.saturating_add(term.ttl_ms),
            confirmed: true,
            basis: ClaimBasis::Originated,
        }
    }

    /// Confirms an unconfirmed claim on `basis` (`Acknowledged` or `SyncRound`). `Originated` and
    /// `Unconfirmed` are not confirmations of background work and are ignored.
    pub fn confirm(&mut self, basis: ClaimBasis) {
        if matches!(basis, ClaimBasis::Acknowledged | ClaimBasis::SyncRound) {
            self.confirmed = true;
            self.basis = basis;
        }
    }

    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Whether this claim wins over `other` for the same task or occurrence: the always-on computer,
    /// then the lower device id. Equal device ids (the same holder) do not beat each other.
    pub fn beats(&self, other: &Claim) -> bool {
        match (self.holder_always_on, other.holder_always_on) {
            (true, false) => true,
            (false, true) => false,
            _ => self.holder_device_id < other.holder_device_id,
        }
    }

    /// Whether the holder may run an effect of `class` now. A claim from an older generation or another
    /// membership revision, or past its expiry, permits nothing. An unconfirmed claim permits only
    /// reversible effects: asks-once, mandate and scheduled-send effects wait for confirmation.
    ///
    /// Expiry is checked here only to stop new work. It does not prove the holder stopped, so a holder
    /// that returns is refused by its generation and by the effect key, whatever this says.
    pub fn permits(&self, class: EffectClass, epoch: ClaimEpoch) -> Result<(), ClaimRefusal> {
        if self.generation != epoch.generation {
            return Err(ClaimRefusal::StaleGeneration);
        }
        if self.membership_revision != epoch.membership_revision {
            return Err(ClaimRefusal::StaleMembership);
        }
        if self.is_expired(epoch.now_ms) {
            return Err(ClaimRefusal::Expired);
        }
        if !self.confirmed && class.is_irreversible() {
            return Err(ClaimRefusal::Unconfirmed);
        }
        Ok(())
    }
}

/// Occurrence id of one schedule firing: the schedule id and the minute (epoch milliseconds divided by 60 000).
pub fn schedule_occurrence_id(schedule_id: &str, at_ms: u64) -> String {
    format!("schedule:{schedule_id}:{}", at_ms / 60_000)
}

/// Occurrence id of one mail: its message id.
pub fn mail_occurrence_id(message_id: &str) -> String {
    format!("mail:{message_id}")
}

/// Why a computer owns unattended work. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnerBasis {
    /// The always-on computer.
    AlwaysOn,
    /// No always-on computer: the one the person named.
    Named,
    /// Moved by a handoff the new owner acknowledged.
    Handoff,
}

/// The one computer that runs unattended work that cannot be undone (a pre-approved scheduled send, a
/// standing-mandate payment). Only it runs the work. If it is off, the work waits and says so. A mandate
/// names one executor computer the same way: its budget is reserved and settled in that computer's
/// journal only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerComputer {
    pub schema_version: u32,
    pub device_id: String,
    pub basis: OwnerBasis,
    /// Circle membership revision when the owner was recorded.
    pub membership_revision: u64,
    pub recorded_at_ms: u64,
    /// The handoff the new owner acknowledged, when `basis` is `handoff`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_id: Option<String>,
}

impl OwnerComputer {
    /// The owner for new unattended work: the always-on computer when there is one, otherwise the named one.
    pub fn choose(
        always_on: Option<&DeviceRef>,
        named: &DeviceRef,
        membership_revision: u64,
        now_ms: u64,
    ) -> Self {
        let (device, basis) = match always_on {
            Some(device) => (device, OwnerBasis::AlwaysOn),
            None => (named, OwnerBasis::Named),
        };
        Self {
            schema_version: OWNER_COMPUTER_SCHEMA_VERSION,
            device_id: device.device_id.clone(),
            basis,
            membership_revision,
            recorded_at_ms: now_ms,
            handoff_id: None,
        }
    }

    pub fn validate(&self) -> Result<(), IdError> {
        check_id("device_id", &self.device_id)?;
        if let Some(handoff) = &self.handoff_id {
            check_id("handoff_id", handoff)?;
        }
        Ok(())
    }

    /// Only the owner runs the work.
    pub fn may_run(&self, device_id: &str) -> bool {
        self.device_id == device_id
    }
}
