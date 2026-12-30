#![forbid(unsafe_code)]

use core::fmt;

use base64ct::{Base64UrlUnpadded, Encoding};
use p256::ecdsa::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::cbor;
use crate::error::PasskeyError;
use crate::extensions::{CredRandom, MAX_LARGE_BLOB_LEN};

/// Version of the stored record this build writes and reads. The PRF, largeBlob and last-use fields are
/// optional within version 1: a record without them loads as a credential without those features.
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

/// One passkey: everything the vault item stores. The private key and the PRF secrets are kept as zeroizing
/// bytes and never exposed by an accessor; they leave only through [`PasskeyCredential::to_json_bytes`]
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
    /// Unix seconds of the last assertion this credential answered. `None` when never used, or unknown.
    pub(crate) last_used_at: Option<u64>,
    /// The PRF secrets, present when the credential was created with `prf`.
    pub(crate) cred_random: Option<CredRandom>,
    /// The largeBlob, present when the credential supports largeBlob (empty until written). At most
    /// [`MAX_LARGE_BLOB_LEN`] bytes.
    pub(crate) large_blob: Option<Zeroizing<Vec<u8>>>,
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
    /// Unix seconds of the last assertion this credential answered, when known.
    pub fn last_used_at(&self) -> Option<u64> {
        self.last_used_at
    }
    /// Whether the credential holds PRF secrets, so it can answer `prf` inputs.
    pub fn prf_enabled(&self) -> bool {
        self.cred_random.is_some()
    }
    /// Whether the credential supports largeBlob. Fixed at creation.
    pub fn large_blob_supported(&self) -> bool {
        self.large_blob.is_some()
    }
    /// Fields of the stored record this build does not know, kept so a newer build's data survives a
    /// round trip.
    pub fn extra(&self) -> &Map<String, Value> {
        &self.extra
    }

    /// Sets the names the relying party now gives this user (WebAuthn `signalCurrentUserDetails`), or the owner's
    /// edit of them: the only members of a passkey that change after creation. `true` when either differs, so the
    /// caller knows to store the record. A name over 1024 bytes is refused and nothing changes.
    pub fn rename(
        &mut self,
        user_name: &str,
        user_display_name: &str,
    ) -> Result<bool, PasskeyError> {
        if user_name.len() > MAX_TEXT_LEN || user_display_name.len() > MAX_TEXT_LEN {
            return Err(PasskeyError::InvalidRecord("user_name"));
        }
        let changed = self.user_name != user_name || self.user_display_name != user_display_name;
        if changed {
            self.user_name = user_name.to_string();
            self.user_display_name = user_display_name.to_string();
        }
        Ok(changed)
    }

    /// Updates BS. A credential that is not backup eligible can never be backed up.
    pub fn set_backup_state(&mut self, backed_up: bool) -> Result<(), PasskeyError> {
        if backed_up && !self.backup_eligible {
            return Err(PasskeyError::InvalidRecord("backup_state"));
        }
        self.backup_state = backed_up;
        Ok(())
    }

    /// Brings BS up to date before an assertion is signed. It only ever raises the flag: `backed_up` false can mean
    /// no more than that this copy of the vault cannot see the sync state, and a relying party may treat BS going
    /// from 1 to 0 as suspicious. A device-bound credential is left alone. Nothing is persisted here; the new value
    /// is stored with the record the next time the record is written.
    pub fn refresh_backup_state(&mut self, backed_up: bool) {
        self.backup_state |= backed_up && self.backup_eligible;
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

    /// Records a successful assertion: the counter, the time of use and, when one was made, the largeBlob
    /// write. Called only after the signature is made.
    pub(crate) fn commit_use(
        &mut self,
        counter: u32,
        now_unix: u64,
        blob: Option<Zeroizing<Vec<u8>>>,
    ) {
        self.sign_count = counter;
        self.last_used_at = Some(now_unix);
        if let Some(blob) = blob {
            self.large_blob = Some(blob);
        }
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
        if self
            .large_blob
            .as_ref()
            .is_some_and(|blob| blob.len() > MAX_LARGE_BLOB_LEN)
        {
            return Err(PasskeyError::InvalidRecord("large_blob"));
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

    /// The versioned JSON record for the vault item. The result holds the private key and the PRF secrets
    /// and zeroizes on drop; the caller encrypts it into the item and must not log it.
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
            last_used_at: self.last_used_at,
            cred_random: self.cred_random.as_ref().map(|secrets| WireCredRandom {
                with_uv: Base64UrlUnpadded::encode_string(secrets.with_uv.as_slice()),
                without_uv: Base64UrlUnpadded::encode_string(secrets.without_uv.as_slice()),
            }),
            large_blob: self
                .large_blob
                .as_ref()
                .map(|blob| Base64UrlUnpadded::encode_string(blob.as_slice())),
            extra: self.extra.clone(),
        };
        serde_json::to_vec(&wire)
            .map(Zeroizing::new)
            .map_err(|_| PasskeyError::InvalidRecord("json"))
    }

    /// Reads a record written by [`PasskeyCredential::to_json_bytes`]. A newer version is refused, not
    /// guessed at; unknown fields of this version are kept in [`PasskeyCredential::extra`]. Every
    /// invariant is checked, including that the private key is a valid P-256 scalar. A record written
    /// before the PRF, largeBlob and last-use fields existed loads with those features absent.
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
        let cred_random = wire.cred_random.as_ref().map(decode_secrets).transpose()?;
        let large_blob = wire
            .large_blob
            .as_deref()
            .map(|text| decode(text, "large_blob").map(Zeroizing::new))
            .transpose()?;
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
            last_used_at: wire.last_used_at,
            cred_random,
            large_blob,
            extra: std::mem::take(&mut wire.extra),
        };
        credential.validate()?;
        Ok(credential)
    }
}

