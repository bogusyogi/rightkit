//! Sans-IO C ABI bindings over `rightkit-vault-sync` for native hosts (pairing, recovery,
//! device-session auth, sync pull/push/checkpoint, and verified-roster revocation).
//!
//! All cryptography, wire JSON construction, Ed25519 signing/verification, X25519 key agreement,
//! SAS short-code derivation, sealed `EnrollTranscript` bundle opening, signed `RosterEntry`
//! chain replay, signed `Checkpoint` creation, and `v2_log` op verification run inside
//! `rightkit-vault-sync`. The native host performs only HTTPS transport and local persistence.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

use rightkit_vault_provider::pairing::{
    ct_eq, device_keys_from_seeds, generate_device_seeds, hex_array, hex_encode, initial_snapshot,
    map_sync_error, parse_roster_entries, serialize_secret_json, split_seeds, Joiner,
    SecretJsonString,
};
use rightkit_vault_provider::{Failure, Status};
use rightkit_vault_sync::wire::{base64_decode, base64_encode, error_for_status, push_chunks};
use rightkit_vault_sync::{
    chain_link, enroll_with_recovery, generate_recovery_code, recovery_device_keys,
    refusal_from_worker, sign_session, AppendOutcome, Config as SyncConfig, DeviceId, DeviceKeys,
    Error as SyncError, Hash, KeyWrap, OpKind, OpPage, PushItem, PushOutcome, RecoveryKeys,
    RefusalCode, Roster, RosterEntry, Route, SessionChallenge, SignedCheckpoint, Snapshot,
    SyncClient, SyncServer, TransportError, ZERO_HASH,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::{bytes, clear, json_bytes, publish, run, RkvpBuffer};

/// Largest JSON input accepted by sync/pairing/recovery calls (matches `wire::MAX_ANSWER_BYTES`).
const MAX_SYNC_INPUT_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_PULL_LIMIT: usize = 100;
const DEFAULT_MAX_PUSH_OPS: usize = 40;
const DEFAULT_MAX_PUSH_BYTES: usize = 2 * 1024 * 1024;

/// Opaque pairing session handle (new device joining an account).
#[repr(C)]
pub struct RkvpPairingSession {
    _opaque: [u8; 0],
}

/// Opaque recovery session handle.
#[repr(C)]
pub struct RkvpRecoverySession {
    _opaque: [u8; 0],
}

/// Opaque sync session handle over `rightkit_vault_sync::SyncClient`.
#[repr(C)]
pub struct RkvpSyncSession {
    _opaque: [u8; 0],
}

#[derive(Serialize)]
struct RecoveryStatementWire<'a> {
    v: u8,
    generation: u64,
    device: &'a str,
}

#[derive(Serialize)]
struct RecoveryEnrollRequestWire<'a> {
    entry: &'a RosterEntry,
    statement: RecoveryStatementWire<'a>,
    #[serde(rename = "newVerifier")]
    new_verifier: String,
}

#[derive(Serialize)]
struct RecoveryPrepareReply<'a> {
    account: &'a str,
    device_id: &'a str,
    root_device: &'a str,
    generation: u64,
    roster_seq: u64,
    roster_hash: String,
    enroll_request: RecoveryEnrollRequestWire<'a>,
    new_recovery_code: SecretJsonString,
    device_sign_seed_b64: SecretJsonString,
    device_enc_seed_b64: SecretJsonString,
    meta: &'a Value,
    statements: &'a Value,
    sync_snapshot_json: &'a str,
}

struct RecoveryState {
    account: String,
    code: Zeroizing<String>,
    recovery_keys: RecoveryKeys,
    seeds: Zeroizing<[u8; 64]>,
    device_keys: DeviceKeys,
}

struct StagedPull {
    client: SyncClient,
    checkpoint: Option<SignedCheckpoint>,
    new_collection_keys: BTreeMap<(String, u64), Zeroizing<[u8; 32]>>,
}

struct SyncState {
    account: String,
    seeds: Zeroizing<[u8; 64]>,
    keys: DeviceKeys,
    client: SyncClient,
    collection_keys: BTreeMap<(String, u64), Zeroizing<[u8; 32]>>,
    staged_pull: Option<StagedPull>,
}

// ---- helpers -------------------------------------------------------------------------------------

/// Reads a NUL-terminated UTF-8 string bounded by `MAX_SYNC_INPUT_BYTES`.
///
/// # Safety
///
/// `pointer` is null or points to a NUL-terminated string that stays valid and unchanged for `'a`.
unsafe fn sync_text<'a>(pointer: *const c_char) -> Result<&'a str, Failure> {
    if pointer.is_null() {
        return Err(Failure::malformed("argument"));
    }
    // SAFETY: not null (checked above); the caller promises a NUL-terminated string valid for `'a`.
    let c_text = unsafe { CStr::from_ptr(pointer) };
    let text = c_text
        .to_str()
        .map_err(|_| Failure::malformed("text is not UTF-8"))?;
    if text.len() > MAX_SYNC_INPUT_BYTES {
        return Err(Failure::malformed("text is too long"));
    }
    Ok(text)
}

/// Mutable borrow of a pairing handle.
///
/// # Safety
///
/// `handle` is null or a live pointer returned by `rkvp_pair_join_begin`, used exclusively by this call.
unsafe fn pairing_mut<'a>(
    handle: *mut RkvpPairingSession,
) -> Result<&'a mut Joiner, Failure> {
    if handle.is_null() {
        return Err(Failure::malformed("pairing session"));
    }
    // SAFETY: not null; allocated by `Box::into_raw(Box<Joiner>)` and exclusively borrowed here.
    Ok(unsafe { &mut *handle.cast::<Joiner>() })
}

/// Shared borrow of a recovery handle.
///
/// # Safety
///
/// `handle` is null or a live pointer returned by `rkvp_recovery_begin`, not concurrently closed.
unsafe fn recovery_ref<'a>(
    handle: *const RkvpRecoverySession,
) -> Result<&'a RecoveryState, Failure> {
    if handle.is_null() {
        return Err(Failure::malformed("recovery session"));
    }
    // SAFETY: not null; allocated by `Box::into_raw(Box<RecoveryState>)` and shared-borrowed here.
    Ok(unsafe { &*handle.cast::<RecoveryState>() })
}

/// Shared borrow of a sync handle.
///
/// # Safety
///
/// `handle` is null or a live pointer returned by `rkvp_sync_session_open`, not concurrently mutated.
unsafe fn sync_ref<'a>(handle: *const RkvpSyncSession) -> Result<&'a SyncState, Failure> {
    if handle.is_null() {
        return Err(Failure::malformed("sync session"));
    }
    // SAFETY: not null; allocated by `Box::into_raw(Box<SyncState>)` and shared-borrowed here.
    Ok(unsafe { &*handle.cast::<SyncState>() })
}

