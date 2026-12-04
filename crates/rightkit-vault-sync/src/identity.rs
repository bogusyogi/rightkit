//! Device identity: an Ed25519 signing pair and an X25519 encryption pair, and a device id derived from both public
//! keys, so an id cannot be attached to keys it does not belong to.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, SharedSecret, StaticSecret};
use zeroize::Zeroizing;

use crate::codec::{hex_decode, hex_encode, random_array, sha256, Enc};
use crate::error::{Error, Result};

/// 32 lower-case hex characters: the first 16 bytes of SHA-256 over a domain label and both public keys.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn derive(sign_key: &[u8; 32], enc_key: &[u8; 32]) -> DeviceId {
        let mut e = Enc::new("rightkit-vault-sync/device-id/1");
        e.bytes(sign_key);
        e.bytes(enc_key);
        let digest = sha256(&e.finish());
        DeviceId(hex_encode(digest.get(..16).unwrap_or(&digest)))
    }

    pub fn parse(text: &str) -> Result<DeviceId> {
        match hex_decode(text) {
            Some(bytes) if bytes.len() == 16 => Ok(DeviceId(text.to_string())),
            _ => Err(Error::Invalid {
                what: "device id",
                reason: "must be 32 lower-case hex characters",
            }),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The keys of one device. The secrets never leave it and are zeroed on drop.
pub struct DeviceKeys {
    signing: SigningKey,
    enc: StaticSecret,
    sign_key: [u8; 32],
    enc_key: [u8; 32],
    id: DeviceId,
}

impl DeviceKeys {
    pub fn generate() -> Result<DeviceKeys> {
        let sign_seed = Zeroizing::new(random_array::<32>()?);
        let enc_seed = Zeroizing::new(random_array::<32>()?);
        DeviceKeys::from_seeds(&sign_seed, &enc_seed)
    }

    /// For a host that keeps the seeds in the OS credential store.
    pub fn from_seeds(sign_seed: &[u8; 32], enc_seed: &[u8; 32]) -> Result<DeviceKeys> {
        let signing = SigningKey::from_bytes(sign_seed);
        let sign_key = signing.verifying_key().to_bytes();
        let enc = StaticSecret::from(*enc_seed);
        let enc_key = PublicKey::from(&enc).to_bytes();
        let id = DeviceId::derive(&sign_key, &enc_key);
        Ok(DeviceKeys {
            signing,
            enc,
            sign_key,
            enc_key,
            id,
        })
    }

    pub fn id(&self) -> &DeviceId {
        &self.id
    }

    pub fn sign_public(&self) -> [u8; 32] {
        self.sign_key
    }

    pub fn enc_public(&self) -> [u8; 32] {
        self.enc_key
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing.sign(message).to_bytes().to_vec()
    }

    /// X25519 agreement. A low-order peer key is refused.
    pub(crate) fn agree(&self, peer: &[u8; 32]) -> Result<SharedSecret> {
        let shared = self.enc.diffie_hellman(&PublicKey::from(*peer));
        if !shared.was_contributory() {
            return Err(Error::BadKey);
        }
        Ok(shared)
    }
}

impl core::fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "DeviceKeys({})", self.id)
    }
}

/// Strict Ed25519 verification: malleable signatures and small-order keys are refused.
pub(crate) fn verify(public: &[u8; 32], message: &[u8], signature: &[u8]) -> Result<()> {
    let key = VerifyingKey::from_bytes(public).map_err(|_| Error::BadKey)?;
    let raw: [u8; 64] = signature.try_into().map_err(|_| Error::BadSignature)?;
    key.verify_strict(message, &Signature::from_bytes(&raw))
        .map_err(|_| Error::BadSignature)
}

/// An ephemeral X25519 pair for one key wrap.
pub(crate) fn ephemeral() -> Result<(StaticSecret, [u8; 32])> {
    let seed = Zeroizing::new(random_array::<32>()?);
    let secret = StaticSecret::from(*seed);
    let public = PublicKey::from(&secret).to_bytes();
    Ok((secret, public))
}

pub(crate) fn agree_ephemeral(secret: &StaticSecret, peer: &[u8; 32]) -> Result<SharedSecret> {
    let shared = secret.diffie_hellman(&PublicKey::from(*peer));
    if !shared.was_contributory() {
        return Err(Error::BadKey);
    }
    Ok(shared)
}
