//! Binding decision per runtime epoch and typed outcomes (MBR-3: R21 vocabulary, MBR-003..005).
//!
//! The decision is made once per epoch and reused by every request in it; a request receipt
//! (`ContextReceiptV1`) names the epoch. MARKER: the neutral locator (R20) and the one-shot write
//! rule (R22) live in `rightkit-memory-client`; `TrustCheckV1` is filled by them. Until Pulse's
//! delivery proposal fixes the locator, no code here finds a binary.

use serde::{Deserialize, Serialize};

/// Why Membrane context is not in use: the typed replacement for the single
/// `off: pulse not installed` reason (R21).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembraneOutcomeV1 {
    /// The person or host turned it off.
    Disabled,
    /// No Membrane binary or endpoint was found.
    Absent,
    /// Found, but its protocol or schema is not one this host speaks.
    Incompatible,
    /// Found, but owner, artifact or protocol did not verify.
    Untrusted,
    /// Verified, but it did not answer (timeout, resident down, store unreadable).
    Unavailable,
}

#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); the typed status of R21 (#2102) shows the label and the per-epoch decision reads `retryable`, and this expectation fails the moment it does (#2135)"
)]
impl MembraneOutcomeV1 {
    /// Text shown after `context off`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Absent => "absent: Membrane is not installed",
            Self::Incompatible => "incompatible: Membrane speaks another protocol version",
            Self::Untrusted => "untrusted: Membrane did not verify",
            Self::Unavailable => "unavailable: Membrane did not answer",
        }
    }

    /// Whether a later request in the same epoch may try again. An untrusted or incompatible
    /// binding stays refused until the epoch changes.
    pub const fn retryable(self) -> bool {
        matches!(self, Self::Unavailable)
    }
}

/// Result of verifying a candidate before it is trusted; a binary's own word is not enough (R20).
#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); the neutral locator of R20 (#2101) fills it, and this expectation fails the moment it does (#2135)"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustCheckV1 {
    pub owner_verified: bool,
    pub artifact_verified: bool,
    pub protocol_verified: bool,
}

#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); the neutral locator of R20 (#2101) fills it, and this expectation fails the moment it does (#2135)"
)]
impl TrustCheckV1 {
    /// `None` when all three hold, else the typed refusal. A protocol mismatch alone is
    /// incompatible; a failed owner or artifact check is untrusted.
    pub const fn refusal(self) -> Option<MembraneOutcomeV1> {
        if !self.owner_verified || !self.artifact_verified {
            Some(MembraneOutcomeV1::Untrusted)
        } else if !self.protocol_verified {
            Some(MembraneOutcomeV1::Incompatible)
        } else {
            None
        }
    }
}

/// The one decision for a runtime epoch.
#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); the R26 resident host (#2104) is the first to build one, and this expectation fails the moment it does (#2135)"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindingDecisionV1 {
    pub epoch: u64,
    /// `None` when bound; the typed reason when not.
    pub off_reason: Option<MembraneOutcomeV1>,
    /// Digest of the verified artifact when bound.
    pub artifact_digest: Option<String>,
}

#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); the R26 resident host (#2104) is the first to build one, and this expectation fails the moment it does (#2135)"
)]
impl BindingDecisionV1 {
    pub fn bound(epoch: u64, artifact_digest: String) -> Self {
        Self {
            epoch,
            off_reason: None,
            artifact_digest: Some(artifact_digest),
        }
    }

    pub fn off(epoch: u64, reason: MembraneOutcomeV1) -> Self {
        Self {
            epoch,
            off_reason: Some(reason),
            artifact_digest: None,
        }
    }

    pub fn is_bound(&self) -> bool {
        self.off_reason.is_none()
    }
}

/// Binding identity a delegated agent carries, so its requests join the parent's epoch.
#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); a delegated agent joins its parent's epoch under MBR-3, and this expectation fails the moment it does (#2135)"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DelegatedBindingV1 {
    pub parent_session_id: String,
    pub epoch: u64,
    pub artifact_digest: Option<String>,
}

#[expect(
    dead_code,
    reason = "contract written ahead of its caller (#2025); a delegated agent joins its parent's epoch under MBR-3, and this expectation fails the moment it does (#2135)"
)]
impl BindingDecisionV1 {
    /// Identity handed to a delegated agent of `parent_session_id`.
    pub fn for_delegate(&self, parent_session_id: impl Into<String>) -> DelegatedBindingV1 {
        DelegatedBindingV1 {
            parent_session_id: parent_session_id.into(),
            epoch: self.epoch,
            artifact_digest: self.artifact_digest.clone(),
        }
    }
}

impl From<rightkit_memory_client::membrane::MembraneOutcome> for MembraneOutcomeV1 {
    fn from(outcome: rightkit_memory_client::membrane::MembraneOutcome) -> Self {
        use rightkit_memory_client::membrane::MembraneOutcome as Client;
        match outcome {
            Client::Disabled => Self::Disabled,
            Client::Absent => Self::Absent,
            Client::Incompatible => Self::Incompatible,
            Client::Untrusted => Self::Untrusted,
            Client::Unavailable => Self::Unavailable,
        }
    }
}
