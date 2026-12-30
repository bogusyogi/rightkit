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
//! sealed     = suite id (u16 big-endian, 0x0002) | X-Wing encapsulated key (1120) | HPKE ciphertext and tag
//! info       = "rightpass-web/enroll-bundle/2"
//! aad        = suite id | transcript
//! plaintext  = Account Root Key (32) | recovery generation (u64 big-endian) | the public vault header as JSON
//! ```
//!
//! The roster head in the transcript is the head of the roster the approver sends with the bundle, so a bundle opens
//! only against the roster it was sealed for. The header is opaque here: the caller parses and checks it. Nothing in
//! this module holds a key past its call except the `Zeroizing` values it returns.

use zeroize::Zeroizing;

use crate::codec::{sha256, Enc};
use crate::error::{Error, Result};
use crate::hybrid::{self, KemKey, KEM_ENCAPSULATED_LEN, SUITE_HYBRID};
use crate::identity::DeviceKeys;

const TRANSCRIPT_DOMAIN: &str = "rightpass-web/enroll-transcript/1";
const BUNDLE_INFO: &[u8] = b"rightpass-web/enroll-bundle/2";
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

fn bundle_aad(transcript: &[u8; 32]) -> Vec<u8> {
    let mut aad = SUITE_HYBRID.to_be_bytes().to_vec();
    aad.extend_from_slice(transcript);
    aad
}

/// The approver's side: seal `contents` to the new device's X-Wing key, bound to `transcript`.
pub fn seal_bundle(
    recipient_enc_pub: &KemKey,
    transcript: &EnrollTranscript<'_>,
    contents: &BundleContents,
) -> Result<Vec<u8>> {
    let transcript = transcript.hash();
    let mut plain: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(
        KEY_LEN + GENERATION_LEN + contents.header_json.len(),
    ));
    plain.extend_from_slice(contents.root.as_slice());
    plain.extend_from_slice(&contents.generation.to_be_bytes());
    plain.extend_from_slice(&contents.header_json);
    let (encapsulated, sealed) = hybrid::seal(
        recipient_enc_pub,
        BUNDLE_INFO,
        &bundle_aad(&transcript),
        &plain,
    )?;
    let mut out = SUITE_HYBRID.to_be_bytes().to_vec();
    out.extend_from_slice(&encapsulated);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// The new device's side: open `sealed` with this device's secret for `transcript`. Anything that is not exactly the
/// bundle sealed to this device for this transcript, or of another suite, is refused.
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
    let (suite, rest) = sealed.split_at_checked(2).ok_or_else(bad)?;
    if suite != SUITE_HYBRID.to_be_bytes() {
        return Err(bad());
    }
    let (encapsulated, ciphertext) = rest
        .split_at_checked(KEM_ENCAPSULATED_LEN)
        .ok_or_else(bad)?;
    let plain = me
        .open_sealed(
            encapsulated,
            BUNDLE_INFO,
            &bundle_aad(&transcript),
            ciphertext,
        )
        .map_err(|_| bad())?;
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
