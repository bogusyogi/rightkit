//! Protocol handlers and HTTP router for `rightkit-sync-v2/1`:
//! health, owner claim, roster, device sign-in, operation log push/pull, checkpoints,
//! pairing mailboxes, and recovery (+ WebAuthn).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER};
use hmac::{Hmac, KeyInit, Mac};
use rightkit_vault_sync::{
    chain_link, random_id, session_bytes, Action, DeviceId, Hash, OpKind, OpPage, PairingProof,
    PushItem, Roster, RosterEntry, ServerOp, SessionChallenge, SignedCheckpoint, MAX_CIPHERTEXT,
    MAX_DEVICES, SUITE_HYBRID, ZERO_HASH,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::{
    address_key, authenticate, mint_device_token, valid_name, verify_claim_secret, Principal,
    Scope, DEVICE_SESSION_TTL_S,
};
use crate::blobs::{
    validate_blob_key, BlobStore, NoopBlobStore, PutBlobResult, DEFAULT_FILE_STORAGE_CAP_BYTES,
    MAX_FILES, MAX_FILE_BYTES,
};
use crate::crypto::{check_strict_ed25519_pubkey, DalekVerifier, Ed25519Verifier};
use crate::error::{Result, ServerError, WireErrorBody, WireErrorInner};
use crate::ledger::{FileCaps, LedgerFile};
use crate::store::{
    decode_hash_hex, encode_stored_op_meta, AppendRosterResult, AppendRowResult, CallerDeviceState,
    CallerGuard, ClaimOwnerResult, CompleteRecoveryEnrollInput, EraseReport, LogHead, LogSnapshot,
    NewLogRow, OpenPairSlotResult, PairSlotRow, PendingZoneWrite, PostPairMessageInput,
    PostPairMessageResult, PrepareZoneResult, PruneReport, PutCheckpointResult,
    RegisterRecoveryInput, RegisterRecoveryResult, RosterWriteGuard, StoredV1Record, SyncStore,
    ZoneCommitResult, ZoneSavePolicy, ZoneWriteOutcome, ERASE_MARKER_TTL_MS, MAX_ROSTER_ENTRIES,
};
use crate::webauthn::{
    parse_assertion, validate_webauthn_credentials, verify_webauthn_assertion, StoredCredential,
};
use crate::worker_auth::{AUTH_BODY_MAX_BYTES, VAULT_HEADER_MAX_BYTES};

type HmacSha256 = Hmac<Sha256>;

pub const PROTOCOL_V1: &str = "rightkit-sync-http/1";
pub const PROTOCOL_V2: &str = "rightkit-sync-v2/1";
pub const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;
pub const MAX_BATCH: usize = 100;
pub const DEFAULT_MAX_PUSH_OPS: usize = 40;
pub const SINGLE_OWNER_FREE_MAX_PUSH_OPS: usize = 35;
pub const MAX_LOG_PAGE: usize = 200;
pub const MAX_ROSTER_PAGE: usize = 200;
pub const MAX_ROSTER_ENTRY_BYTES: usize = 8 * 1024;
pub const ROSTER_POST_MAX_BODY_BYTES: usize = 16 * 1024;
pub const MAX_CHECKPOINT_BYTES: usize = 4 * 1024;
pub const CHECKPOINT_POST_MAX_BODY_BYTES: usize = 8 * 1024;
pub const MAX_ACTIVE_DEVICES: u64 = MAX_DEVICES as u64;
pub const MAX_OP_CIPHERTEXT_BYTES: usize = MAX_CIPHERTEXT;
pub const MAX_PUSH_CIPHERTEXT_BYTES: usize = 2 * 1024 * 1024;
pub const PAGE_BYTE_BUDGET: usize = 4 * 1024 * 1024;
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
pub const DEVICE_SMALL_BODY_BYTES: usize = 16 * 1024;
pub const DEFAULT_STORAGE_CAP_BYTES: u64 = 52_428_800;
pub const RATE_WINDOW_MS: i64 = 60_000;
pub const DEFAULT_RATE_LIMIT_PER_MINUTE: u64 = 1_200;
pub const CLAIM_IP_PER_MIN: u64 = 10;
pub const DEVICE_IP_PER_MIN: u64 = 60;
pub const DEVICE_ACCOUNT_PER_MIN: u64 = 60;
pub const DEVICE_CHALLENGE_TTL_MS: i64 = 2 * 60_000;

pub const PAIR_TTL_MS: i64 = 10 * 60_000;
pub const PAIR_LINGER_MS: i64 = 60_000;
pub const PAIR_MAX_MESSAGES: u64 = 8;
pub const PAIR_MAX_BODY_BYTES: usize = 512 * 1024;
pub const PAIR_MAX_REQUEST_BYTES: usize = 1_100_000;
pub const PAIR_OPEN_MAX_BODY_BYTES: usize = 1024;
pub const PAIR_IP_PER_MIN: u64 = 120;
pub const PAIR_OPEN_PER_IP: u64 = 20;
pub const PAIR_OPEN_PER_ACCOUNT: u64 = 10;
pub const PAIR_REQUEST_PER_IP: u64 = 10;
pub const PAIR_REQUEST_PER_ACCOUNT: u64 = 10;

pub const RECOVERY_CHALLENGE_TTL_MS: i64 = 2 * 60_000;
pub const RECOVERY_SESSION_TTL_MS: i64 = 15 * 60_000;
pub const RECOVERY_IP_PER_MIN: u64 = 30;
pub const RECOVERY_MAX_STEP: u64 = 10_000;
pub const RECOVERY_SMALL_BODY_BYTES: usize = 16 * 1024;
pub const RECOVERY_META_BYTES: usize = 64 * 1024;
pub const RECOVERY_REGISTER_BYTES: usize = 128 * 1024;
pub const RECOVERY_STATEMENT_BYTES: usize = 4 * 1024;
pub const RECOVERY_ENROLL_BYTES: usize = 32 * 1024;
pub const RECOVERY_MAX_STATEMENTS: usize = 256;
pub const RECOVERY_BUNDLE_MAX_CHARS: usize = 1_900_000;
pub const FILES_DELETE_MAX_BODY_BYTES: usize = 64 * 1024;
pub const MAX_ZONES_PER_ACCOUNT: u64 = 16;
pub const MAX_CHANGES_LIMIT: usize = 200;
pub const MAX_RECORD_BYTES: usize = 1_048_576;
pub const DEFAULT_BLOB_SPILL_BYTES: usize = 65_536;

/// The active devices that pull the log. A recovery or sign-in device is a key on the roster, not a
/// client: it never pulls and never confirms a checkpoint.
pub(super) fn syncing_devices(roster: &Roster) -> Vec<DeviceId> {
    let mut ids = roster.active_ids();
    ids.retain(|id| !roster.is_recovery(id) && !roster.is_sign_in(id));
    ids
}

mod hex_32 {
    use data_encoding::HEXLOWER;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&HEXLOWER.encode(v))
    }
}

