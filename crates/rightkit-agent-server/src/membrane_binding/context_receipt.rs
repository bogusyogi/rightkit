//! Context budget profile and per-request receipts (CTX-2: OD-4 ceiling, D9 marker, D23 receipt).
//!
//! Pure data and arithmetic; the provider client decides when to build a receipt. Membrane keeps
//! ranking and selection: nothing here trims or reorders a pull.

use super::binding_decision::MembraneOutcomeV1;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a profile asks Membrane for, never more than `ceiling` (the OD-4 formula's result).
/// `share_permille` is the practical local profile's share of `ceiling`; `None` (the expanded
/// profile, or a host that set no share) asks for the whole ceiling. A share never rounds to
/// zero while room remains.
pub fn profile_requested_budget(ceiling: u64, share_permille: Option<u32>) -> u64 {
    match share_permille {
        None => ceiling,
        Some(_) if ceiling == 0 => 0,
        Some(permille) => {
            let share = ceiling.saturating_mul(u64::from(permille.min(1000))) / 1000;
            share.clamp(1, ceiling)
        }
    }
}

/// Visible marker for context that was left out of one request, with the pull's own reason and
/// detail kept (D9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextDropMarkerV1 {
    /// Tokens requested from Membrane.
    pub requested_tokens: u64,
    /// Tokens measured in what came back, when measured.
    pub measured_tokens: Option<u64>,
    /// True when the pull was left out entirely, false when a smaller retry was used.
    pub left_out: bool,
    /// Membrane's retrieval reason, verbatim.
    pub reason: Option<String>,
    /// Membrane's reason detail, verbatim (`Null` when absent).
    pub detail: Value,
}

impl ContextDropMarkerV1 {
    /// One-line text for the transcript and the receipt.
    pub fn summary(&self) -> String {
        let tokens = self
            .measured_tokens
            .map_or_else(|| "unmeasured".to_string(), |tokens| format!("{tokens} tokens"));
        let outcome = if self.left_out {
            "left out"
        } else {
            "reduced"
        };
        match self.reason.as_deref().filter(|reason| !reason.is_empty()) {
            Some(reason) => format!(
                "context {outcome}: {tokens} against {} requested ({reason})",
                self.requested_tokens
            ),
            None => format!(
                "context {outcome}: {tokens} against {} requested",
                self.requested_tokens
            ),
        }
    }
}

/// Durable record of one request's context. `outcome` is `None` when context was delivered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextReceiptV1 {
    pub session_id: String,
    pub request_id: String,
    /// Runtime epoch of the binding decision this request used.
    pub epoch: u64,
    /// Why context was off, typed; `None` when delivered.
    pub off_reason: Option<MembraneOutcomeV1>,
    /// Free-text detail from Membrane or the host.
    pub off_detail: Option<String>,
    /// Set when the pull was cut to fit.
    pub drop_marker: Option<ContextDropMarkerV1>,
    /// Digest of the delivered envelope; `None` when nothing was delivered.
    pub delivered_digest: Option<String>,
}

impl ContextReceiptV1 {
    /// Receipt for a request that went out without context (D23).
    pub fn context_off(
        session_id: impl Into<String>,
        request_id: impl Into<String>,
        epoch: u64,
        reason: MembraneOutcomeV1,
        detail: Option<String>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            request_id: request_id.into(),
            epoch,
            off_reason: Some(reason),
            off_detail: detail,
            drop_marker: None,
            delivered_digest: None,
        }
    }

    /// Receipt for a request whose context was delivered, with a marker when it was cut.
    pub fn delivered(
        session_id: impl Into<String>,
        request_id: impl Into<String>,
        epoch: u64,
        delivered_digest: String,
        drop_marker: Option<ContextDropMarkerV1>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            request_id: request_id.into(),
            epoch,
            off_reason: None,
            off_detail: None,
            drop_marker,
            delivered_digest: Some(delivered_digest),
        }
    }
}
