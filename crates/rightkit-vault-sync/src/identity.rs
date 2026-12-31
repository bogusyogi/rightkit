//! Device identity: an Ed25519 signing pair and an X-Wing (X25519 with ML-KEM-768) key pair for receiving wraps,
//! and a device id derived from both public keys, so an id cannot be attached to keys it does not belong to.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::codec::{hex_decode, hex_encode, random_array, sha256, Enc};
use crate::error::{Error, Result};
use crate::hybrid::{self, KemKey};

/// 32 lower-case hex characters: the first 16 bytes of SHA-256 over a domain label and both public keys.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn derive(sign_key: &[u8; 32], enc_key: &KemKey) -> DeviceId {
        let mut e = Enc::new("rightkit-vault-sync/device-id/2");
        e.bytes(sign_key);
        e.bytes(enc_key.as_bytes());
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

/// What a device signs with, and its public keys. It opens nothing: a connection holds this and not [`DeviceKeys`].
pub struct DeviceSigner {
    signing: SigningKey,
    sign_key: [u8; 32],
    enc_key: KemKey,
    id: DeviceId,
}

impl DeviceSigner {
    /// From the signing seed and the public half of the other key, as the roster has it.
    pub fn from_seed(sign_seed: &[u8; 32], enc_key: KemKey) -> DeviceSigner {
        let signing = SigningKey::from_bytes(sign_seed);
        let sign_key = signing.verifying_key().to_bytes();
        let id = DeviceId::derive(&sign_key, &enc_key);
        DeviceSigner {
            signing,
            sign_key,
            enc_key,
            id,
        }
    }

    pub fn id(&self) -> &DeviceId {
        &self.id
    }

    pub fn sign_public(&self) -> [u8; 32] {
        self.sign_key
    }

    pub fn enc_public(&self) -> KemKey {
        self.enc_key.clone()
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing.sign(message).to_bytes().to_vec()
    }
}

impl core::fmt::Debug for DeviceSigner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "DeviceSigner({})", self.id)
    }
}

/// The keys of one device. The secrets never leave it and are zeroed on drop.
pub struct DeviceKeys {
    signer: DeviceSigner,
    enc_seed: Zeroizing<[u8; 32]>,
}

impl core::ops::Deref for DeviceKeys {
    type Target = DeviceSigner;

    fn deref(&self) -> &DeviceSigner {
        &self.signer
    }
}

impl AsRef<DeviceSigner> for DeviceKeys {
    fn as_ref(&self) -> &DeviceSigner {
        &self.signer
    }
}

impl AsRef<DeviceSigner> for DeviceSigner {
    fn as_ref(&self) -> &DeviceSigner {
        self
    }
}

/// The seed that opens wraps is zeroed here.
impl From<DeviceKeys> for DeviceSigner {
    fn from(keys: DeviceKeys) -> DeviceSigner {
        keys.signer
    }
}

impl DeviceKeys {
    pub fn generate() -> Result<DeviceKeys> {
        let sign_seed = Zeroizing::new(random_array::<32>()?);
        let enc_seed = Zeroizing::new(random_array::<32>()?);
        DeviceKeys::from_seeds(&sign_seed, &enc_seed)
    }

    /// For a host that keeps the seeds in the OS credential store.
    pub fn from_seeds(sign_seed: &[u8; 32], enc_seed: &[u8; 32]) -> Result<DeviceKeys> {
        Ok(DeviceKeys {
            signer: DeviceSigner::from_seed(sign_seed, hybrid::public_of(enc_seed)?),
            enc_seed: Zeroizing::new(*enc_seed),
        })
    }

    /// Open a wrap sealed to this device's X-Wing key.
    pub(crate) fn open_sealed(
        &self,
        encapsulated: &[u8],
        info: &[u8],
        aad: &[u8],
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        hybrid::open(&self.enc_seed, encapsulated, info, aad, sealed)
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
