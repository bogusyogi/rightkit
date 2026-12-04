//! Effect classification: what counts as irreversible disclosure or publication,
//! and the "no double asking" rule. Also the effect record itself: one consequential act on the outside
//! world, its stable key, its five states and the reconciler that reads the outside service when the
//! outcome is unknown.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::claim::OwnerComputer;
use crate::principal::{IdError, PersonScope, check_id};

/// Vocabulary version for [`EffectClass`].
pub const EFFECT_CLASS_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EffectClass {
    /// Undoable by a later action (for example a Git revert of a local commit
    /// the owner already authorized). Covered by grants and standing policy.
    Reversible,
    /// Cannot be recalled. Deletion that cannot be restored.
    IrreversibleDestruction,
    /// Moves money or a financial asset.
    Spend,
    /// Makes non-public material public, or sends private content to a third
    /// party or a service outside the owner's own accounts. Disclosure is classed
    /// here.
    Publication,
}

impl EffectClass {
    /// True for the classes that go to the owner's approval check (asks once,
    /// bound by [`crate::ApprovalBinding`]). Reversible acts are not
    /// asked again when an unexpired grant or standing policy covers them.
    pub const fn is_irreversible(self) -> bool {
        !matches!(self, EffectClass::Reversible)
    }
}

/// Version of the [`Effect`] record.
pub const EFFECT_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`EffectState`].
pub const EFFECT_STATE_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ObservedOutcome`].
pub const OBSERVED_OUTCOME_SCHEMA_VERSION: u32 = 1;
/// Prefix of an effect key (`eff_`), followed by 64 lowercase hex characters.
pub const EFFECT_KEY_PREFIX: &str = "eff_";

/// The stable key of one effect: derived from the task and the operation, never from the worker, the
/// computer or the attempt, so a retry, a second computer and a resumed run all compute the same key.
/// It is the idempotency key given to the provider.
///
/// `operation` names the one consequential step within the task (the step id plus what it does, in the
/// host's vocabulary); two different operations of one task have different keys. Both inputs are
/// length-prefixed before hashing, so no pair of values collides with another.
pub fn effect_key(task_id: &str, operation: &str) -> String {
    let mut bytes = Vec::with_capacity(32 + task_id.len() + operation.len());
    bytes.extend_from_slice(b"rightkit.effect.v1\0");
    bytes.extend_from_slice(&(task_id.len() as u64).to_be_bytes());
    bytes.extend_from_slice(task_id.as_bytes());
    bytes.extend_from_slice(&(operation.len() as u64).to_be_bytes());
    bytes.extend_from_slice(operation.as_bytes());
    format!(
        "{EFFECT_KEY_PREFIX}{}",
        rightkit_crypto::hex_encode(&rightkit_crypto::sha256(&bytes))
    )
}

/// Where an effect stands. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EffectState {
    /// Written before the outside call. If the process stops here the outcome is unknown.
    Intended,
    /// The outside service confirmed it happened.
    Done,
    /// The outside service refused it, or it provably did not happen.
    Failed,
    /// The outcome is unknown. Held, and no retry, until the outside service is read again.
    Uncertain,
    /// The outside service was read again and what happened is recorded in `observed`.
    Reconciled,
}

impl EffectState {
    /// `done`, `failed` and `reconciled` are final.
    pub const fn is_final(self) -> bool {
        matches!(
            self,
            EffectState::Done | EffectState::Failed | EffectState::Reconciled
        )
    }

    /// An effect whose outcome is unknown blocks any retry. So does one still `intended`: it may
    /// already have happened.
    pub const fn blocks_retry(self) -> bool {
        matches!(self, EffectState::Intended | EffectState::Uncertain)
    }
}

/// Whether an effect may move from `from` to `to`. Nothing returns to `intended`: a retry of a failed
/// effect is a new attempt under the same key, which the provider's idempotency makes safe, and is the
/// host's decision, never an automatic replay.
pub const fn is_legal_effect_transition(from: EffectState, to: EffectState) -> bool {
    use EffectState::*;
    matches!(
        (from, to),
        (Intended, Done | Failed | Uncertain) | (Uncertain, Reconciled | Done | Failed)
    )
}

/// What reading the outside service again showed. Kebab-case on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ObservedOutcome {
    /// It happened (the sent message is in Sent, the charge exists).
    Happened,
    /// It did not happen.
    NotHappened,
    /// Part of it happened. Needs the person.
    Partial,
    /// The service could not say. Stays held.
    Unknown,
}

/// One consequential act on the outside world, recorded before the call and after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effect {
    pub schema_version: u32,
    /// [`effect_key`] of the task and the operation; also the idempotency key given to the provider.
    pub effect_key: String,
    pub task_id: String,
    /// The operation within the task (see [`effect_key`]).
    pub operation: String,
    pub scope: PersonScope,
    pub class: EffectClass,
    pub state: EffectState,
    /// `sha256:<hex>` of the canonical arguments, the same digest the approval binding checks.
    pub digest: String,
    /// The outside service's own reference (message id, charge id), once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside_ref: Option<String>,
    /// Generation of the claim under which the effect was written. A returning holder with an older one is refused.
    pub claim_generation: u64,
    /// Work nobody is watching: a scheduled send, a standing-mandate payment.
    #[serde(default)]
    pub unattended: bool,
    /// The one owner computer. Required when `unattended` and the class cannot be undone; only it runs the effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<OwnerComputer>,
    /// Set when the state is `reconciled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<ObservedOutcome>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Why an effect record or a change to it is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum EffectError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("effect_key is not the key of this task and operation")]
    KeyMismatch,
    #[error("digest must be sha256: followed by 64 lowercase hex characters")]
    Digest,
    #[error("unattended work that cannot be undone needs one owner computer")]
    OwnerRequired,
    #[error("a reconciled effect records what was observed; other states record none")]
    ObservedMismatch,
    #[error("illegal effect transition from {from:?} to {to:?}")]
    Transition { from: EffectState, to: EffectState },
    #[error("the effect was written under another claim generation")]
    StaleGeneration,
    #[error("the effect is held: its outcome is unknown until the outside service is read again")]
    Held,
}