/// Mutable borrow of a sync handle.
///
/// # Safety
///
/// `handle` is null or a live pointer returned by `rkvp_sync_session_open`, used exclusively by this call.
unsafe fn sync_mut<'a>(handle: *mut RkvpSyncSession) -> Result<&'a mut SyncState, Failure> {
    if handle.is_null() {
        return Err(Failure::malformed("sync session"));
    }
    // SAFETY: not null; allocated by `Box::into_raw(Box<SyncState>)` and exclusively borrowed here.
    Ok(unsafe { &mut *handle.cast::<SyncState>() })
}


// ---- Pairing (New Device Join) -------------------------------------------------------------------
// The logic is `rightkit_vault_provider::pairing::Joiner`; these read the arguments and publish the reply.

/// Begins pairing as a new device: generates Ed25519 + X25519 device keys inside Rust, starts a
/// `rightkit_vault_sync::NewDeviceSession`, and returns the `/v2/pair/{slot}/messages` request JSON
/// (`signKey`, `encKey`, `commit`) plus an opaque session handle.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 JSON object; `out_session` points to writable memory
/// for one pointer; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_begin(
    request_json: *const c_char,
    out_session: *mut *mut RkvpPairingSession,
    out: *mut RkvpBuffer,
) -> i32 {
    if !out_session.is_null() {
        // SAFETY: not null; writable for one pointer by caller contract.
        unsafe { out_session.write(std::ptr::null_mut()) };
    }
    // SAFETY: `out` is null or writable for one `RkvpBuffer` by caller contract.
    unsafe { clear(out) };
    run(|| {
        if out_session.is_null() || out.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: caller promises a NUL-terminated UTF-8 string valid for the call.
        let raw = unsafe { sync_text(request_json) }?;
        let (state, reply_bytes) = Joiner::begin(raw)?;
        let handle = Box::into_raw(Box::new(state)).cast::<RkvpPairingSession>();
        // SAFETY: `out` is non-null and writable by caller contract.
        if let Err(err) = unsafe { publish(out, reply_bytes) } {
            // SAFETY: `handle` was just created by `Box::into_raw` and has not been exposed.
            drop(unsafe { Box::from_raw(handle.cast::<Joiner>()) });
            return Err(err);
        }
        // SAFETY: `out_session` is non-null and writable by caller contract.
        unsafe { out_session.write(handle) };
        Ok(())
    })
}

/// Closes and zeroizes a pairing session handle. NULL is ignored.
///
/// # Safety
///
/// `session` is NULL or a live handle returned by `rkvp_pair_join_begin`, not concurrently used.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_close(session: *mut RkvpPairingSession) {
    if session.is_null() {
        return;
    }
    let _dropped = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: non-null handle created by `Box::into_raw` in `rkvp_pair_join_begin`.
        drop(unsafe { Box::from_raw(session.cast::<Joiner>()) });
    }));
}

/// Processes the approver's offer and derives the `rk-pair/1` SAS `pairing_code` (with
/// `host_binding`) and the `reveal` message (`{"nonceNew": "..."}`).
///
/// # Safety
///
/// `session` is a live handle; `offer_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_receive_offer(
    session: *mut RkvpPairingSession,
    offer_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { pairing_mut(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let reply = state.receive_offer(unsafe { sync_text(offer_json) })?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Checks the user-entered 6-digit SAS code in constant time against the session's derived code.
/// Returns `RKVP_NOT_VERIFIED` (12) on mismatch while attempts remain, and `RKVP_DENIED` (10) once
/// `MAX_WRONG_CODES` (3) mismatches burn the session.
///
/// # Safety
///
/// `session` is a live handle; `code` is a NUL-terminated UTF-8 string; `out` is writable for one
/// `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_confirm_code(
    session: *mut RkvpPairingSession,
    code: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { pairing_mut(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let reply = state.confirm_code(unsafe { sync_text(code) })?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Verifies the approver's draft enrollment `RosterEntry` against this pairing session and signs it
/// with the new device's Ed25519 key.
///
/// # Safety
///
/// `session` is a live handle; `draft_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_countersign(
    session: *mut RkvpPairingSession,
    draft_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { pairing_mut(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let reply = state.countersign(unsafe { sync_text(draft_json) })?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Verifies the signed roster from the SAS-confirmed root device, opens the real sealed
/// `EnrollTranscript` bundle using this device's X25519 secret key, and returns the Account Root
/// Key, device signing/encryption seeds, vault header JSON, and initial verified sync snapshot in a
/// Rust-zeroized buffer (`rkvp_buffer_free`).
///
/// # Safety
///
/// `session` is a live handle; `bundle_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_pair_join_finish(
    session: *mut RkvpPairingSession,
    bundle_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { pairing_mut(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let reply_bytes = state.finish(unsafe { sync_text(bundle_json) })?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, reply_bytes) }
    })
}

// ---- Recovery ------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryBeginInput {
    account: String,
    recovery_code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryChallengeInput {
    challenge: String,
    audience: String,
    #[serde(alias = "expiresAt", alias = "expires_at")]
    expires_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryBundlePayload {
    #[serde(default)]
    meta: Value,
    roster: Vec<Value>,
    generation: u64,
    #[serde(default)]
    statements: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryPrepareInput {
    bundle: RecoveryBundlePayload,
    root_device: String,
    #[serde(default)]
    kit_generation: u64,
}

/// Begins access recovery: canonicalizes the `RPR1` recovery code, derives lookup id and Ed25519
/// recovery verifier via `rightkit_vault_sync::RecoveryKeys`, generates new device keys, and
/// returns the `/v2/recovery/challenge` request body plus an opaque recovery session handle.
///
/// # Safety
///
/// `request_json` is a NUL-terminated UTF-8 JSON object; `out_session` points to writable memory
/// for one pointer; `out` points to writable memory for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_recovery_begin(
    request_json: *const c_char,
    out_session: *mut *mut RkvpRecoverySession,
    out: *mut RkvpBuffer,
) -> i32 {
    if !out_session.is_null() {
        // SAFETY: not null; writable for one pointer by caller contract.
        unsafe { out_session.write(std::ptr::null_mut()) };
    }
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        if out_session.is_null() || out.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(request_json) }?;
        let input: RecoveryBeginInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("recovery begin json"))?;
        let code = Zeroizing::new(input.recovery_code);
        let recovery_keys = RecoveryKeys::derive(&code, &input.account)
            .map_err(|_| Failure::malformed("recovery code or account"))?;
        let (seeds, device_keys) = generate_device_seeds()?;
        let reply = json!({
            "account": &input.account,
            "device_id": device_keys.id().as_str(),
            "lookup": recovery_keys.lookup_id(),
            "verifier": recovery_keys.verifier_hex(),
            "challenge_request": {
                "account": &input.account,
                "lookup": recovery_keys.lookup_id(),
            },
        });
        let reply_bytes = json_bytes(&reply)?;
        let state = RecoveryState {
            account: input.account,
            code,
            recovery_keys,
            seeds,
            device_keys,
        };
        let handle = Box::into_raw(Box::new(state)).cast::<RkvpRecoverySession>();
        // SAFETY: `out` is non-null and writable by caller contract.
        if let Err(err) = unsafe { publish(out, reply_bytes) } {
            // SAFETY: `handle` was just created and not yet exposed to the caller.
            drop(unsafe { Box::from_raw(handle.cast::<RecoveryState>()) });
            return Err(err);
        }
        // SAFETY: `out_session` is non-null and writable by caller contract.
        unsafe { out_session.write(handle) };
        Ok(())
    })
}

