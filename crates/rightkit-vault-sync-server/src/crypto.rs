//! Strict Ed25519 verification trait, canonical input pre-checks, native `ed25519-dalek`
//! implementation, and shared parity test vectors for native + Cloudflare WebCrypto.

use async_trait::async_trait;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::error::Result;

/// Curve25519 field prime `p = 2^255 - 19` in little-endian encoding.
const FIELD_PRIME_P: [u8; 32] = [
    0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

/// Ed25519 subgroup order `L = 2^252 + 27742317777372353535851937790883648493` in little-endian.
const GROUP_ORDER_L: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

fn lt_le_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    for (av, bv) in a.iter().rev().zip(b.iter().rev()) {
        if av != bv {
            return av < bv;
        }
    }
    false
}

/// True iff the 255-bit little-endian y-coordinate (with sign bit cleared) is strictly less than `p`.
fn is_canonical_y(point: &[u8; 32]) -> bool {
    let mut y = *point;
    if let Some(last) = y.last_mut() {
        *last &= 0x7f;
    }
    lt_le_32(&y, &FIELD_PRIME_P)
}

/// True iff the 256-bit little-endian scalar `S` is strictly less than `L`.
fn is_canonical_s(s: &[u8; 32]) -> bool {
    lt_le_32(s, &GROUP_ORDER_L)
}

/// Strict canonical public-key pre-check shared between native `ed25519-dalek` and Cloudflare WebCrypto.
///
/// Rejects non-canonical public-key encodings (`y >= p`), off-curve points, and all small-order
/// torsion keys. Note that this is intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215
/// `VerifyingKey::from_bytes`, which reduces `y mod p`. Device enrolment (`POST /v2/sync/roster`)
/// must also apply this check so no device can enrol with a key that cannot pass push verification.
pub fn check_strict_ed25519_pubkey(pub_key: &[u8; 32]) -> bool {
    if !is_canonical_y(pub_key) {
        return false;
    }
    let Ok(vk) = VerifyingKey::from_bytes(pub_key) else {
        return false;
    };
    !vk.is_weak()
}

/// Strict canonical pre-check shared between native `ed25519-dalek` and Cloudflare WebCrypto.
///
/// Rejects:
/// - non-canonical public key encodings (`y >= p`), off-curve points, and all small-order torsion keys
/// - non-canonical signature `R` encodings (`y >= p`), off-curve `R`, and small-order `R` points
/// - non-canonical signature scalars (`S >= L`)
///
/// Running this pure-Rust check before both `DalekVerifier` and `WebCryptoEd25519Verifier` ensures
/// native and Workers enforce identical canonical RFC 8032 + non-small-order acceptance rules.
pub fn check_strict_ed25519_inputs(pub_key: &[u8; 32], sig: &[u8; 64]) -> bool {
    if !check_strict_ed25519_pubkey(pub_key) {
        return false;
    }

    let Some((r_slice, s_slice)) = sig.split_at_checked(32) else {
        return false;
    };
    let Ok(r_bytes): core::result::Result<[u8; 32], _> = r_slice.try_into() else {
        return false;
    };
    let Ok(s_bytes): core::result::Result<[u8; 32], _> = s_slice.try_into() else {
        return false;
    };

    if !check_strict_ed25519_pubkey(&r_bytes) {
        return false;
    }

    is_canonical_s(&s_bytes)
}