const DEFAULT_FILE_CAP_COUNT: u64 = 100_000;
const RESERVATION_TTL_MS: i64 = 3_600_000;
const RECONCILE_BATCH: usize = 16;

mod admission;
mod batch;
mod browser;
mod checkpoint_pair;
mod compact;
mod config;
mod devices;
mod files;
mod header;
mod oplog;
mod recovery;
mod routes;
mod types;
mod util;
mod zones;

pub use browser::{
    AuthChallengeResponse, AuthProveResponse, AuthRotateResponse, ChallengeCaller, RotateCaller,
};
pub use config::ServiceConfig;
pub use header::HeaderReader;

pub use types::{
    live_answer, live_name, worth_telling, AdmittedRecoverySession, AdmittedRoute, BatchCaller,
    CheckpointListResponse, CheckpointPutResponse, CorsPlan, DeviceChallengeResponse,
    DeviceSessionResponse, EraseAccountResponse, FileDeleteResponse, FileListResponse,
    FileStoreResponse, HealthResponse, HealthV1Response, HttpRequest, HttpResponse, LogOutcome,
    LogWrite, OwnerClaimResponse, PairCaller, PairDeleteResponse, PairMessageWire,
    PairMessagesResponse, PairOpenResponse, PairPostMessageResponse, RecoveryBundleResponse,
    RecoveryChallengeResponse, RecoveryEnrollResponse, RecoveryRegisterResponse,
    RecoverySessionResponse, RecoveryWebAuthnChallengeResponse, RosterAppendResponse,
    RosterListResponse, RouteHeaders, StoredFileSummary, WireRecord, ZoneChangesResponse,
    ZonePrepareResponse, ZoneRecordResponse, ZoneSaveOutcome, ZoneSaveResponse, LIVE_WAIT_MS,
};
use types::{FileUpload, ParsedPushItem, PushCtx, DUMMY_SIGNATURE, DUMMY_VERIFY_KEY};
pub use util::{
    apply_cors_headers, block_on, eval_cors_plan, parse_allowed_origin, parse_web_origins,
};
use util::{
    constant_time_eq_32, decode_fixed_hex, hex_lower, is_valid_recovery_bearer, is_valid_v1_name,
    is_valid_v1_tag, is_valid_v1_zone, no_room, pair_role, parse_after, parse_checkpoint_value,
    parse_device, parse_incoming_v1_record, parse_limit, parse_pair_after, parse_query,
    parse_recovery_account_body, parse_roster_entry_value, parse_v1_changes_limit,
    parse_v1_changes_since, percent_decode_path_segment, random_hex_32, rate_window_start,
    rejected, require_live_pair_slot, retry_after_seconds, sha256_hex_str, v1_spill_blob_key,
    ParsedV1Record, StagedV1Write,
};

