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

pub use auth::{authenticate, valid_name, Principal, Scope, AUDIENCE, MAX_TOKEN_LIFETIME_S, SCOPE};
pub use crypto::{
    check_strict_ed25519_inputs, check_strict_ed25519_pubkey, ed25519_strict_vectors,
    DalekVerifier, Ed25519StrictVector, Ed25519Verifier,
};
pub use error::{Result, ServerError};
pub use service::{
    AdmittedRoute, HealthResponse, HttpRequest, HttpResponse, LogOutcome, LogWrite, ServiceConfig,
    SyncService, DEFAULT_MAX_PUSH_OPS, DEFAULT_STORAGE_CAP_BYTES, MAX_BATCH, MAX_BODY_BYTES,
    MAX_LOG_PAGE, MAX_OP_CIPHERTEXT_BYTES, MAX_PUSH_CIPHERTEXT_BYTES, MAX_SEQUENCE,
    PAGE_BYTE_BUDGET, PROTOCOL_V2,
};
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteSyncStore;
pub use store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, encode_stored_op_meta, AdmissionSnapshot,
    AppendRowResult, CallerDeviceState, DeviceRecord, LogHead, LogSnapshot, MemorySyncStore,
    NewLogRow, StoredLogRow, SyncStore, MAX_ROSTER_ENTRIES,
};