/// Async strict Ed25519 verifier abstraction (`?Send` for Cloudflare Workers `JsFuture`).
#[async_trait(?Send)]
pub trait Ed25519Verifier {
    async fn verify_strict(&self, pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<bool>;
}

/// Native pure-Rust strict Ed25519 verifier backed by `ed25519-dalek::VerifyingKey::verify_strict`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DalekVerifier;

#[async_trait(?Send)]
impl Ed25519Verifier for DalekVerifier {
    async fn verify_strict(&self, pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<bool> {
        if !check_strict_ed25519_inputs(pub_key, sig) {
            return Ok(false);
        }
        let Ok(vk) = VerifyingKey::from_bytes(pub_key) else {
            return Ok(false);
        };
        Ok(vk.verify_strict(msg, &Signature::from_bytes(sig)).is_ok())
    }
}

/// One strict-Ed25519 parity test vector shared between native tests and the Workers WebCrypto self-test.
#[derive(Clone, Debug)]
pub struct Ed25519StrictVector {
    pub name: &'static str,
    pub pub_key: [u8; 32],
    pub message: Vec<u8>,
    pub signature: [u8; 64],
    pub expected_valid: bool,
    pub expected_precheck: bool,
}

fn join_r_s(r: &[u8; 32], s: &[u8; 32]) -> [u8; 64] {
    let mut out = [0u8; 64];
    let (left, right) = out.split_at_mut(32);
    left.copy_from_slice(r);
    right.copy_from_slice(s);
    out
}

fn add_le_32(a: &[u8; 32], b: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut carry = 0u16;
    for ((o, &av), &bv) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
        let sum = u16::from(av) + u16::from(bv) + carry;
        *o = (sum & 0xff) as u8;
        carry = sum >> 8;
    }
    out
}

/// Shared strict Ed25519 parity vectors covering valid signatures, corrupted signatures/messages,
/// small-order public keys and `R` points, non-canonical `y >= p`, and non-canonical `S >= L`.
pub fn ed25519_strict_vectors() -> Vec<Ed25519StrictVector> {
    let sk = SigningKey::from_bytes(&[0x42u8; 32]);
    let valid_pk = sk.verifying_key().to_bytes();
    let msg = b"rightkit-sync-v2/1 ed25519 strict parity".to_vec();
    let valid_sig = sk.sign(&msg).to_bytes();

    let (r_slice, s_slice) = valid_sig.split_at(32);
    let mut valid_r = [0u8; 32];
    let mut valid_s = [0u8; 32];
    valid_r.copy_from_slice(r_slice);
    valid_s.copy_from_slice(s_slice);

    // Flip 1 bit in S while keeping S < L so the pre-check passes and cryptographic verification fails.
    let mut flipped_s = valid_s;
    if let Some(first) = flipped_s.first_mut() {
        *first ^= 0x01;
    }
    if !is_canonical_s(&flipped_s) {
        if let Some(first) = flipped_s.first_mut() {
            *first = first.wrapping_sub(2);
        }
    }
    let flipped_sig = join_r_s(&valid_r, &flipped_s);

    // Small-order torsion points on Ed25519:
    let mut pk_identity = [0u8; 32];
    if let Some(first) = pk_identity.first_mut() {
        *first = 1;
    }
    let pk_order2: [u8; 32] = [
        0xec, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    let pk_zero = [0u8; 32];
    let pk_order8: [u8; 32] = [
        0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67,
        0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac,
        0x03, 0x7a,
    ];

    // Non-canonical y >= p encodings: y = p and y = p + 3 (reduces mod p to on-curve non-weak y = 3).
    let pk_y_eq_p = FIELD_PRIME_P;
    let mut pk_y_p_plus_3 = FIELD_PRIME_P;
    if let Some(first) = pk_y_p_plus_3.first_mut() {
        *first = 0xf0;
    }

    // Non-canonical S >= L: S = L and S = valid_S + L.
    let sig_s_eq_l = join_r_s(&valid_r, &GROUP_ORDER_L);
    let sig_s_plus_l = join_r_s(&valid_r, &add_le_32(&valid_s, &GROUP_ORDER_L));

    // Small-order R and non-canonical R.
    let sig_r_identity = join_r_s(&pk_identity, &valid_s);
    let sig_r_zero = join_r_s(&pk_zero, &valid_s);
    let sig_r_non_canonical = join_r_s(&pk_y_eq_p, &valid_s);

    vec![
        Ed25519StrictVector {
            name: "valid_signature",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: true,
            expected_precheck: true,
        },
        Ed25519StrictVector {
            name: "bit_flipped_signature",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: flipped_sig,
            expected_valid: false,
            expected_precheck: true,
        },
        Ed25519StrictVector {
            name: "wrong_message",
            pub_key: valid_pk,
            message: b"tampered-message".to_vec(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: true,
        },
        Ed25519StrictVector {
            name: "small_order_pk_identity",
            pub_key: pk_identity,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "small_order_pk_order2",
            pub_key: pk_order2,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "small_order_pk_zero",
            pub_key: pk_zero,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "small_order_pk_order8",
            pub_key: pk_order8,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "non_canonical_pk_y_eq_p",
            pub_key: pk_y_eq_p,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "non_canonical_pk_y_p_plus_3",
            pub_key: pk_y_p_plus_3,
            message: msg.clone(),
            signature: valid_sig,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "non_canonical_s_eq_l",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: sig_s_eq_l,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "non_canonical_s_plus_l",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: sig_s_plus_l,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "small_order_r_identity",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: sig_r_identity,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "small_order_r_zero",
            pub_key: valid_pk,
            message: msg.clone(),
            signature: sig_r_zero,
            expected_valid: false,
            expected_precheck: false,
        },
        Ed25519StrictVector {
            name: "non_canonical_r_y_eq_p",
            pub_key: valid_pk,
            message: msg,
            signature: sig_r_non_canonical,
            expected_valid: false,
            expected_precheck: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::block_on;

    #[test]
    fn strict_vectors_match_precheck_and_dalek_verifier(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let verifier = DalekVerifier;
        let vectors = ed25519_strict_vectors();
        assert_eq!(vectors.len(), 14);
        for v in vectors {
            if v.name == "non_canonical_pk_y_p_plus_3" {
                // Confirm y = p + 3 is on-curve and non-weak under ZIP-215 (ed25519-dalek 3.0.0),
                // proving check_strict_ed25519_pubkey enforces canonical y < p beyond ZIP-215.
                let zip215_vk = VerifyingKey::from_bytes(&v.pub_key)?;
                assert!(!zip215_vk.is_weak());
                assert!(!check_strict_ed25519_pubkey(&v.pub_key));
            }
            let pre = check_strict_ed25519_inputs(&v.pub_key, &v.signature);
            assert_eq!(pre, v.expected_precheck, "precheck mismatch for {}", v.name);
            let actual = block_on(verifier.verify_strict(&v.pub_key, &v.message, &v.signature))?;
            assert_eq!(
                actual, v.expected_valid,
                "dalek verify_strict mismatch for {}",
                v.name
            );
        }
        Ok(())
    }
}
