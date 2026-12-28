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

/// WebAuthn COSE algorithm identifiers accepted for recovery authenticators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebAuthnAlg {
    /// COSE `-7`: ECDSA w/ SHA-256 on P-256.
    Es256,
    /// COSE `-257`: RSASSA-PKCS1-v1_5 w/ SHA-256.
    Rs256,
}

impl WebAuthnAlg {
    pub const fn from_cose(id: i64) -> Option<Self> {
        match id {
            -7 => Some(Self::Es256),
            -257 => Some(Self::Rs256),
            _ => None,
        }
    }

    pub const fn as_cose(self) -> i64 {
        match self {
            Self::Es256 => -7,
            Self::Rs256 => -257,
        }
    }
}

/// Async strict Ed25519 + WebAuthn SPKI verifier abstraction (`?Send` for Cloudflare Workers `JsFuture`).
#[async_trait(?Send)]
pub trait Ed25519Verifier {
    async fn verify_strict(&self, pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<bool>;

    /// True when `spki` (DER SubjectPublicKeyInfo) is a usable public key for `alg`.
    async fn webauthn_spki_importable(&self, _alg: WebAuthnAlg, _spki: &[u8]) -> Result<bool> {
        Ok(false)
    }

    /// Verify a WebAuthn assertion signature (`sig`: DER ECDSA for ES256 or PKCS#1 v1.5 for RS256)
    /// over `msg` (`authenticatorData || SHA-256(clientDataJSON)`) against DER `spki`.
    async fn verify_webauthn_spki(
        &self,
        _alg: WebAuthnAlg,
        _spki: &[u8],
        _msg: &[u8],
        _sig: &[u8],
    ) -> Result<bool> {
        Ok(false)
    }
}

/// Native pure-Rust verifier backed by `ed25519-dalek` (Ed25519) plus `p256` / `rsa` (WebAuthn SPKI).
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

    #[cfg(not(target_arch = "wasm32"))]
    async fn webauthn_spki_importable(&self, alg: WebAuthnAlg, spki: &[u8]) -> Result<bool> {
        use p256::pkcs8::DecodePublicKey as _;
        Ok(match alg {
            WebAuthnAlg::Es256 => p256::PublicKey::from_public_key_der(spki).is_ok(),
            WebAuthnAlg::Rs256 => rsa::PublicKey::from_public_key_der(spki).is_ok(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn verify_webauthn_spki(
        &self,
        alg: WebAuthnAlg,
        spki: &[u8],
        msg: &[u8],
        sig: &[u8],
    ) -> Result<bool> {
        use p256::ecdsa::signature::Verifier as _;
        use p256::pkcs8::DecodePublicKey as _;
        use sha2::{Digest as _, Sha256};

        match alg {
            WebAuthnAlg::Es256 => {
                let Some(raw) = crate::webauthn::der_to_raw_p256(sig) else {
                    return Ok(false);
                };
                let Ok(ec) = p256::PublicKey::from_public_key_der(spki) else {
                    return Ok(false);
                };
                let vk = p256::ecdsa::VerifyingKey::from(&ec);
                let Ok(parsed_sig) = p256::ecdsa::Signature::from_slice(&raw) else {
                    return Ok(false);
                };
                Ok(vk.verify(msg, &parsed_sig).is_ok())
            }
            WebAuthnAlg::Rs256 => {
                let Ok(key) = rsa::PublicKey::from_public_key_der(spki) else {
                    return Ok(false);
                };
                let digest = Sha256::digest(msg);
                Ok(key
                    .verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &digest, sig)
                    .is_ok())
            }
        }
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod rs256_vector {
    use super::*;
    use crate::service::block_on;

    // Made with OpenSSL and a key that no longer exists; no private half is kept.
    const SPKI: &str = concat!(
        "30820122300d06092a864886f70d01010105000382010f003082010a02820101009c468a086ab95fe06943c0d3f60a97",
        "f4f2d4e2dcdd3f9cfee3a81b174b35d27d7a8da3a374b9e99f2c98f5def3940cb82b3174b987f095306923a9d2df8322",
        "6115c1147e9de52185ea234f4a13a3e1e3e50ca064eea7eb1fb71456ea35c27e32214283a2673f9dc5283cb46bb999ee",
        "73ffb35483d9f07e83f466df33e743bcc36234776bd9e2bca6c2b0f81df66fca0ffaeb78612519ecbd7e25f7ec768b2a",
        "824269658c79af7bdd63514bc7b63e5b9cafde7a851bdbddeee1d13e681fe75f9b9eb443b08b42efa2b220c237662018",
        "33425421ae89b49ab3fafa73300882de1b47e44741f54919b2f5b89eb25eaced9128939c53f9a522cde793b7087582e7",
        "ab0203010001",
    );
    const SIGNATURE: &str = concat!(
        "652161b6e57f064c9f33a36fe0a318cdd63dfdb1b04e504d6d84d61113cef78afb9e8e9696bf62cbf61d029e68de7fd6",
        "caad895a4c09a271681cb44e470134061cfa87e8ea6ab33c87e56d9252a60eaef43d12150c031b5630f85443837f06a7",
        "75331f80de2d324a918df3c25624a405f5df064cc31233602694da2f9f65c3c322b9658244a0d99bb13f2a83fc2ae220",
        "f3983fa6ef757084f6d86f123361f960857e6c06d5dd463e0f5f1c1cc88ace2d347c18530fd45265a9543980f7f93657",
        "ea7aaa0b286a12605cdb8e8a4a5b8d599a4e9ac50a5fc9f76f521cd09e615135cefe80e3414c12b5f2a9d25343cd07d1",
        "12f15b3c0db180b162e01948f64a6227",
    );

    #[test]
    fn an_openssl_signature_verifies_and_a_changed_one_does_not(
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let hex = data_encoding::HEXLOWER;
        let spki = hex.decode(SPKI.as_bytes())?;
        let mut signature = hex.decode(SIGNATURE.as_bytes())?;
        let message = b"rightkit rsa vector";
        let accepts = |message: &[u8], signature: &[u8]| {
            block_on(DalekVerifier.verify_webauthn_spki(
                WebAuthnAlg::Rs256,
                &spki,
                message,
                signature,
            ))
        };
        assert!(block_on(
            DalekVerifier.webauthn_spki_importable(WebAuthnAlg::Rs256, &spki)
        )?);
        assert!(accepts(message, &signature)?);
        assert!(!accepts(b"another message", &signature)?);
        signature.reverse();
        assert!(!accepts(message, &signature)?);
        Ok(())
    }
}