/// Portable `rightkit-sync-v2/1` server over any [`SyncStore`], [`Ed25519Verifier`], and [`BlobStore`].
pub struct SyncService<
    S: SyncStore,
    V: Ed25519Verifier = DalekVerifier,
    B: BlobStore = NoopBlobStore,
> {
    store: S,
    config: ServiceConfig,
    verifier: V,
    blobs: B,
}

impl<S: SyncStore> SyncService<S, DalekVerifier, NoopBlobStore> {
    pub fn new(store: S, config: ServiceConfig) -> Self {
        Self {
            store,
            config,
            verifier: DalekVerifier,
            blobs: NoopBlobStore,
        }
    }
}

impl<S: SyncStore, V: Ed25519Verifier> SyncService<S, V, NoopBlobStore> {
    pub fn with_verifier(store: S, config: ServiceConfig, verifier: V) -> Self {
        Self {
            store,
            config,
            verifier,
            blobs: NoopBlobStore,
        }
    }
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub fn with_verifier_and_blobs(store: S, config: ServiceConfig, verifier: V, blobs: B) -> Self {
        Self {
            store,
            config,
            verifier,
            blobs,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn blobs(&self) -> &B {
        &self.blobs
    }

    /// Logical blob key for one sealed attachment (`{app}/{account}/v2-files/{id}`).
    pub fn file_key(scope: &Scope, id: &str) -> String {
        format!("{}/{}/v2-files/{id}", scope.app(), scope.account())
    }

    /// Evaluate strict exact-origin CORS headers for one request (matches `v2/cors.ts`).
    pub fn cors_plan(
        &self,
        path: &str,
        api_origin: &str,
        request_origin: Option<&str>,
    ) -> CorsPlan {
        eval_cors_plan(&self.config.web_origins, path, api_origin, request_origin)
    }

    /// Answer an `OPTIONS` preflight for an allowlisted `/v2/` origin; `None` routes normally.
    pub fn preflight_response(&self, method: &str, cors: &CorsPlan) -> Option<HttpResponse> {
        if method != "OPTIONS" {
            return None;
        }
        let allowed = cors.allow_origin.as_deref()?;
        Some(HttpResponse {
            status: 204,
            headers: vec![
                ("access-control-allow-origin".to_owned(), allowed.to_owned()),
                ("vary".to_owned(), "Origin".to_owned()),
                (
                    "access-control-allow-methods".to_owned(),
                    "GET, POST, DELETE".to_owned(),
                ),
                (
                    "access-control-allow-headers".to_owned(),
                    "authorization, content-type, x-rightkit-sha256".to_owned(),
                ),
                ("access-control-max-age".to_owned(), "600".to_owned()),
                ("cache-control".to_owned(), "no-store".to_owned()),
            ],
            body: Vec::new(),
        })
    }

    /// Apply evaluated CORS headers (`Access-Control-Allow-Origin` and/or `Vary: Origin`) to a response.
    pub fn apply_cors(&self, resp: &mut HttpResponse, cors: &CorsPlan) {
        apply_cors_headers(resp, cors);
    }

    /// Run scheduled housekeeping purge (expired rate windows, erase markers, pairing slots,
    /// recovery tokens, and stale throttle rows).
    pub async fn prune_housekeeping(&self, now_ms: i64) -> Result<PruneReport> {
        self.store
            .prune_housekeeping(now_ms, ERASE_MARKER_TTL_MS)
            .await
    }

    /// Run scheduled housekeeping: file reconciliation, then `prune_housekeeping`.
    ///
    /// v1 tombstones are not compacted: per `HTTP-PROTOCOL.md`, every tombstone must keep its sealed
    /// `enc` body so offline devices can verify and apply deletions on replay. The v2 log is compacted
    /// when a push would pass the storage cap ([`SyncService::compact_log`]).
    pub async fn run_scheduled(&self, now_ms: i64) -> Result<PruneReport> {
        self.reconcile_files(now_ms).await?;
        self.prune_housekeeping(now_ms).await
    }

    /// `GET /v1/sync/health` payload.
    pub fn health_v1(&self) -> HealthV1Response {
        HealthV1Response {
            ok: true,
            protocol: PROTOCOL_V1,
            max_save_records: self.config.effective_max_push_ops(),
        }
    }

    /// `GET /v2/sync/health` payload (sync/static fields only).
    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            ok: true,
            protocol: PROTOCOL_V2,
            max_push_ops: self.config.effective_max_push_ops(),
            max_op_ciphertext_bytes: MAX_OP_CIPHERTEXT_BYTES,
            max_push_ciphertext_bytes: MAX_PUSH_CIPHERTEXT_BYTES,
            signature_verify: true,
            claimed: None,
        }
    }

