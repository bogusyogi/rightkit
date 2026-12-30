//! The user-verification step: Windows Hello through the plugin API's own path, `WebAuthNPluginPerformUserVerification`
//! (the Microsoft sample's `PerformUserVerification`), not a prompt the plugin draws or a Windows Hello call of its own.
//! The order of the step and the verdict are [`crate::plugin::host::VerifiedPrompter`].
//!
//! What a `Verified` here is: the OS showed its Windows Hello prompt for this transaction, with the account and the
//! relying party on it, the person passed it, and the signature the OS returned verifies, under the user-verification
//! key the OS keeps for this plugin, over the SHA-256 of this operation's encoded request. A result that does not
//! verify, a key that cannot be fetched and any API failure are all `NotVerified`: nothing was proved.
//!
//! Cancellation: the call blocks the COM thread while the OS shows the prompt. `CancelOperation` arrives on another
//! thread and trips the token; the OS ends its own prompt for a cancelled transaction, the call returns, and the token is
//! looked at again by the prompter and by the ceremony before anything is signed.
//!
//! ASSUMPTION A6 (verify on device): the signature is over `SHA-256(pbEncodedRequest)`, which is what the sample checks
//! (it records the check's result in its own status and carries on). This build refuses a result that does not verify.
//! If every operation ends as "not verified" on a device while Windows Hello itself succeeds, that is the first thing to
//! look at.

#![forbid(unsafe_code)]

use windows::core::GUID;

use super::bcrypt::verify_digest;
use super::ffi::{api, choose_account};
use crate::plugin::ceremony::{CancelToken, Choice};
use crate::plugin::host::{ApiError, VerificationApi};

pub struct OsVerification {
    pub clsid: GUID,
}

impl VerificationApi for OsVerification {
    fn key(&self) -> Option<Vec<u8>> {
        api().user_verification_key(&self.clsid).ok()
    }

    fn perform(
        &self,
        window: isize,
        transaction: [u8; 16],
        username: &str,
        hint: &str,
    ) -> Result<Vec<u8>, ApiError> {
        let transaction = GUID::from_u128(u128::from_be_bytes(transaction));
        api().perform_user_verification(window, &transaction, username, hint)
    }

    fn choose(
        &self,
        window: isize,
        rp_id: &str,
        accounts: &[String],
        cancel: &CancelToken,
    ) -> Choice {
        choose_account(window, rp_id, accounts, &|| cancel.is_cancelled())
    }

    fn check(&self, key: &[u8], digest: &[u8; 32], signature: &[u8]) -> bool {
        verify_digest(key, digest, signature)
    }
}
