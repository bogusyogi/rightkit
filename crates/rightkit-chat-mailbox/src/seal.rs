//! Sealing to the receiver: HPKE (RFC 9180) base mode, X-Wing, HKDF-SHA256, ChaCha20-Poly1305, the construction of
//! `rightkit-vault-sync`. Sender, receiver and message id are the associated data, and the sender signs the sealed
//! bytes, so a message moved to another sender, receiver or id does not open.

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable};
use rightkit_circle_key::encode;

use crate::protocol::Deployment;

const INFO: &[u8] = b"rightkit-chat-mailbox/seal/1";

fn aad(deployment: &Deployment, from: &str, to: &str, id: &str) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/seal/1",
        &[
            deployment.host.as_bytes(),
            deployment.account.as_bytes(),
            from.as_bytes(),
            to.as_bytes(),
            id.as_bytes(),
        ],
    )
}

/// The encapsulated key and the ciphertext.
pub fn seal(
    deployment: &Deployment,
    receiver: &[u8],
    from: &str,
    to: &str,
    id: &str,
    text: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), &'static str> {
    let public = <XWing as Kem>::PublicKey::from_bytes(receiver).map_err(|_| "bad receiver key")?;
    let (encapsulated, sealed) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &public,
        INFO,
        text,
        &aad(deployment, from, to, id),
    )
    .map_err(|_| "the message could not be sealed")?;
    Ok((encapsulated.to_bytes().to_vec(), sealed))
}

/// Opens what [`seal`] made for the key pair of `seed`.
pub fn open(
    deployment: &Deployment,
    seed: &[u8; 32],
    from: &str,
    to: &str,
    id: &str,
    encapsulated: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, &'static str> {
    const BAD: &str = "the message does not open";
    let secret = <XWing as Kem>::PrivateKey::from_bytes(seed).map_err(|_| BAD)?;
    let encapsulated = <XWing as Kem>::EncappedKey::from_bytes(encapsulated).map_err(|_| BAD)?;
    hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        &secret,
        &encapsulated,
        INFO,
        sealed,
        &aad(deployment, from, to, id),
    )
    .map_err(|_| BAD)
}
