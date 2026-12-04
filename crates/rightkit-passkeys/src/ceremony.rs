use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use zeroize::Zeroizing;

use crate::cbor;
use crate::context::{
    client_data, require_proof, resolve, sha256, ClientContext, UserProof, UserVerification,
};
use crate::credential::{
    CounterPolicy, PasskeyCredential, ALG_ES256, GENERATED_ID_LEN, MAX_USER_HANDLE_LEN,
};
use crate::error::PasskeyError;

/// The AAGUID this authenticator reports: all zero. With `none` attestation a client may zero it anyway
/// (WebAuthn 6.5.1), and an all-zero AAGUID claims no identity. RightPass has no registered AAGUID yet;
/// replace this constant when one is registered (a product decision, not a code one).
pub const AAGUID: [u8; 16] = [0u8; 16];

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_BE: u8 = 0x08;
const FLAG_BS: u8 = 0x10;
const FLAG_AT: u8 = 0x40;

/// Where a new credential lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backup {
    /// Bound to this device: BE=0, BS=0, signature counter increments and the caller persists it.
    DeviceBound,
    /// May be synced and backed up: BE=1, signature counter always 0. `backed_up` is BS, whether it is
    /// backed up now; the caller says so truthfully.
    Synced { backed_up: bool },
}

/// `navigator.credentials.create()` options for a public-key credential, as far as this core uses them.
#[derive(Debug, Clone)]
pub struct CreationOptions {
    /// The requested RP ID. A web caller may leave it out (the origin's host); an app caller must give it.
    pub rp_id: Option<String>,
    /// 1 to 64 bytes, chosen by the relying party.
    pub user_handle: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    /// COSE algorithm identifiers the relying party accepts. Empty means the WebAuthn default, which
    /// includes ES256. Non-empty without -7 is refused.
    pub algorithms: Vec<i64>,
    /// Credential IDs the relying party already knows for this user.
    pub exclude_credentials: Vec<Vec<u8>>,
    pub user_verification: UserVerification,
    pub backup: Backup,
}

/// `navigator.credentials.get()` options.
#[derive(Debug, Clone, Default)]
pub struct RequestOptions {
    pub rp_id: Option<String>,
    /// Empty: discoverable credentials of the relying party. Otherwise only these IDs.
    pub allow_credentials: Vec<Vec<u8>>,
    pub user_verification: UserVerification,
}

/// Fresh secrets for a credential. [`create`] draws them from the system random source; a fixed value is
/// for reproducing a known vector.
pub struct NewMaterial {
    pub credential_id: Vec<u8>,
    pub private_key: Zeroizing<[u8; 32]>,
}

/// What the platform returns to the relying party after a creation (`none` attestation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttestationResult {
    pub credential_id: Vec<u8>,
    /// CBOR `{"fmt":"none","attStmt":{},"authData":<authenticator_data>}`.
    pub attestation_object: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    /// COSE_Key of the public key (the same bytes as inside the attested credential data).
    pub public_key_cose: Vec<u8>,
    /// DER SubjectPublicKeyInfo, for `getPublicKey()`.
    pub public_key_spki: Vec<u8>,
    pub algorithm: i64,
    /// The `clientDataJSON` when built here ([`crate::ClientData::FromOrigin`]).
    pub client_data_json: Option<Vec<u8>>,
}

/// A created credential and the answer for the relying party. The caller stores `credential` (encrypted,
/// in the vault) before releasing `attestation`.
#[derive(Debug)]
pub struct Creation {
    pub credential: PasskeyCredential,
    pub attestation: AttestationResult,
}

/// What the platform returns after an assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionResult {
    pub credential_id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    /// ASN.1 DER ECDSA-Sig-Value over `authenticator_data || clientDataHash`.
    pub signature: Vec<u8>,
    /// Returned only when the allow list was empty (a discoverable lookup).
    pub user_handle: Option<Vec<u8>>,
    /// The counter reported in `authenticator_data`. Already applied to the credential.
    pub sign_count: u32,
    pub client_data_json: Option<Vec<u8>>,
}

fn random_private_key() -> Result<Zeroizing<[u8; 32]>, PasskeyError> {
    let mut key = Zeroizing::new([0u8; 32]);
    // A random 32-byte string is a valid P-256 scalar except with probability about 2^-32.
    for _ in 0..16 {
        getrandom::fill(key.as_mut_slice()).map_err(|_| PasskeyError::Random)?;
        if SigningKey::from_slice(key.as_slice()).is_ok() {
            return Ok(key);
        }
    }
    Err(PasskeyError::Random)
}

