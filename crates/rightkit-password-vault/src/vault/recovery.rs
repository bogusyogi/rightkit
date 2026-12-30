//! Opening the vault with something the user holds when the master password is forgotten (R9, P1.10): the printed
//! recovery code, or a recovery passkey's PRF output. Each gets its own wrap of the root key. The wrap is sealed data
//! the host stores beside the vault; it opens only with the code or the passkey, neither of which Cloudflare or Orthic
//! ever holds. The host gates the whole flow on the Cloudflare account proof, then calls
//! [`Vault::unlock_with_recovery`] and [`Vault::reset_password_after_recovery`].
//!
//! Both secrets are random and long (the code carries 160 bits), so HKDF without stretching is enough. A root key
//! rotation makes every wrap stale: the host makes them again then.

use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::Vault;
use crate::error::{Error, Result};
use crate::keys::{unwrap_key, wrap_key, Aad, Envelope, SUITE_V1};
use crate::secret::Key;

const LABEL: &[u8] = b"rightkit-password-vault/3 recovery-wrap\0";
/// The shortest secret accepted: 128 bits.
const MIN_SECRET_BYTES: usize = 16;

/// What kind of secret a wrap is for. It is part of the binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryMethod {
    /// The recovery code in its canonical form.
    Code,
    /// The PRF output of a recovery passkey.
    PasskeyPrf,
}

impl RecoveryMethod {
    fn purpose(self) -> &'static str {
        match self {
            RecoveryMethod::Code => "recovery-code-root-key",
            RecoveryMethod::PasskeyPrf => "recovery-passkey-root-key",
        }
    }
}

/// The root key sealed for one recovery secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryWrap {
    suite: u16,
    method: RecoveryMethod,
    root: Envelope,
}

impl RecoveryWrap {
    pub fn method(&self) -> RecoveryMethod {
        self.method
    }

    /// The root key the wrap holds, for a browser that has the wraps and not yet the vault (contracts 1.2): it proves
    /// itself with the sign-in device made from this key and is then given the header.
    #[cfg(feature = "root-key")]
    pub fn open(&self, account: &str, secret: &[u8]) -> Result<crate::secret::RootKey> {
        self.root_under(account, secret).map(crate::secret::RootKey)
    }

    fn root_under(&self, account: &str, secret: &[u8]) -> Result<Key> {
        if self.suite != SUITE_V1 {
            return Err(Error::Format("unknown suite"));
        }
        unwrap_key(
            &wrapping_key(account, secret)?,
            &aad(account, self.method),
            &self.root,
        )
        .map_err(|_| Error::UnlockFailed)
    }
}

fn wrapping_key(account: &str, secret: &[u8]) -> Result<Key> {
    if secret.len() < MIN_SECRET_BYTES {
        return Err(Error::Invalid {
            what: "recovery secret",
            reason: "is too short",
        });
    }
    let mut info = Vec::from(LABEL);
    crate::keys::lp(&mut info, account.as_bytes());
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, secret)
        .expand(&info, &mut out[..])
        .map_err(|_| Error::Format("key derivation failed"))?;
    Ok(Key::from_bytes(out))
}

fn aad(account: &str, method: RecoveryMethod) -> Aad<'_> {
    Aad {
        account,
        purpose: method.purpose(),
        collection: "",
        item: "",
        revision: 0,
    }
}

impl Vault {
    /// Seal the root key for a recovery secret. Needs the vault unlocked.
    pub fn recovery_wrap(&self, method: RecoveryMethod, secret: &[u8]) -> Result<RecoveryWrap> {
        let account = self.account();
        Ok(RecoveryWrap {
            suite: SUITE_V1,
            method,
            root: wrap_key(
                &wrapping_key(account, secret)?,
                &aad(account, method),
                &self.keys()?.root,
            )?,
        })
    }

    /// Open the vault with a recovery secret and its wrap. A wrong secret, a stale or foreign wrap and an altered file
    /// all answer `UnlockFailed`.
    pub fn unlock_with_recovery(&mut self, secret: &[u8], wrap: &RecoveryWrap) -> Result<()> {
        let root = wrap.root_under(self.account(), secret)?;
        self.unlock_with_root(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KdfParams;

    const PASSWORD: &str = "correct horse battery staple";

    #[test]
    fn a_code_or_passkey_opens_the_vault_and_sets_a_new_password() -> Result<()> {
        let vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let code = b"RPR10123456789ABCDEFGHJKMNPQRSTVWXYZ";
        let prf = [7u8; 32];
        let by_code = vault.recovery_wrap(RecoveryMethod::Code, code)?;
        let by_passkey = vault.recovery_wrap(RecoveryMethod::PasskeyPrf, &prf)?;
        let file = vault.to_bytes()?;
        for (secret, wrap) in [(&code[..], &by_code), (&prf[..], &by_passkey)] {
            let mut reopened = Vault::open_from_bytes(&file)?;
            assert!(reopened.unlock_with_recovery(&[1; 32], wrap).is_err());
            reopened.unlock_with_recovery(secret, wrap)?;
            reopened.reset_password_after_recovery("violet anchor pudding 41")?;
            let mut after = Vault::open_from_bytes(&reopened.to_bytes()?)?;
            assert!(after.unlock(PASSWORD).is_err());
            after.unlock("violet anchor pudding 41")?;
        }
        // A wrap passed off as the other kind does not open.
        let mut mislabelled = by_code.clone();
        mislabelled.method = RecoveryMethod::PasskeyPrf;
        let mut reopened = Vault::open_from_bytes(&file)?;
        assert!(reopened.unlock_with_recovery(code, &mislabelled).is_err());
        assert!(vault.recovery_wrap(RecoveryMethod::Code, b"short").is_err());
        Ok(())
    }

    #[test]
    fn a_wrap_of_a_replaced_root_key_opens_nothing() -> Result<()> {
        let mut vault = Vault::create_in_memory(PASSWORD, "Personal", KdfParams::minimum())?;
        let prf = [7u8; 32];
        let stale = vault.recovery_wrap(RecoveryMethod::PasskeyPrf, &prf)?;
        vault.rotate_root()?;
        let mut reopened = Vault::open_from_bytes(&vault.to_bytes()?)?;
        assert!(reopened.unlock_with_recovery(&prf, &stale).is_err());
        Ok(())
    }
}