/// Closes and zeroizes a recovery session handle. NULL is ignored.
///
/// # Safety
///
/// `session` is NULL or a live handle returned by `rkvp_recovery_begin`, not concurrently used.
#[no_mangle]
pub unsafe extern "C" fn rkvp_recovery_close(session: *mut RkvpRecoverySession) {
    if session.is_null() {
        return;
    }
    let _dropped = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: non-null handle created by `Box::into_raw` in `rkvp_recovery_begin`.
        drop(unsafe { Box::from_raw(session.cast::<RecoveryState>()) });
    }));
}

/// Signs the `/v2/recovery/challenge` response using `RecoveryKeys::sign_proof` and returns the
/// exact `/v2/recovery/session` request JSON (`{account, lookup, challenge, signature}`).
///
/// # Safety
///
/// `session` is a live handle; `challenge_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_recovery_sign_proof(
    session: *const RkvpRecoverySession,
    challenge_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises a live handle.
        let state = unsafe { recovery_ref(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(challenge_json) }?;
        let input: RecoveryChallengeInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("recovery challenge json"))?;
        if hex_array::<32>(&input.challenge).is_none() || !input.audience.starts_with("https://") {
            return Err(Failure::malformed("recovery challenge fields"));
        }
        let message = format!(
            "rightpass-recovery/1\n{}\n{}\n{}\n{}\n{}",
            state.account,
            state.recovery_keys.lookup_id(),
            input.challenge,
            input.audience,
            input.expires_at
        );
        let signature = state
            .recovery_keys
            .sign_proof(&message)
            .map_err(|e| map_sync_error(&e))?;
        let signature_hex = hex_encode(&signature);
        let reply = json!({
            "signature": &signature_hex,
            "session_request": {
                "account": &state.account,
                "lookup": state.recovery_keys.lookup_id(),
                "challenge": &input.challenge,
                "signature": &signature_hex,
            },
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Verifies the `/v2/recovery/bundle` signed roster from the Emergency Kit root device, checks
/// recovery generation rollback, derives the recovery code's device keys from `(code, root_key,
/// account)`, builds a real signed + countersigned `RosterEntry` via `enroll_with_recovery`,
/// generates a fresh replacement recovery code, and returns the exact `/v2/recovery/enroll` wire
/// object (`entry` and `statement` as real JSON objects, `newVerifier`) plus the new device's
/// private seeds and initial verified sync snapshot in a Rust-zeroized buffer.
///
/// # Safety
///
/// `session` is a live handle; `root_key` points to `root_key_len` readable bytes (32 bytes);
/// `bundle_json` is a NUL-terminated UTF-8 JSON object; `out` is writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_recovery_prepare_enroll(
    session: *const RkvpRecoverySession,
    root_key: *const u8,
    root_key_len: usize,
    bundle_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises a live handle.
        let state = unsafe { recovery_ref(session) }?;
        // SAFETY: caller promises `root_key_len` readable bytes.
        let key_slice = unsafe { bytes(root_key, root_key_len) }?;
        let key_arr = Zeroizing::new(
            <[u8; 32]>::try_from(key_slice)
                .map_err(|_| Failure::malformed("root key must be 32 bytes"))?,
        );
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(bundle_json) }?;
        let input: RecoveryPrepareInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("recovery bundle json"))?;
        if input.bundle.generation < input.kit_generation {
            return Err(Failure::with_status(
                "denied",
                "recovery generation rollback",
                Status::Denied,
            ));
        }
        let entries = parse_roster_entries(input.bundle.roster)?;
        if entries.is_empty() {
            return Err(Failure::with_status(
                "vault_format",
                "empty recovery roster",
                Status::VaultFormat,
            ));
        }
        // A device with no Emergency Kit anchors the list on its first entry. That is not taken on the server's word:
        // `enroll_with_recovery` below requires this code's device to be in the replayed list, and that device signed its
        // own entry over the chain up to it, with a key only the code and the root key derive.
        let named = input.root_device.trim();
        let root = if named.is_empty() {
            entries.first().map(|first| first.device.clone())
        } else {
            DeviceId::parse(named).ok()
        }
        .ok_or_else(|| Failure::malformed("root device"))?;
        let mut roster = Roster::new(&state.account, root.clone());
        for entry in &entries {
            roster.apply(entry).map_err(|e| map_sync_error(&e))?;
        }
        let recovery_device = recovery_device_keys(&state.code, &key_arr, &state.account)
            .map_err(|e| map_sync_error(&e))?;
        let enroll_entry = enroll_with_recovery(&roster, &recovery_device, &state.device_keys)
            .map_err(|e| map_sync_error(&e))?;
        roster
            .apply(&enroll_entry)
            .map_err(|e| map_sync_error(&e))?;

        let next_generation = input.bundle.generation.saturating_add(1);
        let new_code = generate_recovery_code().map_err(|_| Failure::internal("recovery code"))?;
        let new_keys = RecoveryKeys::derive(&new_code, &state.account)
            .map_err(|_| Failure::internal("recovery verifier"))?;
        let device_id = state.device_keys.id().as_str();
        let (sign_seed, enc_seed) = split_seeds(&state.seeds)?;
        let sync_keys = device_keys_from_seeds(&state.seeds)?;
        let snapshot = initial_snapshot(&state.account, sync_keys, &root, &roster)?;
        let snapshot_json =
            serde_json::to_string(&snapshot).map_err(|_| Failure::internal("snapshot json"))?;

        let reply = RecoveryPrepareReply {
            account: &state.account,
            device_id,
            root_device: root.as_str(),
            generation: next_generation,
            roster_seq: roster.head_seq(),
            roster_hash: hex_encode(&roster.head_hash()),
            enroll_request: RecoveryEnrollRequestWire {
                entry: &enroll_entry,
                statement: RecoveryStatementWire {
                    v: 1,
                    generation: next_generation,
                    device: device_id,
                },
                new_verifier: new_keys.verifier_hex(),
            },
            new_recovery_code: SecretJsonString::from_zeroizing(new_code),
            device_sign_seed_b64: SecretJsonString::new(base64_encode(sign_seed)),
            device_enc_seed_b64: SecretJsonString::new(base64_encode(enc_seed)),
            meta: &input.bundle.meta,
            statements: &input.bundle.statements,
            sync_snapshot_json: &snapshot_json,
        };
        let reply_bytes = serialize_secret_json(&reply)?;
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, reply_bytes) }
    })
}

