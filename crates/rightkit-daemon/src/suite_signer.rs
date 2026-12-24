//! The suite's release signers: the one [`PeerPolicy`] for a host that admits only the suite's own
//! signed programs, checked by [`verify_peer`](crate::verify_peer) and
//! `CallContext::verify_peer_signed`.
//!
//! Both values are the release certificates' own names, as signed suite binaries carry them
//! (`codesign -dvv`, `Get-AuthenticodeSignature`), not a development identity. An unsigned local
//! build is refused by design.

use crate::peer_signature::{PeerPolicy, SigningIdentity};

/// Apple team identifier of the Developer ID certificate that signs the suite.
pub const SUITE_MAC_TEAM_ID: &str = "6KLGD3LLKF";
/// Common name of the Authenticode leaf signer of the suite's Windows releases.
pub const SUITE_WINDOWS_SIGNER_COMMON_NAME: &str = "Damned Ventures LLC";

// An empty name would admit nobody, or be read as "any signer" by a later change.
const _: () =
    assert!(!SUITE_MAC_TEAM_ID.is_empty() && !SUITE_WINDOWS_SIGNER_COMMON_NAME.is_empty());

/// Only suite-signed peers: the macOS team and the Windows Authenticode signer, and no other.
pub fn suite_peer_policy() -> PeerPolicy {
    PeerPolicy::signed_by(SigningIdentity::MacTeamId(SUITE_MAC_TEAM_ID.to_string())).or_signed_by(
        SigningIdentity::WindowsCommonName(SUITE_WINDOWS_SIGNER_COMMON_NAME.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Literals, not the constants above, so that a changed value fails here. Whole-policy
    /// equality also fails on an added signer or an added executable rule.
    #[test]
    fn the_suite_policy_admits_exactly_the_two_release_signers() {
        let expected = PeerPolicy::signed_by(SigningIdentity::MacTeamId("6KLGD3LLKF".to_string()))
            .or_signed_by(SigningIdentity::WindowsCommonName(
                "Damned Ventures LLC".to_string(),
            ));
        assert_eq!(suite_peer_policy(), expected);
        assert_eq!(SUITE_MAC_TEAM_ID, "6KLGD3LLKF");
        assert_eq!(SUITE_WINDOWS_SIGNER_COMMON_NAME, "Damned Ventures LLC");
    }
}
