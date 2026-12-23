//! The byte layouts and derivations both sides of a pairing must compute identically.

use rightkit_crypto::{hex_encode, hmac_sha256, sha256};

use crate::device::DeviceRef;
use crate::wire::Enc;

pub const PAIRING_CODE_DIGITS: usize = 8;
pub const ROLE_HOST: &str = "host";
pub const ROLE_JOINER: &str = "joiner";

// v2: the host TLS pin, link port and the joiner's platform are part of both layouts.
const COMMIT_DOMAIN: &str = "pulse-link/pair-commit/v2";
const TRANSCRIPT_DOMAIN: &str = "pulse-link/pair-transcript/v2";
const SAS_DOMAIN: &str = "pulse-link/pair-code/v1";
const CONFIRM_DOMAIN: &str = "pulse-link/pair-confirm/v1";
const JOIN_VERIFIER_DOMAIN: &str = "pulse-link/join-verifier/v1";
const JOIN_PROOF_DOMAIN: &str = "pulse-link/join-proof/v1";
const FINGERPRINT_DOMAIN: &str = "pulse-link/key-fingerprint/v1";
const DEVICE_ID_DOMAIN: &[u8] = b"pulse-link/device-id/v1";

/// `dev_` plus the first 32 hex characters of SHA-256 over the public key. The id is derived
/// from the key, so a peer cannot claim an id it does not hold the key for, and every message
/// carrying an id is checked against the key it arrives with.
pub fn device_id_for_key(public_key: &[u8]) -> String {
    let mut input = DEVICE_ID_DOMAIN.to_vec();
    input.extend_from_slice(public_key);
    let digest = sha256(&input);
    format!("dev_{}", hex_encode(&digest[..16]))
}

/// Grouped hex fingerprint of an identity public key (`a1b2 c3d4 ...`, 96 bits) for the
/// owner to compare across two screens.
pub fn key_fingerprint(public_key: &[u8; 32]) -> String {
    let digest = sha256(&Enc::new(FINGERPRINT_DOMAIN).bytes(public_key).finish());
    let full = hex_encode(&digest[..12]);
    full.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Everything both sides agree on before the nonces.
pub struct Parties {
    pub pairing_id: [u8; 16],
    pub host: DeviceRef,
    pub host_key: [u8; 32],
    pub host_tls_pin: [u8; 32],
    pub host_link_port: u16,
    pub joiner: DeviceRef,
    pub joiner_key: [u8; 32],
    pub joiner_platform: &'static str,
}

impl Parties {
    pub fn commitment(&self, joiner_nonce: &[u8; 32]) -> [u8; 32] {
        sha256(
            &Enc::new(COMMIT_DOMAIN)
                .bytes(&self.pairing_id)
                .device(&self.host)
                .bytes(&self.host_key)
                .bytes(&self.host_tls_pin)
                .u64(u64::from(self.host_link_port))
                .device(&self.joiner)
                .bytes(&self.joiner_key)
                .str(self.joiner_platform)
                .bytes(joiner_nonce)
                .finish(),
        )
    }

    pub fn transcript_hash(&self, host_nonce: &[u8; 32], joiner_nonce: &[u8; 32]) -> [u8; 32] {
        sha256(
            &Enc::new(TRANSCRIPT_DOMAIN)
                .bytes(&self.pairing_id)
                .device(&self.host)
                .bytes(&self.host_key)
                .bytes(&self.host_tls_pin)
                .u64(u64::from(self.host_link_port))
                .device(&self.joiner)
                .bytes(&self.joiner_key)
                .str(self.joiner_platform)
                .bytes(host_nonce)
                .bytes(joiner_nonce)
                .finish(),
        )
    }
}

/// The eight-digit code for a transcript. Taking 64 bits modulo 10^8 leaves a bias far below
/// anything an attacker could use.
pub fn code_for(transcript_hash: &[u8; 32]) -> String {
    let digest = sha256(&Enc::new(SAS_DOMAIN).bytes(transcript_hash).finish());
    let mut word = [0u8; 8];
    word.copy_from_slice(&digest[..8]);
    let modulus = 10u64.pow(PAIRING_CODE_DIGITS as u32);
    format!(
        "{:0width$}",
        u64::from_be_bytes(word) % modulus,
        width = PAIRING_CODE_DIGITS
    )
}

/// What each side signs to confirm the transcript in its role.
pub fn confirm_input(role: &str, transcript_hash: &[u8; 32]) -> Vec<u8> {
    Enc::new(CONFIRM_DOMAIN)
        .str(role)
        .bytes(transcript_hash)
        .finish()
}

/// What a host keeps of a join token's secret: SHA-256 over a domain and the secret. The secret
/// itself is never stored on the host.
pub fn join_verifier(secret: &[u8; 32]) -> [u8; 32] {
    sha256(&Enc::new(JOIN_VERIFIER_DOMAIN).bytes(secret).finish())
}

/// The join-token proof: HMAC-SHA256 keyed by [`join_verifier`] over the confirmed transcript
/// hash.
pub fn join_proof(verifier: &[u8; 32], transcript_hash: &[u8; 32]) -> [u8; 32] {
    hmac_sha256(
        verifier,
        &Enc::new(JOIN_PROOF_DOMAIN).bytes(transcript_hash).finish(),
    )
}
