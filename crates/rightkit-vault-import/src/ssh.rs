//! SSH keys between the two forms: the vault keeps the OpenSSH text people paste and agents use; FIDO Credential
//! Exchange carries the private key as unencrypted PKCS#8 DER, base64url.

use base64ct::{Base64UrlUnpadded, Encoding};
use ed25519_dalek::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use p256::elliptic_curve::sec1::ToSec1Point as _;
use ssh_key::private::{EcdsaKeypair, Ed25519Keypair, KeypairData, PrivateKey, RsaKeypair};
use ssh_key::LineEnding;
use zeroize::Zeroizing;

/// A key in exchange form.
pub(crate) struct Exchanged {
    /// The SSH algorithm name, such as `ssh-ed25519`.
    pub key_type: String,
    /// PKCS#8 DER, base64url without padding.
    pub private_key: Zeroizing<String>,
    pub comment: String,
}

fn encode(der: &[u8]) -> Zeroizing<String> {
    Zeroizing::new(Base64UrlUnpadded::encode_string(der))
}

/// The stored OpenSSH text as PKCS#8. `passphrase` opens a protected key. `None` when it cannot be done: not an
/// OpenSSH key, protected and no passphrase that opens it, or a kind PKCS#8 has no place for (security-key, DSA).
pub(crate) fn to_exchange(openssh: &str, passphrase: Option<&str>) -> Option<Exchanged> {
    let mut key = PrivateKey::from_openssh(openssh.trim()).ok()?;
    if key.is_encrypted() {
        key = key.decrypt(passphrase?).ok()?;
    }
    let der = match key.key_data() {
        KeypairData::Ed25519(pair) => {
            let signing = ed25519_dalek::SigningKey::from_bytes(&pair.private.to_bytes());
            encode(signing.to_pkcs8_der().ok()?.as_bytes())
        }
        KeypairData::Ecdsa(EcdsaKeypair::NistP256 { private, .. }) => {
            let secret = p256::SecretKey::from_slice(private.as_slice()).ok()?;
            encode(secret.to_pkcs8_der().ok()?.as_bytes())
        }
        KeypairData::Ecdsa(EcdsaKeypair::NistP384 { private, .. }) => {
            let secret = p384::SecretKey::from_slice(private.as_slice()).ok()?;
            encode(secret.to_pkcs8_der().ok()?.as_bytes())
        }
        KeypairData::Ecdsa(EcdsaKeypair::NistP521 { private, .. }) => {
            let secret = p521::SecretKey::from_slice(private.as_slice()).ok()?;
            encode(secret.to_pkcs8_der().ok()?.as_bytes())
        }
        KeypairData::Rsa(pair) => {
            let secret = rsa::PrivateKey::try_from(pair).ok()?;
            encode(secret.to_pkcs8_der().ok()?.as_bytes())
        }
        _ => return None,
    };
    Some(Exchanged {
        key_type: key.algorithm().as_str().to_string(),
        private_key: der,
        comment: key.comment().to_string(),
    })
}

fn keypair(der: &[u8]) -> Option<KeypairData> {
    if let Ok(signing) = ed25519_dalek::SigningKey::from_pkcs8_der(der) {
        return Some(KeypairData::Ed25519(Ed25519Keypair::from_seed(
            &signing.to_bytes(),
        )));
    }
    if let Ok(secret) = p256::SecretKey::from_pkcs8_der(der) {
        return Some(KeypairData::Ecdsa(EcdsaKeypair::NistP256 {
            public: secret.public_key().to_sec1_point(false),
            private: secret.into(),
        }));
    }
    if let Ok(secret) = p384::SecretKey::from_pkcs8_der(der) {
        return Some(KeypairData::Ecdsa(EcdsaKeypair::NistP384 {
            public: secret.public_key().to_sec1_point(false),
            private: secret.into(),
        }));
    }
    if let Ok(secret) = p521::SecretKey::from_pkcs8_der(der) {
        return Some(KeypairData::Ecdsa(EcdsaKeypair::NistP521 {
            public: secret.public_key().to_sec1_point(false),
            private: secret.into(),
        }));
    }
    let secret = rsa::PrivateKey::from_pkcs8_der(der).ok()?;
    Some(KeypairData::Rsa(RsaKeypair::try_from(&secret).ok()?))
}

/// The key as the vault keeps it: unprotected OpenSSH text, and its public key line.
pub(crate) struct Stored {
    pub private_key: Zeroizing<String>,
    pub public_key: String,
}

/// An exchanged key as OpenSSH text. `None` when it is not PKCS#8 of a kind SSH signs with.
pub(crate) fn from_exchange(private_key: &str, comment: &str) -> Option<Stored> {
    let der =
        Zeroizing::new(Base64UrlUnpadded::decode_vec(private_key.trim_end_matches('=')).ok()?);
    let key = PrivateKey::new(keypair(&der)?, comment).ok()?;
    Some(Stored {
        private_key: key.to_openssh(LineEnding::LF).ok()?,
        public_key: key.public_key().to_openssh().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use getrandom::rand_core::UnwrapErr;

    #[test]
    fn rsa_ssh_key_round_trips_through_credential_exchange(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut rng = UnwrapErr(getrandom::SysRng);
        let secret = rsa::PrivateKey::new(&mut rng, 2048)?;
        let rsa_pair = RsaKeypair::try_from(&secret)?;
        let key = PrivateKey::new(KeypairData::Rsa(rsa_pair), "rsa-test")?;
        let openssh = key.to_openssh(LineEnding::LF)?;
        let exchanged = to_exchange(&openssh, None).ok_or("to_exchange")?;
        assert_eq!(exchanged.key_type, "ssh-rsa");
        let restored = from_exchange(&exchanged.private_key, "rsa-test").ok_or("from_exchange")?;
        assert!(restored.public_key.starts_with("ssh-rsa "));
        assert!(restored.public_key.ends_with(" rsa-test"));
        let reparsed = PrivateKey::from_openssh(&restored.private_key)?;
        assert_eq!(
            reparsed.public_key().key_data(),
            key.public_key().key_data()
        );
        Ok(())
    }

    #[test]
    fn passphrase_protected_ssh_key_opens_only_with_matching_passphrase(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut rng = UnwrapErr(getrandom::SysRng);
        let key = PrivateKey::new(
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&[17u8; 32])),
            "enc-test",
        )?;
        let encrypted = key.encrypt(&mut rng, "made-up-passphrase-42")?;
        let openssh = encrypted.to_openssh(LineEnding::LF)?;
        assert!(to_exchange(&openssh, None).is_none());
        assert!(to_exchange(&openssh, Some("wrong-passphrase")).is_none());
        let exchanged = to_exchange(&openssh, Some("made-up-passphrase-42")).ok_or("decrypt")?;
        assert_eq!(exchanged.key_type, "ssh-ed25519");
        let restored = from_exchange(&exchanged.private_key, "enc-test").ok_or("restore")?;
        let reparsed = PrivateKey::from_openssh(&restored.private_key)?;
        assert!(!reparsed.is_encrypted());
        assert_eq!(
            reparsed.public_key().key_data(),
            key.public_key().key_data()
        );
        Ok(())
    }
}
