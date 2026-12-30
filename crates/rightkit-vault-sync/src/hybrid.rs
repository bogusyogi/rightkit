//! The one public-key wrap of the sync layer: HPKE (RFC 9180) base mode with X-Wing (X25519 and ML-KEM-768
//! together), HKDF-SHA256 and ChaCha20-Poly1305. Its suite id is [`SUITE_HYBRID`]. Collection keys and enrollment
//! bundles are wrapped with it, so a copy taken today is not opened by a later quantum computer that breaks X25519.
//!
//! The crates are `hpke` and `x-wing`, pinned exactly. `hpke` is the maintained RustCrypto-based RFC 9180
//! implementation that carries X-Wing, so this crate combines no primitives of its own; neither has had an
//! independent audit of the hybrid, which the review before the format freeze has to weigh. The published X-Wing
//! vectors (`xwing_vectors.json`, from the `x-wing` crate) run against both, natively and on `wasm32`.

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

use crate::codec::{hex_decode, hex_encode};
use crate::error::{Error, Result};

/// Suite `0x0002`: HPKE with X-Wing, HKDF-SHA256, ChaCha20-Poly1305. Anything else is refused.
pub const SUITE_HYBRID: u16 = 0x0002;
/// The length of an X-Wing public key.
pub const KEM_PUBLIC_LEN: usize = 1216;
/// The length of an X-Wing encapsulated key.
pub const KEM_ENCAPSULATED_LEN: usize = 1120;

/// A device's public key for receiving wraps. Always a well-formed X-Wing key.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KemKey(Vec<u8>);

impl KemKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<KemKey> {
        <XWing as Kem>::PublicKey::from_bytes(bytes).map_err(|_| Error::BadKey)?;
        Ok(KemKey(bytes.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl core::fmt::Debug for KemKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let start = self.0.get(..8).unwrap_or_default();
        write!(f, "KemKey({}..)", hex_encode(start))
    }
}

impl Serialize for KemKey {
    fn serialize<S: Serializer>(&self, s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&hex_encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for KemKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> core::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        hex_decode(&text)
            .and_then(|bytes| KemKey::from_bytes(&bytes).ok())
            .ok_or_else(|| serde::de::Error::custom("not an X-Wing public key"))
    }
}

fn secret(seed: &[u8; 32]) -> Result<<XWing as Kem>::PrivateKey> {
    <XWing as Kem>::PrivateKey::from_bytes(seed).map_err(|_| Error::BadKey)
}

/// The public key of the X-Wing key pair whose 32-byte secret is `seed`.
pub(crate) fn public_of(seed: &[u8; 32]) -> Result<KemKey> {
    Ok(KemKey(XWing::sk_to_pk(&secret(seed)?).to_bytes().to_vec()))
}

/// Seal to `recipient`: the encapsulated key and the ciphertext.
pub(crate) fn seal(
    recipient: &KemKey,
    info: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(Vec<u8>, Vec<u8>)> {
    let public = <XWing as Kem>::PublicKey::from_bytes(&recipient.0).map_err(|_| Error::BadKey)?;
    let (encapsulated, sealed) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &public,
        info,
        plaintext,
        aad,
    )
    .map_err(|_| Error::BadKey)?;
    Ok((encapsulated.to_bytes().to_vec(), sealed))
}

/// Open what [`seal`] made for the key pair of `seed`.
pub(crate) fn open(
    seed: &[u8; 32],
    encapsulated: &[u8],
    info: &[u8],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let encapsulated =
        <XWing as Kem>::EncappedKey::from_bytes(encapsulated).map_err(|_| Error::BadKey)?;
    hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        &secret(seed)?,
        &encapsulated,
        info,
        sealed,
        aad,
    )
    .map(Zeroizing::new)
    .map_err(|_| Error::BadKey)
}
