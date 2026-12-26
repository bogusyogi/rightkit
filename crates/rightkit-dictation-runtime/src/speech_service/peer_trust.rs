//! Orthic-only peer admission for the shared speech service.
//!
//! Decision (Adrian, relayed by the Dell lead chat, 2026-10-31): the service accepts "Only orthic apps for now".
//! `rightkit-daemon`'s `Listener` proves only that the peer is the current user; every accepted connection is then
//! checked here with `rightkit_daemon::verify_peer` (rightkit#1319) before one request byte is read
//! (`transport::listen`). The platform checks (macOS `SecCodeCheckValidity` from the peer's audit token, Windows
//! `WinVerifyTrust` and the leaf signer's common name, every other platform refused) are that crate's; this module
//! only names the identities.
//!
//! The identities are `rightkit-daemon`'s suite policy (`suite_peer_policy`): the macOS Developer ID
//! team and the Windows Authenticode signer of the suite's releases.
//!
//! Every build enforces; there is no environment switch.

use rightkit_daemon::{suite_peer_policy, verify_peer, PeerIdentity};

/// `true` admits the connection; `false` means the caller must close it without reading. Fails closed: anything
/// short of a proven Orthic signature is refused. A refusal is logged with the peer pid and a content-free reason.
pub(super) fn admit(peer: &PeerIdentity) -> bool {
    match verify_peer(peer, &suite_peer_policy()) {
        Ok(_) => true,
        Err(error) => {
            if crate::host::service_log_names().untrusted_peer_field_is_reason {
                tracing::warn!(event = "service_peer_untrusted", pid = ?peer.pid, reason = %error);
            } else {
                tracing::warn!(event = "service_peer_untrusted", pid = ?peer.pid, %error);
            }
            false
        }
    }
}
