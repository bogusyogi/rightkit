//! A secret sealed to the workload's X25519 key, and the keys the broker derives for itself from that same key.
//!
//! ```text
//! sealed = ephemeral X25519 public key (32) | nonce (24) | XChaCha20-Poly1305 ciphertext and tag
//! key    = HKDF-SHA256(salt = SHA-256(aad), ikm = X25519(ephemeral secret, workload enc key),
//!                      info = "rightpass-workload/share/1 key")
//! aad    = Enc("rightpass-workload/share/1", str credential id, str share id, str workload device id)
//! ```
//!
//! The ephemeral key makes the sealed blob unreadable to everyone but the holder of the workload's encryption seed, and
//! gives the sender no key it could be made to disclose later. It does not say who sealed it: anyone who knows the public
//! key can make a blob that opens. What binds a blob to the owner is the credential, which carries the blob's SHA-256 and is
//! signed.
//!
//! The local derivations (`derive`) give the broker its vault password and the key that wraps the vault's Secret Key, from the
//! workload's encryption seed. Neither is stored.
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::text::{random_array, sha256, Enc};

const SHARE_DOMAIN: &str = "rightpass-workload/share/1";
const SHARE_INFO: &[u8] = b"rightpass-workload/share/1 key";
const NONCE_LEN: usize = 24;

/// Whether an encryption key can take part in a key agreement: a low-order point gives an all-zero shared secret for any
/// private key, and [`seal`] refuses it. Asked before a workload is enrolled, so the sealing that follows cannot fail for
/// this reason.
pub fn usable_enc_key(key: &[u8; 32]) -> bool {
    StaticSecret::from([1u8; 32])
        .diffie_hellman(&PublicKey::from(*key))
        .was_contributory()
}

/// The associated data of one share: it ties the blob to its credential, its slot and its machine.
pub fn share_aad(credential_id: &str, share_id: &str, workload: &str) -> Vec<u8> {
    let mut e = Enc::new(SHARE_DOMAIN);
    e.str(credential_id);
    e.str(share_id);
    e.str(workload);
    e.finish()
}

fn share_key(shared: &[u8; 32], aad: &[u8]) -> Result<Zeroizing<[u8; 32]>, &'static str> {
    let salt = sha256(aad);
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(salt.as_slice()), shared.as_slice())
        .expand(SHARE_INFO, out.as_mut_slice())
        .map_err(|_| "the share key could not be derived")?;
    Ok(out)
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
pub fn seal(recipient: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, &'static str> {
    let seed = Zeroizing::new(random_array::<32>()?);
    let ephemeral = StaticSecret::from(*seed);
    let ephemeral_public = PublicKey::from(&ephemeral).to_bytes();
    let shared = ephemeral.diffie_hellman(&PublicKey::from(*recipient));
    if !shared.was_contributory() {
        return Err("the workload key is not usable");
    }
    let key = share_key(shared.as_bytes(), aad)?;
    let body = encrypt(&key, aad, plain)?;
    let mut out = Vec::with_capacity(32 + body.len());
    out.extend_from_slice(&ephemeral_public);
    out.extend_from_slice(&body);
    Ok(out)
}

/// The workload's side: opens a sealed blob with its encryption seed.
pub fn open(
    enc_seed: &[u8; 32],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    const BAD: &str = "the sealed data does not open for this machine";
    let (ephemeral, rest) = sealed.split_at_checked(32).ok_or(BAD)?;
    let ephemeral = <[u8; 32]>::try_from(ephemeral).map_err(|_| BAD)?;
    let secret = StaticSecret::from(*enc_seed);
    let shared = secret.diffie_hellman(&PublicKey::from(ephemeral));
    if !shared.was_contributory() {
        return Err(BAD);
    }
    let key = share_key(shared.as_bytes(), aad)?;
    decrypt(&key, aad, rest).map_err(|_| BAD)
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

    fn pair() -> ([u8; 32], [u8; 32]) {
        let seed = random_array::<32>().unwrap();
        let public = PublicKey::from(&StaticSecret::from(seed)).to_bytes();
        (seed, public)
    }

    #[test]
    fn a_share_opens_only_for_its_holder_and_its_slot() {
        let (seed, public) = pair();
        let (other_seed, _) = pair();
        let aad = share_aad("wl_a", "sh_1", "dev");
        let sealed = seal(&public, &aad, b"token-value").unwrap();
        assert_eq!(
            open(&seed, &aad, &sealed).unwrap().as_slice(),
            b"token-value"
        );
        assert!(open(&other_seed, &aad, &sealed).is_err());
        assert!(open(&seed, &share_aad("wl_a", "sh_2", "dev"), &sealed).is_err());
        let mut changed = sealed.clone();
        if let Some(last) = changed.last_mut() {
            *last ^= 1;
        }
        assert!(open(&seed, &aad, &changed).is_err());
    }

    #[test]
    fn a_low_order_key_is_refused() {
        assert!(!usable_enc_key(&[0u8; 32]));
        let (_, public) = pair();
        assert!(usable_enc_key(&public));
        assert!(seal(&[0u8; 32], b"aad", b"x").is_err());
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