fn decode(text: &str, field: &'static str) -> Result<Vec<u8>, PasskeyError> {
    Base64UrlUnpadded::decode_vec(text).map_err(|_| PasskeyError::InvalidRecord(field))
}

/// Both PRF secrets, each exactly 32 bytes; anything else is refused.
fn decode_secrets(wire: &WireCredRandom) -> Result<CredRandom, PasskeyError> {
    Ok(CredRandom {
        with_uv: decode_key32(&wire.with_uv, "cred_random")?,
        without_uv: decode_key32(&wire.without_uv, "cred_random")?,
    })
}

fn decode_key32(text: &str, field: &'static str) -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let bytes = Zeroizing::new(decode(text, field)?);
    if bytes.len() != 32 {
        return Err(PasskeyError::InvalidRecord(field));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (slot, byte) in out.iter_mut().zip(bytes.iter()) {
        *slot = *byte;
    }
    Ok(out)
}

/// The PRF secrets as written: base64url, zeroized on drop.
#[derive(Serialize, Deserialize)]
struct WireCredRandom {
    with_uv: String,
    without_uv: String,
}

impl Drop for WireCredRandom {
    fn drop(&mut self) {
        self.with_uv.zeroize();
        self.without_uv.zeroize();
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cred_random: Option<WireCredRandom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    large_blob: Option<String>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.private_key.zeroize();
        if let Some(blob) = self.large_blob.as_mut() {
            blob.zeroize();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn refreshing_backup_state_only_raises_it_and_only_when_eligible(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::ceremony::tests::{client, creation, NoSuffixes, NOW};

        let psl = NoSuffixes;
        let context = client(&psl, crate::context::UserProof::Presence, NOW);
        let mut options = creation(Default::default());
        let mut bound = crate::ceremony::create(&options, &context, &[])?.credential;
        bound.refresh_backup_state(true);
        assert!(!bound.backup_state());

        options.backup = crate::ceremony::Backup::Synced { backed_up: false };
        let mut synced = crate::ceremony::create(&options, &context, &[])?.credential;
        assert!(!synced.backup_state());
        synced.refresh_backup_state(true);
        assert!(synced.backup_state());
        synced.refresh_backup_state(false);
        assert!(synced.backup_state());
        Ok(())
    }

    use super::*;
    use crate::ceremony::create;
    use crate::ceremony::tests::{client, creation, NoSuffixes, NOW};
    use crate::context::UserProof;
    use crate::extensions::{CreationExtensions, CreationPrf};

    fn enc(bytes: &[u8]) -> String {
        Base64UrlUnpadded::encode_string(bytes)
    }

    /// The scalar 1: a valid P-256 private key, small enough to write out.
    fn scalar_one() -> [u8; 32] {
        let mut key = [0u8; 32];
        if let Some(last) = key.last_mut() {
            *last = 1;
        }
        key
    }

    /// A record in the shape written before the PRF, largeBlob and last-use fields existed.
    fn v1_record() -> Value {
        serde_json::json!({
            "v": 1,
            "credential_id": enc(&[7u8; 16]),
            "rp_id": "example.com",
            "user_handle": enc(&[1u8, 2, 3]),
            "user_name": "ada@example.com",
            "user_display_name": "Ada",
            "algorithm": -7,
            "private_key": enc(&scalar_one()),
            "sign_count": 0,
            "sign_count_policy": "increment",
            "created_at": NOW,
            "discoverable": true,
            "backup_eligible": false,
            "backup_state": false
        })
    }

    #[test]
    fn record_without_new_fields_still_loads() -> Result<(), Box<dyn std::error::Error>> {
        let bytes = serde_json::to_vec(&v1_record())?;
        let loaded = PasskeyCredential::from_json_bytes(&bytes)?;
        assert!(loaded.rp_id() == "example.com");
        assert!(loaded.cred_random.is_none());
        assert!(loaded.large_blob.is_none());
        assert!(loaded.last_used_at().is_none());
        assert!(!loaded.prf_enabled());
        assert!(!loaded.large_blob_supported());
        // Written back without the new fields, so an old build reads it unchanged.
        let rewritten: Value = serde_json::from_slice(&loaded.to_json_bytes()?)?;
        assert!(rewritten.get("cred_random").is_none());
        assert!(rewritten.get("large_blob").is_none());
        assert!(rewritten.get("last_used_at").is_none());
        Ok(())
    }

    #[test]
    fn prf_secrets_round_trip_and_stay_out_of_debug() -> Result<(), Box<dyn std::error::Error>> {
        let psl = NoSuffixes;
        let presence = client(&psl, UserProof::Presence, NOW);
        let ext = CreationExtensions {
            prf: Some(CreationPrf::default()),
            ..Default::default()
        };
        let original = create(&creation(ext), &presence, &[])?.credential;
        let loaded = PasskeyCredential::from_json_bytes(&original.to_json_bytes()?)?;
        assert!(loaded.cred_random == original.cred_random);
        assert!(loaded.prf_enabled());
        let secrets = original.cred_random.as_ref().ok_or("no prf secrets")?;
        let shown = format!("{loaded:?}");
        assert!(!shown.contains(&enc(secrets.with_uv.as_slice())));
        assert!(!shown.contains(&enc(secrets.without_uv.as_slice())));
        Ok(())
    }

    fn set(
        record: &mut serde_json::Value,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), &'static str> {
        let fields = record.as_object_mut().ok_or("not an object")?;
        fields.insert(key.to_string(), value);
        Ok(())
    }

    #[test]
    fn malformed_prf_secrets_are_refused_on_load() -> Result<(), Box<dyn std::error::Error>> {
        let mut short = v1_record();
        set(
            &mut short,
            "cred_random",
            serde_json::json!({
                "with_uv": enc(&[1u8; 16]),
                "without_uv": enc(&[2u8; 32]),
            }),
        )?;
        assert!(PasskeyCredential::from_json_bytes(&serde_json::to_vec(&short)?).is_err());

        let mut whole = v1_record();
        set(
            &mut whole,
            "cred_random",
            serde_json::json!({
                "with_uv": enc(&[1u8; 32]),
                "without_uv": enc(&[2u8; 32]),
            }),
        )?;
        assert!(PasskeyCredential::from_json_bytes(&serde_json::to_vec(&whole)?).is_ok());
        Ok(())
    }

    #[test]
    fn a_rename_changes_the_names_only_and_is_stored() -> Result<(), Box<dyn std::error::Error>> {
        let bytes = serde_json::to_vec(&v1_record())?;
        let mut credential = PasskeyCredential::from_json_bytes(&bytes)?;
        let key = credential.public_key_cose()?;
        assert!(credential.rename("ada@example.org", "Ada L")?);
        assert!(!credential.rename("ada@example.org", "Ada L")?);
        let too_long = "a".repeat(MAX_TEXT_LEN + 1);
        assert!(credential.rename("other", &too_long).is_err());
        let loaded = PasskeyCredential::from_json_bytes(&credential.to_json_bytes()?)?;
        assert_eq!(loaded.user_name(), "ada@example.org");
        assert_eq!(loaded.user_display_name(), "Ada L");
        assert_eq!(loaded.user_handle(), [1u8, 2, 3]);
        assert_eq!(loaded.public_key_cose()?, key);
        Ok(())
    }

    #[test]
    fn an_ml_dsa_record_is_refused_as_an_algorithm_not_as_damage() -> Result<(), &'static str> {
        // COSE ML-DSA-44, -65 and -87. The private key slot holds a 32-byte seed, which is also an ML-DSA seed.
        for algorithm in [-48, -49, -50] {
            let mut record = v1_record();
            set(&mut record, "algorithm", serde_json::json!(algorithm))?;
            let bytes = serde_json::to_vec(&record).map_err(|_| "json")?;
            assert_eq!(
                PasskeyCredential::from_json_bytes(&bytes).err(),
                Some(PasskeyError::UnsupportedAlgorithm)
            );
        }
        Ok(())
    }

    #[test]
    fn oversized_large_blob_is_refused_on_load() -> Result<(), Box<dyn std::error::Error>> {
        let mut record = v1_record();
        set(
            &mut record,
            "large_blob",
            serde_json::json!(enc(&vec![0u8; MAX_LARGE_BLOB_LEN + 1])),
        )?;
        assert!(PasskeyCredential::from_json_bytes(&serde_json::to_vec(&record)?).is_err());
        set(
            &mut record,
            "large_blob",
            serde_json::json!(enc(&vec![0u8; MAX_LARGE_BLOB_LEN])),
        )?;
        assert!(PasskeyCredential::from_json_bytes(&serde_json::to_vec(&record)?).is_ok());
        Ok(())
    }
}
