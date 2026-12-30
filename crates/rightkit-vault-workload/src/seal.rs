//! A secret sealed to the workload's X-Wing key (X25519 and ML-KEM-768 together, contract C5), and the keys the broker
//! derives for itself from the seed of that key.
//!
//! ```text
//! sealed = suite (2 bytes, big-endian: 0x0002) | X-Wing encapsulated key (1120) | ciphertext and tag
//! HPKE (RFC 9180) base mode, X-Wing, HKDF-SHA256, ChaCha20-Poly1305
//! info   = "rightpass-workload/share/2 key"
//! aad    = Enc("rightpass-workload/share/2", str credential id, str share id, str workload device id)
//! ```
//!
//! It is the wrap of the sync layer (`rightkit-vault-sync`, `hybrid.rs`): the same suite id, the same pinned crates and
//! the same 32-byte secret, so the machine's device key opens it. An unknown suite is refused. A copy of a package
//! taken today is not opened by a later quantum computer that breaks X25519 alone. It does not say who sealed it: what
//! binds a blob to the owner is the credential, which carries the blob's SHA-256 and is signed.
//!
//! The local derivations (`derive`) give the broker its vault password and the key that wraps the vault's device key,
//! from the workload's encryption seed. Neither is stored.
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::XWing;
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable};
use rightkit_vault_sync::KemKey;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::text::{random_array, Enc};

const SHARE_DOMAIN: &str = "rightpass-workload/share/2";
const SHARE_INFO: &[u8] = b"rightpass-workload/share/2 key";
/// HPKE with X-Wing, HKDF-SHA256, ChaCha20-Poly1305. Anything else is refused.
pub const SUITE_HYBRID: u16 = 0x0002;
const ENCAPSULATED_LEN: usize = 1120;
const NONCE_LEN: usize = 24;

/// The associated data of one share: it ties the blob to its credential, its slot and its machine.
pub fn share_aad(credential_id: &str, share_id: &str, workload: &str) -> Vec<u8> {
    let mut e = Enc::new(SHARE_DOMAIN);
    e.str(credential_id);
    e.str(share_id);
    e.str(workload);
    e.finish()
}

/// `nonce | ciphertext` under a 32-byte key.
pub fn encrypt(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, &'static str> {
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| "the key is not usable")?;
    let nonce = random_array::<NONCE_LEN>()?;
    let sealed = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
        .map_err(|_| "the data could not be sealed")?;
    let mut out = Vec::with_capacity(NONCE_LEN + sealed.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The inverse of [`encrypt`]. A wrong key, wrong associated data or a changed byte is one refusal.
pub fn decrypt(
    key: &[u8; 32],
    aad: &[u8],
    data: &[u8],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    const BAD: &str = "the sealed data does not open";
    let (nonce, ciphertext) = data.split_at_checked(NONCE_LEN).ok_or(BAD)?;
    let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| BAD)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| BAD)?;
    let plain = cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| BAD)?;
    Ok(Zeroizing::new(plain))
}

/// The owner's side: seals `plain` to the workload's encryption key.
pub fn seal(recipient: &KemKey, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, &'static str> {
    const BAD: &str = "the workload key is not usable";
    let public = <XWing as Kem>::PublicKey::from_bytes(recipient.as_bytes()).map_err(|_| BAD)?;
    let (encapsulated, sealed) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &public,
        SHARE_INFO,
        plain,
        aad,
    )
    .map_err(|_| BAD)?;
    let mut out = SUITE_HYBRID.to_be_bytes().to_vec();
    out.extend_from_slice(&encapsulated.to_bytes());
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The workload's side: opens a sealed blob with its encryption seed.
pub fn open(
    enc_seed: &[u8; 32],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    const BAD: &str = "the sealed data does not open for this machine";
    let (suite, rest) = sealed.split_at_checked(2).ok_or(BAD)?;
    if suite != SUITE_HYBRID.to_be_bytes() {
        return Err(BAD);
    }
    let (encapsulated, rest) = rest.split_at_checked(ENCAPSULATED_LEN).ok_or(BAD)?;
    let secret = <XWing as Kem>::PrivateKey::from_bytes(enc_seed).map_err(|_| BAD)?;
    let encapsulated = <XWing as Kem>::EncappedKey::from_bytes(encapsulated).map_err(|_| BAD)?;
    hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        &secret,
        &encapsulated,
        SHARE_INFO,
        rest,
        aad,
    )
    .map(Zeroizing::new)
    .map_err(|_| BAD)
}

/// 32 bytes derived from the workload's encryption seed for one local purpose (`info` names it).
pub fn derive(seed: &[u8; 32], info: &str) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, seed.as_slice())
        .expand(info.as_bytes(), out.as_mut_slice())
        .map_err(|_| "the local key could not be derived")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_vault_sync::DeviceKeys;

    fn pair() -> ([u8; 32], KemKey) {
        let sign = random_array::<32>().unwrap();
        let seed = random_array::<32>().unwrap();
        let keys = DeviceKeys::from_seeds(&sign, &seed).unwrap();
        (seed, keys.enc_public())
    }

    #[test]
    fn a_share_opens_only_for_its_holder_its_slot_and_its_suite() {
        let (seed, public) = pair();
        let (other_seed, _) = pair();
        let aad = share_aad("wl_a", "sh_1", "dev");
        let sealed = seal(&public, &aad, b"token-value").unwrap();
        assert_eq!(&sealed[..2], &[0x00, 0x02]);
        assert_eq!(
            sealed.len(),
            2 + ENCAPSULATED_LEN + b"token-value".len() + 16
        );
        assert_eq!(
            open(&seed, &aad, &sealed).unwrap().as_slice(),
            b"token-value"
        );
        assert!(open(&other_seed, &aad, &sealed).is_err());
        assert!(open(&seed, &share_aad("wl_a", "sh_2", "dev"), &sealed).is_err());
        for at in [1, 2, 600, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open(&seed, &aad, &changed).is_err(), "byte {at}");
        }
        assert!(open(&seed, &aad, &sealed[..ENCAPSULATED_LEN]).is_err());
    }

    #[test]
    fn local_keys_differ_by_purpose_and_wrap_round_trips() {
        let (seed, _) = pair();
        let a = derive(&seed, "purpose/a").unwrap();
        let b = derive(&seed, "purpose/b").unwrap();
        assert_ne!(a.as_slice(), b.as_slice());
        let wrapped = encrypt(&a, b"aad", b"secret").unwrap();
        assert_eq!(decrypt(&a, b"aad", &wrapped).unwrap().as_slice(), b"secret");
        assert!(decrypt(&b, b"aad", &wrapped).is_err());
    }
}
