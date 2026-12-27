//! Deterministic cross-target Known-Answer Test (KAT) vectors for sync wraps, enrollment bundles,
//! and recovery proofs.
//!
//! Pure Rust with zero OS, filesystem, clock, or entropy dependencies: runs identically on native
//! targets and `wasm32-unknown-unknown` via [`verify_all`].

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

use crate::codec::{hex_decode, hex_encode, ZERO_HASH};
use crate::enroll::{open_bundle, EnrollTranscript};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::keydist::{key_id, CollectionMetaEnvelope, KeyWrap};
use crate::recovery::{canonicalize, RecoveryKeys};
use crate::roster::{Action, PairingProof, Roster, RosterEntry};

/// Explicit vector suite version (unfrozen until external cryptographic review).
pub const KAT_SUITE_VERSION: u32 = 1;

pub const ACCOUNT_ID: &str = "acct_00000000000000000000000000000001";
pub const COLLECTION_ID: &str = "col_00000000000000000000000000000001";
pub const COLLECTION_EPOCH: u64 = 1;
pub const COLLECTION_NAME: &str = "Personal";
pub const ROOT_KEY_HEX: &str = "303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f";
pub const COLLECTION_KEY_HEX: &str =
    "505152535455565758595a5b5c5d5e5f606162636465666768696a6b6c6d6e6f";

// ---- Vector 1: Recovery Code & Ed25519 Proof -----------------------------------------------------

pub const RECOVERY_CODE: &str = "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ";
pub const RECOVERY_CODE_CANONICAL: &str = "RPR10123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const RECOVERY_LOOKUP_HEX: &str =
    "abb5db7e0bf31e1ec2f82dcf2e0ce7978df4ac708985140d58ced928e7d911ab";
pub const RECOVERY_VERIFIER_HEX: &str =
    "6994ed71f9d8d3d1fa371a915693f6a0aebb33260067a9f19fe3afd521193bd0";
pub const RECOVERY_CHALLENGE: &str = "ward-kat-recovery-challenge-1";
pub const RECOVERY_PROOF_SIGNATURE_HEX: &str = "e9639d45f138f1d410406b2fbe503548726fbcc8d25437d3722e933e68bb7c042a0313319c399642d8f5f5186011ea53f5e6ded7b28973aa3aa76003b3ba8e08";

// ---- Vector 2: Collection Key Wrap & Encrypted Collection Name -----------------------------------

pub const ISSUER_SIGN_SEED: [u8; 32] = [0x01; 32];
pub const ISSUER_ENC_SEED: [u8; 32] = [0x02; 32];
pub const RECIPIENT_SIGN_SEED: [u8; 32] = [0x03; 32];
pub const RECIPIENT_ENC_SEED: [u8; 32] = [0x04; 32];

pub const ISSUER_DEVICE_ID: &str = "8463c2f42467676db4cca643735250a1";
pub const RECIPIENT_DEVICE_ID: &str = "fea7b818e697765291cc64f742f05fa6";
pub const COLLECTION_KEY_ID: &str = "b882f1d8787a6b30";

pub const WRAP_EPH_PUBLIC_HEX: &str =
    "50a61409b1ddd0325e9b16b700e719e9772c07000b1bd7786e907c653d20495d";
pub const WRAP_NONCE_HEX: &str = "5152535455565758595a5b5c5d5e5f606162636465666768";
pub const WRAP_SEALED_HEX: &str =
    "578077befeab63c3d0842f25b9f3a3aa43820cc2dec9971f6d48b57e081af7d8bf75148185fa00cba05fcee14893d1cf";
pub const META_NONCE_HEX: &str = "6162636465666768696a6b6c6d6e6f707172737475767778";
pub const META_SEALED_HEX: &str = "15ad44bf014b2db5a087ce2593e02c758b5cf99671ea35f2";
pub const WRAP_SIGNATURE_HEX: &str = "6502728c331543c0a1e85629d652d88c41e64501e677aa35a5f77775c086782391a86238ed3f2b288db50144bc5522cdd427646f874cc044ee48bbc8c456e707";

// ---- Vector 3: Enrollment Transcript & Sealed Enrollment Bundle ----------------------------------

