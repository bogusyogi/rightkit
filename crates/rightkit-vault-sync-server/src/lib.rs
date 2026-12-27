//! Portable async server core for `rightkit-sync-v2/1`.
//!
//! Shared between the Cloudflare Workers D1 host (`rightkit-vault-sync-worker`, `wasm32-unknown-unknown`)
//! and the native SQLite self-host carrier (`sqlite` feature).

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

pub mod auth;
pub mod crypto;
pub mod error;
pub mod service;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod store;

pub use auth::{
    address_key, authenticate, mint_device_token, valid_name, verify_claim_secret, Principal,
    Scope, AUDIENCE, DEVICE_SESSION_TTL_S, MAX_TOKEN_LIFETIME_S, MIN_CLAIM_SECRET_LEN, SCOPE,
};
pub use crypto::{
    check_strict_ed25519_inputs, check_strict_ed25519_pubkey, ed25519_strict_vectors,
    DalekVerifier, Ed25519StrictVector, Ed25519Verifier,
};
pub use error::{Result, ServerError};
pub use service::{
    AdmittedRoute, DeviceChallengeResponse, DeviceSessionResponse, HealthResponse, HttpRequest,
    HttpResponse, LogOutcome, LogWrite, OwnerClaimResponse, RosterAppendResponse,
    RosterListResponse, ServiceConfig, SyncService, CLAIM_IP_PER_MIN, DEFAULT_MAX_PUSH_OPS,
    DEFAULT_RATE_LIMIT_PER_MINUTE, DEFAULT_RECOVERY_APP, DEFAULT_STORAGE_CAP_BYTES,
    DEVICE_ACCOUNT_PER_MIN, DEVICE_CHALLENGE_TTL_MS, DEVICE_IP_PER_MIN, DEVICE_SMALL_BODY_BYTES,
    MAX_ACTIVE_DEVICES, MAX_BATCH, MAX_BODY_BYTES, MAX_LOG_PAGE, MAX_OP_CIPHERTEXT_BYTES,
    MAX_PUSH_CIPHERTEXT_BYTES, MAX_ROSTER_ENTRY_BYTES, MAX_ROSTER_PAGE, MAX_SEQUENCE,
    PAGE_BYTE_BUDGET, PROTOCOL_V2, RATE_WINDOW_MS, ROSTER_POST_MAX_BODY_BYTES,
};
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteSyncStore;
pub use store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, encode_stored_op_meta, AdmissionSnapshot,
    AppendRosterResult, AppendRowResult, CallerDeviceState, ClaimOwnerResult, DeviceRecord,
    DeviceSessionLookup, LogHead, LogSnapshot, MemorySyncStore, NewLogRow, RosterAppendSnapshot,
    RosterHead, RosterPage, StoredLogRow, SyncStore, MAX_ROSTER_ENTRIES,
};
