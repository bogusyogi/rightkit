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

pub use rightkit_vault_sync_server_core::{
    auth, blobs, compaction, crypto, error, ledger, migrations, service, store, webauthn,
    worker_auth,
};
pub use rightkit_vault_sync_server_core::{live_answer, live_name, worth_telling, LIVE_WAIT_MS};
pub use rightkit_vault_sync_server_core::{AppProfile, PRANA, WARD};
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
pub mod selfhost;
#[cfg(feature = "sqlite")]
pub mod sqlite;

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
#[cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
pub use selfhost::{
    parse_public_origin, serve as serve_selfhost, serve_with_clock as serve_selfhost_with_clock,
    serve_with_options as serve_selfhost_with_options, system_now_ms, ClockFn, ConfigError,
    NativeSyncService, RunningSelfHost, SelfHostConfig, SelfHostOptions, DEFAULT_COMPACT_HOURS,
    DEFAULT_HEADER_READ_TIMEOUT, DEFAULT_IDLE_TIMEOUT, DEFAULT_SELFHOST_HOST,
    DEFAULT_SELFHOST_PORT, DEFAULT_SHUTDOWN_DRAIN_TIMEOUT, DEFAULT_UNAUTH_CONN_TIMEOUT,
    MAX_COMPACT_HOURS, MAX_CONCURRENT_FILE_UPLOADS, MAX_OPEN_CONNECTIONS, MIN_SYNC_JWT_SECRET_LEN,
};
pub use service::{
    apply_cors_headers, eval_cors_plan, parse_allowed_origin, parse_web_origins,
    AdmittedRecoverySession, AdmittedRoute, AuthChallengeResponse, AuthProveResponse,
    AuthRotateResponse, ChallengeCaller, CheckpointListResponse, CheckpointPutResponse, CorsPlan,
    DeviceChallengeResponse, DeviceSessionResponse, EraseAccountResponse, FileDeleteResponse,
    FileListResponse, FileStoreResponse, HeaderReader, HealthResponse, HealthV1Response,
    HttpRequest, HttpResponse, LogOutcome, LogWrite, OwnerClaimResponse, PairCaller,
    PairDeleteResponse, PairMessageWire, PairMessagesResponse, PairOpenResponse,
    PairPostMessageResponse, RecoveryBundleResponse, RecoveryChallengeResponse,
    RecoveryEnrollResponse, RecoveryRegisterResponse, RecoverySessionResponse,
    RecoveryWebAuthnChallengeResponse, RosterAppendResponse, RosterListResponse, RotateCaller,
    RouteHeaders, ServiceConfig, StoredFileSummary, SyncService, WireRecord, ZoneChangesResponse,
    ZonePrepareResponse, ZoneRecordResponse, ZoneSaveOutcome, ZoneSaveResponse,
    CHECKPOINT_POST_MAX_BODY_BYTES, CLAIM_IP_PER_MIN, DEFAULT_BLOB_SPILL_BYTES,
    DEFAULT_MAX_PUSH_OPS, DEFAULT_RATE_LIMIT_PER_MINUTE, DEFAULT_STORAGE_CAP_BYTES,
    DEVICE_ACCOUNT_PER_MIN, DEVICE_CHALLENGE_TTL_MS, DEVICE_IP_PER_MIN, DEVICE_SMALL_BODY_BYTES,
    FILES_DELETE_MAX_BODY_BYTES, MAX_ACTIVE_DEVICES, MAX_BATCH, MAX_BODY_BYTES, MAX_CHANGES_LIMIT,
    MAX_CHECKPOINT_BYTES, MAX_LOG_PAGE, MAX_OP_CIPHERTEXT_BYTES, MAX_PUSH_CIPHERTEXT_BYTES,
    MAX_RECORD_BYTES, MAX_ROSTER_ENTRY_BYTES, MAX_ROSTER_PAGE, MAX_SEQUENCE, MAX_ZONES_PER_ACCOUNT,
    PAGE_BYTE_BUDGET, PAIR_IP_PER_MIN, PAIR_LINGER_MS, PAIR_MAX_BODY_BYTES, PAIR_MAX_MESSAGES,
    PAIR_MAX_REQUEST_BYTES, PAIR_OPEN_MAX_BODY_BYTES, PAIR_OPEN_PER_ACCOUNT, PAIR_OPEN_PER_IP,
    PAIR_REQUEST_PER_ACCOUNT, PAIR_REQUEST_PER_IP, PAIR_TTL_MS, PROTOCOL_V1, PROTOCOL_V2,
    RATE_WINDOW_MS, RECOVERY_BUNDLE_MAX_CHARS, RECOVERY_CHALLENGE_TTL_MS, RECOVERY_ENROLL_BYTES,
    RECOVERY_IP_PER_MIN, RECOVERY_MAX_STATEMENTS, RECOVERY_MAX_STEP, RECOVERY_META_BYTES,
    RECOVERY_REGISTER_BYTES, RECOVERY_SESSION_TTL_MS, RECOVERY_SMALL_BODY_BYTES,
    RECOVERY_STATEMENT_BYTES, ROSTER_POST_MAX_BODY_BYTES, SINGLE_OWNER_FREE_MAX_PUSH_OPS,
};
#[cfg(feature = "sqlite")]
pub use sqlite::{SqliteSyncStore, SQLITE_SCHEMA_VERSION};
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
