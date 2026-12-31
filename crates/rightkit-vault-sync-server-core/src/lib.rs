//! Portable async protocol core for `rightkit-sync-v2/1`: authentication, signatures, the
//! operation log, blobs and the [`store::SyncStore`] trait, with no HTTP listener or database.
//!
//! Hosts depend on `rightkit-vault-sync-server`, which re-exports this crate.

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
pub mod blobs;
pub mod compaction;
pub mod crypto;
pub mod error;
pub mod ledger;
pub mod migrations;
pub mod service;
pub mod store;
pub mod webauthn;
pub mod worker_auth;

pub use auth::{
    address_key, authenticate, mint_device_token, mint_proof_token, valid_name,
    verify_claim_secret, Principal, Scope, AUDIENCE, CLOCK_SKEW_S, DEVICE_SESSION_TTL_S,
    MAX_TOKEN_LIFETIME_S, MIN_CLAIM_SECRET_LEN, SCOPE,
};
#[cfg(not(target_arch = "wasm32"))]
pub use blobs::FsBlobStore;
pub use blobs::{
    classify_r2_put_error, validate_blob_key, validate_blob_prefix, BlobEntry, BlobHead,
    BlobListPage, BlobStore, BulkListState, MemoryBlobStore, NoopBlobStore, PutBlobResult,
    DEFAULT_FILE_STORAGE_CAP_BYTES, MAX_FILES, MAX_FILE_BYTES,
};
pub use compaction::{superseded, CompactionStore, LogMeta};
pub use crypto::{
    check_strict_ed25519_inputs, check_strict_ed25519_pubkey, ed25519_strict_vectors,
    DalekVerifier, Ed25519StrictVector, Ed25519Verifier, WebAuthnAlg,
};
pub use error::{Result, ServerError};
pub use ledger::{
    FileCaps, FileLedger, LedgerFile, MemoryFileLedger, LEDGER_SCHEMA_SQL,
    LEDGER_TOMBSTONES_SCHEMA_SQL,
};
pub use migrations::{
    is_unique_constraint_error, run_migrations_once, split_sql_statements, MigrationBatchExecutor,
    CREATE_MIGRATIONS_TABLE_SQL,
};
pub use rightkit_account_client::{AppProfile, PRANA, WARD};
pub use service::{
    apply_cors_headers, eval_cors_plan, live_answer, live_name, parse_allowed_origin,
    parse_web_origins, worth_telling, AdmittedRecoverySession, AdmittedRoute,
    AuthChallengeResponse, AuthProveResponse, AuthRotateResponse, ChallengeCaller,
    CheckpointListResponse, CheckpointPutResponse, CorsPlan, DeviceChallengeResponse,
    DeviceSessionResponse, EraseAccountResponse, FileDeleteResponse, FileListResponse,
    FileStoreResponse, HeaderReader, HealthResponse, HealthV1Response, HttpRequest, HttpResponse,
    LogOutcome, LogWrite, OwnerClaimResponse, PairCaller, PairDeleteResponse, PairMessageWire,
    PairMessagesResponse, PairOpenResponse, PairPostMessageResponse, RecoveryBundleResponse,
    RecoveryChallengeResponse, RecoveryEnrollResponse, RecoveryRegisterResponse,
    RecoverySessionResponse, RecoveryWebAuthnChallengeResponse, RosterAppendResponse,
    RosterListResponse, RotateCaller, RouteHeaders, ServiceConfig, StoredFileSummary, SyncService,
    WireRecord, ZoneChangesResponse, ZonePrepareResponse, ZoneRecordResponse, ZoneSaveOutcome,
    ZoneSaveResponse, CHECKPOINT_POST_MAX_BODY_BYTES, CLAIM_IP_PER_MIN, DEFAULT_BLOB_SPILL_BYTES,
    DEFAULT_MAX_PUSH_OPS, DEFAULT_RATE_LIMIT_PER_MINUTE, DEFAULT_STORAGE_CAP_BYTES,
    DEVICE_ACCOUNT_PER_MIN, DEVICE_CHALLENGE_TTL_MS, DEVICE_IP_PER_MIN, DEVICE_SMALL_BODY_BYTES,
    FILES_DELETE_MAX_BODY_BYTES, LIVE_WAIT_MS, MAX_ACTIVE_DEVICES, MAX_BATCH, MAX_BODY_BYTES,
    MAX_CHANGES_LIMIT, MAX_CHECKPOINT_BYTES, MAX_LOG_PAGE, MAX_OP_CIPHERTEXT_BYTES,
    MAX_PUSH_CIPHERTEXT_BYTES, MAX_RECORD_BYTES, MAX_ROSTER_ENTRY_BYTES, MAX_ROSTER_PAGE,
    MAX_SEQUENCE, MAX_ZONES_PER_ACCOUNT, PAGE_BYTE_BUDGET, PAIR_IP_PER_MIN, PAIR_LINGER_MS,
    PAIR_MAX_BODY_BYTES, PAIR_MAX_MESSAGES, PAIR_MAX_REQUEST_BYTES, PAIR_OPEN_MAX_BODY_BYTES,
    PAIR_OPEN_PER_ACCOUNT, PAIR_OPEN_PER_IP, PAIR_REQUEST_PER_ACCOUNT, PAIR_REQUEST_PER_IP,
    PAIR_TTL_MS, PROTOCOL_V1, PROTOCOL_V2, RATE_WINDOW_MS, RECOVERY_BUNDLE_MAX_CHARS,
    RECOVERY_CHALLENGE_TTL_MS, RECOVERY_ENROLL_BYTES, RECOVERY_IP_PER_MIN, RECOVERY_MAX_STATEMENTS,
    RECOVERY_MAX_STEP, RECOVERY_META_BYTES, RECOVERY_REGISTER_BYTES, RECOVERY_SESSION_TTL_MS,
    RECOVERY_SMALL_BODY_BYTES, RECOVERY_STATEMENT_BYTES, ROSTER_POST_MAX_BODY_BYTES,
    SINGLE_OWNER_FREE_MAX_PUSH_OPS,
};
pub use store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, encode_stored_op_meta, AdmissionSnapshot,
    AppendRosterResult, AppendRowResult, CallerDeviceState, CallerGuard, CheckpointDeviceState,
    CheckpointPrefetch, ClaimOwnerResult, CompleteRecoveryEnrollInput, DeviceRecord,
    DeviceSessionLookup, EraseDbCounts, EraseReport, EraseState, LogHead, LogSnapshot,
    MemorySyncStore, NewLogRow, OpenPairSlotResult, PairMessageRow, PairSlotRow, PendingZoneWrite,
    PostPairMessageInput, PostPairMessageResult, PrepareZoneResult, PruneReport,
    PutCheckpointResult, RecoveryBundleData, RecoveryChallengeConsumed, RecoveryRow,
    RecoverySessionRow, RegisterRecoveryInput, RegisterRecoveryResult, RosterAppendSnapshot,
    RosterHead, RosterPage, RosterWriteGuard, StoredCheckpointRow, StoredLogRow, StoredV1Record,
    SyncStore, ZoneCommitResult, ZoneInfo, ZoneSavePolicy, ZoneSavePrefetch, ZoneWriteOutcome,
    ERASE_MARKER_TTL_MS, MAX_ROSTER_ENTRIES,
};
pub use webauthn::{
    der_to_raw_p256, parse_assertion, validate_webauthn_credentials, verify_webauthn_assertion,
    StoredCredential, WebAuthnAssertion, RECOVERY_MAX_WEBAUTHN,
};
pub use worker_auth::{
    proof_transcript, proof_transcript_in, rotate_transcript, rotate_transcript_in, AuthStore,
    DecodedTicket, KdfCost, Ticket, WorkerAuthRecord, ACCESS_TICKET_DOMAIN, ACCOUNT_SERVICE_ORIGIN,
    ACTION_PROVE, ACTION_RECOVER, ACTION_ROTATE, LEVEL1_SESSION_DOMAIN, PROOF_CHALLENGE_TTL_S,
    RECOVERY_SESSION_DOMAIN, RECOVERY_TICKET_DOMAIN, TICKET_MAX_LIFETIME_S,
};
