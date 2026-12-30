//! A key pair: Ed25519 to sign and X-Wing to receive sealed messages.

use ed25519_dalek::{Signer, SigningKey};
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, Serializable};
use zeroize::Zeroizing;

use crate::signed::{PublicKeys, Sign};

/// The secret half of a device's, cloud key's or session's keys. Zeroed on drop and never printed.
pub struct Keys {
    signing: SigningKey,
    enc_seed: Zeroizing<[u8; 32]>,
    public: PublicKeys,
}

impl Keys {
    pub fn generate() -> Result<Keys, &'static str> {
        let (sign, enc) = (random()?, random()?);
        Keys::from_seeds(&sign, &enc)
    }

    /// For a host that keeps the two seeds in its credential store, or a container that gets them from its environment.
    pub fn from_seeds(sign_seed: &[u8; 32], enc_seed: &[u8; 32]) -> Result<Keys, &'static str> {
        let signing = SigningKey::from_bytes(sign_seed);
        let secret = <XWing as Kem>::PrivateKey::from_bytes(enc_seed)
            .map_err(|_| "the key is not usable")?;
        let public = PublicKeys {
            sign: signing.verifying_key().to_bytes(),
            enc: XWing::sk_to_pk(&secret).to_bytes().to_vec(),
        };
        Ok(Keys {
            signing,
            enc_seed: Zeroizing::new(*enc_seed),
            public,
        })
    }

    pub fn public(&self) -> &PublicKeys {
        &self.public
    }

    /// The seed of the X-Wing key, to open what was sealed to [`Keys::public`].
    pub fn enc_seed(&self) -> &[u8; 32] {
        &self.enc_seed
    }
}

impl Sign for Keys {
    fn sign_public(&self) -> [u8; 32] {
        self.public.sign
    }

    fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(<redacted>)")
    }
}

/// 32 random hex characters, for the id of a cloud grant or a message.
pub fn new_id() -> Result<String, &'static str> {
    Ok(hex::encode(&random()?[..16]))
}

fn random() -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(bytes.as_mut_slice()).map_err(|_| "no random numbers")?;
    Ok(bytes)
}