// ---- Sync & Verified Revocation ------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceChallengeInput {
    challenge: String,
    audience: String,
    #[serde(alias = "expiresAt", alias = "expires_at")]
    expires_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StagePullInput {
    #[serde(default)]
    roster_entries: Vec<Value>,
    #[serde(default)]
    log_page: Option<OpPage>,
    #[serde(default)]
    checkpoints: Vec<SignedCheckpoint>,
    #[serde(default)]
    wraps: Vec<KeyWrap>,
    #[serde(default)]
    http_status: Option<u16>,
    #[serde(default)]
    error_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CollectionKeyInput {
    collection: String,
    epoch: u64,
    key_b64: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteOpInput {
    collection: String,
    item: String,
    kind: String,
    #[serde(default)]
    ciphertext_b64: Option<String>,
    #[serde(default)]
    resolve: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparePushInput {
    #[serde(default)]
    collection_keys: Vec<CollectionKeyInput>,
    #[serde(default)]
    writes: Vec<WriteOpInput>,
    #[serde(default)]
    max_push_ops: Option<usize>,
    #[serde(default)]
    max_push_bytes: Option<usize>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum WirePushOutcome {
    Accepted {
        server_seq: u64,
        link: String,
    },
    /// Where the server already holds it does not matter: the next pull settles every position.
    Duplicate {
        link: String,
    },
    Rejected {
        permanent: bool,
        code: String,
        #[serde(default)]
        message: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyPushResponseInput {
    #[serde(default)]
    pushed_ops: Vec<PushItem>,
    #[serde(default)]
    outcomes: Vec<WirePushOutcome>,
    #[serde(default)]
    http_status: Option<u16>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    roster_entries: Vec<Value>,
}

#[derive(Serialize)]
struct VerifiedOpOut<'a> {
    server_seq: u64,
    op_id: &'a str,
    account: &'a str,
    device: &'a str,
    counter: u64,
    collection: &'a str,
    item: &'a str,
    revision: &'a str,
    parents: &'a [String],
    kind: OpKind,
    key_epoch: u64,
    roster_seq: u64,
    ciphertext_hash: String,
    ciphertext_b64: String,
}

/// In-memory sans-IO `SyncServer` feeding a single server response batch into `SyncClient::sync`.
struct StagedPullServer {
    roster_entries: Vec<RosterEntry>,
    roster_served: Cell<bool>,
    log_page: Option<OpPage>,
    log_error: Option<TransportError>,
    ops_served: Cell<bool>,
    current_cursor: u64,
    current_link: Hash,
    last_cp_seq: u64,
    checkpoints: Vec<SignedCheckpoint>,
    wraps: Vec<KeyWrap>,
    captured_checkpoint: RefCell<Option<SignedCheckpoint>>,
}

impl SyncServer for StagedPullServer {
    fn roster_since(
        &self,
        _after_seq: u64,
    ) -> core::result::Result<Vec<RosterEntry>, TransportError> {
        if self.roster_served.replace(true) {
            return Ok(Vec::new());
        }
        Ok(self.roster_entries.clone())
    }

    fn roster_append(
        &self,
        _entry: &RosterEntry,
    ) -> core::result::Result<AppendOutcome, TransportError> {
        Ok(AppendOutcome::SeqTaken)
    }

    fn ops_since(
        &self,
        _cursor: u64,
        _limit: usize,
        _device: &DeviceId,
    ) -> core::result::Result<OpPage, TransportError> {
        if let Some(error) = &self.log_error {
            return Err(error.clone());
        }
        let Some(page) = &self.log_page else {
            return Ok(OpPage {
                ops: Vec::new(),
                head_seq: self.current_cursor,
                head_link: self.current_link,
                prev_link: self.current_link,
                more: false,
                floor: self.last_cp_seq,
                account_floor: 0,
            });
        };
        if !self.ops_served.replace(true) {
            return Ok(page.clone());
        }
        // Second call happens only when `page.more == true`: terminate this single-page pull
        // cleanly without claiming `applied == head_seq`, so no premature checkpoint is emitted.
        let mut link = page.prev_link;
        for served in &page.ops {
            link = chain_link(&link, served.server_seq, &served.op.envelope_hash());
        }
        Ok(OpPage {
            ops: Vec::new(),
            head_seq: page.head_seq,
            head_link: page.head_link,
            prev_link: link,
            more: false,
            floor: page.floor,
            account_floor: page.account_floor,
        })
    }

    fn ops_push(&self, ops: &[PushItem]) -> core::result::Result<Vec<PushOutcome>, TransportError> {
        Ok(ops
            .iter()
            .map(|_| PushOutcome::Rejected {
                permanent: false,
                code: RefusalCode::Other("deferred".to_string()),
                reason: "pull staging does not push".to_string(),
            })
            .collect())
    }

    fn checkpoint_put(
        &self,
        checkpoint: &SignedCheckpoint,
    ) -> core::result::Result<(), TransportError> {
        *self.captured_checkpoint.borrow_mut() = Some(checkpoint.clone());
        Ok(())
    }

    fn checkpoints(&self) -> core::result::Result<Vec<SignedCheckpoint>, TransportError> {
        Ok(self.checkpoints.clone())
    }

    fn wraps_put(&self, _wraps: &[KeyWrap]) -> core::result::Result<(), TransportError> {
        Ok(())
    }

    fn wraps_for(
        &self,
        _recipient: &DeviceId,
    ) -> core::result::Result<Vec<KeyWrap>, TransportError> {
        Ok(self.wraps.clone())
    }
}

fn clone_sync_client(state: &SyncState) -> Result<SyncClient, Failure> {
    let keys = device_keys_from_seeds(&state.seeds)?;
    let snap = state.client.snapshot();
    let mut cloned = SyncClient::restore(&state.account, keys, SyncConfig::default(), &snap)
        .map_err(|e| map_sync_error(&e))?;
    for ((collection, epoch), key) in &state.collection_keys {
        cloned
            .load_collection_key(collection, *epoch, key)
            .map_err(|e| map_sync_error(&e))?;
    }
    Ok(cloned)
}

fn current_chain_link(snap: &Snapshot) -> Result<Hash, Failure> {
    match snap.links.last() {
        Some(hex) => hex_array::<32>(hex)
            .ok_or_else(|| Failure::with_status("vault_format", "chain link", Status::VaultFormat)),
        None => Ok(ZERO_HASH),
    }
}

fn verified_revocation_info(client: &SyncClient) -> Option<(String, u64)> {
    let record = client.confirmed_roster().device(client.id())?;
    let rev = record.revoked.as_ref()?;
    Some((rev.by.as_str().to_string(), rev.roster_seq))
}

fn transport_error_for_log(
    http_status: Option<u16>,
    error_code: Option<&str>,
) -> Option<TransportError> {
    if error_code == Some("device_revoked") {
        return Some(TransportError::Refused {
            code: RefusalCode::DeviceRevoked,
            message: "server claimed device_revoked".to_string(),
        });
    }
    let status = http_status?;
    if (200..300).contains(&status) {
        return None;
    }
    let body = match error_code {
        Some(code) => json!({ "error": { "code": code, "message": code } })
            .to_string()
            .into_bytes(),
        None => Vec::new(),
    };
    Some(error_for_status(Route::Log, status, &body, None))
}

/// Opens a sans-IO `RkvpSyncSession` backed by `rightkit_vault_sync::SyncClient`.
/// If `snapshot_json` is non-NULL, restores and re-verifies the persisted `Snapshot`; otherwise
/// initializes a fresh joined client anchored to `root_device`.
///
/// # Safety
///
/// `account` is a NUL-terminated UTF-8 string; `root_device` is NULL (when `snapshot_json` is
/// supplied) or NUL-terminated UTF-8; `sign_seed` and `enc_seed` point to 32 readable bytes each;
/// `snapshot_json` is NULL or NUL-terminated UTF-8 JSON; `out_session` is writable for one pointer.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_session_open(
    account: *const c_char,
    root_device: *const c_char,
    sign_seed: *const u8,
    sign_seed_len: usize,
    enc_seed: *const u8,
    enc_seed_len: usize,
    snapshot_json: *const c_char,
    out_session: *mut *mut RkvpSyncSession,
) -> i32 {
    if !out_session.is_null() {
        // SAFETY: not null; writable for one pointer by caller contract.
        unsafe { out_session.write(std::ptr::null_mut()) };
    }
    run(|| {
        if out_session.is_null() {
            return Err(Failure::malformed("argument"));
        }
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let account_str = unsafe { sync_text(account) }?;
        // SAFETY: caller promises `sign_seed_len` readable bytes.
        let sign_slice = unsafe { bytes(sign_seed, sign_seed_len) }?;
        // SAFETY: caller promises `enc_seed_len` readable bytes.
        let enc_slice = unsafe { bytes(enc_seed, enc_seed_len) }?;
        if sign_slice.len() != 32 || enc_slice.len() != 32 {
            return Err(Failure::malformed("device seeds must be 32 bytes each"));
        }
        let mut seeds = Zeroizing::new([0u8; 64]);
        for (dst, src) in seeds
            .iter_mut()
            .zip(sign_slice.iter().chain(enc_slice.iter()))
        {
            *dst = *src;
        }
        let keys = device_keys_from_seeds(&seeds)?;
        let client_keys = device_keys_from_seeds(&seeds)?;

        let client = if snapshot_json.is_null() {
            // SAFETY: caller promises a NUL-terminated UTF-8 string when snapshot is null.
            let root_str = unsafe { sync_text(root_device) }?;
            let root =
                DeviceId::parse(root_str.trim()).map_err(|_| Failure::malformed("root device"))?;
            SyncClient::join(account_str, client_keys, root, SyncConfig::default())
                .map_err(|e| map_sync_error(&e))?
        } else {
            // SAFETY: non-null NUL-terminated UTF-8 string by caller contract.
            let snap_raw = unsafe { sync_text(snapshot_json) }?;
            let snap: Snapshot = serde_json::from_str(snap_raw).map_err(|_| {
                Failure::with_status("vault_format", "sync snapshot json", Status::VaultFormat)
            })?;
            SyncClient::restore(account_str, client_keys, SyncConfig::default(), &snap)
                .map_err(|e| map_sync_error(&e))?
        };

        let state = SyncState {
            account: account_str.to_string(),
            seeds,
            keys,
            client,
            collection_keys: BTreeMap::new(),
            staged_pull: None,
        };
        let handle = Box::into_raw(Box::new(state)).cast::<RkvpSyncSession>();
        // SAFETY: `out_session` is non-null and writable by caller contract.
        unsafe { out_session.write(handle) };
        Ok(())
    })
}

/// Closes and zeroizes a sync session handle. NULL is ignored.
///
/// # Safety
///
/// `session` is NULL or a live handle returned by `rkvp_sync_session_open`, not concurrently used.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_session_close(session: *mut RkvpSyncSession) {
    if session.is_null() {
        return;
    }
    let _dropped = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: non-null handle created by `Box::into_raw` in `rkvp_sync_session_open`.
        drop(unsafe { Box::from_raw(session.cast::<SyncState>()) });
    }));
}

