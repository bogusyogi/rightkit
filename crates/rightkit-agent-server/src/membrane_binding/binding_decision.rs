//! Typed outcomes of the Membrane binding (R21 vocabulary, MBR-003..005).
//!
//! A request receipt (`ContextReceiptV1`) names the reason context was off with this type. The
//! binding decision per runtime epoch, the trust check the neutral locator fills (R20) and the
//! identity a delegated agent carries were written here under #2025 with no caller; they are
//! removed until the code that makes them exists (R20 rightkit#2101, R26 rightkit#2104, MBR-3),
//! because this crate carries no unused items and no lint waivers (rightkit#2135).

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
