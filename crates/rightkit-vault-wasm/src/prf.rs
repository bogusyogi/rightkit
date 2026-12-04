//! The WebAssembly PRF remembered browser (03_Web_Vault.md 5.5): wrap the Account Root Key, and a canary, under a key
//! derived from the authenticator's PRF output.
//!
//! ```text
//! info   = Enc("rightpass-web/prf-wrap/1", u64 version = 1, str account, str deviceId, str credentialId, str purpose)
//! key    = HKDF-SHA256(ikm = prfOutput (32 bytes), salt = kdfSalt (32 bytes), info)
//! sealed = XChaCha20-Poly1305(key, random 24-byte nonce, aad = info, plaintext)      returned as { n, c } hex
//! ```
//!
//! The associated data is the same `Enc` string as the key's `info`, so an envelope never opens under another account,
//! device, credential or purpose. The caller's `purpose` is ignored: each function sets its own. The PRF output is
//! taken as `Zeroizing` and is zeroed when the call returns.
#![deny(unsafe_code)]

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::crypt::{
    ct_eq, hex_decode, hkdf32, open_device_keys, open_envelope, seal_envelope, Enc, Key32,
};
use crate::error::{Code, CoreError, Result};
use crate::session::valid_id;
use crate::wire::EnvelopeWire;
use crate::MAX_CONTEXT_BYTES;

const WRAP_DOMAIN: &str = "rightpass-web/prf-wrap/1";
const CANARY: &[u8] = b"rightpass-prf-canary/1";
const MAX_CREDENTIAL_ID: usize = 1024;

/// What a PRF call binds to, as the browser sends it. A caller-supplied `purpose` is accepted and ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContextWire {
    version: u64,
    account: String,
    device_id: String,
    credential_id: String,
    #[serde(default)]
    purpose: Option<String>,
}

/// The inputs every PRF call takes: the authenticator output, the context JSON and the hex HKDF salt.
pub struct PrfInput<'a> {
    pub output: &'a [u8],
    pub context_json: &'a str,
    pub kdf_salt_hex: &'a str,
}

#[derive(Clone, Copy)]
enum Purpose {
    Vault,
    Canary,
}

impl Purpose {
    fn as_str(self) -> &'static str {
        match self {
            Purpose::Vault => "vault",
            Purpose::Canary => "canary",
        }
    }
}

/// The account and device a context names.
pub(crate) struct Bound {
    pub account: String,
    pub device_id: String,
}

/// A derived wrap key with the associated data of its envelopes.
struct Wrap {
    key: Key32,
    info: Vec<u8>,
    bound: Bound,
}

fn invalid(message: &'static str) -> CoreError {
    CoreError::invalid(message)
}

fn derive(input: &PrfInput<'_>, purpose: Purpose) -> Result<Wrap> {
    let output: &[u8; 32] = input
        .output
        .try_into()
        .map_err(|_| invalid("The passkey output is not 32 bytes."))?;
    if input.context_json.len() > MAX_CONTEXT_BYTES {
        return Err(invalid("The passkey context is too long."));
    }
    let context: ContextWire = serde_json::from_str(input.context_json)
        .map_err(|_| invalid("The passkey context is not readable."))?;
    let credential_ok = !context.credential_id.is_empty()
        && context.credential_id.len() <= MAX_CREDENTIAL_ID
        && context
            .credential_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    // A caller-supplied purpose is never used, but it must at least be one of the two this module knows.
    let purpose_ok = context
        .purpose
        .as_deref()
        .is_none_or(|p| p == "vault" || p == "canary");
    if context.version != 1
        || !purpose_ok
        || !valid_id(&context.account)
        || !valid_id(&context.device_id)
        || !credential_ok
    {
        return Err(invalid("The passkey context is not valid."));
    }
    let salt = hex_decode(input.kdf_salt_hex)
        .filter(|s| s.len() == 32)
        .ok_or_else(|| invalid("The passkey salt is not valid."))?;
    let mut e = Enc::new(WRAP_DOMAIN);
    e.u64(context.version);
    e.str(&context.account);
    e.str(&context.device_id);
    e.str(&context.credential_id);
    e.str(purpose.as_str());
    let info = e.finish();
    let key = hkdf32(Some(salt.as_slice()), output.as_slice(), &info)?;
    Ok(Wrap {
        key,
        info,
        bound: Bound {
            account: context.account,
            device_id: context.device_id,
        },
    })
}