    /// `GET /v2/sync/health` payload including single-owner `claimed` state from storage.
    pub async fn health_v2(&self) -> Result<HealthResponse> {
        let mut resp = self.health();
        if self.config.single_owner {
            resp.claimed = Some(self.store.load_deployment_owner().await?.is_some());
        }
        Ok(resp)
    }

    fn authenticate_header_raw(&self, auth_header: Option<&str>, now_ms: i64) -> Result<Principal> {
        let mut secrets: Vec<&str> = Vec::with_capacity(2);
        if !self.config.jwt_secret.is_empty() {
            secrets.push(self.config.jwt_secret.as_str());
        }
        if let Some(prev) = self.config.jwt_secret_previous.as_deref() {
            if !prev.is_empty() {
                secrets.push(prev);
            }
        }
        let now_secs = now_ms.div_euclid(1000);
        authenticate(auth_header, &secrets, &self.config.allowed_apps, now_secs)
    }

    /// Verify a bearer JWT against this service's configured secrets and allowed apps.
    /// Refuses `act: "erase"` tokens with `403 erase_only`.
    pub fn authenticate_header(&self, auth_header: Option<&str>, now_ms: i64) -> Result<Principal> {
        let principal = self.authenticate_header_raw(auth_header, now_ms)?;
        if principal.erase {
            return Err(ServerError::refused(
                403,
                "erase_only",
                "this token only deletes the account",
            ));
        }
        Ok(principal)
    }
}
