//! The sealed enrollment bundle: what an approving device hands a new device so it can join an account, and the
//! transcript both sides hash to bind the bundle to one pairing and one roster head. The web vault
//! (`rightkit-vault-wasm`) and the desktop engine share this one implementation, so a browser and a desktop approve and
//! join one another byte for byte.
//!
//! ```text
//! transcript = SHA-256(Enc("rightpass-web/enroll-transcript/1", str slot, str account, str approver id,
//!              str new device id, str root device id, bytes nonce_new (16), bytes nonce_approver (16),
//!              u64 roster head seq, bytes roster head hash (32)))
//! Enc        = a field is an 8-byte big-endian length then the bytes; a u64 is 8 bytes big-endian; the domain is the
//!              first str (see `codec.rs`)
//! sealed     = ephemeral X25519 public key (32) | nonce (24) | XChaCha20-Poly1305 ciphertext and tag
//! key        = HKDF-SHA256(salt = transcript, ikm = X25519(ephemeral secret, new device enc key),
//!              info = "rightpass-web/enroll-bundle/1 key")
//! aad        = transcript
//! plaintext  = Account Root Key (32) | recovery generation (u64 big-endian) | the public vault header as JSON
//! ```
//!
//! The roster head in the transcript is the head of the roster the approver sends with the bundle, so a bundle opens
//! only against the roster it was sealed for. The header is opaque here: the caller parses and checks it. Nothing in
//! this module holds a key past its call except the `Zeroizing` values it returns.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::codec::{random_array, sha256, Enc};
use crate::error::{Error, Result};
use crate::identity::{agree_ephemeral, ephemeral, DeviceKeys};

const TRANSCRIPT_DOMAIN: &str = "rightpass-web/enroll-transcript/1";
const BUNDLE_INFO: &[u8] = b"rightpass-web/enroll-bundle/1 key";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;
const GENERATION_LEN: usize = 8;

/// What the two devices agreed in the pairing and the roster head the approver signed. Both sides hash it.
#[derive(Debug, Clone, Copy)]
pub struct EnrollTranscript<'a> {
    pub slot: &'a str,
    pub account: &'a str,
    pub approver: &'a str,
    pub new_device: &'a str,
    pub root_device: &'a str,
    pub nonce_new: [u8; 16],
    pub nonce_approver: [u8; 16],
    pub roster_seq: u64,
    pub roster_head: [u8; 32],
}

impl EnrollTranscript<'_> {
    /// The hash that salts the bundle key and is its associated data.
    pub fn hash(&self) -> [u8; 32] {
        let mut e = Enc::new(TRANSCRIPT_DOMAIN);
        e.str(self.slot);
        e.str(self.account);
        e.str(self.approver);
        e.str(self.new_device);
        e.str(self.root_device);
        e.bytes(&self.nonce_new);
        e.bytes(&self.nonce_approver);
        e.u64(self.roster_seq);
        e.bytes(&self.roster_head);
        sha256(&e.finish())
    }
}

/// What a bundle carries: the Account Root Key, the recovery generation and the public vault header as JSON. The root
/// key is zeroed on drop and `Debug` shows no byte of it.
pub struct BundleContents {
    pub root: Zeroizing<[u8; 32]>,
    pub generation: u64,
    pub header_json: Vec<u8>,
}

impl core::fmt::Debug for BundleContents {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "BundleContents(generation {}, header {} bytes, root redacted)",
            self.generation,
            self.header_json.len()
        )
    }
}

fn bundle_key(shared: &[u8; 32], transcript: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>> {
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    Hkdf::<Sha256>::new(Some(transcript.as_slice()), shared.as_slice())
        .expand(BUNDLE_INFO, out.as_mut_slice())
        .map_err(|_| Error::BadKey)?;
    Ok(out)
}

/// The approver's side: seal `contents` to the new device's X25519 key, bound to `transcript`. A low-order recipient
/// key is `BadKey`.
pub fn seal_bundle(
    recipient_enc_pub: &[u8; 32],
    transcript: &EnrollTranscript<'_>,
    contents: &BundleContents,
) -> Result<Vec<u8>> {
    let transcript = transcript.hash();
    let (secret, ephemeral_public) = ephemeral()?;
    let shared = agree_ephemeral(&secret, recipient_enc_pub)?;
    let key = bundle_key(shared.as_bytes(), &transcript)?;
    let mut plain: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(
        KEY_LEN + GENERATION_LEN + contents.header_json.len(),
    ));
    plain.extend_from_slice(contents.root.as_slice());
    plain.extend_from_slice(&contents.generation.to_be_bytes());
    plain.extend_from_slice(&contents.header_json);
    let nonce = random_array::<NONCE_LEN>()?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| Error::BadKey)?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plain.as_slice(),
                aad: transcript.as_slice(),
            },
        )
        .map_err(|_| Error::BadKey)?;
    let mut out = Vec::with_capacity(KEY_LEN + NONCE_LEN + sealed.len());
    out.extend_from_slice(&ephemeral_public);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The new device's side: open `sealed` with this device's X25519 secret for `transcript`. Anything that is not exactly
/// the bundle sealed to this device for this transcript is refused.
pub fn open_bundle(
    me: &DeviceKeys,
    transcript: &EnrollTranscript<'_>,
    sealed: &[u8],
) -> Result<BundleContents> {
    let bad = || Error::Invalid {
        what: "enrollment bundle",
        reason: "it does not open for this device",
    };
    let transcript = transcript.hash();
    let (ephemeral_public, rest) = sealed.split_at_checked(KEY_LEN).ok_or_else(bad)?;
    let (nonce, ciphertext) = rest.split_at_checked(NONCE_LEN).ok_or_else(bad)?;
    let ephemeral_public = <[u8; KEY_LEN]>::try_from(ephemeral_public).map_err(|_| bad())?;
    let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| bad())?;
    let shared = me.agree(&ephemeral_public).map_err(|_| bad())?;
    let key = bundle_key(shared.as_bytes(), &transcript)?;
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| Error::BadKey)?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad: transcript.as_slice(),
                },
            )
            .map_err(|_| bad())?,
    );
    let (root, rest) = plain.split_at_checked(KEY_LEN).ok_or_else(bad)?;
    let (generation, header) = rest.split_at_checked(GENERATION_LEN).ok_or_else(bad)?;
    Ok(BundleContents {
        root: Zeroizing::new(<[u8; KEY_LEN]>::try_from(root).map_err(|_| bad())?),
        generation: u64::from_be_bytes(
            <[u8; GENERATION_LEN]>::try_from(generation).map_err(|_| bad())?,
        ),
        header_json: header.to_vec(),
    })
}
