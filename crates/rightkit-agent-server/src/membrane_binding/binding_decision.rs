//! Binding decision per runtime epoch and typed outcomes (R20, R21; MBR-003..005).
//!
//! The decision is made from what the neutral locator in `rightkit-memory-client` verified
//! (R20, rightkit#2101): [`TrustCheckV1`] is its trust check, and a bound decision carries the
//! digest of the verified artifact. One decision holds for a runtime epoch, which is the epoch of
//! the process-wide Membrane handle's binding: it holds while the payload found and verified does
//! not change, and rises when the handle rebinds (a Membrane that installs, goes, or is refused
//! and then verifies), with no restart. A request receipt
//! (`ContextReceiptV1`) names the epoch when `host_options::membrane_binding_receipts` is on.
//! The identity a delegated agent carries is not here: it returns with MBR-3, its first caller.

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
}

/// Result of verifying a candidate before it is trusted; a binary's own word is not enough (R20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustCheckV1 {
    pub owner_verified: bool,
    pub artifact_verified: bool,
    pub protocol_verified: bool,
}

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

impl From<rightkit_memory_client::membrane::TrustCheck> for TrustCheckV1 {
    fn from(trust: rightkit_memory_client::membrane::TrustCheck) -> Self {
        Self {
            owner_verified: trust.owner_verified,
            artifact_verified: trust.artifact_verified,
            protocol_verified: trust.protocol_verified,
        }
    }
}

/// The one decision for a runtime epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindingDecisionV1 {
    pub epoch: u64,
    /// `None` when bound; the typed reason when not.
    pub off_reason: Option<MembraneOutcomeV1>,
    /// Digest of the verified artifact when bound from the installed payload. `None` when off,
    /// and for an adapter a host supplied itself, which no locator verified.
    pub artifact_digest: Option<String>,
}

impl BindingDecisionV1 {
    pub fn bound(epoch: u64, artifact_digest: Option<String>) -> Self {
        Self {
            epoch,
            off_reason: None,
            artifact_digest,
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

/// Give `rightkit-memory-client` the checks that need this crate's dependencies (R20): where the
/// suite root puts the shared runtime, SHA-256, Authenticode, and the signed-manifest check of
/// a platform with no OS code signature. Called once, first thing in
/// [`crate::run`], before any Membrane use; without it the client fails closed.
pub(crate) fn install_membrane_host_checks() {
    fn authenticode(path: &std::path::Path, common_name: &str) -> Result<(), String> {
        rightkit_daemon::verify_authenticode(path, Some(common_name))
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    /// Linux has no OS code signature, so the payload is trusted by the signed runtime-artifact
    /// manifest it was installed from. The app pins the runtime-artifact key and hands the check
    /// in ([`crate::host_options::set_membrane_signed_manifest_check`]); an app that set none
    /// has no trusted Membrane on Linux.
    fn signed_manifest(
        folder: &std::path::Path,
    ) -> Result<rightkit_memory_client::membrane::SignedPayloadRecord, String> {
        match crate::host_options::membrane_signed_manifest_check() {
            Some(check) => check(folder),
            None => Err("this app pinned no runtime-artifact key".to_owned()),
        }
    }
    let shared_runtime_dir = rightkit_daemon::Suite::resolve().ok().map(|suite| {
        suite
            .root()
            .join("tools")
            .join(rightkit_memory_client::membrane::SHARED_RUNTIME_KIND)
            .join("current")
    });
    let _ = rightkit_memory_client::membrane::install_host_checks(
        rightkit_memory_client::membrane::HostChecks {
            shared_runtime_dir,
            sha256_file: rightkit_fs::digest::sha256_file_with_len,
            authenticode,
            signed_manifest,
        },
    );
}

/// The epoch of the process-wide Membrane handle's binding, in Unix milliseconds. Never 0; it
/// rises when the handle rebinds.
#[cfg(test)]
fn runtime_epoch() -> u64 {
    rightkit_memory_client::backend::MembraneHandle::epoch()
}

/// The binding decision of the current epoch, from the one process-wide Membrane handle, looked
/// at again first so a payload that appeared, went or changed since the last call rebinds. May
/// run the handle's verification when the binding changed (bounded).
pub(crate) fn current_decision() -> BindingDecisionV1 {
    rightkit_memory_client::backend::MembraneHandle::refresh();
    let (handle, epoch) = rightkit_memory_client::backend::MembraneHandle::shared_with_epoch();
    if let Some(payload) = handle.verified_payload() {
        return match TrustCheckV1::from(payload.trust).refusal() {
            None => BindingDecisionV1::bound(epoch, payload.artifact_digest),
            Some(reason) => BindingDecisionV1::off(epoch, reason),
        };
    }
    match handle.refusal() {
        Some(refusal) => {
            // A trust failure is named by what the trust check says; absent and unavailable
            // are not trust failures and keep the locator's own outcome.
            let reason = TrustCheckV1::from(refusal.trust)
                .refusal()
                .filter(|_| {
                    matches!(
                        refusal.outcome,
                        rightkit_memory_client::membrane::MembraneOutcome::Untrusted
                            | rightkit_memory_client::membrane::MembraneOutcome::Incompatible
                    )
                })
                .unwrap_or_else(|| refusal.outcome.into());
            BindingDecisionV1::off(epoch, reason)
        }
        None => match handle.outcome() {
            Some(outcome) => BindingDecisionV1::off(epoch, outcome.into()),
            None => BindingDecisionV1::bound(epoch, None),
        },
    }
}

/// The epoch a request receipt names: the binding decision's when
/// `host_options::membrane_binding_receipts` is on, else 0 as before.
pub(crate) fn receipt_epoch() -> u64 {
    if crate::host_options::membrane_binding_receipts() {
        current_decision().epoch
    } else {
        0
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trust_check_names_its_refusal() {
        let all = TrustCheckV1 {
            owner_verified: true,
            artifact_verified: true,
            protocol_verified: true,
        };
        assert_eq!(all.refusal(), None);
        assert_eq!(
            TrustCheckV1 {
                protocol_verified: false,
                ..all
            }
            .refusal(),
            Some(MembraneOutcomeV1::Incompatible)
        );
        assert_eq!(
            TrustCheckV1 {
                owner_verified: false,
                ..all
            }
            .refusal(),
            Some(MembraneOutcomeV1::Untrusted)
        );
    }

    #[test]
    fn a_decision_is_bound_or_names_why_not() {
        let bound = BindingDecisionV1::bound(7, Some("sha256:00".into()));
        assert!(bound.is_bound());
        let off = BindingDecisionV1::off(7, MembraneOutcomeV1::Untrusted);
        assert!(!off.is_bound());
        assert_eq!(off.artifact_digest, None);
        assert_eq!(
            serde_json::to_value(&off).expect("json")["offReason"],
            "untrusted"
        );
        assert!(runtime_epoch() > 0);
        assert_eq!(runtime_epoch(), runtime_epoch());
    }

    #[test]
    fn the_server_labels_follow_the_client_tokens() {
        use rightkit_memory_client::membrane::MembraneOutcome as Client;
        for outcome in [
            Client::Disabled,
            Client::Absent,
            Client::Incompatible,
            Client::Untrusted,
            Client::Unavailable,
        ] {
            let typed = MembraneOutcomeV1::from(outcome);
            assert!(typed.label().starts_with(outcome.as_str()));
            assert_eq!(serde_json::to_value(typed).expect("json"), outcome.as_str());
        }
    }
}
