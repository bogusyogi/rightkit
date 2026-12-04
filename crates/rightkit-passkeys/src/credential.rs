use core::fmt;

use base64ct::{Base64UrlUnpadded, Encoding};
use p256::ecdsa::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::cbor;
use crate::error::PasskeyError;

/// Version of the stored record this build writes and reads.
pub const RECORD_VERSION: u32 = 1;
/// COSE algorithm identifier for ECDSA with SHA-256 on P-256.
pub const ALG_ES256: i64 = -7;
/// Shortest and longest credential ID this core accepts (CTAP2 allows up to 1023; WebAuthn recommends at
/// least 16 random bytes). New credentials get [`GENERATED_ID_LEN`].
pub const MIN_CREDENTIAL_ID_LEN: usize = 16;
pub const MAX_CREDENTIAL_ID_LEN: usize = 64;
pub const GENERATED_ID_LEN: usize = 32;
/// WebAuthn user handle limit: 1 to 64 bytes.
pub const MAX_USER_HANDLE_LEN: usize = 64;
const MAX_TEXT_LEN: usize = 1024;

/// SPKI prefix for an uncompressed P-256 public key (`id-ecPublicKey`, `prime256v1`, BIT STRING of 65
/// bytes): the DER a relying party expects from `getPublicKey()`.
const SPKI_P256_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// How the signature counter behaves.
///
/// * `Zero`: the counter is always 0. Used for credentials that can be backed up or synced
///   (`backup_eligible`): two devices cannot keep one counter consistent, and a counter that goes
///   backwards looks like a cloned authenticator to the relying party. WebAuthn lets a relying party
///   ignore the counter when it is 0 for a multi-device credential.
/// * `Increment`: device-bound credentials add one per assertion and the caller persists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CounterPolicy {
    Zero,
    Increment,
}

/// One passkey: everything the vault item stores. The private key is ES256 (P-256), kept as zeroizing
/// bytes and never exposed by an accessor; it leaves only through [`PasskeyCredential::to_json_bytes`]
/// (the encrypted vault item, or a reviewed encrypted export).
#[derive(Clone)]
pub struct PasskeyCredential {
    pub(crate) credential_id: Vec<u8>,
    pub(crate) rp_id: String,
    pub(crate) user_handle: Vec<u8>,
    pub(crate) user_name: String,
    pub(crate) user_display_name: String,
    pub(crate) private_key: Zeroizing<[u8; 32]>,
    pub(crate) sign_count: u32,
    pub(crate) counter_policy: CounterPolicy,
    pub(crate) created_at: u64,
    pub(crate) discoverable: bool,
    pub(crate) backup_eligible: bool,
    pub(crate) backup_state: bool,
    pub(crate) extra: Map<String, Value>,
}