/// Exports the committed sync state snapshot (never uncommitted staged pull state) as JSON.
///
/// # Safety
///
/// `session` is a live handle; `out` is writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_session_snapshot(
    session: *const RkvpSyncSession,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises a live handle.
        let state = unsafe { sync_ref(session) }?;
        let snap = state.client.snapshot();
        let root_device = snap.root.as_str().to_string();
        let revoked = verified_revocation_info(&state.client);
        let reply = json!({
            "account": &state.account,
            "device_id": state.client.id().as_str(),
            "root_device": root_device,
            "roster_seq": state.client.confirmed_roster().head_seq(),
            "applied_seq": state.client.applied_seq(),
            "is_member": state.client.is_member(),
            "self_revoked": revoked.is_some(),
            "snapshot": snap,
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Signs a `/v2/device/challenge` response with this device's Ed25519 signing key via
/// `rightkit_vault_sync::sign_session` and returns the `/v2/device/session` request JSON.
///
/// # Safety
///
/// `session` is a live handle; `challenge_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_sign_session_challenge(
    session: *const RkvpSyncSession,
    challenge_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises a live handle.
        let state = unsafe { sync_ref(session) }?;
        if verified_revocation_info(&state.client).is_some() {
            return Err(Failure::with_status(
                "denied",
                "device is revoked",
                Status::Denied,
            ));
        }
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(challenge_json) }?;
        let input: DeviceChallengeInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("device challenge json"))?;
        let challenge = hex_array::<32>(&input.challenge)
            .ok_or_else(|| Failure::malformed("challenge must be 32 hex bytes"))?;
        let asked = SessionChallenge {
            challenge,
            audience: input.audience,
            expires_at: input.expires_at,
        };
        let signature =
            sign_session(&state.keys, &state.account, &asked).map_err(|e| map_sync_error(&e))?;
        let reply = json!({
            "account": &state.account,
            "device": state.keys.id().as_str(),
            "challenge": &input.challenge,
            "signature": hex_encode(&signature),
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Builds the next `/v2/sync/roster`, `/v2/sync/log`, and `/v2/sync/checkpoints` pull paths from
/// the session's committed cursor.
///
/// # Safety
///
/// `session` is a live handle; `out` is writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_pull_request(
    session: *const RkvpSyncSession,
    limit: usize,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises a live handle.
        let state = unsafe { sync_ref(session) }?;
        if verified_revocation_info(&state.client).is_some() {
            return Err(Failure::with_status(
                "denied",
                "device is revoked",
                Status::Denied,
            ));
        }
        let page_limit = if limit == 0 {
            DEFAULT_PULL_LIMIT
        } else {
            limit.min(500)
        };
        let roster_after = state.client.confirmed_roster().head_seq();
        let log_after = state.client.applied_seq();
        let device = state.client.id().as_str();
        let reply = json!({
            "roster_path": format!("/v2/sync/roster?after={roster_after}"),
            "log_path": format!("/v2/sync/log?after={log_after}&limit={page_limit}&device={device}"),
            "checkpoints_path": "/v2/sync/checkpoints",
            "challenge_request": {
                "account": &state.account,
                "device": device,
            },
            "roster_after": roster_after,
            "log_after": log_after,
            "device_id": device,
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Verifies a pulled roster + log page + checkpoint response on a staged `SyncClient` clone without
/// advancing the session's committed cursor or releasing a signed checkpoint yet.
///
/// * Returns `status: "revoked"` with `verified_revoked: true` ONLY when the Rust-verified signed
///   roster from the pinned root proves this device was revoked by an active member.
/// * Returns `status: "server_contradicts_roster"` or `"unverified_refusal"` with
///   `verified_revoked: false` when the server returned HTTP 403/410 or `device_revoked` without a
///   valid signed roster revocation.
/// * Returns `status: "ok"` with verified ops to apply locally; the caller MUST then invoke
///   `rkvp_sync_confirm_apply` after local apply succeeds to commit the cursor and obtain any
///   signed `Checkpoint`.
///
/// # Safety
///
/// `session` is a live handle; `response_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_stage_pull(
    session: *mut RkvpSyncSession,
    response_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { sync_mut(session) }?;
        state.staged_pull = None;

        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(response_json) }?;
        let input: StagePullInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("stage pull json"))?;
        let roster_entries = parse_roster_entries(input.roster_entries)?;
        let prev_applied_seq = state.client.applied_seq();
        let current_snap = state.client.snapshot();
        let current_link = current_chain_link(&current_snap)?;
        let page_more = input.log_page.as_ref().is_some_and(|p| p.more);
        let log_error = transport_error_for_log(input.http_status, input.error_code.as_deref());

        let mut staged = clone_sync_client(state)?;
        let server = StagedPullServer {
            roster_entries,
            roster_served: Cell::new(false),
            log_page: input.log_page,
            log_error,
            ops_served: Cell::new(false),
            current_cursor: prev_applied_seq,
            current_link,
            last_cp_seq: current_snap.last_cp_seq,
            checkpoints: input.checkpoints,
            wraps: input.wraps,
            captured_checkpoint: RefCell::new(None),
        };

        match staged.sync(&server, 0) {
            Ok(report) => {
                let staged_snap = staged.snapshot();
                let refused_ids: BTreeSet<&str> = report
                    .refused_ops
                    .iter()
                    .map(|(id, _)| id.as_str())
                    .collect();
                let mut new_ops: Vec<&rightkit_vault_sync::SnapshotOp> = staged_snap
                    .ops
                    .iter()
                    .filter(|item| {
                        item.server_seq.is_some_and(|seq| seq > prev_applied_seq)
                            && !refused_ids.contains(item.op.op_id.as_str())
                    })
                    .collect();
                new_ops.sort_by_key(|item| item.server_seq.unwrap_or(0));

                let ops_out: Vec<VerifiedOpOut<'_>> = new_ops
                    .iter()
                    .map(|item| VerifiedOpOut {
                        server_seq: item.server_seq.unwrap_or(0),
                        op_id: &item.op.op_id,
                        account: &item.op.account,
                        device: item.op.device.as_str(),
                        counter: item.op.counter,
                        collection: &item.op.collection,
                        item: &item.op.item,
                        revision: &item.op.revision,
                        parents: &item.op.parents,
                        kind: item.op.kind,
                        key_epoch: item.op.key_epoch,
                        roster_seq: item.op.roster_seq,
                        ciphertext_hash: hex_encode(&item.op.ciphertext_hash),
                        ciphertext_b64: base64_encode(&item.op.ciphertext),
                    })
                    .collect();

                let mut new_collection_keys = BTreeMap::new();
                for collection in staged.key_book().collections() {
                    for epoch in staged.key_book().epochs(&collection) {
                        if let Some(key) = staged.key_book().key(&collection, epoch) {
                            let _prev = new_collection_keys
                                .insert((collection.clone(), epoch), Zeroizing::new(*key));
                        }
                    }
                }

                let checkpoint = server.captured_checkpoint.into_inner();
                let checkpoint_ready = checkpoint.is_some();
                let next_cursor = staged.applied_seq();
                let refused_out: Vec<Value> = report
                    .refused_ops
                    .iter()
                    .map(|(id, reason)| json!({ "op_id": id, "reason": reason.as_str() }))
                    .collect();
                let conflicts_out: Vec<Value> = report
                    .conflicts
                    .iter()
                    .map(|(col, item)| json!({ "collection": col, "item": item }))
                    .collect();

                let reply = json!({
                    "status": "ok",
                    "verified_revoked": false,
                    "roster_entries_applied": report.roster_entries,
                    "applied_seq": prev_applied_seq,
                    "next_cursor": next_cursor,
                    "more": page_more,
                    "ops": ops_out,
                    "refused_ops": refused_out,
                    "conflicts": conflicts_out,
                    "checkpoint_ready": checkpoint_ready,
                });
                let reply_bytes = json_bytes(&reply)?;
                state.staged_pull = Some(StagedPull {
                    client: staged,
                    checkpoint,
                    new_collection_keys,
                });
                // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                unsafe { publish(out, reply_bytes) }
            }
            Err(SyncError::SelfRevoked) => {
                let (revoked_by, revoked_roster_seq) = verified_revocation_info(&staged)
                    .ok_or_else(|| Failure::internal("verified revocation record"))?;
                // Commit verified revocation roster so subsequent calls refuse immediately.
                state.client = staged;
                let reply = json!({
                    "status": "revoked",
                    "verified_revoked": true,
                    "revoked_by": revoked_by,
                    "revoked_roster_seq": revoked_roster_seq,
                    "applied_seq": prev_applied_seq,
                    "next_cursor": prev_applied_seq,
                    "more": false,
                    "ops": [],
                    "refused_ops": [],
                    "conflicts": [],
                    "checkpoint_ready": false,
                });
                // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                unsafe { publish(out, json_bytes(&reply)?) }
            }
            Err(SyncError::ServerContradictsRoster) => {
                let reply = json!({
                    "status": "server_contradicts_roster",
                    "verified_revoked": false,
                    "applied_seq": prev_applied_seq,
                    "next_cursor": prev_applied_seq,
                    "more": false,
                    "ops": [],
                    "refused_ops": [],
                    "conflicts": [],
                    "checkpoint_ready": false,
                });
                // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                unsafe { publish(out, json_bytes(&reply)?) }
            }
            Err(SyncError::Transport(TransportError::Refused { code, .. })) => {
                let reply = json!({
                    "status": "unverified_refusal",
                    "verified_revoked": false,
                    "refusal_code": code.to_string(),
                    "applied_seq": prev_applied_seq,
                    "next_cursor": prev_applied_seq,
                    "more": false,
                    "ops": [],
                    "refused_ops": [],
                    "conflicts": [],
                    "checkpoint_ready": false,
                });
                // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                unsafe { publish(out, json_bytes(&reply)?) }
            }
            Err(other) => Err(map_sync_error(&other)),
        }
    })
}