/// Creates a discoverable ES256 credential with fresh random secrets. `existing` are the caller's stored
/// credentials, checked against the exclude list. Nothing is stored here and an existing credential for
/// the same user is not replaced: the vault keeps both (several passkeys per relying party).
pub fn create(
    options: &CreationOptions,
    client: &ClientContext<'_>,
    existing: &[PasskeyCredential],
) -> Result<Creation, PasskeyError> {
    // Refuse a bad caller before drawing any secret.
    resolve(client, options.rp_id.as_deref())?;
    let mut credential_id = vec![0u8; GENERATED_ID_LEN];
    getrandom::fill(&mut credential_id).map_err(|_| PasskeyError::Random)?;
    let private_key = random_private_key()?;
    create_with(
        options,
        client,
        existing,
        NewMaterial {
            credential_id,
            private_key,
        },
    )
}

/// [`create`] with the secrets supplied. The caller guarantees they are random and unique, except when
/// reproducing a published vector.
pub fn create_with(
    options: &CreationOptions,
    client: &ClientContext<'_>,
    existing: &[PasskeyCredential],
    material: NewMaterial,
) -> Result<Creation, PasskeyError> {
    let resolved = resolve(client, options.rp_id.as_deref())?;
    if !options.algorithms.is_empty() && !options.algorithms.contains(&ALG_ES256) {
        return Err(PasskeyError::UnsupportedAlgorithm);
    }
    if options.user_handle.is_empty() || options.user_handle.len() > MAX_USER_HANDLE_LEN {
        return Err(PasskeyError::InvalidUserHandle);
    }
    require_proof(client.user, options.user_verification)?;
    let rp_id = resolved.rp_id.as_str();
    let excluded = existing.iter().any(|c| {
        c.rp_id() == rp_id
            && options
                .exclude_credentials
                .iter()
                .any(|id| id.as_slice() == c.credential_id())
    });
    if excluded {
        return Err(PasskeyError::CredentialExcluded);
    }
    // A creation signs nothing under `none` attestation, so the hash itself is not used. Building the
    // client data still validates the challenge and the origin the platform will return it for.
    let (_client_data_hash, client_data_json) = client_data(client, "webauthn.create", &resolved)?;

    let (backup_eligible, backup_state, counter_policy) = match options.backup {
        Backup::DeviceBound => (false, false, CounterPolicy::Increment),
        Backup::Synced { backed_up } => (true, backed_up, CounterPolicy::Zero),
    };
    let credential = PasskeyCredential {
        credential_id: material.credential_id,
        rp_id: rp_id.to_string(),
        user_handle: options.user_handle.clone(),
        user_name: options.user_name.clone(),
        user_display_name: options.user_display_name.clone(),
        private_key: material.private_key,
        sign_count: 0,
        counter_policy,
        created_at: client.now_unix,
        discoverable: true,
        backup_eligible,
        backup_state,
        extra: serde_json::Map::new(),
    };
    credential.validate()?;

    let cose = credential.public_key_cose()?;
    let spki = credential.public_key_spki()?;
    let flags = flags(client.user, &credential) | FLAG_AT;
    let authenticator_data = authenticator_data(
        &sha256(rp_id.as_bytes()),
        flags,
        0,
        Some((credential.credential_id(), &cose)),
    )?;

    let mut attestation_object = Vec::with_capacity(authenticator_data.len() + 40);
    cbor::map_header(&mut attestation_object, 3);
    cbor::tstr(&mut attestation_object, "fmt");
    cbor::tstr(&mut attestation_object, "none");
    cbor::tstr(&mut attestation_object, "attStmt");
    cbor::map_header(&mut attestation_object, 0);
    cbor::tstr(&mut attestation_object, "authData");
    cbor::bstr(&mut attestation_object, &authenticator_data);

    let attestation = AttestationResult {
        credential_id: credential.credential_id().to_vec(),
        attestation_object,
        authenticator_data,
        public_key_cose: cose,
        public_key_spki: spki,
        algorithm: ALG_ES256,
        client_data_json,
    };
    Ok(Creation {
        credential,
        attestation,
    })
}

fn allowed(options: &RequestOptions, credential: &PasskeyCredential) -> bool {
    if options.allow_credentials.is_empty() {
        credential.discoverable()
    } else {
        options
            .allow_credentials
            .iter()
            .any(|id| id.as_slice() == credential.credential_id())
    }
}

/// The stored credentials that may answer this request: same relying party as the validated RP ID, and
/// discoverable (empty allow list) or listed (allow list). Validates the caller first, so a wrong origin
/// lists nothing. Use it to build the account chooser.
pub fn candidates<'a>(
    options: &RequestOptions,
    client: &ClientContext<'_>,
    store: &'a [PasskeyCredential],
) -> Result<Vec<&'a PasskeyCredential>, PasskeyError> {
    let resolved = resolve(client, options.rp_id.as_deref())?;
    Ok(store
        .iter()
        .filter(|c| c.rp_id() == resolved.rp_id.as_str() && allowed(options, c))
        .collect())
}