impl fmt::Debug for PasskeyCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasskeyCredential")
            .field("rp_id", &self.rp_id)
            .field("credential_id_len", &self.credential_id.len())
            .field("sign_count", &self.sign_count)
            .field("counter_policy", &self.counter_policy)
            .field("discoverable", &self.discoverable)
            .field("backup_eligible", &self.backup_eligible)
            .field("backup_state", &self.backup_state)
            .field("private_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl PasskeyCredential {
    pub fn credential_id(&self) -> &[u8] {
        &self.credential_id
    }
    /// The canonical (lower-case ASCII, punycode) relying-party ID.
    pub fn rp_id(&self) -> &str {
        &self.rp_id
    }
    pub fn user_handle(&self) -> &[u8] {
        &self.user_handle
    }
    pub fn user_name(&self) -> &str {
        &self.user_name
    }
    pub fn user_display_name(&self) -> &str {
        &self.user_display_name
    }
    pub fn sign_count(&self) -> u32 {
        self.sign_count
    }
    pub fn counter_policy(&self) -> CounterPolicy {
        self.counter_policy
    }
    /// Unix seconds.
    pub fn created_at(&self) -> u64 {
        self.created_at
    }
    pub fn discoverable(&self) -> bool {
        self.discoverable
    }
    /// BE: the credential may be backed up or synced. Fixed for the life of the credential.
    pub fn backup_eligible(&self) -> bool {
        self.backup_eligible
    }
    /// BS: the credential is backed up now.
    pub fn backup_state(&self) -> bool {
        self.backup_state
    }
    /// Fields of the stored record this build does not know, kept so a newer build's data survives a
    /// round trip.
    pub fn extra(&self) -> &Map<String, Value> {
        &self.extra
    }

    /// Updates BS. A credential that is not backup eligible can never be backed up.
    pub fn set_backup_state(&mut self, backed_up: bool) -> Result<(), PasskeyError> {
        if backed_up && !self.backup_eligible {
            return Err(PasskeyError::InvalidRecord("backup_state"));
        }
        self.backup_state = backed_up;
        Ok(())
    }

    pub(crate) fn signing_key(&self) -> Result<SigningKey, PasskeyError> {
        SigningKey::from_slice(self.private_key.as_slice()).map_err(|_| PasskeyError::Crypto)
    }

    fn public_xy(&self) -> Result<([u8; 32], [u8; 32]), PasskeyError> {
        let key = self.signing_key()?;
        let point = key.verifying_key().to_sec1_point(false);
        let bytes = point.as_bytes();
        // Uncompressed SEC1: 0x04 || x || y.
        if bytes.len() != 65 || bytes.first() != Some(&0x04) {
            return Err(PasskeyError::Crypto);
        }
        let x = bytes.get(1..33).ok_or(PasskeyError::Crypto)?;
        let y = bytes.get(33..65).ok_or(PasskeyError::Crypto)?;
        Ok((
            <[u8; 32]>::try_from(x).map_err(|_| PasskeyError::Crypto)?,
            <[u8; 32]>::try_from(y).map_err(|_| PasskeyError::Crypto)?,
        ))
    }

    /// The public key as a COSE_Key (EC2, ES256), canonical CBOR, 77 bytes.
    pub fn public_key_cose(&self) -> Result<Vec<u8>, PasskeyError> {
        let (x, y) = self.public_xy()?;
        Ok(cbor::cose_es256_public_key(&x, &y))
    }

    /// The public key as DER SubjectPublicKeyInfo (what `getPublicKey()` returns), 91 bytes.
    pub fn public_key_spki(&self) -> Result<Vec<u8>, PasskeyError> {
        let (x, y) = self.public_xy()?;
        let mut out = Vec::with_capacity(91);
        out.extend_from_slice(&SPKI_P256_PREFIX);
        out.push(0x04);
        out.extend_from_slice(&x);
        out.extend_from_slice(&y);
        Ok(out)
    }

    /// The counter value the next assertion reports. Does not change the credential.
    pub(crate) fn next_counter(&self) -> Result<u32, PasskeyError> {
        match self.counter_policy {
            CounterPolicy::Zero => Ok(0),
            CounterPolicy::Increment => self
                .sign_count
                .checked_add(1)
                .ok_or(PasskeyError::CounterExhausted),
        }
    }

    pub(crate) fn commit_counter(&mut self, value: u32) {
        self.sign_count = value;
    }

    /// The invariants every credential must hold, on creation and on load.
    pub(crate) fn validate(&self) -> Result<(), PasskeyError> {
        if !(MIN_CREDENTIAL_ID_LEN..=MAX_CREDENTIAL_ID_LEN).contains(&self.credential_id.len()) {
            return Err(PasskeyError::InvalidRecord("credential_id"));
        }
        if self.user_handle.is_empty() || self.user_handle.len() > MAX_USER_HANDLE_LEN {
            return Err(PasskeyError::InvalidRecord("user_handle"));
        }
        let rp_shape_ok = !self.rp_id.is_empty()
            && self.rp_id.len() <= 253
            && self.rp_id.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_')
            });
        if !rp_shape_ok {
            return Err(PasskeyError::InvalidRecord("rp_id"));
        }
        if self.user_name.len() > MAX_TEXT_LEN || self.user_display_name.len() > MAX_TEXT_LEN {
            return Err(PasskeyError::InvalidRecord("user_name"));
        }
        // BS only with BE (WebAuthn: a credential that cannot be backed up is never backed up).
        if self.backup_state && !self.backup_eligible {
            return Err(PasskeyError::InvalidRecord("backup_state"));
        }
        match self.counter_policy {
            // A synced credential reporting a counter would desynchronise across devices.
            CounterPolicy::Increment if self.backup_eligible => {
                return Err(PasskeyError::InvalidRecord("sign_count_policy"));
            }
            // Reporting 0 after a non-zero counter would look like a clone.
            CounterPolicy::Zero if self.sign_count != 0 => {
                return Err(PasskeyError::InvalidRecord("sign_count"));
            }
            _ => {}
        }
        self.signing_key()
            .map(|_| ())
            .map_err(|_| PasskeyError::InvalidRecord("private_key"))
    }

    /// The versioned JSON record for the vault item. The result holds the private key and zeroizes on
    /// drop; the caller encrypts it into the item and must not log it.
    pub fn to_json_bytes(&self) -> Result<Zeroizing<Vec<u8>>, PasskeyError> {
        let wire = Wire {
            v: RECORD_VERSION,
            credential_id: Base64UrlUnpadded::encode_string(&self.credential_id),
            rp_id: self.rp_id.clone(),
            user_handle: Base64UrlUnpadded::encode_string(&self.user_handle),
            user_name: self.user_name.clone(),
            user_display_name: self.user_display_name.clone(),
            algorithm: ALG_ES256,
            private_key: Base64UrlUnpadded::encode_string(self.private_key.as_slice()),
            sign_count: self.sign_count,
            sign_count_policy: self.counter_policy,
            created_at: self.created_at,
            discoverable: self.discoverable,
            backup_eligible: self.backup_eligible,
            backup_state: self.backup_state,
            extra: self.extra.clone(),
        };
        serde_json::to_vec(&wire)
            .map(Zeroizing::new)
            .map_err(|_| PasskeyError::InvalidRecord("json"))
    }

    /// Reads a record written by [`PasskeyCredential::to_json_bytes`]. A newer version is refused, not
    /// guessed at; unknown fields of this version are kept in [`PasskeyCredential::extra`]. Every
    /// invariant is checked, including that the private key is a valid P-256 scalar.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, PasskeyError> {
        #[derive(Deserialize)]
        struct Peek {
            v: u32,
        }
        let peek: Peek =
            serde_json::from_slice(bytes).map_err(|_| PasskeyError::InvalidRecord("json"))?;
        if peek.v != RECORD_VERSION {
            return Err(PasskeyError::UnsupportedVersion(peek.v));
        }
        let mut wire: Wire =
            serde_json::from_slice(bytes).map_err(|_| PasskeyError::InvalidRecord("json"))?;
        if wire.algorithm != ALG_ES256 {
            return Err(PasskeyError::UnsupportedAlgorithm);
        }
        let credential_id = decode(&wire.credential_id, "credential_id")?;
        let user_handle = decode(&wire.user_handle, "user_handle")?;
        let key_bytes = Zeroizing::new(decode(&wire.private_key, "private_key")?);
        if key_bytes.len() != 32 {
            return Err(PasskeyError::InvalidRecord("private_key"));
        }
        let mut private_key = Zeroizing::new([0u8; 32]);
        for (slot, byte) in private_key.iter_mut().zip(key_bytes.iter()) {
            *slot = *byte;
        }
        let credential = PasskeyCredential {
            credential_id,
            rp_id: std::mem::take(&mut wire.rp_id),
            user_handle,
            user_name: std::mem::take(&mut wire.user_name),
            user_display_name: std::mem::take(&mut wire.user_display_name),
            private_key,
            sign_count: wire.sign_count,
            counter_policy: wire.sign_count_policy,
            created_at: wire.created_at,
            discoverable: wire.discoverable,
            backup_eligible: wire.backup_eligible,
            backup_state: wire.backup_state,
            extra: std::mem::take(&mut wire.extra),
        };
        credential.validate()?;
        Ok(credential)
    }
}

fn decode(text: &str, field: &'static str) -> Result<Vec<u8>, PasskeyError> {
    Base64UrlUnpadded::decode_vec(text).map_err(|_| PasskeyError::InvalidRecord(field))
}

/// The record as written. Binary fields are base64url without padding (strict: non-canonical encodings
/// are refused on read).
#[derive(Serialize, Deserialize)]
struct Wire {
    v: u32,
    credential_id: String,
    rp_id: String,
    user_handle: String,
    user_name: String,
    user_display_name: String,
    algorithm: i64,
    private_key: String,
    sign_count: u32,
    sign_count_policy: CounterPolicy,
    created_at: u64,
    discoverable: bool,
    backup_eligible: bool,
    backup_state: bool,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.private_key.zeroize();
    }
}