/// Commits or discards the staged pull from `rkvp_sync_stage_pull`.
///
/// * When `applied_ok == 1`, advances the committed cursor/snapshot and returns any Rust-signed
///   `checkpoint_request` (`{"checkpoint": <SignedCheckpoint>}`) ready to POST to
///   `/v2/sync/checkpoints`.
/// * When `applied_ok == 0`, discards the staged pull, leaves the cursor and snapshot unchanged,
///   and emits no checkpoint (`checkpoint_request: null`).
///
/// # Safety
///
/// `session` is a live handle; `out` is writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_confirm_apply(
    session: *mut RkvpSyncSession,
    applied_ok: u8,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { sync_mut(session) }?;
        let staged = state
            .staged_pull
            .take()
            .ok_or_else(|| Failure::malformed("no staged pull"))?;
        if applied_ok == 1 {
            state.client = staged.client;
            for (k, v) in staged.new_collection_keys {
                let _prev = state.collection_keys.insert(k, v);
            }
            let checkpoint_request = staged
                .checkpoint
                .map(|checkpoint| json!({ "checkpoint": checkpoint }));
            let reply = json!({
                "committed": true,
                "applied_seq": state.client.applied_seq(),
                "roster_seq": state.client.confirmed_roster().head_seq(),
                "checkpoint_request": checkpoint_request,
                "snapshot": state.client.snapshot(),
            });
            // SAFETY: `out` is null or writable for one `RkvpBuffer`.
            return unsafe { publish(out, json_bytes(&reply)?) };
        }
        let reply = json!({
            "committed": false,
            "applied_seq": state.client.applied_seq(),
            "roster_seq": state.client.confirmed_roster().head_seq(),
            "checkpoint_request": Value::Null,
            "snapshot": state.client.snapshot(),
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Queues local encrypted writes/tombstones through `SyncClient::put` / `delete` / `resolve`
/// (producing real `SignedOp`s with `item`, `revision`, `parents`, `kind`, `ciphertext_hash`,
/// `ciphertext`, `signature`, `op_id`) and returns chunked `/v2/sync/log/push` request batches.
///
/// # Safety
///
/// `session` is a live handle; `request_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_prepare_push(
    session: *mut RkvpSyncSession,
    request_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { sync_mut(session) }?;
        if !state.client.is_member() {
            return Err(Failure::with_status(
                "denied",
                "device is not an active member",
                Status::Denied,
            ));
        }
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(request_json) }?;
        let input: PreparePushInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("prepare push json"))?;

        for ck in input.collection_keys {
            let decoded = base64_decode(&ck.key_b64)
                .ok_or_else(|| Failure::malformed("collection key base64"))?;
            let key = Zeroizing::new(
                <[u8; 32]>::try_from(decoded)
                    .map_err(|_| Failure::malformed("collection key must be 32 bytes"))?,
            );
            state
                .client
                .load_collection_key(&ck.collection, ck.epoch, &key)
                .map_err(|e| map_sync_error(&e))?;
            let _prev = state.collection_keys.insert((ck.collection, ck.epoch), key);
        }

        let mut receipts = Vec::with_capacity(input.writes.len());
        for write in input.writes {
            let receipt = match write.kind.as_str() {
                "put" => {
                    let b64 = write
                        .ciphertext_b64
                        .as_deref()
                        .ok_or_else(|| Failure::malformed("put requires ciphertext_b64"))?;
                    let ciphertext = base64_decode(b64)
                        .ok_or_else(|| Failure::malformed("ciphertext base64"))?;
                    if write.resolve {
                        state
                            .client
                            .resolve(&write.collection, &write.item, Some(ciphertext))
                            .map_err(|e| map_sync_error(&e))?
                    } else {
                        state
                            .client
                            .put(&write.collection, &write.item, ciphertext)
                            .map_err(|e| map_sync_error(&e))?
                    }
                }
                "delete" => {
                    if write.resolve {
                        state
                            .client
                            .resolve(&write.collection, &write.item, None)
                            .map_err(|e| map_sync_error(&e))?
                    } else {
                        state
                            .client
                            .delete(&write.collection, &write.item)
                            .map_err(|e| map_sync_error(&e))?
                    }
                }
                _ => return Err(Failure::malformed("unknown write kind")),
            };
            receipts.push(json!({
                "op_id": receipt.op_id,
                "revision": receipt.revision,
                "item": receipt.item,
            }));
        }

        let snap = state.client.snapshot();
        let me = state.client.id().clone();
        let mut queue: Vec<_> = snap
            .ops
            .iter()
            .filter(|s| s.server_seq.is_none() && s.op.device == me)
            .map(|s| s.op.clone())
            .collect();
        queue.sort_by_key(|op| op.counter);

        let mut next_seq = state.client.applied_seq();
        let mut prev = current_chain_link(&snap)?;
        let mut items = Vec::with_capacity(queue.len());
        for op in queue {
            let seq = next_seq
                .checked_add(1)
                .ok_or_else(|| Failure::internal("sequence overflow"))?;
            let link = chain_link(&prev, seq, &op.envelope_hash());
            items.push(PushItem {
                seq,
                prev_link: prev,
                op,
            });
            next_seq = seq;
            prev = link;
        }

        let max_ops = input.max_push_ops.unwrap_or(DEFAULT_MAX_PUSH_OPS).max(1);
        let max_bytes = input
            .max_push_bytes
            .unwrap_or(DEFAULT_MAX_PUSH_BYTES)
            .max(1);
        let mut batches = Vec::new();
        let mut start = 0usize;
        for end in push_chunks(&items, max_ops, max_bytes) {
            let chunk = items.get(start..end).unwrap_or_default();
            start = end;
            batches.push(json!({ "ops": chunk }));
        }

        let reply = json!({
            "push_path": "/v2/sync/log/push",
            "batches": batches,
            "receipts": receipts,
            "pending_count": items.len(),
            "snapshot": snap,
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}

/// Verifies `/v2/sync/log/push` outcomes against the client's expected chain positions and links
/// (detecting forks), and handles server `device_revoked` / HTTP 403/410 claims strictly against
/// the Rust-verified signed roster.
///
/// # Safety
///
/// `session` is a live handle; `response_json` is a NUL-terminated UTF-8 JSON object; `out` is
/// writable for one `RkvpBuffer`.
#[no_mangle]
pub unsafe extern "C" fn rkvp_sync_apply_push_response(
    session: *mut RkvpSyncSession,
    response_json: *const c_char,
    out: *mut RkvpBuffer,
) -> i32 {
    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
    unsafe { clear(out) };
    run(|| {
        // SAFETY: caller promises an exclusive live handle.
        let state = unsafe { sync_mut(session) }?;
        // SAFETY: caller promises a NUL-terminated UTF-8 string.
        let raw = unsafe { sync_text(response_json) }?;
        let input: ApplyPushResponseInput = serde_json::from_str(raw)
            .map_err(|_| Failure::malformed("apply push response json"))?;

        // If roster entries were supplied (e.g. re-fetched after a revocation claim), verify them first.
        if !input.roster_entries.is_empty() {
            let entries = parse_roster_entries(input.roster_entries)?;
            let mut staged = clone_sync_client(state)?;
            let current_snap = state.client.snapshot();
            let current_link = current_chain_link(&current_snap)?;
            let server = StagedPullServer {
                roster_entries: entries,
                roster_served: Cell::new(false),
                log_page: None,
                log_error: None,
                ops_served: Cell::new(false),
                current_cursor: state.client.applied_seq(),
                current_link,
                last_cp_seq: current_snap.last_cp_seq,
                checkpoints: Vec::new(),
                wraps: Vec::new(),
                captured_checkpoint: RefCell::new(None),
            };
            match staged.sync(&server, 0) {
                Ok(_) => {}
                Err(SyncError::SelfRevoked) => {
                    let (revoked_by, revoked_roster_seq) = verified_revocation_info(&staged)
                        .ok_or_else(|| Failure::internal("verified revocation record"))?;
                    state.client = staged;
                    let reply = json!({
                        "status": "revoked",
                        "verified_revoked": true,
                        "revoked_by": revoked_by,
                        "revoked_roster_seq": revoked_roster_seq,
                        "accepted": 0,
                        "duplicates": 0,
                        "conflicts": 0,
                        "rejected": [],
                        "needs_repull": false,
                    });
                    // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                    return unsafe { publish(out, json_bytes(&reply)?) };
                }
                Err(other) => return Err(map_sync_error(&other)),
            }
        }

        if let Some(status) = input.http_status {
            if !(200..300).contains(&status) {
                let status_label = if input.error_code.as_deref() == Some("device_revoked") {
                    "server_contradicts_roster"
                } else {
                    "unverified_refusal"
                };
                let reply = json!({
                    "status": status_label,
                    "verified_revoked": false,
                    "accepted": 0,
                    "duplicates": 0,
                    "conflicts": 0,
                    "rejected": [],
                    "needs_repull": false,
                });
                // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                return unsafe { publish(out, json_bytes(&reply)?) };
            }
        }

        if input.outcomes.len() != input.pushed_ops.len() {
            return Err(Failure::malformed(
                "outcomes length does not match pushed_ops",
            ));
        }

        let mut accepted = 0usize;
        let mut duplicates = 0usize;
        let mut conflicts = 0usize;
        let mut needs_repull = false;
        let mut rejected = Vec::new();

        for (item, outcome) in input.pushed_ops.iter().zip(input.outcomes) {
            match outcome {
                WirePushOutcome::Accepted { server_seq, link } => {
                    let got = hex_array::<32>(&link).ok_or_else(|| {
                        Failure::with_status("vault_format", "push link hex", Status::VaultFormat)
                    })?;
                    let expected = chain_link(&item.prev_link, item.seq, &item.op.envelope_hash());
                    if server_seq != item.seq || !ct_eq(&got, &expected) {
                        return Err(Failure::with_status(
                            "vault_format",
                            "push chain fork",
                            Status::VaultFormat,
                        ));
                    }
                    accepted += 1;
                    needs_repull = true;
                }
                WirePushOutcome::Duplicate { link, .. } => {
                    if hex_array::<32>(&link).is_none() {
                        return Err(Failure::with_status(
                            "vault_format",
                            "duplicate link hex",
                            Status::VaultFormat,
                        ));
                    }
                    duplicates += 1;
                    needs_repull = true;
                }
                WirePushOutcome::Rejected {
                    permanent,
                    code,
                    message,
                } => match refusal_from_worker(Route::Push, &code) {
                    RefusalCode::DeviceRevoked => {
                        let reply = json!({
                            "status": "server_contradicts_roster",
                            "verified_revoked": false,
                            "accepted": accepted,
                            "duplicates": duplicates,
                            "conflicts": conflicts,
                            "rejected": rejected,
                            "needs_repull": false,
                        });
                        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
                        return unsafe { publish(out, json_bytes(&reply)?) };
                    }
                    RefusalCode::SeqTaken => {
                        conflicts += 1;
                        needs_repull = true;
                    }
                    other => {
                        rejected.push(json!({
                            "op_id": &item.op.op_id,
                            "permanent": permanent,
                            "code": other.to_string(),
                            "message": message.chars().filter(|c| !c.is_control()).take(200).collect::<String>(),
                        }));
                    }
                },
            }
        }

        let status = if conflicts > 0 { "needs_repull" } else { "ok" };
        let reply = json!({
            "status": status,
            "verified_revoked": false,
            "accepted": accepted,
            "duplicates": duplicates,
            "conflicts": conflicts,
            "rejected": rejected,
            "needs_repull": needs_repull,
        });
        // SAFETY: `out` is null or writable for one `RkvpBuffer`.
        unsafe { publish(out, json_bytes(&reply)?) }
    })
}
