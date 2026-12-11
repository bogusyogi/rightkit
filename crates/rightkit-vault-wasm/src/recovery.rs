//! Thin adapter over `rightkit_vault_sync::recovery::RecoveryKeys` (RP-C07).
//! All recovery-code canonicalization, HKDF derivation and Ed25519 proof signing live in one shared
//! implementation inside `rightkit-vault-sync`.
#![deny(unsafe_code)]

use rightkit_vault_sync::recovery::RecoveryKeys as SyncRecoveryKeys;
use rightkit_vault_sync::Error as SyncError;
use zeroize::Zeroizing;

use crate::error::{Code, CoreError, Result};

/// The keys derived from one access recovery code for one account.
pub struct RecoveryKeys {
    inner: SyncRecoveryKeys,
}

impl RecoveryKeys {
    /// `recovery_invalid` for a code that does not parse; `invalid` for an account that is not a valid name.
    pub fn derive(code: Zeroizing<String>, account: &str) -> Result<RecoveryKeys> {
        let derived = SyncRecoveryKeys::derive(&code, account);
        drop(code);
        match derived {
            Ok(inner) => Ok(RecoveryKeys { inner }),
            Err(SyncError::Invalid {
                what: "account", ..
            }) => Err(CoreError::invalid("The account id is not valid.")),
            Err(_) => Err(CoreError::new(
                Code::RecoveryInvalid,
                "The recovery code is not well formed.",
            )),
        }
    }

    /// The hex lookup id the server finds the verifier by.
    pub fn lookup_id(&self) -> &str {
        self.inner.lookup_id()
    }

    /// The hex Ed25519 public key the server compares with the verifier it holds.
    pub fn verifier(&self) -> String {
        self.inner.verifier_hex()
    }

    /// Sign `"rightpass-recovery/1 proof\0" + message`.
    pub fn sign(&self, message: &str) -> Result<Vec<u8>> {
        self.inner
            .sign_proof(message)
            .map_err(|_| CoreError::invalid("The message is too long."))
    }
}