pub const ENROLL_SLOT: &str = "slot_kat_01";
pub const ENROLL_NONCE_NEW: [u8; 16] = [0xaa; 16];
pub const ENROLL_NONCE_APPROVER: [u8; 16] = [0xbb; 16];
pub const ENROLL_ROSTER_SEQ: u64 = 2;
pub const ENROLL_ROSTER_HEAD: [u8; 32] = [0xcc; 32];
pub const ENROLL_GENERATION: u64 = 3;
pub const ENROLL_HEADER_JSON: &str =
    r#"{"format":"rightkit-password-vault/2","account":"acct_00000000000000000000000000000001"}"#;
pub const ENROLL_TRANSCRIPT_HASH_HEX: &str =
    "70e0107079dbcb9b153ea4871dd2bc73862c61894a5bb0ae51f26852f8d9f60c";
pub const ENROLL_BUNDLE_HEX: &str = "f5b2d6e60f9477e310c2982daaa6c9136c108a1777c5947e448fa37d681745577172737475767778797a7b7c7d7e7f808182838485868788e8b1ae848c2604184ba67986d305e507a283010dd0d57479abde17008a3f5990996c70de546f0390718ee9c47e4770479d64d1a657f40b811d5e63dea4e95080f0bf3ca8a7325474bfece321546697ea5c6b70987b24bb28231bfd8ae4c4b7625a414819a624049d0b3f1ad1c6660f20ca10068576340453df03ba9df1922fd0566e7d86dbdb01ebf0375b73e6d5c003";

fn fail(reason: &'static str) -> Error {
    Error::Invalid {
        what: "kat",
        reason,
    }
}

fn decode_hex(hex: &str, reason: &'static str) -> Result<Vec<u8>> {
    hex_decode(hex).ok_or_else(|| fail(reason))
}

fn decode_32(hex: &str, reason: &'static str) -> Result<[u8; 32]> {
    decode_hex(hex, reason)?
        .try_into()
        .map_err(|_| fail(reason))
}

/// Verify recovery code canonicalization, lookup id, Ed25519 verifier, and deterministic proof signature.
pub fn verify_recovery_proof() -> Result<()> {
    let canonical = canonicalize(RECOVERY_CODE)?;
    if canonical.as_str() != RECOVERY_CODE_CANONICAL {
        return Err(fail("recovery canonicalization mismatch"));
    }
    let keys = RecoveryKeys::derive(RECOVERY_CODE, ACCOUNT_ID)?;
    if keys.lookup_id() != RECOVERY_LOOKUP_HEX {
        return Err(fail("recovery lookup mismatch"));
    }
    if keys.verifier_hex() != RECOVERY_VERIFIER_HEX {
        return Err(fail("recovery verifier mismatch"));
    }
    let sig_bytes = keys.sign_proof(RECOVERY_CHALLENGE)?;
    if hex_encode(&sig_bytes) != RECOVERY_PROOF_SIGNATURE_HEX {
        return Err(fail("recovery proof signature mismatch"));
    }
    let vk = VerifyingKey::from_bytes(&keys.verifier_bytes()).map_err(|_| Error::BadKey)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| Error::BadSignature)?;
    let mut signed = Vec::from(&b"rightpass-recovery/1 proof\0"[..]);
    signed.extend_from_slice(RECOVERY_CHALLENGE.as_bytes());
    vk.verify(&signed, &sig).map_err(|_| Error::BadSignature)?;
    let mut forged = Vec::from(&b"rightpass-recovery/1 proof\0"[..]);
    forged.extend_from_slice(b"ward-kat-recovery-challenge-2");
    if vk.verify(&forged, &sig).is_ok() {
        return Err(fail("forged recovery proof accepted"));
    }
    Ok(())
}