fn envelope_json(envelope: &EnvelopeWire) -> Result<String> {
    serde_json::to_string(envelope).map_err(|_| CoreError::internal())
}

/// Seal the fixed canary under purpose `canary`. Returns an `{ n, c }` envelope as JSON.
pub fn canary_seal(input: &PrfInput<'_>) -> Result<String> {
    let wrap = derive(input, Purpose::Canary)?;
    envelope_json(&seal_envelope(&wrap.key, &wrap.info, CANARY)?)
}

/// True only if the envelope opens under purpose `canary` to exactly the canary. A bad tag, a malformed envelope and a
/// wrong context are all `false`; only unusable inputs (a PRF output of the wrong length, an unreadable context) throw.
pub fn canary_open(input: &PrfInput<'_>, envelope_json: &str) -> Result<bool> {
    let wrap = derive(input, Purpose::Canary)?;
    let Ok(envelope) = serde_json::from_str::<EnvelopeWire>(envelope_json) else {
        return Ok(false);
    };
    Ok(open_envelope(&wrap.key, &wrap.info, &envelope)
        .is_some_and(|plain| ct_eq(plain.as_slice(), CANARY)))
}

/// What `seal_vault` seals: the root key, and the device key set when the device record has one.
pub(crate) struct VaultSeal<'a> {
    pub root: &'a [u8; 32],
    /// The `{ n, c }` JSON the device record stores, opened with the root key (`seal_device_keys`).
    pub device_keys_json: Option<&'a str>,
    /// The account of the core that seals. The context must name it.
    pub account: &'a str,
    /// The device the core was opened for, when it knows (a core made from a stored header does).
    pub device_id: Option<&'a str>,
}

/// Seal `{ root key, device key set }` under purpose `vault`: the plaintext is the root key (32 bytes), then the sign seed
/// and the enc seed (64 bytes) when the device record has keys. Returns an `{ n, c }` envelope as JSON.
pub(crate) fn seal_vault(input: &PrfInput<'_>, seal: &VaultSeal<'_>) -> Result<String> {
    let wrap = derive(input, Purpose::Vault)?;
    if wrap.bound.account != seal.account
        || seal
            .device_id
            .is_some_and(|device| device != wrap.bound.device_id)
    {
        return Err(invalid("The passkey context is for another vault."));
    }
    let mut plain: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(96));
    plain.extend_from_slice(seal.root.as_slice());
    if let Some(json) = seal.device_keys_json {
        let envelope: EnvelopeWire =
            serde_json::from_str(json).map_err(|_| invalid("The device keys are not readable."))?;
        let seeds = open_device_keys(
            seal.root,
            &wrap.bound.account,
            &wrap.bound.device_id,
            &envelope,
        )
        .ok_or_else(|| invalid("The device keys do not open under this vault."))?;
        plain.extend_from_slice(seeds.as_slice());
    }
    envelope_json(&seal_envelope(&wrap.key, &wrap.info, &plain)?)
}

/// Open the vault envelope. `unlock_failed` when it does not open: a wrong PRF output, another account, device,
/// credential or purpose, or an altered envelope. The context must also name `expect`.
pub(crate) fn open_vault(
    input: &PrfInput<'_>,
    envelope_json: &str,
    expect: &Bound,
) -> Result<Key32> {
    let wrap = derive(input, Purpose::Vault)?;
    if wrap.bound.account != expect.account || wrap.bound.device_id != expect.device_id {
        return Err(CoreError::unlock_failed());
    }
    let envelope: EnvelopeWire =
        serde_json::from_str(envelope_json).map_err(|_| CoreError::unlock_failed())?;
    let plain =
        open_envelope(&wrap.key, &wrap.info, &envelope).ok_or_else(CoreError::unlock_failed)?;
    if plain.len() != 32 && plain.len() != 96 {
        return Err(CoreError::new(
            Code::UnlockFailed,
            "The passkey record is not valid.",
        ));
    }
    let (root, _device_seeds) = plain
        .split_at_checked(32)
        .ok_or_else(CoreError::unlock_failed)?;
    let root = <[u8; 32]>::try_from(root).map_err(|_| CoreError::unlock_failed())?;
    Ok(Zeroizing::new(root))
}