/// Signs an assertion with the chosen credential. Everything is checked again here, whatever the chooser
/// did: the caller, the RP ID against the credential's stored RP ID (equality), the allow list and the
/// user proof. On success the credential's counter is advanced (device-bound) and the caller must persist
/// the credential before releasing the result.
pub fn get(
    options: &RequestOptions,
    client: &ClientContext<'_>,
    credential: &mut PasskeyCredential,
) -> Result<AssertionResult, PasskeyError> {
    let resolved = resolve(client, options.rp_id.as_deref())?;
    require_proof(client.user, options.user_verification)?;
    if credential.rp_id() != resolved.rp_id.as_str() || !allowed(options, credential) {
        return Err(PasskeyError::NoCredential);
    }
    let (client_data_hash, client_data_json) = client_data(client, "webauthn.get", &resolved)?;
    let counter = credential.next_counter()?;
    let authenticator_data = authenticator_data(
        &sha256(resolved.rp_id.as_str().as_bytes()),
        flags(client.user, credential),
        counter,
        None,
    )?;

    let mut message = Vec::with_capacity(authenticator_data.len() + 32);
    message.extend_from_slice(&authenticator_data);
    message.extend_from_slice(&client_data_hash);
    // ES256 hashes the message with SHA-256 inside the signer: it is not pre-hashed here.
    let key = credential.signing_key()?;
    let signature: Signature = key.try_sign(&message).map_err(|_| PasskeyError::Crypto)?;
    let raw = signature.to_bytes();
    let raw = <[u8; 64]>::try_from(raw.as_slice()).map_err(|_| PasskeyError::Crypto)?;

    credential.commit_counter(counter);
    Ok(AssertionResult {
        credential_id: credential.credential_id().to_vec(),
        authenticator_data,
        signature: der_signature_from_raw(&raw),
        user_handle: options
            .allow_credentials
            .is_empty()
            .then(|| credential.user_handle().to_vec()),
        sign_count: counter,
        client_data_json,
    })
}

/// UP, UV, BE and BS for the authenticator data. UP and UV come from the proof alone; BS only with BE.
fn flags(proof: UserProof, credential: &PasskeyCredential) -> u8 {
    let mut flags = 0u8;
    if proof >= UserProof::Presence {
        flags |= FLAG_UP;
    }
    if proof >= UserProof::Verification {
        flags |= FLAG_UV;
    }
    if credential.backup_eligible() {
        flags |= FLAG_BE;
        if credential.backup_state() {
            flags |= FLAG_BS;
        }
    }
    flags
}

/// `rpIdHash (32) || flags (1) || signCount (4, big endian)`, then for a creation `AAGUID (16) ||
/// credentialIdLength (2, big endian) || credentialId || COSE_Key`.
fn authenticator_data(
    rp_id_hash: &[u8; 32],
    flags: u8,
    counter: u32,
    attested: Option<(&[u8], &[u8])>,
) -> Result<Vec<u8>, PasskeyError> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(rp_id_hash);
    out.push(flags);
    out.extend_from_slice(&counter.to_be_bytes());
    if let Some((credential_id, cose)) = attested {
        out.extend_from_slice(&AAGUID);
        let len = u16::try_from(credential_id.len())
            .map_err(|_| PasskeyError::InvalidRecord("credential_id"))?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(credential_id);
        out.extend_from_slice(cose);
    }
    Ok(out)
}

fn der_integer(out: &mut Vec<u8>, big_endian: &[u8]) {
    let start = big_endian
        .iter()
        .position(|b| *b != 0)
        .unwrap_or(big_endian.len());
    let trimmed = big_endian.get(start..).unwrap_or(&[]);
    // A leading 0x00 keeps a value with the top bit set positive; zero is the single byte 0x00.
    let pad = trimmed.first().is_none_or(|b| b & 0x80 != 0);
    out.push(0x02);
    out.push((trimmed.len() + usize::from(pad)) as u8);
    if pad {
        out.push(0x00);
    }
    out.extend_from_slice(trimmed);
}

/// Encodes a raw 64-byte `r || s` ECDSA P-256 signature as ASN.1 DER `SEQUENCE { INTEGER r, INTEGER s }`
/// with minimal integers, as WebAuthn requires for ES256.
pub fn der_signature_from_raw(raw: &[u8; 64]) -> Vec<u8> {
    let (r, s) = raw.split_at(32);
    let mut body = Vec::with_capacity(70);
    der_integer(&mut body, r);
    der_integer(&mut body, s);
    // The body is at most 2 * (2 + 33) = 70 bytes: a one-byte length.
    let mut out = Vec::with_capacity(body.len() + 2);
    out.push(0x30);
    out.push(body.len() as u8);
    out.extend_from_slice(&body);
    out
}