/// Who starts an effect, under which claim generation, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectStart {
    /// The generation of the claim the effect runs under.
    pub claim_generation: u64,
    /// The computer that owns unattended work, if any.
    pub owner: Option<OwnerComputer>,
    /// Whether no one is present to answer for the effect.
    pub unattended: bool,
    /// When the effect is recorded, in Unix milliseconds.
    pub now_ms: u64,
}

impl Effect {
    /// A new effect in state `intended`. Write it before the outside call.
    pub fn intended(
        task_id: &str,
        operation: &str,
        scope: PersonScope,
        class: EffectClass,
        digest: String,
        start: EffectStart,
    ) -> Self {
        let EffectStart {
            claim_generation,
            owner,
            unattended,
            now_ms,
        } = start;
        Self {
            schema_version: EFFECT_SCHEMA_VERSION,
            effect_key: effect_key(task_id, operation),
            task_id: task_id.to_string(),
            operation: operation.to_string(),
            scope,
            class,
            state: EffectState::Intended,
            digest,
            outside_ref: None,
            claim_generation,
            unattended,
            owner,
            observed: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        }
    }

    /// The idempotency key to give the provider.
    pub fn idempotency_key(&self) -> &str {
        &self.effect_key
    }

    pub fn validate(&self) -> Result<(), EffectError> {
        check_id("task_id", &self.task_id)?;
        check_id("operation", &self.operation)?;
        self.scope.validate()?;
        if self.effect_key != effect_key(&self.task_id, &self.operation) {
            return Err(EffectError::KeyMismatch);
        }
        let digest_ok = self.digest.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if !digest_ok {
            return Err(EffectError::Digest);
        }
        if self.unattended && self.class.is_irreversible() {
            match &self.owner {
                Some(owner) => owner.validate()?,
                None => return Err(EffectError::OwnerRequired),
            }
        }
        if (self.state == EffectState::Reconciled) != self.observed.is_some() {
            return Err(EffectError::ObservedMismatch);
        }
        Ok(())
    }

    /// Whether `device_id` may run this effect: always when it has no owner, otherwise only the owner.
    pub fn may_run_on(&self, device_id: &str) -> bool {
        self.owner
            .as_ref()
            .is_none_or(|owner| owner.may_run(device_id))
    }

    /// Whether a new attempt of this operation may start: not while the outcome is unknown or the
    /// effect is still `intended`.
    pub fn check_retry(&self) -> Result<(), EffectError> {
        if self.state.blocks_retry() {
            Err(EffectError::Held)
        } else {
            Ok(())
        }
    }

    /// Moves the effect to `to` after the table allows it. Refuses a generation other than the one it
    /// was written under, so a returning holder cannot settle an effect another holder now owns.
    /// Use [`Effect::reconcile`] to reach `reconciled`.
    pub fn advance(
        &mut self,
        to: EffectState,
        claim_generation: u64,
        outside_ref: Option<String>,
        now_ms: u64,
    ) -> Result<(), EffectError> {
        if claim_generation != self.claim_generation {
            return Err(EffectError::StaleGeneration);
        }
        if to == EffectState::Reconciled || !is_legal_effect_transition(self.state, to) {
            return Err(EffectError::Transition {
                from: self.state,
                to,
            });
        }
        self.state = to;
        if outside_ref.is_some() {
            self.outside_ref = outside_ref;
        }
        self.updated_at_ms = now_ms;
        Ok(())
    }

    /// Settles an `uncertain` effect from what a [`Reconciler`] observed. `Happened`, `NotHappened`
    /// and `Partial` reconcile it (a partial outcome is the person's follow-up); `Unknown` leaves it
    /// held and changes nothing.
    pub fn reconcile(
        &mut self,
        observed: ObservedOutcome,
        outside_ref: Option<String>,
        now_ms: u64,
    ) -> Result<(), EffectError> {
        if self.state != EffectState::Uncertain {
            return Err(EffectError::Transition {
                from: self.state,
                to: EffectState::Reconciled,
            });
        }
        if observed == ObservedOutcome::Unknown {
            return Ok(());
        }
        self.state = EffectState::Reconciled;
        self.observed = Some(observed);
        if outside_ref.is_some() {
            self.outside_ref = outside_ref;
        }
        self.updated_at_ms = now_ms;
        Ok(())
    }
}

/// Observes the outside service for an effect and says what happened. One per connector (a mail
/// reconciler looks in Sent for the message id the effect set). Implementations only read: they never
/// repeat the effect.
pub trait Reconciler {
    /// The reason an observation could not be made (service unreachable, not signed in).
    type Error;

    /// What the outside service shows for `effect`, and its own reference when it has one.
    fn observe(&self, effect: &Effect) -> Result<(ObservedOutcome, Option<String>), Self::Error>;
}