/// Verify `KeyWrap` X25519 + HKDF-SHA256 + XChaCha20-Poly1305 + Ed25519 signature and collection name AAD.
pub fn verify_key_wrap() -> Result<()> {
    let issuer = DeviceKeys::from_seeds(&ISSUER_SIGN_SEED, &ISSUER_ENC_SEED)?;
    let recipient = DeviceKeys::from_seeds(&RECIPIENT_SIGN_SEED, &RECIPIENT_ENC_SEED)?;
    if issuer.id().as_str() != ISSUER_DEVICE_ID || recipient.id().as_str() != RECIPIENT_DEVICE_ID {
        return Err(fail("device id derivation mismatch"));
    }
    let col_key = decode_32(COLLECTION_KEY_HEX, "collection key hex")?;
    if key_id(&col_key) != COLLECTION_KEY_ID {
        return Err(fail("collection key_id mismatch"));
    }

    let e1 = RosterEntry::bootstrap(ACCOUNT_ID, &issuer);
    let mut roster = Roster::new(ACCOUNT_ID, issuer.id().clone());
    roster.apply(&e1)?;
    let mut e2 = RosterEntry {
        account: ACCOUNT_ID.to_string(),
        seq: 2,
        prev_hash: roster.head_hash(),
        action: Action::Enroll,
        device: recipient.id().clone(),
        sign_key: recipient.sign_public(),
        enc_key: recipient.enc_public(),
        signer: issuer.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: ENROLL_NONCE_NEW,
            nonce_approver: ENROLL_NONCE_APPROVER,
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    e2.sign(&issuer);
    e2.countersign(&recipient);
    roster.apply(&e2)?;

    let wrap = KeyWrap {
        account: ACCOUNT_ID.to_string(),
        collection: COLLECTION_ID.to_string(),
        epoch: COLLECTION_EPOCH,
        key_id: COLLECTION_KEY_ID.to_string(),
        recipient: DeviceId::parse(RECIPIENT_DEVICE_ID)?,
        issuer: DeviceId::parse(ISSUER_DEVICE_ID)?,
        roster_seq: 2,
        eph_key: decode_32(WRAP_EPH_PUBLIC_HEX, "wrap eph key")?,
        nonce: decode_hex(WRAP_NONCE_HEX, "wrap nonce")?,
        sealed: decode_hex(WRAP_SEALED_HEX, "wrap sealed")?,
        meta: Some(CollectionMetaEnvelope {
            nonce: decode_hex(META_NONCE_HEX, "meta nonce")?,
            sealed: decode_hex(META_SEALED_HEX, "meta sealed")?,
        }),
        signature: decode_hex(WRAP_SIGNATURE_HEX, "wrap signature")?,
    };
    let (opened_key, opened_name) = wrap.open_with_name(&recipient, &roster)?;
    if *opened_key != col_key || opened_name.as_deref() != Some(COLLECTION_NAME) {
        return Err(fail("key wrap open mismatch"));
    }

    // Tampered wrap must fail verification.
    let mut tampered = wrap;
    if let Some(first) = tampered.sealed.first_mut() {
        *first ^= 0x01;
    }
    if tampered.open_with_name(&recipient, &roster).is_ok() {
        return Err(fail("tampered key wrap accepted"));
    }
    Ok(())
}

/// Verify `EnrollTranscript::hash` and sealed enrollment bundle opening via `open_bundle`.
pub fn verify_enroll_bundle() -> Result<()> {
    let recipient = DeviceKeys::from_seeds(&RECIPIENT_SIGN_SEED, &RECIPIENT_ENC_SEED)?;
    let root_key = decode_32(ROOT_KEY_HEX, "root key hex")?;
    let transcript = EnrollTranscript {
        slot: ENROLL_SLOT,
        account: ACCOUNT_ID,
        approver: ISSUER_DEVICE_ID,
        new_device: RECIPIENT_DEVICE_ID,
        root_device: ISSUER_DEVICE_ID,
        nonce_new: ENROLL_NONCE_NEW,
        nonce_approver: ENROLL_NONCE_APPROVER,
        roster_seq: ENROLL_ROSTER_SEQ,
        roster_head: ENROLL_ROSTER_HEAD,
    };
    if hex_encode(&transcript.hash()) != ENROLL_TRANSCRIPT_HASH_HEX {
        return Err(fail("enroll transcript hash mismatch"));
    }
    let sealed = decode_hex(ENROLL_BUNDLE_HEX, "enroll bundle hex")?;
    let opened = open_bundle(&recipient, &transcript, &sealed)?;
    if *opened.root != root_key
        || opened.generation != ENROLL_GENERATION
        || opened.header_json.as_slice() != ENROLL_HEADER_JSON.as_bytes()
    {
        return Err(fail("enroll bundle contents mismatch"));
    }
    let wrong_transcript = EnrollTranscript {
        roster_seq: ENROLL_ROSTER_SEQ + 1,
        ..transcript
    };
    if open_bundle(&recipient, &wrong_transcript, &sealed).is_ok() {
        return Err(fail("wrong enroll transcript accepted"));
    }
    Ok(())
}

/// Execute every deterministic KAT vector in this crate. Safe on both native targets and `wasm32`.
pub fn verify_all() -> Result<()> {
    verify_recovery_proof()?;
    verify_key_wrap()?;
    verify_enroll_bundle()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: contract
    #[test]
    fn all_sync_kat_vectors_verify_deterministically() -> Result<()> {
        verify_all()
    }
}
