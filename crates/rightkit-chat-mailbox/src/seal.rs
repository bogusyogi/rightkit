//! Sealing to the receiver: HPKE (RFC 9180) base mode, X-Wing, HKDF-SHA256, ChaCha20-Poly1305, the construction of
//! `rightkit-vault-sync`. Sender, receiver and message id are the associated data, and the sender signs the sealed
//! bytes, so a message moved to another sender, receiver or id does not open.

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable};
use rightkit_circle_key::encode;

use crate::protocol::{Route, MAX_PADDED_BYTES, MAX_PLAINTEXT_BYTES};

const INFO: &[u8] = b"rightkit-chat-mailbox/seal/1";

fn aad(route: &Route<'_>) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/seal/1",
        &[
            route.mailbox.as_bytes(),
            route.from.as_bytes(),
            route.to.as_bytes(),
            route.id.as_bytes(),
        ],
    )
}

/// The text with its length before it, filled to the next power of two from 256 bytes, so that the sealed size
/// says only about how long it is.
fn pad(text: &[u8]) -> Result<Vec<u8>, &'static str> {
    if text.len() > MAX_PLAINTEXT_BYTES {
        return Err("the message is too long");
    }
    let length = u32::try_from(text.len()).map_err(|_| "the message is too long")?;
    let size = (text.len() + 4)
        .next_power_of_two()
        .clamp(256, MAX_PADDED_BYTES);
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(text);
    out.resize(size, 0);
    Ok(out)
}

fn unpad(padded: Vec<u8>) -> Option<Vec<u8>> {
    let length = u32::from_be_bytes(padded.get(..4)?.try_into().ok()?);
    let end = 4usize.checked_add(usize::try_from(length).ok()?)?;
    padded.get(4..end).map(<[u8]>::to_vec)
}

/// The encapsulated key and the ciphertext.
pub fn seal(
    route: &Route<'_>,
    receiver: &[u8],
    text: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), &'static str> {
    let public = <XWing as Kem>::PublicKey::from_bytes(receiver).map_err(|_| "bad receiver key")?;
    let (encapsulated, sealed) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &public,
        INFO,
        &pad(text)?,
        &aad(route),
    )
    .map_err(|_| "the message could not be sealed")?;
    Ok((encapsulated.to_bytes().to_vec(), sealed))
}

/// Opens what [`seal`] made for the key pair of `seed`.
pub fn open(
    route: &Route<'_>,
    seed: &[u8; 32],
    encapsulated: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, &'static str> {
    const BAD: &str = "the message does not open";
    let secret = <XWing as Kem>::PrivateKey::from_bytes(seed).map_err(|_| BAD)?;
    let encapsulated = <XWing as Kem>::EncappedKey::from_bytes(encapsulated).map_err(|_| BAD)?;
    let padded = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        &secret,
        &encapsulated,
        INFO,
        sealed,
        &aad(route),
    )
    .map_err(|_| BAD)?;
    unpad(padded).ok_or(BAD)
}
