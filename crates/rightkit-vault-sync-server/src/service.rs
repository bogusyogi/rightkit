//! Protocol handlers and HTTP router for `rightkit-sync-v2/1`:
//! health, owner claim, roster, device sign-in, operation log push/pull, checkpoints,
//! pairing mailboxes, and recovery (+ WebAuthn).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use data_encoding::{BASE64, BASE64URL_NOPAD, HEXLOWER};
use hmac::{Hmac, KeyInit, Mac};
use rightkit_vault_sync::{
    chain_link, random_id, session_bytes, Action, DeviceId, Hash, OpKind, OpPage, PushItem,
    RosterEntry, ServerOp, SessionChallenge, SignedCheckpoint, MAX_CIPHERTEXT, MAX_DEVICES,
    ZERO_HASH,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::{
    address_key, authenticate, mint_device_token, valid_name, verify_claim_secret, Principal,
    Scope, DEVICE_SESSION_TTL_S,
};
use crate::blobs::{
    validate_blob_key, BlobEntry, BlobStore, NoopBlobStore, PutBlobResult,
    DEFAULT_FILE_STORAGE_CAP_BYTES, MAX_FILES, MAX_FILE_BYTES,
};
use crate::crypto::{check_strict_ed25519_pubkey, DalekVerifier, Ed25519Verifier};
use crate::error::{Result, ServerError, WireErrorBody, WireErrorInner};
use crate::store::{
    encode_stored_op_meta, AppendRosterResult, AppendRowResult, CallerDeviceState, CallerGuard,
    ClaimOwnerResult, CompactReport, CompleteRecoveryEnrollInput, EraseReport, LogHead,
    LogSnapshot, NewLogRow, OpenPairSlotResult, PairSlotRow, PendingZoneWrite,
    PostPairMessageInput, PostPairMessageResult, PrepareZoneResult, PruneReport,
    PutCheckpointResult, RegisterRecoveryInput, RegisterRecoveryResult, RosterWriteGuard,
    StoredV1Record, SyncStore, ZoneCommitResult, ZoneSavePolicy, ZoneWriteOutcome,
    ERASE_MARKER_TTL_MS, MAX_ROSTER_ENTRIES,
};
use crate::webauthn::{
    parse_assertion, validate_webauthn_credentials, verify_webauthn_assertion, StoredCredential,
};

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
pub const DEFAULT_RECOVERY_APP: &str = "rightpass";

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
pub const DEFAULT_TOMBSTONE_COMPACT_DAYS: u64 = 90;
pub const FREE_QUERY_BUDGET: usize = 50;
pub const PAID_QUERY_BUDGET: usize = 1_000;
const COMPACT_SELECT_LIMIT: usize = 50;
const COMPACT_MAX_ROUNDS: usize = 20;
const PRUNE_QUERY_COST: usize = 6;
const DAY_MS: i64 = 86_400_000;
const RECOVERY_PROOF_DOMAIN: &str = "rightpass-recovery/1 proof\0";

mod hex_32 {
    use data_encoding::HEXLOWER;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&HEXLOWER.encode(v))
    }
}

/// Configuration for [`SyncService`].
#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub jwt_secret: String,
    pub jwt_secret_previous: Option<String>,
    pub allowed_apps: BTreeSet<String>,
    pub web_origins: BTreeSet<String>,
    pub max_push_ops: usize,
    pub storage_cap_bytes: u64,
    pub file_cap_bytes: u64,
    pub blob_spill_bytes: usize,
    pub tombstone_compact_days: u64,
    pub query_budget: usize,
    pub single_owner: bool,
    pub owner_account_id: Option<String>,
    pub rate_limit_per_minute: u64,
    pub recovery_app: String,
    pub enrolment_claim_secret: Option<String>,
}

impl ServiceConfig {
    pub fn new(jwt_secret: impl Into<String>, allowed_apps: BTreeSet<String>) -> Self {
        Self {
            jwt_secret: jwt_secret.into(),
            jwt_secret_previous: None,
            allowed_apps,
            web_origins: BTreeSet::new(),
            max_push_ops: DEFAULT_MAX_PUSH_OPS,
            storage_cap_bytes: DEFAULT_STORAGE_CAP_BYTES,
            file_cap_bytes: DEFAULT_FILE_STORAGE_CAP_BYTES,
            blob_spill_bytes: DEFAULT_BLOB_SPILL_BYTES,
            tombstone_compact_days: DEFAULT_TOMBSTONE_COMPACT_DAYS,
            query_budget: FREE_QUERY_BUDGET,
            single_owner: false,
            owner_account_id: None,
            rate_limit_per_minute: DEFAULT_RATE_LIMIT_PER_MINUTE,
            recovery_app: DEFAULT_RECOVERY_APP.to_owned(),
            enrolment_claim_secret: None,
        }
    }

    /// Build configuration from a key-value lookup (environment secrets and vars).
    /// Fails closed on any unrecognized `DEPLOYMENT_MODE`.
    pub fn from_env_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let jwt_secret = get("SYNC_JWT_SECRET").unwrap_or_default();
        let jwt_secret_previous = get("SYNC_JWT_SECRET_PREVIOUS").filter(|s| !s.is_empty());
        let allowed_apps: BTreeSet<String> = get("ALLOWED_APPS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let single_owner = match get("DEPLOYMENT_MODE").as_deref().map(str::trim) {
            None | Some("") | Some("multi-tenant") => false,
            Some("single-owner") => true,
            Some(_) => {
                return Err(ServerError::Encoding(
                    "unknown DEPLOYMENT_MODE value".to_owned(),
                ))
            }
        };
        let paid_plan = matches!(get("CF_PLAN").as_deref().map(str::trim), Some("paid"));
        let default_max_push_ops = if paid_plan {
            MAX_BATCH
        } else if single_owner {
            SINGLE_OWNER_FREE_MAX_PUSH_OPS
        } else {
            DEFAULT_MAX_PUSH_OPS
        };
        let max_push_ops = get("MAX_SAVE_RECORDS")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(default_max_push_ops);
        let storage_cap_bytes = get("ACCOUNT_STORAGE_CAP_BYTES")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_STORAGE_CAP_BYTES);
        let file_cap_bytes = get("FILE_STORAGE_CAP_BYTES")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_FILE_STORAGE_CAP_BYTES);
        let blob_spill_bytes = get("BLOB_SPILL_BYTES")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_BLOB_SPILL_BYTES);
        let tombstone_compact_days = get("TOMBSTONE_COMPACT_DAYS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_TOMBSTONE_COMPACT_DAYS);
        let query_budget = if paid_plan {
            PAID_QUERY_BUDGET
        } else {
            FREE_QUERY_BUDGET
        };
        let web_origins = parse_web_origins(get("WEB_ORIGINS").as_deref(), single_owner);
        let owner_account_id = get("OWNER_ACCOUNT_ID")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let rate_limit_per_minute = get("RATE_LIMIT_PER_MINUTE")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or(DEFAULT_RATE_LIMIT_PER_MINUTE);
        let recovery_app = get("RECOVERY_APP")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_RECOVERY_APP.to_owned());
        let enrolment_claim_secret = get("ENROLMENT_CLAIM_SECRET").filter(|s| !s.is_empty());

        Ok(Self {
            jwt_secret,
            jwt_secret_previous,
            allowed_apps,
            web_origins,
            max_push_ops,
            storage_cap_bytes,
            file_cap_bytes,
            blob_spill_bytes,
            tombstone_compact_days,
            query_budget,
            single_owner,
            owner_account_id,
            rate_limit_per_minute,
            recovery_app,
            enrolment_claim_secret,
        })
    }

    pub fn effective_max_push_ops(&self) -> usize {
        self.max_push_ops.clamp(1, MAX_BATCH)
    }
}

/// Authenticated caller for pairing mailbox routes (`POST/GET /v2/pair/{slot}/messages`, `DELETE /v2/pair/{slot}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairCaller {
    Approver { scope: Scope, erase_cutoff_ms: i64 },
    NewDevice { secret_hash: Hash },
}

/// Verified opaque recovery bearer session loaded during admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedRecoverySession {
    pub token_hash_hex: String,
    pub scope: Scope,
    pub generation: u64,
}

/// Authenticated and admitted route ready for host-side body reading and execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmittedRoute {
    HealthV1,
    Health,
    OwnerClaim,
    DeviceChallenge,
    DeviceSession,
    ListRoster {
        scope: Scope,
    },
    AppendRoster {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
    },
    ListCheckpoints {
        scope: Scope,
    },
    PutCheckpoint {
        scope: Scope,
        erase_cutoff_ms: i64,
    },
    PairOpen {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        slot: String,
    },
    PairDelete {
        slot: String,
        caller: PairCaller,
    },
    PairPostMessage {
        slot: String,
        caller: PairCaller,
        client_ip: Option<String>,
    },
    PairGetMessages {
        slot: String,
        caller: PairCaller,
    },
    RecoveryRegister {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
    },
    RecoveryChallenge,
    RecoveryWebAuthnChallenge,
    RecoverySession,
    RecoveryWebAuthnSession,
    RecoveryBundle {
        session: AdmittedRecoverySession,
    },
    RecoveryEnroll {
        session: AdmittedRecoverySession,
    },
    ListFiles {
        scope: Scope,
    },
    GetFile {
        scope: Scope,
        id: String,
    },
    PutFile {
        scope: Scope,
        erase_cutoff_ms: i64,
        id: String,
        declared_size: u64,
        sha256: [u8; 32],
    },
    DeleteFiles {
        scope: Scope,
    },
    EraseAccount {
        scope: Scope,
    },
    ZonePrepare {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        zone: String,
    },
    ZoneChanges {
        scope: Scope,
        zone: String,
    },
    ZoneGetRecord {
        scope: Scope,
        zone: String,
        name: String,
    },
    ZoneSave {
        scope: Scope,
        erase_cutoff_ms: i64,
        device: Option<DeviceId>,
        zone: String,
    },
    PushLog {
        scope: Scope,
        erase_cutoff_ms: i64,
    },
    PullLog {
        scope: Scope,
    },
}

/// Request headers inspected during admission before reading the request body.
#[derive(Clone, Copy, Debug, Default)]
pub struct RouteHeaders<'a> {
    pub authorization: Option<&'a str>,
    pub client_ip: Option<&'a str>,
    pub x_rightkit_confirm: Option<&'a str>,
    pub x_rightkit_sha256: Option<&'a str>,
    pub content_length: Option<&'a str>,
}

/// Evaluated CORS headers for one request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CorsPlan {
    pub allow_origin: Option<String>,
    pub vary_origin: bool,
}

/// Compressed Ed25519 basepoint `B` (`y = 4/5 mod p`, prime order `L`): canonical, on-curve,
/// and non-weak so dummy constant-timing verification passes `check_strict_ed25519_inputs` and
/// executes full curve verification in both `DalekVerifier` and `WebCryptoEd25519Verifier`.
const DUMMY_VERIFY_KEY: [u8; 32] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
];

/// Canonical dummy signature (`R = B`, `S = 1 < L`) paired with [`DUMMY_VERIFY_KEY`].
const DUMMY_SIGNATURE: [u8; 64] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

impl AdmittedRoute {
    /// Returns `true` when this admitted route proved caller identity (bearer JWT, claim secret,
    /// pairing secret, or recovery session). Unauthenticated routes return `false`.
    pub const fn is_authenticated(&self) -> bool {
        !matches!(
            self,
            Self::HealthV1
                | Self::Health
                | Self::DeviceChallenge
                | Self::DeviceSession
                | Self::RecoveryChallenge
                | Self::RecoveryWebAuthnChallenge
                | Self::RecoverySession
                | Self::RecoveryWebAuthnSession
        )
    }

    /// Maximum request body size (bytes) permitted for this route; `0` means no body is read.
    pub const fn max_body_bytes(&self) -> usize {
        match self {
            Self::HealthV1
            | Self::Health
            | Self::ListRoster { .. }
            | Self::ListCheckpoints { .. }
            | Self::PairDelete { .. }
            | Self::PairGetMessages { .. }
            | Self::RecoveryBundle { .. }
            | Self::ListFiles { .. }
            | Self::GetFile { .. }
            | Self::EraseAccount { .. }
            | Self::ZoneChanges { .. }
            | Self::ZoneGetRecord { .. }
            | Self::PullLog { .. } => 0,
            Self::OwnerClaim => MAX_ROSTER_ENTRY_BYTES + 1024,
            Self::AppendRoster { .. } | Self::ZonePrepare { .. } => ROSTER_POST_MAX_BODY_BYTES,
            Self::PutCheckpoint { .. } => CHECKPOINT_POST_MAX_BODY_BYTES,
            Self::PairOpen { .. } => PAIR_OPEN_MAX_BODY_BYTES,
            Self::PairPostMessage { .. } => PAIR_MAX_REQUEST_BYTES,
            Self::DeviceChallenge
            | Self::DeviceSession
            | Self::RecoveryChallenge
            | Self::RecoveryWebAuthnChallenge
            | Self::RecoverySession
            | Self::RecoveryWebAuthnSession => RECOVERY_SMALL_BODY_BYTES,
            Self::RecoveryRegister { .. } => RECOVERY_REGISTER_BYTES,
            Self::RecoveryEnroll { .. } => RECOVERY_ENROLL_BYTES,
            Self::DeleteFiles { .. } => FILES_DELETE_MAX_BODY_BYTES,
            Self::PutFile { .. } => MAX_FILE_BYTES,
            Self::ZoneSave { .. } | Self::PushLog { .. } => MAX_BODY_BYTES,
        }
    }
}

/// Wire body of `POST /v1/sync/zones/{zone}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZonePrepareResponse {
    pub zone: String,
    pub created: bool,
}

/// Wire record for `rightkit-sync-http/1` (`GET .../changes`, `GET .../records/{name}`, conflicts).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WireRecord {
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub seq: u64,
    pub change_tag: String,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: Option<String>,
}

/// Wire body of `GET /v1/sync/zones/{zone}/changes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneChangesResponse {
    pub records: Vec<WireRecord>,
    pub deleted_record_names: Vec<String>,
    pub new_token: String,
    pub more_coming: bool,
}

/// Wire body of `GET /v1/sync/zones/{zone}/records/{name}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneRecordResponse {
    pub record: Option<WireRecord>,
}

/// Per-record outcome inside `POST /v1/sync/zones/{zone}/save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ZoneSaveOutcome {
    Ok {
        name: String,
        change_tag: String,
        seq: u64,
    },
    Conflict {
        name: String,
        server_record: Option<WireRecord>,
    },
    Error {
        name: String,
        code: String,
        message: String,
    },
}

/// Wire body of `POST /v1/sync/zones/{zone}/save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ZoneSaveResponse {
    pub outcomes: Vec<ZoneSaveOutcome>,
}

/// Combined summary returned by [`SyncService::run_scheduled`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ScheduledReport {
    pub pruned: PruneReport,
    pub compacted: CompactReport,
}

/// Wire body of `POST /v2/sync/checkpoints`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckpointPutResponse {
    pub accepted: bool,
    pub counter: u64,
    pub floor: u64,
}

/// Wire body of `GET /v2/sync/checkpoints`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckpointListResponse {
    pub checkpoints: Vec<serde_json::Value>,
    pub floors: BTreeMap<String, u64>,
}

/// Wire body of `POST /v2/pair/{slot}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairOpenResponse {
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairPostMessageResponse {
    pub n: u64,
}

/// One message entry inside `GET /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairMessageWire {
    pub n: u64,
    pub from: String,
    pub kind: String,
    pub body: String,
}

/// Wire body of `GET /v2/pair/{slot}/messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairMessagesResponse {
    pub messages: Vec<PairMessageWire>,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `DELETE /v2/pair/{slot}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairDeleteResponse {
    pub deleted: bool,
}

/// Wire body of `POST /v2/recovery/register`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryRegisterResponse {
    pub generation: u64,
}

/// Wire body of `POST /v2/recovery/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/recovery/webauthn/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryWebAuthnChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    #[serde(rename = "credentialIds")]
    pub credential_ids: Vec<String>,
}

/// Wire body of `POST /v2/recovery/session` and `POST /v2/recovery/webauthn/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoverySessionResponse {
    pub token: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
    pub scope: &'static str,
}

/// Wire body of `GET /v2/recovery/bundle`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryBundleResponse {
    pub meta: serde_json::Value,
    pub roster: Vec<serde_json::Value>,
    pub generation: u64,
    pub statements: serde_json::Value,
}

/// Wire body of `POST /v2/recovery/enroll`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryEnrollResponse {
    pub outcome: &'static str,
    pub generation: u64,
}

/// One sealed attachment entry inside `GET /v2/files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoredFileSummary {
    pub id: String,
    pub size: u64,
    pub uploaded: i64,
}

/// Wire body of `GET /v2/files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileListResponse {
    pub files: Vec<StoredFileSummary>,
}

/// The bytes of one `POST /v2/files/{id}` and what the client says they are.
struct FileUpload<S> {
    declared_size: u64,
    sha256: [u8; 32],
    source: S,
}

/// Wire body of `POST /v2/files/{id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileStoreResponse {
    pub stored: bool,
}

/// Wire body of `POST /v2/files/delete`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileDeleteResponse {
    pub deleted: usize,
}

/// Wire body of `DELETE /v1/sync/account`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EraseAccountResponse {
    pub erased: EraseReport,
}

/// Wire body of `POST /v2/owner/claim` (HTTP `201`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OwnerClaimResponse {
    pub outcome: &'static str,
    pub app: String,
    pub account: String,
    pub device: String,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
    pub token: String,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

/// Wire body of `GET /v2/sync/roster`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RosterListResponse {
    pub entries: Vec<serde_json::Value>,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
    pub more: bool,
}

/// Wire body of `POST /v2/sync/roster`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RosterAppendResponse {
    pub outcome: &'static str,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_hash: Hash,
}

/// Wire body of `POST /v2/device/challenge`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceChallengeResponse {
    pub challenge: String,
    pub audience: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// Wire body of `POST /v2/device/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeviceSessionResponse {
    pub token: String,
    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

/// Wire body of `GET /v1/sync/health` (exact parity with `packages/sync-worker/src/index.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthV1Response {
    pub ok: bool,
    pub protocol: &'static str,
    pub max_save_records: usize,
}

/// Wire body of `GET /v2/sync/health` (exact parity with `packages/sync-worker/src/v2/routes.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub protocol: &'static str,
    pub max_push_ops: usize,
    pub max_op_ciphertext_bytes: usize,
    pub max_push_ciphertext_bytes: usize,
    pub signature_verify: bool,
}

/// One per-op outcome inside `POST /v2/sync/log/push` (exact parity with `v2/log.ts` & `native_authority.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LogOutcome {
    Accepted {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Duplicate {
        server_seq: u64,
        #[serde(with = "hex_32")]
        link: Hash,
    },
    Rejected {
        permanent: bool,
        code: &'static str,
        message: &'static str,
    },
}

/// Wire body of `POST /v2/sync/log/push`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogWrite {
    pub outcomes: Vec<LogOutcome>,
    pub head_seq: u64,
    #[serde(with = "hex_32")]
    pub head_link: Hash,
}

enum ParsedPushItem {
    Valid(Box<PushItem>),
    Invalid(&'static str, &'static str),
}

#[derive(Clone, Copy)]
struct PushCtx<'a> {
    scope: &'a Scope,
    erase_cutoff_ms: i64,
    now_ms: i64,
}

/// Host-agnostic HTTP request passed into [`SyncService::handle_request`].
#[derive(Clone, Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub origin: String,
    pub origin_header: Option<String>,
    pub client_ip: Option<String>,
    pub x_rightkit_confirm: Option<String>,
    pub x_rightkit_sha256: Option<String>,
    pub content_length: Option<String>,
    pub body: Vec<u8>,
    pub now_ms: i64,
}

/// Host-agnostic HTTP response returned by [`SyncService::handle_request`].
#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    fn json<T: Serialize>(status: u16, payload: &T, extra_headers: &[(&str, &str)]) -> Self {
        let mut headers = vec![
            (
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            ),
            ("cache-control".to_owned(), "no-store".to_owned()),
        ];
        for (k, v) in extra_headers {
            headers.push(((*k).to_owned(), (*v).to_owned()));
        }
        let body = serde_json::to_vec(payload).unwrap_or_else(|_| {
            br#"{"error":{"code":"internal","message":"internal error"}}"#.to_vec()
        });
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn from_error(err: &ServerError) -> Self {
        let status = err.status();
        let payload = WireErrorBody {
            error: WireErrorInner {
                code: err.code(),
                message: err.client_message(),
            },
        };
        if let Some(retry_after) = err.retry_after_seconds() {
            let retry_str = retry_after.to_string();
            Self::json(status, &payload, &[("retry-after", retry_str.as_str())])
        } else if status == 401 {
            Self::json(status, &payload, &[("www-authenticate", "Bearer")])
        } else {
            Self::json(status, &payload, &[])
        }
    }
}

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

    /// Compact old v1 tombstones (`deleted_at < now_ms - tombstone_compact_days`) within a D1
    /// query budget, raising `zones.floor_seq` before dropping any out-of-line `r2_key` body.
    /// Inline `enc` payloads and tombstone rows themselves are never dropped.
    pub async fn compact_tombstones(&self, now_ms: i64, budget: usize) -> Result<CompactReport> {
        let days = i64::try_from(self.config.tombstone_compact_days).unwrap_or(90);
        let cutoff_ms = now_ms.saturating_sub(days.saturating_mul(DAY_MS));
        let mut remaining = budget;
        let mut report = CompactReport::default();

        for _ in 0..COMPACT_MAX_ROUNDS {
            let limit = COMPACT_SELECT_LIMIT.min(remaining.saturating_sub(1) / 2);
            if limit < 1 {
                report.budget_exhausted = true;
                break;
            }
            remaining = remaining.saturating_sub(1);
            let candidates = self
                .store
                .select_compactable_tombstones(cutoff_ms, limit)
                .await?;
            if candidates.is_empty() {
                break;
            }
            let distinct_zones: BTreeSet<(&str, &str, &str)> = candidates
                .iter()
                .filter(|c| c.r2_key.is_some())
                .map(|c| (c.app.as_str(), c.account_id.as_str(), c.zone.as_str()))
                .collect();
            let batch_cost = distinct_zones.len().saturating_add(candidates.len());
            remaining = remaining.saturating_sub(batch_cost);

            let batch = self
                .store
                .apply_tombstone_compaction(&candidates, now_ms)
                .await?;
            report.compacted = report.compacted.saturating_add(batch.compacted);
            report.zones_raised = report.zones_raised.saturating_add(batch.zones_raised);
            if !batch.deleted_r2_keys.is_empty() && self.blobs.is_available() {
                for key in &batch.deleted_r2_keys {
                    if self
                        .blobs
                        .delete_keys(std::slice::from_ref(key))
                        .await
                        .is_ok()
                    {
                        report.blobs_deleted = report.blobs_deleted.saturating_add(1);
                    }
                }
            }
            if candidates.len() < limit {
                break;
            }
        }
        Ok(report)
    }

    /// Run scheduled housekeeping (`prune_housekeeping` + `compact_tombstones`) inside
    /// `self.config.query_budget` (50 free / 1,000 paid).
    pub async fn run_scheduled(&self, now_ms: i64) -> Result<ScheduledReport> {
        let total = self.config.query_budget;
        let (pruned, compact_budget) = if total >= PRUNE_QUERY_COST {
            (
                self.prune_housekeeping(now_ms).await?,
                total.saturating_sub(PRUNE_QUERY_COST),
            )
        } else {
            (PruneReport::default(), total)
        };
        let compacted = self.compact_tombstones(now_ms, compact_budget).await?;
        Ok(ScheduledReport { pruned, compacted })
    }

    /// `GET /v1/sync/health` payload.
    pub fn health_v1(&self) -> HealthV1Response {
        HealthV1Response {
            ok: true,
            protocol: PROTOCOL_V1,
            max_save_records: self.config.effective_max_push_ops(),
        }
    }

    /// `GET /v2/sync/health` payload.
    pub fn health(&self) -> HealthResponse {
        HealthResponse {
            ok: true,
            protocol: PROTOCOL_V2,
            max_push_ops: self.config.effective_max_push_ops(),
            max_op_ciphertext_bytes: MAX_OP_CIPHERTEXT_BYTES,
            max_push_ciphertext_bytes: MAX_PUSH_CIPHERTEXT_BYTES,
            signature_verify: true,
        }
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

    /// `POST /v2/sync/log/push` from already-typed [`PushItem`] entries.
    pub async fn push_log(
        &self,
        scope: &Scope,
        batch: &[PushItem],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let parsed: Vec<ParsedPushItem> = batch
            .iter()
            .cloned()
            .map(Box::new)
            .map(ParsedPushItem::Valid)
            .collect();
        self.push_parsed_batch(
            PushCtx {
                scope,
                erase_cutoff_ms: i64::MIN,
                now_ms,
            },
            &parsed,
        )
        .await
    }

    /// `POST /v2/sync/log/push` from raw JSON operation entries, rejecting individual
    /// malformed entries as permanent `invalid_op` outcomes rather than failing the batch.
    pub async fn push_raw_ops(
        &self,
        scope: &Scope,
        raw_ops: &[serde_json::Value],
        now_ms: i64,
    ) -> Result<LogWrite> {
        self.push_raw_ops_with_cutoff(scope, raw_ops, i64::MIN, now_ms)
            .await
    }

    async fn push_raw_ops_with_cutoff(
        &self,
        scope: &Scope,
        raw_ops: &[serde_json::Value],
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if raw_ops.is_empty() || raw_ops.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let mut parsed = Vec::with_capacity(raw_ops.len());
        for raw in raw_ops {
            match serde_json::from_value::<PushItem>(raw.clone()) {
                Ok(item) => parsed.push(ParsedPushItem::Valid(Box::new(item))),
                Err(_) => parsed.push(ParsedPushItem::Invalid(
                    "invalid_op",
                    "invalid operation envelope",
                )),
            }
        }
        self.push_parsed_batch(
            PushCtx {
                scope,
                erase_cutoff_ms,
                now_ms,
            },
            &parsed,
        )
        .await
    }

    async fn push_parsed_batch(
        &self,
        ctx: PushCtx<'_>,
        parsed: &[ParsedPushItem],
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if parsed.is_empty() || parsed.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let total_ciphertext = parsed.iter().fold(0usize, |acc, entry| match entry {
            ParsedPushItem::Valid(item) => acc.saturating_add(item.op.ciphertext.len()),
            ParsedPushItem::Invalid(_, _) => acc,
        });
        if total_ciphertext > MAX_PUSH_CIPHERTEXT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "ciphertext batch exceeds max_push_ciphertext_bytes",
            ));
        }

        let candidate_op_ids: Vec<String> = parsed
            .iter()
            .filter_map(|entry| match entry {
                ParsedPushItem::Valid(item) => Some(item.op.op_id.clone()),
                ParsedPushItem::Invalid(_, _) => None,
            })
            .collect();

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` + existing `op_id`s.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut snapshot = self
            .store
            .load_log_snapshot(ctx.scope, &candidate_op_ids)
            .await?;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if snapshot.head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        let mut outcomes = Vec::with_capacity(parsed.len());
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();

        for entry in parsed {
            let outcome = match entry {
                ParsedPushItem::Valid(item) => {
                    self.push_one(ctx, &mut snapshot, &mut seen_ids, item)
                        .await?
                }
                ParsedPushItem::Invalid(code, message) => rejected(true, code, message),
            };
            outcomes.push(outcome);
        }

        Ok(LogWrite {
            outcomes,
            head_seq: snapshot.head.seq,
            head_link: snapshot.head.link,
        })
    }

    async fn push_one(
        &self,
        ctx: PushCtx<'_>,
        snapshot: &mut LogSnapshot,
        seen_ids: &mut BTreeSet<String>,
        item: &PushItem,
    ) -> Result<LogOutcome> {
        let scope = ctx.scope;
        let now_ms = ctx.now_ms;
        let op = &item.op;
        if op.kind == OpKind::Put
            && (op.ciphertext.is_empty() || op.ciphertext.len() > MAX_OP_CIPHERTEXT_BYTES)
        {
            return Ok(rejected(
                true,
                "op_too_large",
                "ciphertext exceeds operation size limit",
            ));
        }
        if op.counter > MAX_SEQUENCE
            || op.roster_seq > MAX_SEQUENCE
            || op.key_epoch > MAX_SEQUENCE
            || op.check_shape().is_err()
        {
            return Ok(rejected(true, "invalid_op", "invalid operation envelope"));
        }
        if op.compute_id() != op.op_id {
            return Ok(rejected(
                true,
                "op_id_mismatch",
                "op_id is not the hash of the signed bytes",
            ));
        }
        if seen_ids.contains(&op.op_id) {
            return Ok(rejected(true, "invalid_op", "op repeated within one push"));
        }
        if let Some(&(server_seq, link)) = snapshot.existing_ops.get(&op.op_id) {
            return Ok(LogOutcome::Duplicate { server_seq, link });
        }
        seen_ids.insert(op.op_id.clone());

        if op.account != scope.account() {
            return Ok(rejected(
                true,
                "account_mismatch",
                "op is for another account",
            ));
        }
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let Some(device) = snapshot.devices.get(&op.device) else {
            return Ok(rejected(
                false,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if device.revoked {
            return Ok(rejected(true, "device_revoked", "device was revoked"));
        }
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> = op.signature.as_slice().try_into()
        else {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        };
        let verified = self
            .verifier
            .verify_strict(&device.sign_key, &op.signing_bytes(), &sig_bytes)
            .await?;
        if !verified {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        }
        if item.seq == 0 || item.seq > MAX_SEQUENCE {
            return Ok(rejected(true, "invalid_op", "seq is out of range"));
        }
        if item.seq != snapshot.head.seq.saturating_add(1) || item.prev_link != snapshot.head.link {
            return Ok(rejected(
                false,
                "chain_mismatch",
                "pull, then push with seq and prev from the head",
            ));
        }

        let size_bytes = u64::try_from(op.ciphertext.len()).map_err(|_| ServerError::Corrupt)?;
        let used = snapshot
            .head
            .bytes_cum
            .checked_add(size_bytes)
            .ok_or(ServerError::Corrupt)?;
        if self.config.storage_cap_bytes > 0
            && size_bytes > 0
            && used > self.config.storage_cap_bytes
        {
            return Ok(rejected(
                false,
                "quota_exceeded",
                "account storage cap reached",
            ));
        }

        let link = chain_link(&snapshot.head.link, item.seq, &op.envelope_hash());
        let new_row = NewLogRow {
            seq: item.seq,
            op_id: op.op_id.clone(),
            link,
            prev_link: snapshot.head.link,
            device: op.device.clone(),
            size_bytes,
            bytes_cum: used,
            op_meta_json: encode_stored_op_meta(op)?,
            ciphertext: op.ciphertext.clone(),
            created_at: now_ms,
            erase_cutoff_ms: ctx.erase_cutoff_ms,
        };

        match self.store.append_log_row(scope, &new_row).await? {
            AppendRowResult::Accepted => {
                snapshot.head = LogHead {
                    seq: item.seq,
                    link,
                    bytes_cum: used,
                };
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (item.seq, link));
                Ok(LogOutcome::Accepted {
                    server_seq: item.seq,
                    link,
                })
            }
            AppendRowResult::Duplicate { server_seq, link } => {
                snapshot.head = self.store.load_log_head(scope).await?;
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (server_seq, link));
                Ok(LogOutcome::Duplicate { server_seq, link })
            }
            AppendRowResult::DeviceRevoked => {
                Ok(rejected(true, "device_revoked", "device was revoked"))
            }
            AppendRowResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            AppendRowResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            AppendRowResult::ChainMismatch { head: fresh } => {
                snapshot.head = fresh;
                Ok(rejected(
                    false,
                    "chain_mismatch",
                    "pull, then push with seq and prev from the head",
                ))
            }
        }
    }

    /// `GET /v2/sync/log?after=&limit=&device=`.
    pub async fn pull_log(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
        device: Option<&DeviceId>,
    ) -> Result<OpPage> {
        if after > MAX_SEQUENCE {
            return Err(ServerError::refused(
                400,
                "bad_cursor",
                "after must be a non-negative integer",
            ));
        }
        if limit == 0 {
            return Err(ServerError::refused(
                400,
                "bad_limit",
                "limit must be a positive integer",
            ));
        }
        let capped_limit = limit.min(MAX_LOG_PAGE);

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` keys/floors.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snapshot = self.store.load_log_snapshot(scope, &[]).await?;
        let head = snapshot.head;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        if let Some(dev) = device {
            if snapshot.devices.get(dev).is_some_and(|rec| rec.revoked) {
                return Err(ServerError::refused(
                    409,
                    "device_revoked",
                    "device was revoked",
                ));
            }
        }

        if after > head.seq {
            return Err(ServerError::refused(
                409,
                "cursor_ahead",
                "cursor is beyond the log head",
            ));
        }

        let prev_link = if after == 0 {
            ZERO_HASH
        } else {
            self.store
                .load_link_at(scope, after)
                .await?
                .ok_or(ServerError::Corrupt)?
        };

        let rows = self
            .store
            .read_log_page(scope, after, capped_limit.saturating_add(1))
            .await?;

        let mut more = rows.len() > capped_limit;
        let mut ops: Vec<ServerOp> = Vec::with_capacity(rows.len().min(capped_limit));
        let mut wire_bytes = 0usize;

        for row in rows.into_iter().take(capped_limit) {
            let expected_seq = ops.last().map_or(after.saturating_add(1), |last| {
                last.server_seq.saturating_add(1)
            });
            if row.seq != expected_seq || row.op.account != scope.account() {
                return Err(ServerError::Corrupt);
            }
            let hex_len = row.op.ciphertext.len().saturating_mul(2);
            if !ops.is_empty() && wire_bytes.saturating_add(hex_len) > PAGE_BYTE_BUDGET {
                more = true;
                break;
            }
            wire_bytes = wire_bytes.saturating_add(hex_len);
            ops.push(ServerOp {
                server_seq: row.seq,
                op: row.op,
            });
        }

        let last_seq = ops.last().map_or(after, |o| o.server_seq);
        if ops.is_empty() && last_seq < head.seq {
            return Err(ServerError::Corrupt);
        }

        let floor = device
            .and_then(|d| snapshot.devices.get(d).map(|rec| rec.ck_seq))
            .unwrap_or(0);

        Ok(OpPage {
            ops,
            head_seq: head.seq,
            head_link: head.link,
            prev_link,
            more,
            floor,
            account_floor,
        })
    }

    async fn throttle_ip(
        &self,
        scope_name: &str,
        client_ip: Option<&str>,
        limit: u64,
        now_ms: i64,
    ) -> Result<()> {
        let key = address_key(client_ip);
        let window_start = rate_window_start(now_ms);
        let count = self
            .store
            .bump_throttle(&format!("ip_{scope_name}"), &key, window_start)
            .await?;
        if count > limit {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    async fn throttle_account(
        &self,
        scope: &Scope,
        scope_name: &str,
        limit: u64,
        now_ms: i64,
        part: &str,
    ) -> Result<()> {
        let key = if part.is_empty() {
            format!("{}|{}", scope.app(), scope.account())
        } else {
            format!("{}|{}|{part}", scope.app(), scope.account())
        };
        let window_start = rate_window_start(now_ms);
        let count = self
            .store
            .bump_throttle(&format!("acct_{scope_name}"), &key, window_start)
            .await?;
        if count > limit {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    async fn admit_principal(
        &self,
        principal: &Principal,
        scope: &Scope,
        rate_cost: u64,
        now_ms: i64,
    ) -> Result<()> {
        self.admit_principal_with_mode(principal, scope, rate_cost, now_ms, false)
            .await
    }

    async fn admit_principal_with_mode(
        &self,
        principal: &Principal,
        scope: &Scope,
        rate_cost: u64,
        now_ms: i64,
        allow_erase: bool,
    ) -> Result<()> {
        if self.config.single_owner {
            if let Some(expected_owner) = self.config.owner_account_id.as_deref() {
                if scope.account() != expected_owner {
                    return Err(ServerError::refused(
                        403,
                        "owner_mismatch",
                        "account is not the owner of this deployment",
                    ));
                }
            }
        }

        // Single batched admission read (`erased_accounts`, `rate_limits`, `v2_devices`, optional `v2_deployment_owner`).
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snap = self
            .store
            .load_admission_snapshot(
                scope,
                principal.device.as_ref(),
                self.config.single_owner,
                rate_window_start(now_ms),
                rate_cost,
            )
            .await?;

        if self.config.single_owner {
            let Some((owner_app, owner_account)) = snap.owner else {
                return Err(ServerError::refused(
                    403,
                    "deployment_unclaimed",
                    "this single-owner deployment must be claimed before use",
                ));
            };
            if owner_app != scope.app() || owner_account != scope.account() {
                return Err(ServerError::refused(
                    403,
                    "owner_mismatch",
                    "account is not the owner of this deployment",
                ));
            }
        }

        if principal.erase && !allow_erase {
            return Err(ServerError::refused(
                403,
                "erase_only",
                "this token only deletes the account",
            ));
        }

        if !allow_erase {
            let erase_cutoff_ms = principal.erase_cutoff_ms();
            if let Some(erased_at) = snap.erased_at {
                if erased_at >= erase_cutoff_ms {
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
            }
            if snap.erase_pending {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            match snap.caller_device_state {
                Some(CallerDeviceState::Active) => {}
                Some(CallerDeviceState::RevokedOrUnknown) => {
                    return Err(ServerError::refused(
                        401,
                        "device_revoked",
                        "this device is not on the account",
                    ));
                }
                None => {
                    if snap.has_any_device {
                        return Err(ServerError::refused(
                            401,
                            "device_token_needed",
                            "sign in with the device key",
                        ));
                    }
                }
            }
        } else {
            // Erase admission (matching `guard.ts`): a retried erase may have removed the device
            // list already; while devices exist, require an active device token or `act: "erase"`.
            let allowed = if !snap.has_any_device {
                principal.device.is_none() || snap.erased_at.is_some()
            } else {
                principal.erase || snap.caller_device_state == Some(CallerDeviceState::Active)
            };
            if !allowed {
                let code = if principal.device.is_none() {
                    "erase_token_needed"
                } else {
                    "device_revoked"
                };
                return Err(ServerError::refused(
                    401,
                    code,
                    "this token may not delete the account",
                ));
            }
        }

        if snap.rate_count > self.config.rate_limit_per_minute {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    /// `POST /v2/owner/claim` body processing after IP throttle and claim secret verification.
    async fn claim_owner_body(&self, body: &[u8], now_ms: i64) -> Result<OwnerClaimResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };
        let Some(entry_val) = obj.get("entry").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };

        let app = match obj.get("app") {
            None => self.config.recovery_app.clone(),
            Some(serde_json::Value::String(s)) => s.trim().to_owned(),
            Some(_) => String::new(),
        };
        if app.is_empty() || !self.config.allowed_apps.contains(&app) {
            return Err(ServerError::refused(
                403,
                "app_not_allowed",
                "app is not enabled on this deployment",
            ));
        }

        let (entry, entry_json) = parse_roster_entry_value(entry_val)?;
        if !valid_name(&entry.account) {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "account must match [A-Za-z0-9._:@-]{1,128}",
            ));
        }
        if let Some(expected_owner) = self.config.owner_account_id.as_deref() {
            if entry.account != expected_owner {
                return Err(ServerError::refused(
                    403,
                    "owner_mismatch",
                    "account does not match configured deployment owner",
                ));
            }
        }
        if entry.seq != 1
            || entry.action != Action::Enroll
            || entry.signer != entry.device
            || entry.pairing.is_some()
            || !entry.subject_signature.is_empty()
            || entry.prev_hash != ZERO_HASH
            || entry.log_seq != 0
            || entry.log_link != ZERO_HASH
        {
            return Err(ServerError::refused(
                422,
                "bad_root",
                "the first entry must be a root self-enrolment at seq 1",
            ));
        }
        if DeviceId::derive(&entry.sign_key, &entry.enc_key) != entry.device {
            return Err(ServerError::refused(
                422,
                "device_id_mismatch",
                "device id does not match its keys",
            ));
        }
        // Reject non-canonical y >= p and small-order public keys at enrolment.
        if !check_strict_ed25519_pubkey(&entry.sign_key) {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "root device signature does not verify",
            ));
        }
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> =
            entry.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        let verified = self
            .verifier
            .verify_strict(&entry.sign_key, &entry.signing_bytes(), &sig_bytes)
            .await?;
        if !verified {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "root device signature does not verify",
            ));
        }

        let scope = Scope::for_authenticated_principal(&app, &entry.account)?;
        let hash = entry.hash();
        match self
            .store
            .claim_owner(&scope, &entry, &hash, &entry_json, now_ms)
            .await?
        {
            ClaimOwnerResult::Claimed => {}
            ClaimOwnerResult::AlreadyClaimed => {
                return Err(ServerError::refused(
                    409,
                    "deployment_already_claimed",
                    "deployment is already claimed; sign in with an enrolled device",
                ));
            }
        }

        let now_s = now_ms.div_euclid(1000);
        let token = mint_device_token(
            &self.config.jwt_secret,
            &app,
            &entry.account,
            &entry.device,
            now_s,
        )?;
        Ok(OwnerClaimResponse {
            outcome: "claimed",
            app,
            account: entry.account,
            device: entry.device.as_str().to_owned(),
            head_seq: 1,
            head_hash: hash,
            token,
            expires_in: DEVICE_SESSION_TTL_S,
        })
    }

    /// `GET /v2/sync/roster?after=&limit=`.
    pub async fn list_roster(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterListResponse> {
        if after > MAX_SEQUENCE {
            return Err(ServerError::refused(
                400,
                "bad_cursor",
                "after must be a non-negative integer",
            ));
        }
        if limit == 0 {
            return Err(ServerError::refused(
                400,
                "bad_limit",
                "limit must be a positive integer",
            ));
        }
        let page = self
            .store
            .list_roster_page(scope, after, limit.min(MAX_ROSTER_PAGE))
            .await?;
        Ok(RosterListResponse {
            entries: page.entries,
            head_seq: page.head_seq,
            head_hash: page.head_hash,
            more: page.more,
        })
    }

    /// `POST /v2/sync/roster` `{ entry }`.
    async fn append_roster_body(
        &self,
        scope: &Scope,
        guard: RosterWriteGuard<'_>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RosterAppendResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(entry_val) = raw_body
            .as_object()
            .and_then(|obj| obj.get("entry"))
            .filter(|v| v.is_object())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };
        self.append_roster_value(scope, guard, entry_val, now_ms)
            .await
    }

    async fn append_roster_value(
        &self,
        scope: &Scope,
        guard: RosterWriteGuard<'_>,
        entry_val: &serde_json::Value,
        now_ms: i64,
    ) -> Result<RosterAppendResponse> {
        let (entry, entry_json) = parse_roster_entry_value(entry_val)?;
        if entry.account != scope.account() {
            return Err(ServerError::refused(
                422,
                "account_mismatch",
                "entry is for another account",
            ));
        }

        let hash = entry.hash();
        let snap = self
            .store
            .load_roster_append_snapshot(scope, &entry)
            .await?;

        if let Some(existing_hash) = snap.hash_at_seq {
            if existing_hash == hash {
                return Ok(RosterAppendResponse {
                    outcome: "already_present",
                    head_seq: snap.head.seq,
                    head_hash: snap.head.hash,
                });
            }
            return Err(ServerError::refused(
                409,
                "seq_taken",
                "a different roster entry holds that sequence",
            ));
        }

        if entry.seq != snap.head.seq.saturating_add(1) {
            return Err(ServerError::refused(
                422,
                "seq_gap",
                "roster sequence does not follow head",
            ));
        }
        if entry.prev_hash != snap.head.hash {
            return Err(ServerError::refused(
                422,
                "prev_hash_mismatch",
                "prev_hash is not the roster head",
            ));
        }
        let max_entries = u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
        if entry.seq > max_entries {
            return Err(ServerError::refused(
                422,
                "roster_full",
                "roster entry limit reached for this account",
            ));
        }
        if DeviceId::derive(&entry.sign_key, &entry.enc_key) != entry.device {
            return Err(ServerError::refused(
                422,
                "device_id_mismatch",
                "device id does not match its keys",
            ));
        }
        if snap.log_link_at_seq != Some(entry.log_link) {
            return Err(ServerError::refused(
                422,
                "log_position_mismatch",
                "log_seq and log_link are not on this account's chain",
            ));
        }

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let signer_key = if entry.seq == 1 {
            if entry.action != Action::Enroll
                || entry.signer != entry.device
                || entry.pairing.is_some()
                || !entry.subject_signature.is_empty()
            {
                return Err(ServerError::refused(
                    422,
                    "bad_root",
                    "the first entry must be a self-enrolment",
                ));
            }
            if !check_strict_ed25519_pubkey(&entry.sign_key) {
                return Err(ServerError::refused(
                    422,
                    "bad_signature",
                    "signer signature does not verify",
                ));
            }
            entry.sign_key
        } else {
            let Some(signer) = snap.devices.get(&entry.signer) else {
                return Err(ServerError::refused(
                    422,
                    "signer_unknown",
                    "signer is not in the roster",
                ));
            };
            if signer.revoked {
                return Err(ServerError::refused(
                    422,
                    "signer_revoked",
                    "signer was revoked",
                ));
            }
            if entry.log_seq < snap.head.log_seq {
                return Err(ServerError::refused(
                    422,
                    "log_position_regressed",
                    "log_seq is below the previous entry's",
                ));
            }
            let subject = snap.devices.get(&entry.device);
            match entry.action {
                Action::Enroll => {
                    if subject.is_some() {
                        return Err(ServerError::refused(
                            422,
                            "device_present",
                            "device is already in the roster; a revoked device returns only with new keys",
                        ));
                    }
                    if snap.key_reused || entry.sign_key == entry.enc_key {
                        return Err(ServerError::refused(
                            422,
                            "key_reuse",
                            "a key of this device already belongs to a device of the roster",
                        ));
                    }
                    if snap.active_device_count >= MAX_ACTIVE_DEVICES {
                        return Err(ServerError::refused(
                            422,
                            "too_many_devices",
                            "maximum active devices reached for this account",
                        ));
                    }
                    if entry.pairing.is_none() || entry.subject_signature.len() != 64 {
                        return Err(ServerError::refused(
                            422,
                            "pairing_required",
                            "an enrolment needs its pairing proof and the new device's signature",
                        ));
                    }
                    // Reject non-canonical y >= p and small-order keys at enrolment so no device
                    // can enrol with a key that push verification will refuse.
                    if !check_strict_ed25519_pubkey(&entry.sign_key) {
                        return Err(ServerError::refused(
                            422,
                            "bad_subject_signature",
                            "the new device's signature does not verify",
                        ));
                    }
                }
                Action::Revoke => {
                    if entry.pairing.is_some() || !entry.subject_signature.is_empty() {
                        return Err(ServerError::refused(
                            422,
                            "revocation_fields",
                            "a revocation carries no pairing proof and no countersignature",
                        ));
                    }
                    let Some(sub) = subject else {
                        return Err(ServerError::refused(
                            422,
                            "device_unknown",
                            "revoking a device that is not in the roster",
                        ));
                    };
                    if sub.revoked {
                        return Err(ServerError::refused(
                            422,
                            "already_revoked",
                            "device is already revoked",
                        ));
                    }
                    if sub.sign_key != entry.sign_key {
                        return Err(ServerError::refused(
                            422,
                            "key_mismatch",
                            "revocation names other keys than the device holds",
                        ));
                    }
                    if snap.active_device_count <= 1 {
                        return Err(ServerError::refused(
                            422,
                            "last_device",
                            "cannot revoke the last active device",
                        ));
                    }
                }
            }
            signer.sign_key
        };

        let signed = entry.signing_bytes();
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> =
            entry.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        if !self
            .verifier
            .verify_strict(&signer_key, &signed, &sig_bytes)
            .await?
        {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "signer signature does not verify",
            ));
        }

        if entry.action == Action::Enroll && entry.subject_signature.len() == 64 {
            let Ok(sub_sig): core::result::Result<[u8; 64], _> =
                entry.subject_signature.as_slice().try_into()
            else {
                return Err(ServerError::refused(
                    422,
                    "bad_subject_signature",
                    "the new device's signature does not verify",
                ));
            };
            if !self
                .verifier
                .verify_strict(&entry.sign_key, &signed, &sub_sig)
                .await?
            {
                return Err(ServerError::refused(
                    422,
                    "bad_subject_signature",
                    "the new device's signature does not verify",
                ));
            }
        }

        match self
            .store
            .append_roster_entry(scope, guard, &entry, &hash, &entry_json, now_ms)
            .await?
        {
            AppendRosterResult::Appended => Ok(RosterAppendResponse {
                outcome: "appended",
                head_seq: entry.seq,
                head_hash: hash,
            }),
            AppendRosterResult::AlreadyPresent {
                head_seq,
                head_hash,
            } => Ok(RosterAppendResponse {
                outcome: "already_present",
                head_seq,
                head_hash,
            }),
            AppendRosterResult::SeqTaken => Err(ServerError::refused(
                409,
                "seq_taken",
                "a different roster entry holds that sequence",
            )),
            AppendRosterResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            AppendRosterResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            AppendRosterResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            AppendRosterResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
            AppendRosterResult::RecoveryNotClaimed => Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            )),
        }
    }

    /// `POST /v2/device/challenge` `{ account, device }`.
    async fn device_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<DeviceChallengeResponse> {
        let (account, device, _) = self.parse_device_named_body(body, now_ms).await?;
        let app = self.config.recovery_app.as_str();
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let p1 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
        let p2 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
        let challenge = format!("{p1}{p2}");
        let expires_at = now_ms.saturating_add(DEVICE_CHALLENGE_TTL_MS);

        self.store
            .store_device_challenge(&scope, &challenge, &device, now_ms, expires_at)
            .await?;

        Ok(DeviceChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
        })
    }

    /// `POST /v2/device/session` `{ account, device, challenge, signature }`.
    async fn device_session_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<DeviceSessionResponse> {
        let (account, device, raw_obj) = self.parse_device_named_body(body, now_ms).await?;
        let Some(challenge_hex) = raw_obj.get("challenge").and_then(serde_json::Value::as_str)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            ));
        };
        let Some(sig_hex) = raw_obj.get("signature").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            ));
        };

        let challenge_bytes = decode_fixed_hex::<32>(challenge_hex).ok_or_else(|| {
            ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            )
        })?;
        let sig_bytes = decode_fixed_hex::<64>(sig_hex).ok_or_else(|| {
            ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            )
        })?;

        let app = self.config.recovery_app.as_str();
        let scope = Scope::for_authenticated_principal(app, &account)?;
        let lookup = self
            .store
            .consume_device_challenge(
                &scope,
                challenge_hex,
                &device,
                now_ms,
                self.config.single_owner,
            )
            .await?;

        let owner_ok = if !self.config.single_owner {
            true
        } else {
            let env_owner_ok = self
                .config
                .owner_account_id
                .as_deref()
                .is_none_or(|expected| expected == account);
            let db_owner_ok = lookup
                .owner
                .as_ref()
                .is_some_and(|(o_app, o_acct)| o_app == app && o_acct == &account);
            env_owner_ok && db_owner_ok
        };

        let valid_exp = lookup.expires_at.and_then(|exp| u64::try_from(exp).ok());
        let effective_key = if owner_ok {
            lookup.active_sign_key
        } else {
            None
        };

        let signed = session_bytes(
            &account,
            &device,
            &SessionChallenge {
                challenge: challenge_bytes,
                audience: origin.to_owned(),
                expires_at: valid_exp.unwrap_or(0),
            },
        );
        // Always run a full Ed25519 verification (against a canonical dummy key/signature when
        // the device is unknown/revoked or the challenge is missing/expired) to avoid timing leaks.
        let (verify_key, verify_sig) = match effective_key.as_ref() {
            Some(key) if valid_exp.is_some() => (key, &sig_bytes),
            _ => (&DUMMY_VERIFY_KEY, &DUMMY_SIGNATURE),
        };
        let ok = self
            .verifier
            .verify_strict(verify_key, &signed, verify_sig)
            .await?;
        if valid_exp.is_none() || effective_key.is_none() || !ok {
            return Err(ServerError::refused(
                401,
                "device_refused",
                "device sign-in failed",
            ));
        }
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }

        let now_s = now_ms.div_euclid(1000);
        let token = mint_device_token(&self.config.jwt_secret, app, &account, &device, now_s)?;
        Ok(DeviceSessionResponse {
            token,
            expires_in: DEVICE_SESSION_TTL_S,
        })
    }

    async fn parse_device_named_body(
        &self,
        body: &[u8],
        now_ms: i64,
    ) -> Result<(String, DeviceId, serde_json::Map<String, serde_json::Value>)> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object().cloned() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "account is required",
            ));
        };
        let Some(account) = obj
            .get("account")
            .and_then(serde_json::Value::as_str)
            .filter(|s| valid_name(s))
            .map(str::to_owned)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "account is required",
            ));
        };
        let Some(device_raw) = obj.get("device").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "device must be 32 lower-case hex characters",
            ));
        };
        let device = DeviceId::parse(device_raw).map_err(|_| {
            ServerError::refused(
                400,
                "bad_request",
                "device must be 32 lower-case hex characters",
            )
        })?;

        let scope = Scope::for_authenticated_principal(&self.config.recovery_app, &account)?;
        self.throttle_account(
            &scope,
            "device",
            DEVICE_ACCOUNT_PER_MIN,
            now_ms,
            device.as_str(),
        )
        .await?;
        Ok((account, device, obj))
    }

    /// `GET /v2/sync/checkpoints`.
    pub async fn list_checkpoints(&self, scope: &Scope) -> Result<CheckpointListResponse> {
        let rows = self.store.list_checkpoints(scope).await?;
        let mut checkpoints = Vec::with_capacity(rows.len());
        let mut floors = BTreeMap::new();
        for row in rows {
            floors.insert(row.device, row.ck_seq);
            checkpoints.push(row.ck_body);
        }
        Ok(CheckpointListResponse {
            checkpoints,
            floors,
        })
    }

    /// `POST /v2/sync/checkpoints` `{ checkpoint }`.
    async fn put_checkpoint_body(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        body: &[u8],
        now_ms: i64,
    ) -> Result<CheckpointPutResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(cp_val) = raw_body
            .as_object()
            .and_then(|obj| obj.get("checkpoint"))
            .filter(|v| v.is_object())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"checkpoint\": {...}}",
            ));
        };
        let (cp, canonical_json) = parse_checkpoint_value(cp_val)?;
        if cp.account != scope.account() {
            return Err(ServerError::refused(
                422,
                "account_mismatch",
                "checkpoint is for another account",
            ));
        }

        let prefetch = self.store.load_checkpoint_prefetch(scope, &cp).await?;
        let Some(dev) = prefetch.device else {
            return Err(ServerError::refused(
                422,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if dev.revoked {
            return Err(ServerError::refused(
                422,
                "device_revoked",
                "device was revoked",
            ));
        }

        let Ok(sig_bytes): core::result::Result<[u8; 64], _> = cp.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_checkpoint",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        if !self
            .verifier
            .verify_strict(&dev.sign_key, &cp.signing_bytes(), &sig_bytes)
            .await?
        {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "checkpoint signature does not verify",
            ));
        }

        if cp.server_seq > prefetch.log_head_seq {
            return Err(ServerError::refused(
                409,
                "checkpoint_ahead_of_log",
                "checkpoint is ahead of the log head",
            ));
        }
        if prefetch.log_link_at_seq != Some(cp.chain_link) {
            return Err(ServerError::refused(
                409,
                "checkpoint_chain_mismatch",
                "chain_link is not the stored link at server_seq",
            ));
        }
        if prefetch.roster_hash_at_seq != Some(cp.roster_hash) {
            return Err(ServerError::refused(
                409,
                "checkpoint_roster_mismatch",
                "roster_hash is not the stored hash at roster_seq",
            ));
        }
        if cp.counter < dev.ck_counter {
            return Err(ServerError::refused(
                409,
                "checkpoint_stale",
                "a newer checkpoint of this device is already stored",
            ));
        }
        if cp.counter == dev.ck_counter {
            let same = dev.ck_body.as_deref().is_some_and(|stored_json| {
                serde_json::from_str::<SignedCheckpoint>(stored_json)
                    .ok()
                    .is_some_and(|stored| stored.signature == cp.signature)
            });
            if same {
                return Ok(CheckpointPutResponse {
                    accepted: true,
                    counter: cp.counter,
                    floor: dev.ck_seq,
                });
            }
            return Err(ServerError::refused(
                409,
                "checkpoint_fork",
                "a different checkpoint holds this counter",
            ));
        }
        if cp.server_seq < dev.ck_seq {
            return Err(ServerError::refused(
                409,
                "checkpoint_regression",
                "checkpoint position is below the one already acknowledged",
            ));
        }

        match self
            .store
            .put_checkpoint(scope, &cp, &canonical_json, erase_cutoff_ms, now_ms)
            .await?
        {
            PutCheckpointResult::Updated => Ok(CheckpointPutResponse {
                accepted: true,
                counter: cp.counter,
                floor: cp.server_seq,
            }),
            PutCheckpointResult::Idempotent { floor } => Ok(CheckpointPutResponse {
                accepted: true,
                counter: cp.counter,
                floor,
            }),
            PutCheckpointResult::Stale => Err(ServerError::refused(
                409,
                "checkpoint_stale",
                "a concurrent checkpoint or revocation took precedence",
            )),
            PutCheckpointResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PutCheckpointResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
        }
    }

    /// `POST /v2/pair/{slot}` `{ secretHash }`.
    async fn open_pair_slot_body(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<(u16, PairOpenResponse)> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(secret_hash) = raw_body
            .as_object()
            .and_then(|obj| obj.get("secretHash"))
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"secretHash\": 64 lower-case hex characters}",
            ));
        };
        let expires_at = now_ms.saturating_add(PAIR_TTL_MS);
        match self
            .store
            .open_pair_slot(scope, caller, slot, &secret_hash, now_ms, expires_at)
            .await?
        {
            OpenPairSlotResult::Opened { expires_at } => Ok((201, PairOpenResponse { expires_at })),
            OpenPairSlotResult::AlreadyOpenSame { expires_at } => {
                Ok((200, PairOpenResponse { expires_at }))
            }
            OpenPairSlotResult::Taken => Err(ServerError::refused(
                409,
                "slot_taken",
                "that slot id is in use",
            )),
            OpenPairSlotResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            OpenPairSlotResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            OpenPairSlotResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            OpenPairSlotResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
        }
    }

    /// `POST /v2/pair/{slot}/messages` `{ from, kind, body }`.
    async fn post_pair_message_body(
        &self,
        slot: &str,
        caller: &PairCaller,
        client_ip: Option<&str>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<PairPostMessageResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(from) = obj
            .get("from")
            .and_then(serde_json::Value::as_str)
            .filter(|&s| s == "new" || s == "approver")
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(kind) = obj.get("kind").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(msg_body) = obj.get("body").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        if !matches!(
            kind,
            "request" | "offer" | "reveal" | "draft" | "countersignature" | "bundle"
        ) {
            return Err(ServerError::refused(
                400,
                "bad_kind",
                "unknown message kind",
            ));
        }
        if msg_body.len() > PAIR_MAX_BODY_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "message body too large",
            ));
        }
        if kind == "request" && from != "new" {
            return Err(ServerError::refused(
                400,
                "bad_kind",
                "only the new device sends a request",
            ));
        }

        let row = require_live_pair_slot(self.store.get_pair_slot(slot).await?, now_ms)?;
        let role = pair_role(caller, &row)?;
        if from != role {
            return Err(ServerError::refused(
                400,
                "bad_sender",
                "`from` does not match the credential",
            ));
        }
        if kind == "request" {
            self.throttle_ip("pair_request", client_ip, PAIR_REQUEST_PER_IP, now_ms)
                .await?;
            let slot_scope = Scope::for_authenticated_principal(&row.app, &row.account_id)?;
            self.throttle_account(
                &slot_scope,
                "pair_request",
                PAIR_REQUEST_PER_ACCOUNT,
                now_ms,
                "",
            )
            .await?;
        }

        let approver_erase_cutoff_ms = match caller {
            PairCaller::Approver {
                erase_cutoff_ms, ..
            } => Some(*erase_cutoff_ms),
            PairCaller::NewDevice { .. } => None,
        };
        match self
            .store
            .post_pair_message(PostPairMessageInput {
                slot,
                role,
                kind,
                body: msg_body,
                now_ms,
                max_messages: PAIR_MAX_MESSAGES,
                approver_erase_cutoff_ms,
            })
            .await?
        {
            PostPairMessageResult::Posted { n } => Ok(PairPostMessageResponse { n }),
            PostPairMessageResult::UnknownSlot => Err(ServerError::refused(
                404,
                "slot_unknown",
                "no such pairing slot",
            )),
            PostPairMessageResult::Expired => Err(ServerError::refused(
                410,
                "pair_expired",
                "the pairing slot expired",
            )),
            PostPairMessageResult::RequestExists => Err(ServerError::refused(
                409,
                "request_exists",
                "this slot already has a request",
            )),
            PostPairMessageResult::MailboxFull => Err(ServerError::refused(
                409,
                "mailbox_full",
                "mailbox message limit reached",
            )),
            PostPairMessageResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PostPairMessageResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
        }
    }

    /// `GET /v2/pair/{slot}/messages?after=n`.
    async fn get_pair_messages(
        &self,
        slot: &str,
        caller: &PairCaller,
        query: Option<&str>,
        now_ms: i64,
    ) -> Result<PairMessagesResponse> {
        let params = parse_query(query)?;
        let after = parse_pair_after(params.get("after").map(String::as_str))?;
        let (slot_opt, rows) = self
            .store
            .get_pair_slot_and_messages(slot, after, PAIR_MAX_MESSAGES)
            .await?;
        let row = require_live_pair_slot(slot_opt, now_ms)?;
        let role = pair_role(caller, &row)?;
        let filtered: Vec<PairMessageWire> = rows
            .into_iter()
            .filter(|r| r.sender != role)
            .map(|r| PairMessageWire {
                n: r.n,
                from: r.sender,
                kind: r.kind,
                body: r.body,
            })
            .collect();
        let mut expires_at = row.expires_at;
        if role == "new" && filtered.iter().any(|r| r.kind == "bundle") {
            expires_at = expires_at.min(now_ms.saturating_add(PAIR_LINGER_MS));
            if expires_at < row.expires_at {
                self.store
                    .shorten_pair_slot_expiry(slot, expires_at)
                    .await?;
            }
        }
        Ok(PairMessagesResponse {
            messages: filtered,
            expires_at,
        })
    }

    /// `DELETE /v2/pair/{slot}`.
    async fn delete_pair_slot(
        &self,
        slot: &str,
        caller: &PairCaller,
        now_ms: i64,
    ) -> Result<PairDeleteResponse> {
        let row = require_live_pair_slot(self.store.get_pair_slot(slot).await?, now_ms)?;
        pair_role(caller, &row)?;
        self.store.delete_pair_slot(slot).await?;
        Ok(PairDeleteResponse { deleted: true })
    }

    async fn fail_recovery(&self, scope: &Scope, now_ms: i64) -> Result<ServerError> {
        let _ = self.store.record_recovery_failure(scope, now_ms).await?;
        Ok(ServerError::refused(
            401,
            "recovery_failed",
            "recovery failed",
        ))
    }

    async fn mint_recovery_session(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let raw_hex = random_hex_32()?;
        let raw_bytes = HEXLOWER
            .decode(raw_hex.as_bytes())
            .map_err(|_| ServerError::Storage("random decode failed".to_owned()))?;
        let token = BASE64URL_NOPAD.encode(&raw_bytes);
        let token_hash_hex = sha256_hex_str(&format!("rightpass-recovery-session|{token}"));
        let expires_at = now_ms.saturating_add(RECOVERY_SESSION_TTL_MS);
        let stored = self
            .store
            .store_recovery_session(scope, &token_hash_hex, generation, now_ms, expires_at)
            .await?;
        if !stored {
            if self.store.load_erase_state(scope).await?.erase_pending {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            return Err(ServerError::refused(
                401,
                "recovery_failed",
                "recovery failed",
            ));
        }
        Ok(RecoverySessionResponse {
            token,
            expires_at,
            scope: "recovery",
        })
    }

    async fn authenticate_recovery_session(
        &self,
        auth_header: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRecoverySession> {
        let Some(token) = auth_header
            .and_then(|h| h.strip_prefix("Bearer "))
            .filter(|t| is_valid_recovery_bearer(t))
        else {
            return Err(ServerError::refused(
                401,
                "missing_token",
                "recovery token required",
            ));
        };
        let token_hash_hex = sha256_hex_str(&format!("rightpass-recovery-session|{token}"));
        let app = self.config.recovery_app.as_str();
        let Some(row) = self
            .store
            .lookup_recovery_session(app, &token_hash_hex, now_ms)
            .await?
        else {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        };
        let scope = Scope::for_authenticated_principal(app, &row.account_id)?;
        Ok(AdmittedRecoverySession {
            token_hash_hex,
            scope,
            generation: row.generation,
        })
    }

    fn decoy_webauthn_id(&self, account: &str) -> Result<String> {
        if self.config.jwt_secret.is_empty() {
            return Err(ServerError::refused(
                503,
                "auth_not_configured",
                "SYNC_JWT_SECRET is not configured on this deployment",
            ));
        }
        let mut mac = HmacSha256::new_from_slice(self.config.jwt_secret.as_bytes())
            .map_err(|_| ServerError::Storage("hmac init failed".to_owned()))?;
        mac.update(format!("rightpass-webauthn-decoy|{account}").as_bytes());
        Ok(BASE64URL_NOPAD.encode(&mac.finalize().into_bytes()))
    }

    /// `POST /v2/recovery/register` `{ verifier, meta, generation, webauthn? }`.
    async fn recovery_register_body(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryRegisterResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"verifier\", \"meta\", \"generation\"}",
            ));
        };
        let Some(meta_val) = obj.get("meta").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"verifier\", \"meta\", \"generation\"}",
            ));
        };
        let Some(verifier) = obj
            .get("verifier")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "verifier must be 32 bytes of lower-case hex",
            ));
        };
        // Reject non-canonical y >= p and small-order Ed25519 verifiers at registration.
        if !check_strict_ed25519_pubkey(&verifier) {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "verifier must be a valid canonical Ed25519 public key",
            ));
        }
        let Some(generation) = obj
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|&g| g <= MAX_SEQUENCE)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "generation must be a non-negative integer",
            ));
        };
        let meta_json =
            serde_json::to_string(meta_val).map_err(|e| ServerError::Encoding(e.to_string()))?;
        if meta_json.len() > RECOVERY_META_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "meta too large",
            ));
        }
        let replace_webauthn = obj.contains_key("webauthn");
        let creds = validate_webauthn_credentials(&self.verifier, obj.get("webauthn")).await?;
        let webauthn_json =
            serde_json::to_string(&creds).map_err(|e| ServerError::Encoding(e.to_string()))?;

        match self
            .store
            .register_recovery(
                scope,
                caller,
                RegisterRecoveryInput {
                    verifier: &verifier,
                    generation,
                    meta_json: &meta_json,
                    replace_webauthn,
                    webauthn_json: &webauthn_json,
                    now_ms,
                    max_step: RECOVERY_MAX_STEP,
                },
            )
            .await?
        {
            RegisterRecoveryResult::Registered { generation } => {
                Ok(RecoveryRegisterResponse { generation })
            }
            RegisterRecoveryResult::GenerationTooHigh => Err(ServerError::refused(
                422,
                "generation_too_high",
                "generation is too far above the stored one",
            )),
            RegisterRecoveryResult::GenerationRegressed => Err(ServerError::refused(
                409,
                "generation_regressed",
                "generation is below the stored one",
            )),
            RegisterRecoveryResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            RegisterRecoveryResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            RegisterRecoveryResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            RegisterRecoveryResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
        }
    }

    /// `POST /v2/recovery/challenge` `{ account, lookup }`.
    async fn recovery_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryChallengeResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(lookup) = obj
            .get("lookup")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "lookup must be 32 bytes of lower-case hex",
            ));
        };
        let scope = Scope::for_authenticated_principal(&self.config.recovery_app, &account)?;

        let challenge = random_hex_32()?;
        let expires_at = now_ms.saturating_add(RECOVERY_CHALLENGE_TTL_MS);
        self.store
            .store_recovery_challenge(&scope, "challenge", &challenge, lookup, now_ms, expires_at)
            .await?;
        Ok(RecoveryChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
        })
    }

    /// `POST /v2/recovery/webauthn/challenge` `{ account }`.
    async fn recovery_webauthn_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryWebAuthnChallengeResponse> {
        let (account, _) = parse_recovery_account_body(body)?;
        let scope = Scope::for_authenticated_principal(&self.config.recovery_app, &account)?;

        let challenge = random_hex_32()?;
        let expires_at = now_ms.saturating_add(RECOVERY_CHALLENGE_TTL_MS);
        let stored_webauthn = self
            .store
            .store_recovery_challenge(&scope, "webauthn", &challenge, "", now_ms, expires_at)
            .await?;
        let mut credential_ids: Vec<String> = match stored_webauthn {
            Some(raw) => serde_json::from_str::<Vec<StoredCredential>>(&raw)
                .map_err(|e| ServerError::Encoding(e.to_string()))?
                .into_iter()
                .map(|c| c.id)
                .collect(),
            None => Vec::new(),
        };
        if credential_ids.is_empty() {
            credential_ids.push(self.decoy_webauthn_id(&account)?);
        }
        Ok(RecoveryWebAuthnChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
            credential_ids,
        })
    }

    /// `POST /v2/recovery/session` `{ account, lookup, challenge, signature }`.
    async fn recovery_session_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(lookup) = obj
            .get("lookup")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "lookup must be 32 bytes of lower-case hex",
            ));
        };
        let Some(challenge) = obj
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge must be 32 bytes of lower-case hex",
            ));
        };
        let Some(sig_bytes) = obj
            .get("signature")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<64>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "signature must be 64 bytes of lower-case hex",
            ));
        };

        let scope = Scope::for_authenticated_principal(&self.config.recovery_app, &account)?;

        let taken = self
            .store
            .consume_recovery_challenge(&scope, "challenge", challenge, lookup, now_ms)
            .await?;
        let exp = taken.as_ref().map_or(0, |t| t.expires_at);
        let msg = format!(
            "{RECOVERY_PROOF_DOMAIN}rightpass-recovery/1\n{account}\n{lookup}\n{challenge}\n{origin}\n{exp}"
        );
        // Always run a full Ed25519 verification (against a canonical dummy key/signature when
        // the challenge or account is absent) so timing does not leak account state.
        let (verify_key, verify_sig) = match taken.as_ref() {
            Some(t) => (&t.row.verifier, &sig_bytes),
            None => (&DUMMY_VERIFY_KEY, &DUMMY_SIGNATURE),
        };
        let ok = self
            .verifier
            .verify_strict(verify_key, msg.as_bytes(), verify_sig)
            .await?;
        let Some(t) = taken else {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        if !ok {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        }
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }
        self.mint_recovery_session(&scope, t.row.generation, now_ms)
            .await
    }

    /// `POST /v2/recovery/webauthn/session` `{ account, challenge, assertion }`.
    async fn recovery_webauthn_session_body(
        &self,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(challenge) = obj
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge must be 32 bytes of lower-case hex",
            ));
        };
        let assertion = parse_assertion(obj.get("assertion"))?;

        let scope = Scope::for_authenticated_principal(&self.config.recovery_app, &account)?;

        let Some(taken) = self
            .store
            .consume_recovery_challenge(&scope, "webauthn", challenge, "", now_ms)
            .await?
        else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let mut creds: Vec<StoredCredential> = serde_json::from_str(&taken.row.webauthn)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        let Some(pos) = creds.iter().position(|c| c.id == assertion.id) else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let Some(cred) = creds.get(pos) else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let Some(new_counter) =
            verify_webauthn_assertion(&self.verifier, cred, challenge, &assertion).await?
        else {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }
        if let Some(cred_mut) = creds.get_mut(pos) {
            cred_mut.sign_count = new_counter;
        }
        let updated_json =
            serde_json::to_string(&creds).map_err(|e| ServerError::Encoding(e.to_string()))?;
        self.store
            .update_recovery_webauthn(&scope, &updated_json)
            .await?;
        self.mint_recovery_session(&scope, taken.row.generation, now_ms)
            .await
    }

    /// `GET /v2/recovery/bundle`.
    async fn recovery_bundle(
        &self,
        session: &AdmittedRecoverySession,
    ) -> Result<RecoveryBundleResponse> {
        let data = self.store.load_recovery_bundle(&session.scope).await?;
        let Some(row) = data.row else {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        };
        if row.state != "active" || row.generation != session.generation {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        }
        let roster_chars = data.roster_entries.iter().fold(0usize, |acc, e| {
            acc.saturating_add(e.len()).saturating_add(1)
        });
        if row
            .meta
            .len()
            .saturating_add(row.statements.len())
            .saturating_add(roster_chars)
            > RECOVERY_BUNDLE_MAX_CHARS
        {
            return Err(ServerError::refused(
                413,
                "bundle_too_large",
                "recovery bundle is too large",
            ));
        }
        let meta: serde_json::Value =
            serde_json::from_str(&row.meta).map_err(|e| ServerError::Encoding(e.to_string()))?;
        let statements: serde_json::Value = serde_json::from_str(&row.statements)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        let mut roster = Vec::with_capacity(data.roster_entries.len());
        for raw in data.roster_entries {
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            roster.push(val);
        }
        Ok(RecoveryBundleResponse {
            meta,
            roster,
            generation: row.generation,
            statements,
        })
    }

    /// `POST /v2/recovery/enroll` `{ entry, statement, newVerifier }`.
    async fn recovery_enroll_body(
        &self,
        session: &AdmittedRecoverySession,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryEnrollResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(entry_val) = obj.get("entry").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(statement_val) = obj.get("statement").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(new_verifier) = obj
            .get("newVerifier")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "newVerifier must be 32 bytes of lower-case hex",
            ));
        };
        // Reject non-canonical y >= p and small-order Ed25519 verifiers on rotation.
        if !check_strict_ed25519_pubkey(&new_verifier) {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "newVerifier must be a valid canonical Ed25519 public key",
            ));
        }
        let statement_json = serde_json::to_string(statement_val)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        if statement_json.len() > RECOVERY_STATEMENT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "statement too large",
            ));
        }

        let Some(row) = self.store.load_recovery_row(&session.scope).await? else {
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        };
        if row.state != "active" || row.generation != session.generation {
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        }
        if new_verifier == row.verifier {
            return Err(ServerError::refused(
                422,
                "verifier_reused",
                "enrolling needs a new verifier",
            ));
        }
        let mut statements: Vec<serde_json::Value> = serde_json::from_str(&row.statements)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        if statements.len() >= RECOVERY_MAX_STATEMENTS {
            return Err(ServerError::refused(
                409,
                "recovery_history_full",
                "too many recoveries on record; register again from a signed-in device",
            ));
        }

        if !self
            .store
            .claim_recovery_enroll(&session.scope, session.generation, now_ms)
            .await?
        {
            if self
                .store
                .load_erase_state(&session.scope)
                .await?
                .erase_pending
            {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        }

        let outcome = match self
            .append_roster_value(
                &session.scope,
                RosterWriteGuard::Recovery {
                    generation: session.generation,
                },
                entry_val,
                now_ms,
            )
            .await
        {
            Ok(res) => res.outcome,
            Err(err) => {
                let _ = self
                    .store
                    .release_recovery_enroll(&session.scope, session.generation, now_ms)
                    .await;
                return Err(err);
            }
        };

        statements.push(statement_val.clone());
        let statements_json =
            serde_json::to_string(&statements).map_err(|e| ServerError::Encoding(e.to_string()))?;
        let generation = self
            .store
            .complete_recovery_enroll(
                &session.scope,
                CompleteRecoveryEnrollInput {
                    generation: session.generation,
                    new_verifier: &new_verifier,
                    statements_json: &statements_json,
                    session_token_hash: &session.token_hash_hex,
                    now_ms,
                },
            )
            .await?;
        Ok(RecoveryEnrollResponse {
            outcome,
            generation,
        })
    }

    async fn admit_pair_caller(
        &self,
        authorization: Option<&str>,
        client_ip: Option<&str>,
        now_ms: i64,
    ) -> Result<PairCaller> {
        let header = authorization.unwrap_or("");
        if let Some(secret_hex) = header.strip_prefix("Pair ") {
            if let Some(secret_bytes) = decode_fixed_hex::<16>(secret_hex) {
                self.throttle_ip("pair", client_ip, PAIR_IP_PER_MIN, now_ms)
                    .await?;
                let mut hasher = Sha256::new();
                hasher.update(secret_bytes);
                let digest = hasher.finalize();
                let secret_hash: Hash = digest.into();
                return Ok(PairCaller::NewDevice { secret_hash });
            }
        }
        if header.starts_with("Bearer ") {
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_principal(&principal, &scope, 1, now_ms).await?;
            return Ok(PairCaller::Approver {
                scope,
                erase_cutoff_ms: principal.erase_cutoff_ms(),
            });
        }
        Err(ServerError::refused(
            401,
            "missing_token",
            "a pairing secret or a bearer token is required",
        ))
    }

    fn require_blobs(&self) -> Result<&B> {
        if !self.blobs.is_available() {
            return Err(ServerError::refused(
                503,
                "blob_store_unavailable",
                "this worker stores no files",
            ));
        }
        Ok(&self.blobs)
    }

    async fn list_files_vec(&self, scope: &Scope) -> Result<Vec<StoredFileSummary>> {
        let blobs = self.require_blobs()?;
        let prefix = format!("{}/{}/v2-files/", scope.app(), scope.account());
        let page = blobs.list_prefix(&prefix, MAX_FILES, None).await?;
        let mut out = Vec::with_capacity(page.objects.len());
        for obj in page.objects {
            let id = obj.key.strip_prefix(&prefix).unwrap_or(&obj.key).to_owned();
            out.push(StoredFileSummary {
                id,
                size: obj.size,
                uploaded: obj.uploaded_ms,
            });
        }
        Ok(out)
    }

    /// `GET /v2/files`.
    async fn list_files(&self, scope: &Scope) -> Result<FileListResponse> {
        Ok(FileListResponse {
            files: self.list_files_vec(scope).await?,
        })
    }

    /// `GET /v2/files/{id}`.
    async fn get_file(&self, scope: &Scope, id: &str) -> Result<HttpResponse> {
        let blobs = self.require_blobs()?;
        let key = format!("{}/{}/v2-files/{id}", scope.app(), scope.account());
        let Some(bytes) = blobs.get(&key).await? else {
            return Err(ServerError::refused(404, "file_missing", "no such file"));
        };
        let len_str = bytes.len().to_string();
        Ok(HttpResponse {
            status: 200,
            headers: vec![
                (
                    "content-type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
                ("content-length".to_owned(), len_str),
                ("cache-control".to_owned(), "no-store".to_owned()),
                ("x-content-type-options".to_owned(), "nosniff".to_owned()),
            ],
            body: bytes,
        })
    }

    async fn list_all_account_files(&self, prefix: &str) -> Result<Vec<BlobEntry>> {
        let blobs = self.require_blobs()?;
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = blobs
                .list_prefix(prefix, MAX_FILES, cursor.as_deref())
                .await?;
            all.extend(page.objects);
            if !page.truncated {
                return Ok(all);
            }
            let Some(next) = page.cursor else {
                return Err(ServerError::Storage(
                    "blob listing truncated without continuation cursor".to_owned(),
                ));
            };
            cursor = Some(next);
        }
    }

    /// Post-put and retry verification for a committed blob:
    /// 1. Primary re-read of erase state (`erased_at >= erase_cutoff_ms` or `erase_pending`) ->
    ///    delete the blob and refuse.
    /// 2. Deterministic oldest-first quota rank across all account files -> if outside
    ///    `MAX_FILES` or `file_cap_bytes`, delete ONLY this blob and refuse `413 quota_exceeded`.
    ///    Errors from `load_erase_state` or `list_prefix` propagate (`500`) without deleting the
    ///    file, so a client retry of the same `file_id` re-runs this check and answers accurately.
    async fn verify_committed_file(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        prefix: &str,
        key: &str,
    ) -> Result<FileStoreResponse> {
        let erase_state = self.store.load_erase_state(scope).await?;
        if erase_state.erased_at.is_some_and(|t| t >= erase_cutoff_ms) {
            let _ = self.blobs.delete_keys(&[key.to_owned()]).await;
            return Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            ));
        }
        if erase_state.erase_pending {
            let _ = self.blobs.delete_keys(&[key.to_owned()]).await;
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }

        let all_files = self.list_all_account_files(prefix).await?;
        if !is_within_quota_rank(&all_files, key, MAX_FILES, self.config.file_cap_bytes) {
            let _ = self.blobs.delete_keys(&[key.to_owned()]).await;
            return Err(ServerError::refused(
                413,
                "quota_exceeded",
                "the account has no room for this file",
            ));
        }
        Ok(FileStoreResponse { stored: true })
    }

    /// `POST /v2/files/{id}` over any streaming or buffered [`BlobStore::PutSource`].
    async fn put_file_stream(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        id: &str,
        upload: FileUpload<B::PutSource>,
        now_ms: i64,
    ) -> Result<FileStoreResponse> {
        let FileUpload {
            declared_size,
            sha256,
            source,
        } = upload;
        let blobs = self.require_blobs()?;
        let prefix = format!("{}/{}/v2-files/", scope.app(), scope.account());
        let key = Self::file_key(scope, id);
        if let Some(existing) = blobs.head(&key).await? {
            let same = existing
                .sha256
                .as_ref()
                .is_some_and(|stored| constant_time_eq_32(stored, &sha256));
            if !same {
                return Err(ServerError::refused(
                    409,
                    "file_exists",
                    "other bytes are stored under that id",
                ));
            }
            return self
                .verify_committed_file(scope, erase_cutoff_ms, &prefix, &key)
                .await;
        }

        // Fast-fail quota check before streaming up to 50 MiB.
        let before = blobs.list_prefix(&prefix, MAX_FILES, None).await?;
        let used_before = before
            .objects
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.size));
        if before.truncated
            || before.objects.len() >= MAX_FILES
            || used_before.saturating_add(declared_size) > self.config.file_cap_bytes
        {
            return Err(ServerError::refused(
                413,
                "quota_exceeded",
                "the account has no room for this file",
            ));
        }

        // Conditional put-if-absent: never overwrites an existing object on concurrent upload.
        match blobs
            .put_if_absent(&key, source, declared_size, &sha256, now_ms)
            .await?
        {
            PutBlobResult::AlreadyExists => {
                let same = blobs
                    .head(&key)
                    .await?
                    .and_then(|h| h.sha256)
                    .is_some_and(|stored| constant_time_eq_32(&stored, &sha256));
                if !same {
                    return Err(ServerError::refused(
                        409,
                        "file_exists",
                        "other bytes are stored under that id",
                    ));
                }
                self.verify_committed_file(scope, erase_cutoff_ms, &prefix, &key)
                    .await
            }
            PutBlobResult::Stored => {
                self.verify_committed_file(scope, erase_cutoff_ms, &prefix, &key)
                    .await
            }
        }
    }

    /// `POST /v2/files/delete` `{ ids: [...] }`.
    async fn delete_files_body(&self, scope: &Scope, body: &[u8]) -> Result<FileDeleteResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let ids_arr = raw_body
            .as_object()
            .and_then(|obj| obj.get("ids"))
            .and_then(serde_json::Value::as_array);
        let Some(ids_val) = ids_arr else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "ids must name 1 to 1000 files",
            ));
        };
        if ids_val.is_empty() || ids_val.len() > MAX_FILES {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "ids must name 1 to 1000 files",
            ));
        }
        let prefix = format!("{}/{}/v2-files/", scope.app(), scope.account());
        let mut keys = Vec::with_capacity(ids_val.len());
        for item in ids_val {
            let Some(id) = item
                .as_str()
                .filter(|s| decode_fixed_hex::<16>(s).is_some())
            else {
                return Err(ServerError::refused(
                    400,
                    "bad_request",
                    "ids must name 1 to 1000 files",
                ));
            };
            keys.push(format!("{prefix}{id}"));
        }
        let blobs = self.require_blobs()?;
        let _ = blobs.delete_keys(&keys).await?;
        Ok(FileDeleteResponse {
            deleted: keys.len(),
        })
    }

    async fn delete_blobs_by_prefix(&self, prefix: &str) -> Result<u64> {
        if !self.blobs.is_available() {
            return Ok(0);
        }
        let mut deleted = 0u64;
        let mut cursor: Option<String> = None;
        loop {
            let page = self
                .blobs
                .list_prefix(prefix, MAX_FILES, cursor.as_deref())
                .await?;
            if !page.objects.is_empty() {
                let keys: Vec<String> = page.objects.into_iter().map(|o| o.key).collect();
                let count = u64::try_from(keys.len()).unwrap_or(0);
                let _ = self.blobs.delete_keys(&keys).await?;
                deleted = deleted.saturating_add(count);
            }
            if !page.truncated {
                return Ok(deleted);
            }
            let Some(next) = page.cursor else {
                return Err(ServerError::Storage(
                    "blob listing truncated without continuation cursor".to_owned(),
                ));
            };
            cursor = Some(next);
        }
    }

    /// `DELETE /v1/sync/account` (idempotent account erase; `v2_deployment_owner` stays locked).
    async fn erase_account(&self, scope: &Scope, now_ms: i64) -> Result<EraseAccountResponse> {
        // 1. Write erase marker + `erase_pending` generation token atomically first so old tokens
        //    are revoked immediately and concurrent erases cannot clear each other's pending guard.
        let erase_gen = self.store.mark_account_erased(scope, now_ms).await?;

        // 2. Delete all blobs under `{app}/{account}/` (paginated).
        let prefix = format!("{}/{}/", scope.app(), scope.account());
        let mut blobs = self.delete_blobs_by_prefix(&prefix).await?;

        // 3. Delete all account DB rows atomically (NEVER touching `v2_deployment_owner` or `erase_pending`).
        let counts = self.store.delete_account_rows(scope).await?;

        // 4. Sweep blobs a second time for any write that raced step 2.
        blobs = blobs.saturating_add(self.delete_blobs_by_prefix(&prefix).await?);

        // 5. Clear `erase_pending` ONLY if this erase generation is still the latest.
        self.store.clear_erase_pending(scope, erase_gen).await?;

        Ok(EraseAccountResponse {
            erased: EraseReport {
                records: counts.records,
                zones: counts.zones,
                blobs,
                log_ops: counts.log_ops,
            },
        })
    }

    async fn v1_row_to_wire(&self, row: &StoredV1Record) -> Result<WireRecord> {
        let enc = if let Some(inline) = &row.enc {
            Some(BASE64.encode(inline))
        } else if let Some(key) = &row.r2_key {
            if !self.blobs.is_available() {
                return Err(ServerError::refused(
                    500,
                    "blob_missing",
                    "stored body is unavailable",
                ));
            }
            let Some(bytes) = self.blobs.get(key).await? else {
                return Err(ServerError::refused(
                    500,
                    "blob_missing",
                    "stored body is unavailable",
                ));
            };
            Some(BASE64.encode(&bytes))
        } else {
            None
        };
        Ok(WireRecord {
            name: row.name.clone(),
            record_type: row.record_type.clone(),
            seq: row.seq,
            change_tag: row.version.to_string(),
            updated_at: row.updated_at,
            deleted_at: row.deleted_at,
            enc,
        })
    }

    /// `POST /v1/sync/zones/{zone}` (idempotent zone prepare).
    async fn prepare_zone_route(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        now_ms: i64,
    ) -> Result<ZonePrepareResponse> {
        match self
            .store
            .prepare_zone(scope, caller, zone, MAX_ZONES_PER_ACCOUNT, now_ms)
            .await?
        {
            PrepareZoneResult::Created => Ok(ZonePrepareResponse {
                zone: zone.to_owned(),
                created: true,
            }),
            PrepareZoneResult::AlreadyExists => Ok(ZonePrepareResponse {
                zone: zone.to_owned(),
                created: false,
            }),
            PrepareZoneResult::ZoneLimit => Err(ServerError::refused(
                403,
                "zone_limit",
                "at most 16 zones per account",
            )),
            PrepareZoneResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PrepareZoneResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            PrepareZoneResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "device was revoked; sign in again",
            )),
            PrepareZoneResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "device token required once a device is enrolled",
            )),
        }
    }

    /// `GET /v1/sync/zones/{zone}/changes?since=&limit=`.
    async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        query: Option<&str>,
    ) -> Result<ZoneChangesResponse> {
        let params = parse_query(query)?;
        let limit = parse_v1_changes_limit(params.get("limit").map(String::as_str))?;
        let (since, malformed_cursor) =
            parse_v1_changes_since(params.get("since").map(String::as_str));

        let fetch_limit = limit.saturating_add(1);
        let Some((info, rows)) = self
            .store
            .fetch_zone_changes(scope, zone, since, fetch_limit)
            .await?
        else {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        };
        if malformed_cursor || since > info.last_seq || (since != 0 && since < info.floor_seq) {
            return Err(ServerError::refused(
                410,
                "token_expired",
                "cursor is no longer valid; replay from the start",
            ));
        }

        let mut more = rows.len() > limit;
        let mut page: Vec<StoredV1Record> = Vec::new();
        let mut bytes = 0usize;
        for row in rows.into_iter().take(limit) {
            let row_bytes = usize::try_from(row.size_bytes).unwrap_or(usize::MAX);
            if !page.is_empty() && bytes.saturating_add(row_bytes) > PAGE_BYTE_BUDGET {
                more = true;
                break;
            }
            bytes = bytes.saturating_add(row_bytes);
            page.push(row);
        }

        let last_seq_included = page.last().map(|r| r.seq);
        let mut records = Vec::with_capacity(page.len());
        for row in &page {
            records.push(self.v1_row_to_wire(row).await?);
        }
        let new_token = match (more, last_seq_included) {
            (true, Some(seq)) => seq,
            _ => info.last_seq,
        };
        Ok(ZoneChangesResponse {
            records,
            deleted_record_names: Vec::new(),
            new_token: new_token.to_string(),
            more_coming: more,
        })
    }

    /// `GET /v1/sync/zones/{zone}/records/{name}`.
    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<ZoneRecordResponse> {
        let Some((_, row_opt)) = self.store.fetch_zone_record(scope, zone, name).await? else {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        };
        let record = match row_opt {
            Some(row) => Some(self.v1_row_to_wire(&row).await?),
            None => None,
        };
        Ok(ZoneRecordResponse { record })
    }

    async fn rollback_v1_blobs(&self, staged: &[StagedV1Write]) {
        let keys: Vec<String> = staged
            .iter()
            .filter(|w| w.newly_put)
            .filter_map(|w| w.write.r2_key.clone())
            .collect();
        if !keys.is_empty() && self.blobs.is_available() {
            let _ = self.blobs.delete_keys(&keys).await;
        }
    }

    /// `POST /v1/sync/zones/{zone}/save`.
    async fn save_zone_records(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<ZoneSaveResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be an object",
            ));
        };
        let policy = match obj.get("policy").and_then(serde_json::Value::as_str) {
            Some("overwrite") => ZoneSavePolicy::Overwrite,
            Some("if_server_unchanged") => ZoneSavePolicy::IfServerUnchanged,
            _ => {
                return Err(ServerError::refused(
                    400,
                    "bad_policy",
                    "policy must be \"overwrite\" or \"if_server_unchanged\"",
                ))
            }
        };
        let Some(raw_records) = obj.get("records").and_then(serde_json::Value::as_array) else {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "records must be an array",
            ));
        };
        let max_records = self.config.effective_max_push_ops();
        if raw_records.len() > max_records {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "records exceeds max_save_records",
            ));
        }

        // Admission charged cost 1; charge the remaining (len - 1) units so total cost matches len.
        if raw_records.len() > 1 {
            let extra = u64::try_from(raw_records.len().saturating_sub(1))
                .map_err(|_| ServerError::Corrupt)?;
            let count = self
                .store
                .charge_rate_limit(scope, rate_window_start(now_ms), extra)
                .await?;
            if count > self.config.rate_limit_per_minute {
                return Err(ServerError::RateLimited {
                    retry_after_s: retry_after_seconds(now_ms),
                });
            }
        }

        let parsed: Vec<ParsedV1Record> =
            raw_records.iter().map(parse_incoming_v1_record).collect();
        let valid_names: Vec<String> = parsed
            .iter()
            .filter_map(|p| match p {
                ParsedV1Record::Valid(item) => Some(item.name.clone()),
                ParsedV1Record::Invalid { .. } => None,
            })
            .collect();

        let prefetch = self
            .store
            .load_zone_save_prefetch(scope, zone, &valid_names)
            .await?;
        if prefetch.zone.is_none() {
            return Err(ServerError::refused(
                404,
                "zone_missing",
                "zone does not exist; call prepare first",
            ));
        }

        let mut used = prefetch.used_bytes;
        let mut outcomes: Vec<Option<ZoneSaveOutcome>> = vec![None; parsed.len()];
        let mut staged: Vec<StagedV1Write> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();

        for (pos, entry) in parsed.into_iter().enumerate() {
            let item = match entry {
                ParsedV1Record::Valid(v) => v,
                ParsedV1Record::Invalid {
                    name,
                    code,
                    message,
                } => {
                    if let Some(slot) = outcomes.get_mut(pos) {
                        *slot = Some(ZoneSaveOutcome::Error {
                            name,
                            code: code.to_owned(),
                            message: message.to_owned(),
                        });
                    }
                    continue;
                }
            };

            if !seen.insert(item.name.clone()) {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "invalid_record".to_owned(),
                        message: "duplicate name in one save".to_owned(),
                    });
                }
                continue;
            }

            let size = item.enc.as_ref().map_or(0usize, Vec::len);
            if size > MAX_RECORD_BYTES {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "record_too_large".to_owned(),
                        message: "record body exceeds 1048576 bytes".to_owned(),
                    });
                }
                continue;
            }
            let size_u64 = u64::try_from(size).map_err(|_| ServerError::Corrupt)?;
            let current = prefetch.existing.get(&item.name);
            let current_size = current.map_or(0u64, |c| c.size_bytes);
            if size_u64 > current_size
                && used.saturating_add(size_u64.saturating_sub(current_size))
                    > self.config.storage_cap_bytes
            {
                if let Some(slot) = outcomes.get_mut(pos) {
                    *slot = Some(ZoneSaveOutcome::Error {
                        name: item.name,
                        code: "quota_exceeded".to_owned(),
                        message: "account storage cap reached".to_owned(),
                    });
                }
                continue;
            }

            let mut expected_version: Option<u64> = None;
            if policy == ZoneSavePolicy::IfServerUnchanged {
                let mismatch = match item.expected_tag.as_deref() {
                    None => current.is_some(),
                    Some(tag) => {
                        !is_valid_v1_tag(tag)
                            || current.is_none_or(|c| c.version.to_string() != tag)
                    }
                };
                if mismatch {
                    let server_record = match current {
                        Some(c) => Some(self.v1_row_to_wire(c).await?),
                        None => None,
                    };
                    if let Some(slot) = outcomes.get_mut(pos) {
                        *slot = Some(ZoneSaveOutcome::Conflict {
                            name: item.name,
                            server_record,
                        });
                    }
                    continue;
                }
                if let Some(tag) = item.expected_tag.as_deref() {
                    let ver = tag.parse::<u64>().map_err(|_| ServerError::Corrupt)?;
                    expected_version = Some(ver);
                }
            }

            let (inline_enc, r2_key, newly_put) = match item.enc {
                Some(enc_bytes) if size > self.config.blob_spill_bytes => {
                    if !self.blobs.is_available() {
                        if let Some(slot) = outcomes.get_mut(pos) {
                            *slot = Some(ZoneSaveOutcome::Error {
                                name: item.name,
                                code: "blob_store_unavailable".to_owned(),
                                message: "large bodies are not enabled on this worker".to_owned(),
                            });
                        }
                        continue;
                    }
                    let enc_sha: [u8; 32] = Sha256::digest(&enc_bytes).into();
                    let key = v1_spill_blob_key(scope, zone, &item.name, &enc_sha);
                    let mut put_new = false;
                    if current.and_then(|c| c.r2_key.as_deref()) != Some(key.as_str()) {
                        match self
                            .blobs
                            .put_if_absent(&key, enc_bytes.into(), size_u64, &enc_sha, now_ms)
                            .await
                        {
                            Ok(PutBlobResult::Stored) => {
                                put_new = true;
                            }
                            Ok(PutBlobResult::AlreadyExists) => {}
                            Err(_) => {
                                if let Some(slot) = outcomes.get_mut(pos) {
                                    *slot = Some(ZoneSaveOutcome::Error {
                                        name: item.name,
                                        code: "blob_store_error".to_owned(),
                                        message: "could not store body".to_owned(),
                                    });
                                }
                                continue;
                            }
                        }
                    }
                    (None, Some(key), put_new)
                }
                Some(enc_bytes) => (Some(enc_bytes), None, false),
                None => (None, None, false),
            };

            used = if size_u64 >= current_size {
                used.saturating_add(size_u64.saturating_sub(current_size))
            } else {
                used.saturating_sub(current_size.saturating_sub(size_u64))
            };
            let prev_r2_key = current.and_then(|c| c.r2_key.clone());
            staged.push(StagedV1Write {
                pos,
                prev_r2_key,
                newly_put,
                write: PendingZoneWrite {
                    name: item.name,
                    record_type: item.record_type,
                    updated_at: item.updated_at,
                    deleted_at: item.deleted_at,
                    enc: inline_enc,
                    r2_key,
                    size_bytes: size_u64,
                    policy,
                    expected_version,
                },
            });
        }

        if !staged.is_empty() {
            let writes: Vec<PendingZoneWrite> = staged.iter().map(|s| s.write.clone()).collect();
            let commit_res = match self
                .store
                .commit_zone_writes(scope, caller, zone, &writes, now_ms)
                .await
            {
                Ok(r) => r,
                Err(err) => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(err);
                }
            };

            let write_outcomes = match commit_res {
                ZoneCommitResult::Committed(v) => v,
                ZoneCommitResult::ZoneMissing => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        404,
                        "zone_missing",
                        "zone does not exist; call prepare first",
                    ));
                }
                ZoneCommitResult::TokenRevoked => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
                ZoneCommitResult::EraseInProgress => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        409,
                        "erase_in_progress",
                        "account erase did not finish; retry DELETE /v1/sync/account",
                    ));
                }
                ZoneCommitResult::DeviceRevoked => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "device_revoked",
                        "device was revoked; sign in again",
                    ));
                }
                ZoneCommitResult::DeviceTokenNeeded => {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "device_token_needed",
                        "device token required once a device is enrolled",
                    ));
                }
            };

            let mut lost_indices: Vec<usize> = Vec::new();
            let mut any_saved_new_blob = false;
            for (idx, (st, out)) in staged.iter().zip(write_outcomes).enumerate() {
                match out {
                    ZoneWriteOutcome::Saved { version, seq } => {
                        if st.newly_put {
                            any_saved_new_blob = true;
                        }
                        if let Some(old_key) = &st.prev_r2_key {
                            if st.write.r2_key.as_deref() != Some(old_key.as_str())
                                && self.blobs.is_available()
                            {
                                let _ = self.blobs.delete_keys(std::slice::from_ref(old_key)).await;
                            }
                        }
                        if let Some(slot) = outcomes.get_mut(st.pos) {
                            *slot = Some(ZoneSaveOutcome::Ok {
                                name: st.write.name.clone(),
                                change_tag: version.to_string(),
                                seq,
                            });
                        }
                    }
                    ZoneWriteOutcome::Lost => {
                        lost_indices.push(idx);
                    }
                }
            }

            if !lost_indices.is_empty() {
                let mut lost_names = Vec::with_capacity(lost_indices.len());
                let mut lost_blobs = Vec::new();
                for &idx in &lost_indices {
                    if let Some(st) = staged.get(idx) {
                        lost_names.push(st.write.name.clone());
                        if st.newly_put {
                            if let Some(k) = &st.write.r2_key {
                                lost_blobs.push(k.clone());
                            }
                        }
                    }
                }
                if !lost_blobs.is_empty() && self.blobs.is_available() {
                    let _ = self.blobs.delete_keys(&lost_blobs).await;
                }
                let fresh = self
                    .store
                    .load_zone_records_by_names(scope, zone, &lost_names)
                    .await?;
                for &idx in &lost_indices {
                    if let Some(st) = staged.get(idx) {
                        let server_record = match fresh.get(&st.write.name) {
                            Some(row) => Some(self.v1_row_to_wire(row).await?),
                            None => None,
                        };
                        if let Some(slot) = outcomes.get_mut(st.pos) {
                            *slot = Some(ZoneSaveOutcome::Conflict {
                                name: st.write.name.clone(),
                                server_record,
                            });
                        }
                    }
                }
            }

            if any_saved_new_blob {
                let erase_state = self.store.load_erase_state(scope).await?;
                if erase_state
                    .erased_at
                    .is_some_and(|t| t >= caller.erase_cutoff_ms)
                {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
                if erase_state.erase_pending {
                    self.rollback_v1_blobs(&staged).await;
                    return Err(ServerError::refused(
                        409,
                        "erase_in_progress",
                        "account erase did not finish; retry DELETE /v1/sync/account",
                    ));
                }
            }
        }

        let final_outcomes: Vec<ZoneSaveOutcome> = outcomes.into_iter().flatten().collect();
        Ok(ZoneSaveResponse {
            outcomes: final_outcomes,
        })
    }

    /// Match route + method and run authentication, throttling, and admission BEFORE reading any request body.
    pub async fn admit_route(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        client_ip: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        self.admit_route_with_headers(
            method,
            path,
            RouteHeaders {
                authorization,
                client_ip,
                ..RouteHeaders::default()
            },
            now_ms,
        )
        .await
    }

    /// Match route + method and run authentication, header validation, throttling, and admission
    /// BEFORE reading any request body.
    pub async fn admit_route_with_headers(
        &self,
        method: &str,
        path: &str,
        headers: RouteHeaders<'_>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        let authorization = headers.authorization;
        let client_ip = headers.client_ip;
        let trimmed = path.trim_end_matches('/');

        if trimmed == "/v1/sync/health" {
            if method != "GET" {
                return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
            }
            return Ok(AdmittedRoute::HealthV1);
        }

        if trimmed == "/v1/sync/account" {
            if method != "DELETE" {
                return Err(ServerError::refused(
                    405,
                    "method_not_allowed",
                    "use DELETE",
                ));
            }
            let principal = self.authenticate_header_raw(authorization, now_ms)?;
            if headers.x_rightkit_confirm != Some("erase-account") {
                return Err(ServerError::refused(
                    400,
                    "confirmation_required",
                    "send header x-rightkit-confirm: erase-account",
                ));
            }
            let scope = principal.scope()?;
            self.admit_principal_with_mode(&principal, &scope, 1, now_ms, true)
                .await?;
            return Ok(AdmittedRoute::EraseAccount { scope });
        }

        if let Some(rest) = trimmed.strip_prefix("/v1/sync/zones/") {
            let parts: Vec<&str> = rest.split('/').collect();
            enum V1ZoneAction<'a> {
                Prepare(&'a str),
                Changes(&'a str),
                Save(&'a str),
                GetRecord(&'a str, &'a str),
            }
            let action = match parts.as_slice() {
                [raw_zone] if !raw_zone.is_empty() => V1ZoneAction::Prepare(raw_zone),
                [raw_zone, "changes"] if !raw_zone.is_empty() => V1ZoneAction::Changes(raw_zone),
                [raw_zone, "save"] if !raw_zone.is_empty() => V1ZoneAction::Save(raw_zone),
                [raw_zone, "records", raw_name] if !raw_zone.is_empty() && !raw_name.is_empty() => {
                    V1ZoneAction::GetRecord(raw_zone, raw_name)
                }
                _ => return Err(ServerError::refused(404, "not_found", "unknown route")),
            };
            match action {
                V1ZoneAction::Prepare(_) | V1ZoneAction::Save(_) if method != "POST" => {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                V1ZoneAction::Changes(_) | V1ZoneAction::GetRecord(_, _) if method != "GET" => {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                _ => {}
            }
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_principal(&principal, &scope, 1, now_ms).await?;

            let decode_zone = |raw: &str| -> Result<String> {
                let decoded = percent_decode_path_segment(raw)
                    .filter(|z| is_valid_v1_zone(z))
                    .ok_or_else(|| ServerError::refused(400, "bad_zone", "invalid zone name"))?;
                Ok(decoded)
            };

            return match action {
                V1ZoneAction::Prepare(raw_zone) => Ok(AdmittedRoute::ZonePrepare {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    device: principal.device,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::Changes(raw_zone) => Ok(AdmittedRoute::ZoneChanges {
                    scope,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::Save(raw_zone) => Ok(AdmittedRoute::ZoneSave {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    device: principal.device,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::GetRecord(raw_zone, raw_name) => {
                    let zone = decode_zone(raw_zone)?;
                    let name = percent_decode_path_segment(raw_name)
                        .filter(|n| is_valid_v1_name(n))
                        .ok_or_else(|| {
                            ServerError::refused(400, "bad_name", "invalid record name")
                        })?;
                    Ok(AdmittedRoute::ZoneGetRecord { scope, zone, name })
                }
            };
        }

        if trimmed == "/v2/files" || trimmed.starts_with("/v2/files/") {
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_principal(&principal, &scope, 1, now_ms).await?;

            if trimmed == "/v2/files" {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                return Ok(AdmittedRoute::ListFiles { scope });
            }
            let name = trimmed.strip_prefix("/v2/files/").unwrap_or("");
            if name == "delete" {
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                return Ok(AdmittedRoute::DeleteFiles { scope });
            }
            if decode_fixed_hex::<16>(name).is_none() {
                return Err(ServerError::refused(404, "not_found", "unknown route"));
            }
            if method == "GET" {
                return Ok(AdmittedRoute::GetFile {
                    scope,
                    id: name.to_owned(),
                });
            }
            if method == "POST" {
                let declared_u64 = headers
                    .content_length
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .filter(|&n| (1..=MAX_SEQUENCE).contains(&n));
                let sha256 = headers
                    .x_rightkit_sha256
                    .and_then(|v| decode_fixed_hex::<32>(v.trim()));
                let (Some(declared_u64), Some(sha256)) = (declared_u64, sha256) else {
                    return Err(ServerError::refused(
                        400,
                        "bad_request",
                        "a file needs content-length and x-rightkit-sha256",
                    ));
                };
                let max_file_u64 =
                    u64::try_from(MAX_FILE_BYTES).map_err(|_| ServerError::Corrupt)?;
                if declared_u64 > max_file_u64 {
                    return Err(ServerError::refused(
                        413,
                        "body_too_large",
                        "the file is too large",
                    ));
                }
                let _ = self.require_blobs()?;
                return Ok(AdmittedRoute::PutFile {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    id: name.to_owned(),
                    declared_size: declared_u64,
                    sha256,
                });
            }
            return Err(ServerError::refused(
                405,
                "method_not_allowed",
                "use GET or POST",
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("/v2/pair/") {
            let (slot_raw, is_messages) = match rest.strip_suffix("/messages") {
                Some(s) if !s.contains('/') => (s, true),
                None if !rest.contains('/') => (rest, false),
                _ => return Err(ServerError::refused(404, "not_found", "unknown route")),
            };
            if decode_fixed_hex::<16>(slot_raw).is_none() {
                return Err(ServerError::refused(
                    400,
                    "bad_slot",
                    "slot must be 32 lower-case hex characters",
                ));
            }
            let slot = slot_raw.to_owned();
            if !is_messages {
                if method == "POST" {
                    if !authorization.is_some_and(|h| h.starts_with("Bearer ")) {
                        return Err(ServerError::refused(
                            401,
                            "missing_token",
                            "the approver opens a slot with its sync token",
                        ));
                    }
                    let principal = self.authenticate_header(authorization, now_ms)?;
                    let scope = principal.scope()?;
                    self.admit_principal(&principal, &scope, 1, now_ms).await?;
                    self.throttle_ip("pair_open", client_ip, PAIR_OPEN_PER_IP, now_ms)
                        .await?;
                    self.throttle_account(&scope, "pair_open", PAIR_OPEN_PER_ACCOUNT, now_ms, "")
                        .await?;
                    return Ok(AdmittedRoute::PairOpen {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                        slot,
                    });
                }
                if method == "DELETE" {
                    let caller = self
                        .admit_pair_caller(authorization, client_ip, now_ms)
                        .await?;
                    return Ok(AdmittedRoute::PairDelete { slot, caller });
                }
                return Err(ServerError::refused(
                    405,
                    "method_not_allowed",
                    "use POST or DELETE",
                ));
            }
            if method == "POST" {
                let caller = self
                    .admit_pair_caller(authorization, client_ip, now_ms)
                    .await?;
                return Ok(AdmittedRoute::PairPostMessage {
                    slot,
                    caller,
                    client_ip: client_ip.map(str::to_owned),
                });
            }
            if method == "GET" {
                let caller = self
                    .admit_pair_caller(authorization, client_ip, now_ms)
                    .await?;
                return Ok(AdmittedRoute::PairGetMessages { slot, caller });
            }
            return Err(ServerError::refused(
                405,
                "method_not_allowed",
                "use GET or POST",
            ));
        }

        if trimmed.starts_with("/v2/recovery/") {
            if !self.config.allowed_apps.contains(&self.config.recovery_app) {
                return Err(ServerError::refused(
                    403,
                    "app_not_allowed",
                    "recovery is not enabled on this worker",
                ));
            }
            return match trimmed {
                "/v2/recovery/register" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    let principal = self.authenticate_header(authorization, now_ms)?;
                    let scope = principal.scope()?;
                    self.admit_principal(&principal, &scope, 1, now_ms).await?;
                    if principal.app != self.config.recovery_app {
                        return Err(ServerError::refused(
                            403,
                            "app_not_allowed",
                            "recovery is not enabled for this app",
                        ));
                    }
                    Ok(AdmittedRoute::RecoveryRegister {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                    })
                }
                "/v2/recovery/challenge" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryChallenge)
                }
                "/v2/recovery/webauthn/challenge" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryWebAuthnChallenge)
                }
                "/v2/recovery/session" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoverySession)
                }
                "/v2/recovery/webauthn/session" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryWebAuthnSession)
                }
                "/v2/recovery/bundle" => {
                    if method != "GET" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                    }
                    self.throttle_ip("recovery_bundle", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    let session = self
                        .authenticate_recovery_session(authorization, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryBundle { session })
                }
                "/v2/recovery/enroll" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery_enroll", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    let session = self
                        .authenticate_recovery_session(authorization, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryEnroll { session })
                }
                _ => Err(ServerError::refused(404, "not_found", "unknown route")),
            };
        }

        match trimmed {
            "/v2/sync/health" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                Ok(AdmittedRoute::Health)
            }
            "/v2/owner/claim" => {
                if !self.config.single_owner {
                    return Err(ServerError::refused(404, "not_found", "unknown route"));
                }
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                self.throttle_ip("owner_claim", client_ip, CLAIM_IP_PER_MIN, now_ms)
                    .await?;
                verify_claim_secret(authorization, self.config.enrolment_claim_secret.as_deref())?;
                Ok(AdmittedRoute::OwnerClaim)
            }
            "/v2/device/challenge" | "/v2/device/session" => {
                if !self.config.allowed_apps.contains(&self.config.recovery_app) {
                    return Err(ServerError::refused(
                        403,
                        "app_not_allowed",
                        "device sign-in is not enabled on this worker",
                    ));
                }
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                self.throttle_ip("device", client_ip, DEVICE_IP_PER_MIN, now_ms)
                    .await?;
                if trimmed == "/v2/device/challenge" {
                    Ok(AdmittedRoute::DeviceChallenge)
                } else {
                    Ok(AdmittedRoute::DeviceSession)
                }
            }
            "/v2/sync/roster" => {
                if method != "GET" && method != "POST" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET or POST",
                    ));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope, 1, now_ms).await?;
                if method == "GET" {
                    Ok(AdmittedRoute::ListRoster { scope })
                } else {
                    Ok(AdmittedRoute::AppendRoster {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                    })
                }
            }
            "/v2/sync/checkpoints" => {
                if method != "GET" && method != "POST" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET or POST",
                    ));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope, 1, now_ms).await?;
                if method == "GET" {
                    Ok(AdmittedRoute::ListCheckpoints { scope })
                } else {
                    Ok(AdmittedRoute::PutCheckpoint {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                    })
                }
            }
            "/v2/sync/log/push" => {
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope, 1, now_ms).await?;
                Ok(AdmittedRoute::PushLog {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                })
            }
            "/v2/sync/log" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope, 1, now_ms).await?;
                Ok(AdmittedRoute::PullLog { scope })
            }
            _ => Err(ServerError::refused(404, "not_found", "unknown route")),
        }
    }

    /// Execute an already-admitted route against the bounded request body (or an explicit streaming
    /// [`BlobStore::PutSource`] for `POST /v2/files/{id}`), origin, and query string.
    pub async fn execute_route_with_blob_source(
        &self,
        admitted: AdmittedRoute,
        query: Option<&str>,
        origin: &str,
        body: &[u8],
        put_source: Option<B::PutSource>,
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let cap = admitted.max_body_bytes();
        if cap > 0 && body.len() > cap {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "request body too large",
            ));
        }

        match admitted {
            AdmittedRoute::HealthV1 => Ok(HttpResponse::json(200, &self.health_v1(), &[])),
            AdmittedRoute::Health => Ok(HttpResponse::json(200, &self.health(), &[])),
            AdmittedRoute::OwnerClaim => {
                let claimed = self.claim_owner_body(body, now_ms).await?;
                Ok(HttpResponse::json(201, &claimed, &[]))
            }
            AdmittedRoute::DeviceChallenge => {
                let res = self.device_challenge_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::DeviceSession => {
                let res = self.device_session_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ListRoster { scope } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let page = self.list_roster(&scope, after, limit).await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
            AdmittedRoute::AppendRoster {
                scope,
                erase_cutoff_ms,
                device,
            } => {
                let guard = RosterWriteGuard::Caller(CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                });
                let res = self.append_roster_body(&scope, guard, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ListCheckpoints { scope } => {
                let res = self.list_checkpoints(&scope).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PutCheckpoint {
                scope,
                erase_cutoff_ms,
            } => {
                let res = self
                    .put_checkpoint_body(&scope, erase_cutoff_ms, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PairOpen {
                scope,
                erase_cutoff_ms,
                device,
                slot,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let (status, res) = self
                    .open_pair_slot_body(&scope, caller, &slot, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(status, &res, &[]))
            }
            AdmittedRoute::PairDelete { slot, caller } => {
                let res = self.delete_pair_slot(&slot, &caller, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PairPostMessage {
                slot,
                caller,
                client_ip,
            } => {
                let res = self
                    .post_pair_message_body(&slot, &caller, client_ip.as_deref(), body, now_ms)
                    .await?;
                Ok(HttpResponse::json(201, &res, &[]))
            }
            AdmittedRoute::PairGetMessages { slot, caller } => {
                let res = self
                    .get_pair_messages(&slot, &caller, query, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryRegister {
                scope,
                erase_cutoff_ms,
                device,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .recovery_register_body(&scope, caller, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryChallenge => {
                let res = self.recovery_challenge_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryWebAuthnChallenge => {
                let res = self
                    .recovery_webauthn_challenge_body(origin, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoverySession => {
                let res = self.recovery_session_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryWebAuthnSession => {
                let res = self.recovery_webauthn_session_body(body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryBundle { session } => {
                let res = self.recovery_bundle(&session).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryEnroll { session } => {
                let res = self.recovery_enroll_body(&session, body, now_ms).await?;
                Ok(HttpResponse::json(201, &res, &[]))
            }
            AdmittedRoute::ListFiles { scope } => {
                let res = self.list_files(&scope).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::GetFile { scope, id } => self.get_file(&scope, &id).await,
            AdmittedRoute::PutFile {
                scope,
                erase_cutoff_ms,
                id,
                declared_size,
                sha256,
            } => {
                let Some(source) = put_source else {
                    return Err(ServerError::refused(
                        400,
                        "bad_request",
                        "file upload requires a request body",
                    ));
                };
                let res = self
                    .put_file_stream(
                        &scope,
                        erase_cutoff_ms,
                        &id,
                        FileUpload {
                            declared_size,
                            sha256,
                            source,
                        },
                        now_ms,
                    )
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::DeleteFiles { scope } => {
                let res = self.delete_files_body(&scope, body).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::EraseAccount { scope } => {
                let res = self.erase_account(&scope, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZonePrepare {
                scope,
                erase_cutoff_ms,
                device,
                zone,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .prepare_zone_route(&scope, caller, &zone, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneChanges { scope, zone } => {
                let res = self.fetch_zone_changes(&scope, &zone, query).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneGetRecord { scope, zone, name } => {
                let res = self.fetch_zone_record(&scope, &zone, &name).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneSave {
                scope,
                erase_cutoff_ms,
                device,
                zone,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .save_zone_records(&scope, caller, &zone, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PushLog {
                scope,
                erase_cutoff_ms,
            } => {
                let raw_body: serde_json::Value = serde_json::from_slice(body).map_err(|_| {
                    ServerError::refused(400, "bad_json", "request body is not valid JSON")
                })?;
                let Some(ops) = raw_body
                    .as_object()
                    .and_then(|obj| obj.get("ops"))
                    .and_then(serde_json::Value::as_array)
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_batch",
                        "body must be {\"ops\": [...]}",
                    ));
                };
                let write = self
                    .push_raw_ops_with_cutoff(&scope, ops, erase_cutoff_ms, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &write, &[]))
            }
            AdmittedRoute::PullLog { scope } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let device = parse_device(params.get("device").map(String::as_str))?;
                let page = self.pull_log(&scope, after, limit, device.as_ref()).await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
        }
    }
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore<PutSource = Vec<u8>>> SyncService<S, V, B> {
    /// Execute an already-admitted route against a buffered byte slice (native hosts and tests).
    pub async fn execute_route(
        &self,
        admitted: AdmittedRoute,
        query: Option<&str>,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let put_source = if matches!(admitted, AdmittedRoute::PutFile { .. }) {
            Some(body.to_vec())
        } else {
            None
        };
        self.execute_route_with_blob_source(admitted, query, origin, body, put_source, now_ms)
            .await
    }

    /// Pure HTTP router for `rightkit-sync-v2/1` routes (including strict `/v2/` CORS).
    pub async fn handle_request(&self, req: HttpRequest) -> HttpResponse {
        let cors = self.cors_plan(&req.path, &req.origin, req.origin_header.as_deref());
        if let Some(early) = self.preflight_response(&req.method, &cors) {
            return early;
        }
        let mut resp = match self.route(req).await {
            Ok(resp) => resp,
            Err(err) => HttpResponse::from_error(&err),
        };
        self.apply_cors(&mut resp, &cors);
        resp
    }

    async fn route(&self, req: HttpRequest) -> Result<HttpResponse> {
        let admitted = self
            .admit_route_with_headers(
                &req.method,
                &req.path,
                RouteHeaders {
                    authorization: req.authorization.as_deref(),
                    client_ip: req.client_ip.as_deref(),
                    x_rightkit_confirm: req.x_rightkit_confirm.as_deref(),
                    x_rightkit_sha256: req.x_rightkit_sha256.as_deref(),
                    content_length: req.content_length.as_deref(),
                },
                req.now_ms,
            )
            .await?;
        self.execute_route(
            admitted,
            req.query.as_deref(),
            &req.origin,
            &req.body,
            req.now_ms,
        )
        .await
    }
}

/// Deterministic oldest-first quota rank check for a stored file key.
/// Orders all files in the account by `(uploaded_ms, key)` ascending and returns `true` iff `key`
/// is present and the cumulative count and byte total up to and including `key` stay within
/// `max_files` and `file_cap_bytes`.
pub fn is_within_quota_rank(
    files: &[BlobEntry],
    key: &str,
    max_files: usize,
    file_cap_bytes: u64,
) -> bool {
    let mut ordered: Vec<&BlobEntry> = files.iter().collect();
    ordered.sort_by(|a, b| {
        a.uploaded_ms
            .cmp(&b.uploaded_ms)
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in ordered {
        count = count.saturating_add(1);
        bytes = bytes.saturating_add(entry.size);
        if entry.key == key {
            return count <= max_files && bytes <= file_cap_bytes;
        }
    }
    false
}

/// Evaluate strict exact-origin CORS headers from a pre-parsed `WEB_ORIGINS` allowlist.
/// Usable even before `ServiceConfig` finishes parsing (for CORS headers on config error responses).
pub fn eval_cors_plan(
    web_origins: &BTreeSet<String>,
    path: &str,
    api_origin: &str,
    request_origin: Option<&str>,
) -> CorsPlan {
    if !path.starts_with("/v2/") || web_origins.is_empty() {
        return CorsPlan::default();
    }
    let allow_origin = request_origin
        .filter(|&origin| !origin.is_empty() && origin != api_origin)
        .and_then(|origin| web_origins.get(origin).cloned());
    CorsPlan {
        allow_origin,
        vary_origin: true,
    }
}

/// Apply evaluated CORS headers (`Access-Control-Allow-Origin` and/or `Vary: Origin`) to an [`HttpResponse`].
pub fn apply_cors_headers(resp: &mut HttpResponse, cors: &CorsPlan) {
    if let Some(allowed) = cors.allow_origin.as_deref() {
        set_header(&mut resp.headers, "access-control-allow-origin", allowed);
        set_header(&mut resp.headers, "vary", "Origin");
    } else if cors.vary_origin {
        set_header(&mut resp.headers, "vary", "Origin");
    }
}

fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    for (k, v) in headers.iter_mut() {
        if k.eq_ignore_ascii_case(name) {
            *v = value.to_owned();
            return;
        }
    }
    headers.push((name.to_owned(), value.to_owned()));
}

fn is_valid_hostname_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_valid_ipv6_bracketed(host: &str) -> bool {
    let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    !inner.is_empty()
        && inner.len() <= 45
        && inner.contains(':')
        && inner
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b':' | b'.'))
}

/// Validate one bare web origin (`https://...`, or `http://` for loopback hosts only) with no
/// path, trailing slash, query, fragment, userinfo, uppercase hostname, default port, or wildcard.
pub fn parse_allowed_origin(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 512 || raw == "*" || raw == "null" {
        return None;
    }
    if raw.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return None;
    }
    let (is_https, authority) = if let Some(rest) = raw.strip_prefix("https://") {
        (true, rest)
    } else {
        (false, raw.strip_prefix("http://")?)
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return None;
    }

    let (host, port_str) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let host_part = authority.get(..=close)?;
        let rest = authority.get(close.checked_add(1)?..)?;
        if rest.is_empty() {
            (host_part, None)
        } else {
            let p = rest.strip_prefix(':')?;
            (host_part, Some(p))
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        if p.contains(':') {
            return None;
        }
        (h, Some(p))
    } else {
        (authority, None)
    };

    let valid_host = if host.starts_with('[') {
        is_valid_ipv6_bracketed(host)
    } else {
        !host.is_empty()
            && host.len() <= 253
            && !host.starts_with('.')
            && !host.ends_with('.')
            && host.split('.').all(is_valid_hostname_label)
    };
    if !valid_host {
        return None;
    }

    if let Some(p) = port_str {
        if p.is_empty()
            || p.len() > 5
            || p.starts_with('0')
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        if port == 0 || (is_https && port == 443) || (!is_https && port == 80) {
            return None;
        }
    }

    let loopback = host == "localhost" || host == "127.0.0.1" || host == "[::1]";
    if !is_https && !loopback {
        return None;
    }
    Some(raw.to_owned())
}

/// Parse comma-separated `WEB_ORIGINS` allowlist. In `single-owner` mode, at most ONE exact origin
/// is permitted; any multi-origin list or invalid entry fails closed to an empty set.
pub fn parse_web_origins(raw: Option<&str>, single_owner: bool) -> BTreeSet<String> {
    let parts: Vec<&str> = raw
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return BTreeSet::new();
    }
    if single_owner && parts.len() != 1 {
        return BTreeSet::new();
    }
    let mut valid = BTreeSet::new();
    for part in parts {
        match parse_allowed_origin(part) {
            Some(origin) => {
                valid.insert(origin);
            }
            None if single_owner => return BTreeSet::new(),
            None => {}
        }
    }
    valid
}

fn rate_window_start(now_ms: i64) -> i64 {
    now_ms
        .div_euclid(RATE_WINDOW_MS)
        .saturating_mul(RATE_WINDOW_MS)
}

fn retry_after_seconds(now_ms: i64) -> u64 {
    let window_end = rate_window_start(now_ms).saturating_add(RATE_WINDOW_MS);
    let remaining_ms = window_end.saturating_sub(now_ms).max(1);
    let secs = remaining_ms.saturating_add(999).div_euclid(1000);
    u64::try_from(secs).unwrap_or(1).max(1)
}

fn decode_fixed_hex<const N: usize>(raw: &str) -> Option<[u8; N]> {
    let bytes = HEXLOWER.decode(raw.as_bytes()).ok()?;
    bytes.try_into().ok()
}

fn parse_roster_entry_value(raw: &serde_json::Value) -> Result<(RosterEntry, String)> {
    let entry_json =
        serde_json::to_string(raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
    if entry_json.len() > MAX_ROSTER_ENTRY_BYTES {
        return Err(ServerError::refused(
            413,
            "body_too_large",
            "roster entry too large",
        ));
    }
    let entry: RosterEntry = serde_json::from_value(raw.clone())
        .map_err(|_| ServerError::refused(400, "bad_entry", "invalid roster entry"))?;
    if entry.seq == 0
        || entry.seq > MAX_SEQUENCE
        || entry.log_seq > MAX_SEQUENCE
        || DeviceId::parse(entry.device.as_str()).is_err()
        || DeviceId::parse(entry.signer.as_str()).is_err()
        || entry.signature.len() != 64
        || (!entry.subject_signature.is_empty() && entry.subject_signature.len() != 64)
    {
        return Err(ServerError::refused(
            400,
            "bad_entry",
            "invalid roster entry",
        ));
    }
    Ok((entry, entry_json))
}

fn parse_checkpoint_value(raw: &serde_json::Value) -> Result<(SignedCheckpoint, String)> {
    let raw_json = serde_json::to_string(raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
    if raw_json.len() > MAX_CHECKPOINT_BYTES {
        return Err(ServerError::refused(
            413,
            "body_too_large",
            "checkpoint too large",
        ));
    }
    let cp: SignedCheckpoint = serde_json::from_value(raw.clone())
        .map_err(|_| ServerError::refused(400, "bad_checkpoint", "invalid checkpoint"))?;
    if cp.counter == 0
        || cp.counter > MAX_SEQUENCE
        || cp.server_seq > MAX_SEQUENCE
        || cp.roster_seq > MAX_SEQUENCE
        || DeviceId::parse(cp.device.as_str()).is_err()
        || cp.signature.len() != 64
    {
        return Err(ServerError::refused(
            400,
            "bad_checkpoint",
            "invalid checkpoint",
        ));
    }
    let canonical = serde_json::to_string(&cp).map_err(|e| ServerError::Encoding(e.to_string()))?;
    Ok((cp, canonical))
}

fn constant_time_eq_32(a: &Hash, b: &Hash) -> bool {
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (&x, &y)| acc | (x ^ y))
        == 0
}

fn require_live_pair_slot(row: Option<PairSlotRow>, now_ms: i64) -> Result<PairSlotRow> {
    let Some(slot) = row else {
        return Err(ServerError::refused(
            404,
            "slot_unknown",
            "no such pairing slot",
        ));
    };
    if slot.expires_at <= now_ms {
        return Err(ServerError::refused(
            410,
            "pair_expired",
            "the pairing slot expired",
        ));
    }
    Ok(slot)
}

fn pair_role(caller: &PairCaller, row: &PairSlotRow) -> Result<&'static str> {
    match caller {
        PairCaller::NewDevice { secret_hash } => {
            if !constant_time_eq_32(&row.secret_hash, secret_hash) {
                return Err(ServerError::refused(
                    401,
                    "invalid_secret",
                    "wrong pairing secret",
                ));
            }
            Ok("new")
        }
        PairCaller::Approver { scope, .. } => {
            if scope.app() != row.app || scope.account() != row.account_id {
                return Err(ServerError::refused(
                    403,
                    "slot_forbidden",
                    "this slot belongs to another account",
                ));
            }
            Ok("approver")
        }
    }
}

fn parse_pair_after(raw: Option<&str>) -> Result<u64> {
    let Some(val) = raw.filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    if val.len() > 9 || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    val.parse::<u64>().map_err(|_| {
        ServerError::refused(400, "bad_cursor", "after must be a non-negative integer")
    })
}

fn random_hex_32() -> Result<String> {
    let p1 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
    let p2 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
    Ok(format!("{p1}{p2}"))
}

fn sha256_hex_str(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    HEXLOWER.encode(&digest)
}

fn is_valid_recovery_bearer(token: &str) -> bool {
    (16..=2048).contains(&token.len())
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
        })
}

fn parse_recovery_account_body(
    body: &[u8],
) -> Result<(String, serde_json::Map<String, serde_json::Value>)> {
    let raw_body: serde_json::Value = serde_json::from_slice(body)
        .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
    let Some(obj) = raw_body.as_object().cloned() else {
        return Err(ServerError::refused(
            400,
            "bad_request",
            "account is required",
        ));
    };
    let Some(account) = obj
        .get("account")
        .and_then(serde_json::Value::as_str)
        .filter(|s| valid_name(s))
        .map(str::to_owned)
    else {
        return Err(ServerError::refused(
            400,
            "bad_request",
            "account is required",
        ));
    };
    Ok((account, obj))
}

const fn rejected(permanent: bool, code: &'static str, message: &'static str) -> LogOutcome {
    LogOutcome::Rejected {
        permanent,
        code,
        message,
    }
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(raw: &str) -> Result<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let Some(hi_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let Some(lo_b) = iter.next() else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                let (Some(hi), Some(lo)) = (decode_hex_nibble(hi_b), decode_hex_nibble(lo_b))
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_query",
                        "invalid percent-encoding in query string",
                    ));
                };
                out.push((hi << 4) | lo);
            }
            other => out.push(other),
        }
    }
    String::from_utf8(out)
        .map_err(|_| ServerError::refused(400, "bad_query", "invalid UTF-8 in query string"))
}

struct IncomingV1Record {
    name: String,
    record_type: String,
    updated_at: i64,
    deleted_at: Option<i64>,
    enc: Option<Vec<u8>>,
    expected_tag: Option<String>,
}

enum ParsedV1Record {
    Valid(IncomingV1Record),
    Invalid {
        name: String,
        code: &'static str,
        message: &'static str,
    },
}

struct StagedV1Write {
    pos: usize,
    prev_r2_key: Option<String>,
    newly_put: bool,
    write: PendingZoneWrite,
}

fn percent_decode_path_segment(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hi = decode_hex_nibble(iter.next()?)?;
            let lo = decode_hex_nibble(iter.next()?)?;
            out.push((hi << 4) | lo);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

fn is_valid_v1_zone(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_valid_v1_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'-'))
}

fn is_valid_v1_tag(s: &str) -> bool {
    (1..=15).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_v1_changes_limit(raw: Option<&str>) -> Result<usize> {
    let Some(val) = raw else {
        return Ok(MAX_CHANGES_LIMIT);
    };
    let n = val
        .parse::<u64>()
        .map_err(|_| ServerError::refused(400, "bad_limit", "limit must be a positive integer"))?;
    if n == 0 || n > MAX_SEQUENCE {
        return Err(ServerError::refused(
            400,
            "bad_limit",
            "limit must be a positive integer",
        ));
    }
    let clamped = usize::try_from(n).unwrap_or(MAX_CHANGES_LIMIT);
    Ok(clamped.min(MAX_CHANGES_LIMIT))
}

fn parse_v1_changes_since(raw: Option<&str>) -> (u64, bool) {
    let Some(val) = raw else {
        return (0, false);
    };
    if val.is_empty() {
        return (0, false);
    }
    if !is_valid_v1_tag(val) {
        return (0, true);
    }
    match val.parse::<u64>() {
        Ok(n) if n <= MAX_SEQUENCE => (n, false),
        _ => (0, true),
    }
}

fn parse_safe_nonneg_i64(val: &serde_json::Value) -> Option<i64> {
    let n = val.as_u64()?;
    if n > MAX_SEQUENCE {
        return None;
    }
    i64::try_from(n).ok()
}

fn parse_incoming_v1_record(raw: &serde_json::Value) -> ParsedV1Record {
    let name = raw
        .as_object()
        .and_then(|o| o.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let bad = |message: &'static str| ParsedV1Record::Invalid {
        name: name.clone(),
        code: "invalid_record",
        message,
    };
    let Some(obj) = raw.as_object() else {
        return bad("record must be an object");
    };
    if !is_valid_v1_name(&name) {
        return bad("invalid name");
    }
    let Some(record_type) = obj
        .get("type")
        .and_then(serde_json::Value::as_str)
        .filter(|t| is_valid_v1_zone(t))
    else {
        return bad("invalid type");
    };
    let Some(updated_at) = obj.get("updated_at").and_then(parse_safe_nonneg_i64) else {
        return bad("invalid updated_at");
    };
    let deleted_at = match obj.get("deleted_at") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match parse_safe_nonneg_i64(v) {
            Some(ts) => Some(ts),
            None => return bad("invalid deleted_at"),
        },
    };
    let enc = match obj.get("enc") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => match BASE64.decode(s.as_bytes()) {
            Ok(bytes) => Some(bytes),
            Err(_) => return bad("enc is not valid base64"),
        },
        Some(_) => return bad("enc must be a base64 string"),
    };
    let expected_tag = match obj.get("change_tag") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(_) => return bad("change_tag must be a string"),
    };
    ParsedV1Record::Valid(IncomingV1Record {
        name,
        record_type: record_type.to_owned(),
        updated_at,
        deleted_at,
        enc,
        expected_tag,
    })
}

fn v1_spill_blob_key(scope: &Scope, zone: &str, name: &str, enc_sha256: &[u8; 32]) -> String {
    let name_hash = HEXLOWER.encode(&Sha256::digest(name.as_bytes()));
    let body_hash = HEXLOWER.encode(enc_sha256);
    let candidate = format!(
        "{}/{}/{zone}/{name_hash}/{body_hash}",
        scope.app(),
        scope.account()
    );
    if validate_blob_key(&candidate).is_ok() {
        candidate
    } else {
        let zone_hash = HEXLOWER.encode(&Sha256::digest(zone.as_bytes()));
        format!(
            "{}/{}/z-{zone_hash}/{name_hash}/{body_hash}",
            scope.app(),
            scope.account()
        )
    }
}

fn parse_query(raw: Option<&str>) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    let Some(q) = raw else {
        return Ok(map);
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(percent_decode(k)?, percent_decode(v)?);
    }
    Ok(map)
}

fn parse_after(raw: Option<&str>) -> Result<u64> {
    let Some(val) = raw else {
        return Ok(0);
    };
    if val.is_empty() {
        return Ok(0);
    }
    if val.len() > 15 || !val.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    let n = val.parse::<u64>().map_err(|_| {
        ServerError::refused(400, "bad_cursor", "after must be a non-negative integer")
    })?;
    if n > MAX_SEQUENCE {
        return Err(ServerError::refused(
            400,
            "bad_cursor",
            "after must be a non-negative integer",
        ));
    }
    Ok(n)
}

fn parse_limit(raw: Option<&str>) -> Result<usize> {
    let Some(val) = raw else {
        return Ok(MAX_LOG_PAGE);
    };
    let n = val
        .parse::<usize>()
        .map_err(|_| ServerError::refused(400, "bad_limit", "limit must be a positive integer"))?;
    if n == 0 {
        return Err(ServerError::refused(
            400,
            "bad_limit",
            "limit must be a positive integer",
        ));
    }
    Ok(n.min(MAX_LOG_PAGE))
}

fn parse_device(raw: Option<&str>) -> Result<Option<DeviceId>> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let id = DeviceId::parse(val).map_err(|_| {
        ServerError::refused(
            400,
            "bad_device",
            "device must be 32 lower-case hex characters",
        )
    })?;
    Ok(Some(id))
}

#[cfg(any(test, feature = "selfhost"))]
pub(crate) fn block_on<F: core::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Waker};

    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = core::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => core::hint::spin_loop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::mint_test_jwt;
    use crate::blobs::MemoryBlobStore;
    use crate::store::{DeviceRecord, MemorySyncStore};
    use async_trait::async_trait;
    use rightkit_vault_sync::{sign_session, DeviceKeys, OpDraft, PairingProof, SignedOp};

    const SECRET: &str = "test-sync-jwt-secret-0123456789abcdef";
    const NOW_MS: i64 = 1_700_000_000_000;
    const NOW_S: i64 = 1_700_000_000;

    fn test_service(store: MemorySyncStore, cap_bytes: u64) -> SyncService<MemorySyncStore> {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.max_push_ops = 35;
        cfg.storage_cap_bytes = cap_bytes;
        SyncService::new(store, cfg)
    }

    fn bearer(account: &str, app: &str, dev: Option<&DeviceId>) -> Result<String> {
        let mut claims = serde_json::json!({
            "sub": account,
            "app": app,
            "aud": "rightkit-sync",
            "scp": "sync",
            "iat": NOW_S,
            "exp": NOW_S + 3600,
        });
        if let Some(d) = dev {
            if let Some(obj) = claims.as_object_mut() {
                obj.insert("dev".to_owned(), serde_json::json!(d.as_str()));
            }
        }
        Ok(format!("Bearer {}", mint_test_jwt(SECRET, &claims)?))
    }

    fn make_op(
        keys: &DeviceKeys,
        account: &str,
        counter: u64,
        item: &str,
        body: &[u8],
    ) -> core::result::Result<SignedOp, Box<dyn std::error::Error>> {
        let op = SignedOp::create(
            keys,
            OpDraft {
                account,
                counter,
                collection: "vault",
                item,
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: body.to_vec(),
            },
        )?;
        Ok(op)
    }

    #[test]
    fn health_route_matches_ts_worker_shape() -> core::result::Result<(), Box<dyn std::error::Error>>
    {
        let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(resp.status, 200);
        let json: serde_json::Value = serde_json::from_slice(&resp.body)?;
        assert_eq!(
            json,
            serde_json::json!({
                "ok": true,
                "protocol": "rightkit-sync-v2/1",
                "max_push_ops": 35,
                "max_op_ciphertext_bytes": 524_288,
                "max_push_ciphertext_bytes": 2_097_152,
                "signature_verify": true,
            })
        );

        let bad_method = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_method.status, 405);
        Ok(())
    }

    #[test]
    fn jwt_auth_validates_signature_expiry_audience_and_app(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let ok = svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?;
        assert_eq!(ok.account, "alice");
        assert_eq!(ok.app, "ward");

        // Missing token -> 401 missing_token.
        let missing = svc.authenticate_header(None, NOW_MS);
        assert!(matches!(
            missing,
            Err(ServerError::Refused {
                status: 401,
                code: "missing_token",
                ..
            })
        ));

        // Disallowed app -> 403 app_not_allowed.
        let wrong_app = svc.authenticate_header(Some(&bearer("alice", "other", None)?), NOW_MS);
        assert!(matches!(
            wrong_app,
            Err(ServerError::Refused {
                status: 403,
                code: "app_not_allowed",
                ..
            })
        ));

        // Expired token -> 401 session_expired.
        let expired =
            svc.authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS + 4_000_000);
        assert!(matches!(
            expired,
            Err(ServerError::Refused {
                status: 401,
                code: "session_expired",
                ..
            })
        ));

        // Wrong secret -> 401 invalid_token.
        let forged = format!(
            "Bearer {}",
            mint_test_jwt(
                "wrong-secret-0123456789abcdef012345",
                &serde_json::json!({
                    "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                    "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
                }),
            )?
        );
        let bad = svc.authenticate_header(Some(&forged), NOW_MS);
        assert!(matches!(
            bad,
            Err(ServerError::Refused {
                status: 401,
                code: "invalid_token",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn push_pull_duplicate_chain_mismatch_bad_sig_quota_and_revocation(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, root.clone())?;

        // Small quota (50 bytes) to test quota_exceeded.
        let svc = test_service(store, 50);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Push valid op1 at seq 1 -> accepted.
        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ciphertext-1")?;
        let push_body = serde_json::to_vec(&serde_json::json!({
            "ops": [{ "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }]
        }))?;
        let res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: push_body,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(res.status, 200);
        let val: serde_json::Value = serde_json::from_slice(&res.body)?;
        let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
        let link1_hex = data_encoding::HEXLOWER.encode(&link1);
        assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
        assert_eq!(val.get("head_link"), Some(&serde_json::json!(link1_hex)));
        assert_eq!(
            val.pointer("/outcomes/0/status"),
            Some(&serde_json::json!("accepted"))
        );
        assert_eq!(
            val.pointer("/outcomes/0/server_seq"),
            Some(&serde_json::json!(1))
        );

        // 2. Duplicate op1 at stale seq/prev -> duplicate with original seq & link.
        let dup = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 99,
                prev_link: [7u8; 32],
                op: op1.clone(),
            }],
            NOW_MS,
        ))?;
        assert_eq!(
            dup.outcomes.first(),
            Some(&LogOutcome::Duplicate {
                server_seq: 1,
                link: link1,
            })
        );

        // 3. Wrong prev / seq -> chain_mismatch.
        let op2 = make_op(&d1, "alice", 2, "item-2", b"sealed-2")?;
        let mismatch = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: ZERO_HASH,
                op: op2.clone(),
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            mismatch.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "chain_mismatch",
                ..
            })
        ));

        // 4. Forged signature -> bad_signature (permanent).
        let mut forged_op = make_op(&d1, "alice", 2, "item-2", b"forged")?;
        if let Some(first) = forged_op.signature.first_mut() {
            *first ^= 0xff;
        }
        forged_op.op_id = forged_op.compute_id();
        let bad_sig = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: forged_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            bad_sig.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "bad_signature",
                ..
            })
        ));

        // 5. Unknown device -> device_unknown (retryable).
        let unknown_op = make_op(&d2, "alice", 1, "item-u", b"abc")?;
        let unk = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: unknown_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            unk.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "device_unknown",
                ..
            })
        ));

        // 6. Quota exceeded -> quota_exceeded (retryable).
        let big_op = make_op(&d1, "alice", 2, "item-big", &[9u8; 40])?;
        let over = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: big_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            over.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "quota_exceeded",
                ..
            })
        ));

        // 7. Valid op2 fits quota -> accepted; pull paged with limit=1 and check floors.
        let ok2 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 2,
                prev_link: link1,
                op: op2.clone(),
            }],
            NOW_MS,
        ))?;
        assert_eq!(ok2.head_seq, 2);
        svc.store().seed_floor(&scope, d1.id().clone(), 1)?;

        let pull1 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some(format!("after=0&limit=1&device={}", d1.id().as_str())),
            authorization: Some(auth.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(pull1.status, 200);
        let page1: OpPage = serde_json::from_slice(&pull1.body)?;
        assert_eq!(page1.ops.len(), 1);
        assert_eq!(page1.head_seq, 2);
        assert!(page1.more);
        assert_eq!(page1.floor, 1);
        assert_eq!(page1.account_floor, 1);

        let pull_ahead = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some("after=3".to_owned()),
            authorization: Some(auth),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(pull_ahead.status, 409);

        // 8. Enrol & revoke d2 -> d2 pull gets 409 device_revoked, d2 push gets permanent device_revoked.
        let mut enroll_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: rightkit_vault_sync::Action::Enroll,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 2,
            log_link: ok2.head_link,
            pairing: Some(PairingProof {
                nonce_new: [1u8; 16],
                nonce_approver: [2u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enroll_d2.sign(&d1);
        enroll_d2.countersign(&d2);
        svc.store().seed_roster_entry(&scope, enroll_d2.clone())?;

        let mut revoke_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 3,
            prev_hash: enroll_d2.hash(),
            action: rightkit_vault_sync::Action::Revoke,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 2,
            log_link: ok2.head_link,
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        revoke_d2.sign(&d1);
        svc.store().seed_roster_entry(&scope, revoke_d2)?;

        let rev_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
        assert!(matches!(
            rev_pull,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));
        let rev_op = make_op(&d2, "alice", 1, "item-rev", b"r")?;
        let rev_push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 3,
                prev_link: ok2.head_link,
                op: rev_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            rev_push.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "device_revoked",
                ..
            })
        ));

        // 9. Rollback guard: truncate log below floor -> 409 log_behind_checkpoint.
        svc.store().truncate_log(&scope, 0)?;
        let rolled = block_on(svc.pull_log(&scope, 0, 10, None));
        assert!(matches!(
            rolled,
            Err(ServerError::Refused {
                status: 409,
                code: "log_behind_checkpoint",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn deviceless_token_refused_once_account_has_device(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let deviceless = bearer("alice", "ward", None)?;

        // Fresh account with 0 devices: device-less token is admitted.
        let before = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(deviceless.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(before.status, 200);

        // Once a device is registered, device-less token is refused with 401 device_token_needed.
        let d1 = DeviceKeys::generate()?;
        svc.store()
            .seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let after = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(deviceless),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(after.status, 401);
        let err: serde_json::Value = serde_json::from_slice(&after.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("device_token_needed"))
        );

        // Device-scoped token for active device succeeds.
        let with_dev = bearer("alice", "ward", Some(d1.id()))?;
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(with_dev),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        Ok(())
    }

    #[test]
    fn erased_account_refuses_tokens_issued_at_or_before_erase(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        store.seed_erased_at(&scope, NOW_S * 1000)?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Token with iat * 1000 == erased_at -> 401 token_revoked.
        let old_tok = bearer("alice", "ward", None)?;
        let refused = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(old_tok),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(refused.status, 401);
        let err: serde_json::Value = serde_json::from_slice(&refused.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );

        // Deviceless (externally minted) token within the 60s clock-skew margin after erased_at -> 401 token_revoked.
        let skew_tok = format!(
            "Bearer {}",
            mint_test_jwt(
                SECRET,
                &serde_json::json!({
                    "sub": "alice",
                    "app": "ward",
                    "aud": "rightkit-sync",
                    "scp": "sync",
                    "iat": NOW_S + 1,
                    "exp": NOW_S + 3600,
                }),
            )?
        );
        let skew_refused = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(skew_tok),
            body: Vec::new(),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(skew_refused.status, 401);

        // Deviceless token issued strictly after erased_at + CLOCK_SKEW_S -> 200.
        let fresh_tok = format!(
            "Bearer {}",
            mint_test_jwt(
                SECRET,
                &serde_json::json!({
                    "sub": "alice",
                    "app": "ward",
                    "aud": "rightkit-sync",
                    "scp": "sync",
                    "iat": NOW_S + crate::auth::CLOCK_SKEW_S + 1,
                    "exp": NOW_S + 3600,
                }),
            )?
        );
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(fresh_tok),
            body: Vec::new(),
            now_ms: NOW_MS + (crate::auth::CLOCK_SKEW_S + 1) * 1000,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        Ok(())
    }

    #[test]
    fn single_owner_enforces_unclaimed_and_owner_mismatch(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        apps.insert("other".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        let svc = SyncService::new(store, cfg);

        let alice_tok = bearer("alice", "ward", None)?;
        let bob_tok = bearer("bob", "ward", None)?;
        let wrong_app_tok = bearer("alice", "other", None)?;

        // Unclaimed single-owner deployment -> 403 deployment_unclaimed.
        let unclaimed = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(alice_tok.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(unclaimed.status, 403);
        let body: serde_json::Value = serde_json::from_slice(&unclaimed.body)?;
        assert_eq!(
            body.pointer("/error/code"),
            Some(&serde_json::json!("deployment_unclaimed"))
        );

        // Seed owner ("ward", "alice"): bob and other-app get 403 owner_mismatch, alice gets 200.
        svc.store().seed_deployment_owner("ward", "alice")?;
        for tok in [bob_tok, wrong_app_tok] {
            let mismatch = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: "/v2/sync/log".to_owned(),
                query: None,
                authorization: Some(tok),
                body: Vec::new(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(mismatch.status, 403);
            let err: serde_json::Value = serde_json::from_slice(&mismatch.body)?;
            assert_eq!(
                err.pointer("/error/code"),
                Some(&serde_json::json!("owner_mismatch"))
            );
        }

        let owner_ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(alice_tok),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(owner_ok.status, 200);
        Ok(())
    }

    #[test]
    fn env_config_handles_missing_empty_rotated_secret_and_unknown_mode(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        // Missing/empty SYNC_JWT_SECRET fails closed on auth while health stays 200.
        let empty_cfg = ServiceConfig::from_env_lookup(|k| match k {
            "ALLOWED_APPS" => Some("ward".to_owned()),
            _ => None,
        })?;
        let empty_svc = SyncService::new(MemorySyncStore::new(), empty_cfg);
        let health = block_on(empty_svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            query: None,
            authorization: None,
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(health.status, 200);
        let tok = bearer("alice", "ward", None)?;
        let refused = block_on(empty_svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(tok),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(refused.status, 401);

        // Rotated secret: both current and previous verify; a third secret is rejected.
        let prev_secret = "previous-jwt-secret-0123456789abcdef";
        let rot_cfg = ServiceConfig::from_env_lookup(|k| match k {
            "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
            "SYNC_JWT_SECRET_PREVIOUS" => Some(prev_secret.to_owned()),
            "ALLOWED_APPS" => Some("ward".to_owned()),
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            _ => None,
        })?;
        assert!(rot_cfg.single_owner);
        let rot_svc = SyncService::new(MemorySyncStore::new(), rot_cfg);
        let prev_tok = format!(
            "Bearer {}",
            mint_test_jwt(
                prev_secret,
                &serde_json::json!({
                    "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                    "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
                }),
            )?
        );
        assert_eq!(
            rot_svc
                .authenticate_header(Some(&prev_tok), NOW_MS)?
                .account,
            "alice"
        );
        assert_eq!(
            rot_svc
                .authenticate_header(Some(&bearer("alice", "ward", None)?), NOW_MS)?
                .account,
            "alice"
        );

        // Unknown DEPLOYMENT_MODE fails closed.
        let bad_mode = ServiceConfig::from_env_lookup(|k| match k {
            "DEPLOYMENT_MODE" => Some("invalid-mode".to_owned()),
            _ => None,
        });
        assert!(bad_mode.is_err());
        Ok(())
    }

    #[test]
    fn push_auth_before_body_size_json_batch_and_per_op_invalid_op(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Auth happens BEFORE body size check: unauthenticated oversized body -> 401, not 413.
        let unauth_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: None,
            body: vec![b'x'; MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(unauth_big.status, 401);

        // 2. Authenticated oversized body -> 413 body_too_large.
        let auth_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: vec![b'x'; MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(auth_big.status, 413);
        let err_big: serde_json::Value = serde_json::from_slice(&auth_big.body)?;
        assert_eq!(
            err_big.pointer("/error/code"),
            Some(&serde_json::json!("body_too_large"))
        );

        // 3. Invalid JSON -> 400 bad_json.
        let bad_json = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: b"{not-json".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_json.status, 400);
        let err_json: serde_json::Value = serde_json::from_slice(&bad_json.body)?;
        assert_eq!(
            err_json.pointer("/error/code"),
            Some(&serde_json::json!("bad_json"))
        );

        // 4. Op-count limit exceeded -> 400 bad_batch.
        let too_many: Vec<serde_json::Value> = (0..36).map(|_| serde_json::json!({})).collect();
        let over_cap = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "ops": too_many }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(over_cap.status, 400);
        let err_batch: serde_json::Value = serde_json::from_slice(&over_cap.body)?;
        assert_eq!(
            err_batch.pointer("/error/code"),
            Some(&serde_json::json!("bad_batch"))
        );

        // 5. Mixed batch: one malformed op + one valid op -> HTTP 200 with invalid_op + accepted!
        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed-ok")?;
        let mixed_body = serde_json::to_vec(&serde_json::json!({
            "ops": [
                { "seq": "not-a-number", "prev": 123, "op": "broken" },
                { "seq": 1, "prev": data_encoding::HEXLOWER.encode(&ZERO_HASH), "op": op1 }
            ]
        }))?;
        let mixed = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(auth),
            body: mixed_body,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(mixed.status, 200);
        let val: serde_json::Value = serde_json::from_slice(&mixed.body)?;
        assert_eq!(
            val.pointer("/outcomes/0/status"),
            Some(&serde_json::json!("rejected"))
        );
        assert_eq!(
            val.pointer("/outcomes/0/permanent"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            val.pointer("/outcomes/0/code"),
            Some(&serde_json::json!("invalid_op"))
        );
        assert_eq!(
            val.pointer("/outcomes/1/status"),
            Some(&serde_json::json!("accepted"))
        );
        assert_eq!(val.get("head_seq"), Some(&serde_json::json!(1)));
        Ok(())
    }

    #[test]
    fn jwt_null_claims_app_403_and_percent_decoded_query_params(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Explicit JSON null for dev / act / nbf must be rejected with 401 invalid_token.
        for field in ["dev", "act", "nbf"] {
            let mut claims = serde_json::json!({
                "sub": "alice", "app": "ward", "aud": "rightkit-sync",
                "scp": "sync", "iat": NOW_S, "exp": NOW_S + 3600
            });
            if let Some(obj) = claims.as_object_mut() {
                obj.insert(field.to_owned(), serde_json::Value::Null);
            }
            let tok = format!("Bearer {}", mint_test_jwt(SECRET, &claims)?);
            let res = svc.authenticate_header(Some(&tok), NOW_MS);
            assert!(matches!(
                res,
                Err(ServerError::Refused {
                    status: 401,
                    code: "invalid_token",
                    ..
                })
            ));
        }

        // Disallowed app over HTTP returns 403 app_not_allowed.
        let wrong_app = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: None,
            authorization: Some(bearer("alice", "disallowed", None)?),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(wrong_app.status, 403);
        let err: serde_json::Value = serde_json::from_slice(&wrong_app.body)?;
        assert_eq!(
            err.pointer("/error/code"),
            Some(&serde_json::json!("app_not_allowed"))
        );

        // Percent-decoded query keys & values succeed; malformed percent-encoding returns 400.
        let auth = bearer("alice", "ward", Some(d1.id()))?;
        let encoded_q = format!("%61fter=%30&limit=%31&%64evice={}", d1.id().as_str());
        let ok_q = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some(encoded_q),
            authorization: Some(auth.clone()),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok_q.status, 200);

        let bad_q = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some("after=%ZZ".to_owned()),
            authorization: Some(auth),
            body: Vec::new(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_q.status, 400);
        Ok(())
    }

    #[test]
    fn concurrent_same_prev_race_and_roster_cap_refusal(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Two competing pushes proposing seq=1 with prev=ZERO_HASH: first wins, second gets chain_mismatch.
        let op_a = make_op(&d1, "alice", 1, "item-a", b"winner")?;
        let op_b = make_op(&d1, "alice", 2, "item-b", b"loser")?;
        let w1 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op_a,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            w1.outcomes.first(),
            Some(LogOutcome::Accepted { server_seq: 1, .. })
        ));
        let w2 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op_b,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            w2.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "chain_mismatch",
                ..
            })
        ));

        // Exceeding MAX_ROSTER_ENTRIES refuses with Corrupt rather than truncating.
        let over_store = MemorySyncStore::new();
        let over_scope = Scope::for_authenticated_principal("ward", "over")?;
        let root = RosterEntry::bootstrap("over", &d1);
        for _ in 0..=crate::store::MAX_ROSTER_ENTRIES {
            over_store.seed_roster_entry(&over_scope, root.clone())?;
        }
        let roster_res = block_on(over_store.load_roster(&over_scope));
        assert!(matches!(roster_res, Err(ServerError::Corrupt)));
        Ok(())
    }

    #[test]
    fn revoked_device_in_v2_devices_refused_on_admission_push_and_pull(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d_active = DeviceKeys::generate()?;
        let d_revoked = DeviceKeys::generate()?;

        // Seed ONLY materialized v2_devices records (no v2_roster rows) to prove push/pull/admission
        // enforce keys and revocation through the materialized v2_devices path.
        store.seed_device_record(
            &scope,
            d_active.id().clone(),
            DeviceRecord {
                sign_key: d_active.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;
        store.seed_device_record(
            &scope,
            d_revoked.id().clone(),
            DeviceRecord {
                sign_key: d_revoked.sign_public(),
                revoked: true,
                ck_seq: 0,
            },
        )?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // 1. Revoked device token refused at admission with 401 device_revoked (GET and POST).
        let rev_auth = bearer("alice", "ward", Some(d_revoked.id()))?;
        for (method, path) in [("GET", "/v2/sync/log"), ("POST", "/v2/sync/log/push")] {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: method.to_owned(),
                path: path.to_owned(),
                query: None,
                authorization: Some(rev_auth.clone()),
                body: b"{not-json".to_vec(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(resp.status, 401);
            let body: serde_json::Value = serde_json::from_slice(&resp.body)?;
            assert_eq!(
                body.pointer("/error/code"),
                Some(&serde_json::json!("device_revoked"))
            );
        }

        // 2. Push signed by revoked device yields permanent device_revoked outcome.
        let rev_op = make_op(&d_revoked, "alice", 1, "item-rev", b"sealed")?;
        let push_res = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: rev_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            push_res.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "device_revoked",
                ..
            })
        ));
        assert_eq!(push_res.head_seq, 0);

        // 3. Pull specifying revoked device query parameter yields 409 device_revoked.
        let pull_res = block_on(svc.pull_log(&scope, 0, 10, Some(d_revoked.id())));
        assert!(matches!(
            pull_res,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));

        // 4. Active device in v2_devices succeeds on push and pull without any v2_roster replay.
        let ok_op = make_op(&d_active, "alice", 1, "item-ok", b"sealed-ok")?;
        let ok_push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: ok_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            ok_push.outcomes.first(),
            Some(LogOutcome::Accepted { server_seq: 1, .. })
        ));
        let ok_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d_active.id())))?;
        assert_eq!(ok_pull.ops.len(), 1);
        Ok(())
    }

    #[test]
    fn admission_enforced_on_push_before_body_parsing(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        store.seed_device_record(
            &scope,
            d1.id().clone(),
            DeviceRecord {
                sign_key: d1.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;
        store.seed_device_record(
            &scope,
            d2.id().clone(),
            DeviceRecord {
                sign_key: d2.sign_public(),
                revoked: true,
                ck_seq: 0,
            },
        )?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        let svc = SyncService::new(store, cfg);

        let d1_auth = bearer("alice", "ward", Some(d1.id()))?;
        let d2_auth = bearer("alice", "ward", Some(d2.id()))?;
        let deviceless_auth = bearer("alice", "ward", None)?;
        let bob_auth = bearer("bob", "ward", None)?;

        let push_invalid_body = |auth: String| {
            block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/log/push".to_owned(),
                query: None,
                authorization: Some(auth),
                body: b"{not-json".to_vec(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }))
        };

        // 1. Unclaimed single-owner -> 403 deployment_unclaimed (not 400 bad_json).
        let r1 = push_invalid_body(d1_auth.clone());
        assert_eq!(r1.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r1.body)?.pointer("/error/code"),
            Some(&serde_json::json!("deployment_unclaimed"))
        );

        // 2. Claimed owner -> wrong account gets 403 owner_mismatch.
        svc.store().seed_deployment_owner("ward", "alice")?;
        let r2 = push_invalid_body(bob_auth);
        assert_eq!(r2.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r2.body)?.pointer("/error/code"),
            Some(&serde_json::json!("owner_mismatch"))
        );

        // 3. Device-less token -> 401 device_token_needed.
        let r3 = push_invalid_body(deviceless_auth);
        assert_eq!(r3.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r3.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_token_needed"))
        );

        // 4. Revoked device token -> 401 device_revoked.
        let r4 = push_invalid_body(d2_auth);
        assert_eq!(r4.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r4.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );

        // 5. Erased account -> 401 token_revoked.
        svc.store().seed_erased_at(&scope, NOW_MS)?;
        let r5 = push_invalid_body(d1_auth);
        assert_eq!(r5.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r5.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );
        Ok(())
    }

    struct UnavailableVerifier;

    #[async_trait(?Send)]
    impl Ed25519Verifier for UnavailableVerifier {
        async fn verify_strict(
            &self,
            _pub_key: &[u8; 32],
            _msg: &[u8],
            _sig: &[u8; 64],
        ) -> Result<bool> {
            Err(ServerError::Refused {
                status: 503,
                code: "ed25519_unavailable",
                message: "WebCrypto Ed25519 verification is unavailable",
            })
        }
    }

    #[test]
    fn verifier_error_fails_closed_without_storing_ops(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_device_record(
            &scope,
            d1.id().clone(),
            DeviceRecord {
                sign_key: d1.sign_public(),
                revoked: false,
                ck_seq: 0,
            },
        )?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::with_verifier(
            store,
            ServiceConfig::new(SECRET, apps),
            UnavailableVerifier,
        );

        let op1 = make_op(&d1, "alice", 1, "item-1", b"sealed")?;
        let res = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1,
            }],
            NOW_MS,
        ));
        assert!(matches!(
            res,
            Err(ServerError::Refused {
                status: 503,
                code: "ed25519_unavailable",
                ..
            })
        ));
        // Nothing was persisted when verification errored.
        let head = block_on(svc.store().load_log_head(&scope))?;
        assert_eq!(head.seq, 0);
        Ok(())
    }

    const CLAIM_SECRET: &str = "claim-secret-0123456789abcdef0123456789abcdef";

    fn single_owner_service(store: MemorySyncStore) -> SyncService<MemorySyncStore> {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        cfg.recovery_app = "ward".to_owned();
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        SyncService::new(store, cfg)
    }

    fn non_canonical_y_p_plus_3() -> [u8; 32] {
        let mut pk = [0xffu8; 32];
        if let Some(first) = pk.first_mut() {
            *first = 0xf0;
        }
        if let Some(last) = pk.last_mut() {
            *last = 0x7f;
        }
        pk
    }

    fn make_enroll_entry(
        account: &str,
        seq: u64,
        prev_hash: Hash,
        approver: &DeviceKeys,
        subject: &DeviceKeys,
    ) -> RosterEntry {
        let mut entry = RosterEntry {
            account: account.to_owned(),
            seq,
            prev_hash,
            action: Action::Enroll,
            device: subject.id().clone(),
            sign_key: subject.sign_public(),
            enc_key: subject.enc_public(),
            signer: approver.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [3u8; 16],
                nonce_approver: [4u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        entry.sign(approver);
        entry.countersign(subject);
        entry
    }

    fn make_revoke_entry(
        account: &str,
        seq: u64,
        prev_hash: Hash,
        approver: &DeviceKeys,
        subject: &DeviceKeys,
    ) -> RosterEntry {
        let mut entry = RosterEntry {
            account: account.to_owned(),
            seq,
            prev_hash,
            action: Action::Revoke,
            device: subject.id().clone(),
            sign_key: subject.sign_public(),
            enc_key: subject.enc_public(),
            signer: approver.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        entry.sign(approver);
        entry
    }

    #[test]
    fn owner_claim_happy_path_secret_guards_one_time_and_non_canonical_key(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let claim_body = serde_json::to_vec(&serde_json::json!({
            "app": "ward",
            "entry": root,
        }))?;

        // 1. Multi-tenant deployment refuses /v2/owner/claim with 404.
        let mt_svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let mt_res = block_on(mt_svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: claim_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(mt_res.status, 404);

        // 2. Single-owner without ENROLMENT_CLAIM_SECRET fails closed with 503 claim_not_configured.
        let mut uncfg_apps = BTreeSet::new();
        uncfg_apps.insert("ward".to_owned());
        let mut uncfg = ServiceConfig::new(SECRET, uncfg_apps);
        uncfg.single_owner = true;
        uncfg.recovery_app = "ward".to_owned();
        let uncfg_svc = SyncService::new(MemorySyncStore::new(), uncfg);
        let uncfg_res = block_on(uncfg_svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: claim_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(uncfg_res.status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&uncfg_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("claim_not_configured"))
        );

        let svc = single_owner_service(MemorySyncStore::new());

        // 3. Missing and wrong claim secret -> 401 claim_refused.
        for bad_auth in [None, Some("Claim wrong-secret-0123456789abcdef".to_owned())] {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/owner/claim".to_owned(),
                authorization: bad_auth,
                body: claim_body.clone(),
                now_ms: NOW_MS,
                client_ip: Some("203.0.113.10".to_owned()),
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 401);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
                Some(&serde_json::json!("claim_refused"))
            );
        }

        // 4. Non-canonical on-curve y = p + 3 public key refused at claim (422).
        let nc_pk = non_canonical_y_p_plus_3();
        let nc_enc = [0x11u8; 32];
        let nc_dev = DeviceId::derive(&nc_pk, &nc_enc);
        let nc_root = RosterEntry {
            account: "alice".to_owned(),
            seq: 1,
            prev_hash: ZERO_HASH,
            action: Action::Enroll,
            device: nc_dev.clone(),
            sign_key: nc_pk,
            enc_key: nc_enc,
            signer: nc_dev,
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: None,
            signature: vec![0x22u8; 64],
            subject_signature: Vec::new(),
        };
        let nc_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": nc_root }))?,
            now_ms: NOW_MS,
            client_ip: Some("203.0.113.10".to_owned()),
            ..HttpRequest::default()
        }));
        assert_eq!(nc_res.status, 422);

        // 5. Bad root signature refused (422 bad_signature).
        let mut bad_root = root.clone();
        if let Some(first) = bad_root.signature.first_mut() {
            *first ^= 0xff;
        }
        let bad_sig_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": bad_root }))?,
            now_ms: NOW_MS,
            client_ip: Some("203.0.113.10".to_owned()),
            ..HttpRequest::default()
        }));
        assert_eq!(bad_sig_res.status, 422);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bad_sig_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_signature"))
        );

        // 6. Happy path: 201 Created + minted JWT works immediately on GET /v2/sync/log!
        let ok_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: claim_body.clone(),
            now_ms: NOW_MS,
            client_ip: Some("203.0.113.10".to_owned()),
            ..HttpRequest::default()
        }));
        assert_eq!(ok_res.status, 201);
        let ok_json: serde_json::Value = serde_json::from_slice(&ok_res.body)?;
        assert_eq!(ok_json.get("outcome"), Some(&serde_json::json!("claimed")));
        assert_eq!(ok_json.get("app"), Some(&serde_json::json!("ward")));
        assert_eq!(ok_json.get("account"), Some(&serde_json::json!("alice")));
        assert_eq!(
            ok_json.get("device"),
            Some(&serde_json::json!(d1.id().as_str()))
        );
        assert_eq!(ok_json.get("head_seq"), Some(&serde_json::json!(1)));
        assert_eq!(
            ok_json.get("expiresIn"),
            Some(&serde_json::json!(DEVICE_SESSION_TTL_S))
        );
        let minted = ok_json
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token in claim response")?;

        let log_res = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {minted}")),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(log_res.status, 200);

        // 7. Second claim attempt -> 409 deployment_already_claimed.
        let again = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            body: claim_body,
            now_ms: NOW_MS,
            client_ip: Some("203.0.113.10".to_owned()),
            ..HttpRequest::default()
        }));
        assert_eq!(again.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&again.body)?.pointer("/error/code"),
            Some(&serde_json::json!("deployment_already_claimed"))
        );
        Ok(())
    }

    #[test]
    fn roster_list_enroll_idempotent_conflict_non_canonical_key_revoke_and_last_device(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d3 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, root.clone())?;

        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let d1_auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Cannot revoke last active device (422 last_device).
        let revoke_last = make_revoke_entry("alice", 2, root.hash(), &d1, &d1);
        let last_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "entry": revoke_last }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(last_res.status, 422);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&last_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("last_device"))
        );

        // 2. Non-canonical y = p + 3 key refused at enrolment (422).
        let nc_pk = non_canonical_y_p_plus_3();
        let nc_enc = [0x33u8; 32];
        let mut nc_enroll = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: DeviceId::derive(&nc_pk, &nc_enc),
            sign_key: nc_pk,
            enc_key: nc_enc,
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [1u8; 16],
                nonce_approver: [2u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: vec![0x44u8; 64],
        };
        nc_enroll.sign(&d1);
        let nc_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "entry": nc_enroll }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(nc_res.status, 422);

        // 3. Missing pairing proof / subject_signature refused (422 pairing_required).
        let mut no_pair = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        no_pair.pairing = None;
        no_pair.sign(&d1);
        let np_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "entry": no_pair }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(np_res.status, 422);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&np_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("pairing_required"))
        );

        // 4. Bad subject_signature refused (422 bad_subject_signature).
        let mut bad_sub = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        if let Some(first) = bad_sub.subject_signature.first_mut() {
            *first ^= 0xff;
        }
        let bs_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "entry": bad_sub }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bs_res.status, 422);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bs_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_subject_signature"))
        );

        // 5. Valid enroll of d2 -> 200 appended, writes v2_devices atomically so d2 can push!
        let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let enr_body = serde_json::to_vec(&serde_json::json!({ "entry": enroll_d2 }))?;
        let enr_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: enr_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(enr_res.status, 200);
        let enr_json: serde_json::Value = serde_json::from_slice(&enr_res.body)?;
        assert_eq!(
            enr_json.get("outcome"),
            Some(&serde_json::json!("appended"))
        );
        assert_eq!(enr_json.get("head_seq"), Some(&serde_json::json!(2)));

        // Idempotent retry -> 200 already_present.
        let retry_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: enr_body,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(retry_res.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&retry_res.body)?.get("outcome"),
            Some(&serde_json::json!("already_present"))
        );

        // Conflicting entry at seq 2 -> 409 seq_taken.
        let conflict_d3 = make_enroll_entry("alice", 2, root.hash(), &d1, &d3);
        let conf_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "entry": conflict_d3 }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(conf_res.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&conf_res.body)?.pointer("/error/code"),
            Some(&serde_json::json!("seq_taken"))
        );

        // 6. GET /v2/sync/roster?after=0&limit=1 returns page 1 with more=true; page 2 has more=false.
        let p1 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            query: Some("after=0&limit=1".to_owned()),
            authorization: Some(d1_auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(p1.status, 200);
        let p1_json: serde_json::Value = serde_json::from_slice(&p1.body)?;
        assert_eq!(p1_json.get("head_seq"), Some(&serde_json::json!(2)));
        assert_eq!(p1_json.get("more"), Some(&serde_json::json!(true)));
        assert_eq!(
            p1_json
                .get("entries")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        let p2 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            query: Some("after=1&limit=10".to_owned()),
            authorization: Some(d1_auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(p2.status, 200);
        let p2_json: serde_json::Value = serde_json::from_slice(&p2.body)?;
        assert_eq!(p2_json.get("more"), Some(&serde_json::json!(false)));
        assert_eq!(
            p2_json
                .get("entries")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        // 7. Revoke d2 -> updates v2_devices so d2 is immediately refused on pull & push!
        let revoke_d2 = make_revoke_entry("alice", 3, enroll_d2.hash(), &d1, &d2);
        let rev_res = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(d1_auth),
            body: serde_json::to_vec(&serde_json::json!({ "entry": revoke_d2 }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(rev_res.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&rev_res.body)?.get("head_seq"),
            Some(&serde_json::json!(3))
        );

        let d2_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
        assert!(matches!(
            d2_pull,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn device_challenge_and_session_signin_replay_expiry_origin_sig_and_revocation(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d_unknown = DeviceKeys::generate()?;

        let svc = single_owner_service(store);
        let origin = "https://sync.example.com";

        // Claim deployment with d1 and enrol d2, then revoke d2.
        let root = RosterEntry::bootstrap("alice", &d1);
        let claim = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.1".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim.status, 201);
        let d1_tok = serde_json::from_slice::<serde_json::Value>(&claim.body)?
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token")?
            .to_owned();

        let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
        for entry in [enr_d2, rev_d2] {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/roster".to_owned(),
                authorization: Some(format!("Bearer {d1_tok}")),
                body: serde_json::to_vec(&serde_json::json!({ "entry": entry }))?,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
        }

        let ask_challenge = |dev: &DeviceKeys,
                             ts: i64|
         -> core::result::Result<
            (String, [u8; 32], u64),
            Box<dyn std::error::Error>,
        > {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/device/challenge".to_owned(),
                origin: origin.to_owned(),
                client_ip: Some("198.51.100.2".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "device": dev.id().as_str(),
                }))?,
                now_ms: ts,
                ..HttpRequest::default()
            }));
            assert_eq!(resp.status, 200);
            let val: serde_json::Value = serde_json::from_slice(&resp.body)?;
            assert_eq!(val.get("audience"), Some(&serde_json::json!(origin)));
            let ch_hex = val
                .get("challenge")
                .and_then(serde_json::Value::as_str)
                .ok_or("missing challenge")?
                .to_owned();
            let ch_bytes = decode_fixed_hex::<32>(&ch_hex).ok_or("bad challenge hex")?;
            let exp = val
                .get("expiresAt")
                .and_then(serde_json::Value::as_u64)
                .ok_or("missing expiresAt")?;
            Ok((ch_hex, ch_bytes, exp))
        };

        // 1. Happy path: d1 signs challenge -> gets JWT -> JWT works on push & pull!
        let (ch_hex, ch_bytes, exp) = ask_challenge(&d1, NOW_MS)?;
        let sig = sign_session(
            &d1,
            "alice",
            &SessionChallenge {
                challenge: ch_bytes,
                audience: origin.to_owned(),
                expires_at: exp,
            },
        )?;
        let sess_body = serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d1.id().as_str(),
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&sig),
        }))?;
        let sess = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: sess_body.clone(),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(sess.status, 200);
        let sess_json: serde_json::Value = serde_json::from_slice(&sess.body)?;
        assert_eq!(
            sess_json.get("expiresIn"),
            Some(&serde_json::json!(DEVICE_SESSION_TTL_S))
        );
        let session_jwt = sess_json
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing session token")?;

        let op1 = make_op(&d1, "alice", 1, "item-1", b"hello-device-jwt")?;
        let push = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            authorization: Some(format!("Bearer {session_jwt}")),
            body: serde_json::to_vec(&serde_json::json!({
                "ops": [{ "seq": 1, "prev": HEXLOWER.encode(&ZERO_HASH), "op": op1 }]
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(push.status, 200);

        // 2. Replay of consumed challenge -> 401 device_refused.
        let replay = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: sess_body,
            now_ms: NOW_MS + 1_500,
            ..HttpRequest::default()
        }));
        assert_eq!(replay.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&replay.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_refused"))
        );

        // 3. Expired challenge -> 401 device_refused.
        let (exp_hex, exp_bytes, exp_at) = ask_challenge(&d1, NOW_MS)?;
        let exp_sig = sign_session(
            &d1,
            "alice",
            &SessionChallenge {
                challenge: exp_bytes,
                audience: origin.to_owned(),
                expires_at: exp_at,
            },
        )?;
        let expired = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d1.id().as_str(),
                "challenge": exp_hex,
                "signature": HEXLOWER.encode(&exp_sig),
            }))?,
            now_ms: NOW_MS + DEVICE_CHALLENGE_TTL_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(expired.status, 401);

        // 4. Wrong origin -> 401 device_refused.
        let (orig_hex, orig_bytes, orig_exp) = ask_challenge(&d1, NOW_MS)?;
        let orig_sig = sign_session(
            &d1,
            "alice",
            &SessionChallenge {
                challenge: orig_bytes,
                audience: "https://evil.example.com".to_owned(),
                expires_at: orig_exp,
            },
        )?;
        let wrong_orig = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d1.id().as_str(),
                "challenge": orig_hex,
                "signature": HEXLOWER.encode(&orig_sig),
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(wrong_orig.status, 401);

        // 5. Bad signature -> 401 device_refused.
        let (bs_hex, bs_bytes, bs_exp) = ask_challenge(&d1, NOW_MS)?;
        let mut bs_sig = sign_session(
            &d1,
            "alice",
            &SessionChallenge {
                challenge: bs_bytes,
                audience: origin.to_owned(),
                expires_at: bs_exp,
            },
        )?;
        if let Some(first) = bs_sig.first_mut() {
            *first ^= 0xff;
        }
        let bad_sig = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: origin.to_owned(),
            client_ip: Some("198.51.100.2".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d1.id().as_str(),
                "challenge": bs_hex,
                "signature": HEXLOWER.encode(&bs_sig),
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_sig.status, 401);

        // 6. Revoked device (d2) and unknown device (d_unknown) -> 401 device_refused.
        for dev in [&d2, &d_unknown] {
            let (hex, bytes, exp_ts) = ask_challenge(dev, NOW_MS)?;
            let sig_b = sign_session(
                dev,
                "alice",
                &SessionChallenge {
                    challenge: bytes,
                    audience: origin.to_owned(),
                    expires_at: exp_ts,
                },
            )?;
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/device/session".to_owned(),
                origin: origin.to_owned(),
                client_ip: Some("198.51.100.2".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "device": dev.id().as_str(),
                    "challenge": hex,
                    "signature": HEXLOWER.encode(&sig_b),
                }))?,
                now_ms: NOW_MS + 1_000,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 401);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
                Some(&serde_json::json!("device_refused"))
            );
        }
        Ok(())
    }

    #[test]
    fn rate_limits_authenticated_and_ip_throttles_return_429_with_retry_after_and_reset(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.rate_limit_per_minute = 3;
        cfg.single_owner = true;
        cfg.recovery_app = "ward".to_owned();
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        let svc = SyncService::new(store, cfg);
        svc.store().seed_deployment_owner("ward", "alice")?;

        let auth = bearer("alice", "ward", None)?;

        // 1. Authenticated rate limit: 3 allowed, 4th returns 429 rate_limited + Retry-After header.
        for _ in 0..3 {
            let ok = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: "/v2/sync/log".to_owned(),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(ok.status, 200);
        }
        let limited = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(limited.status, 429);
        let limited_json: serde_json::Value = serde_json::from_slice(&limited.body)?;
        assert_eq!(
            limited_json.pointer("/error/code"),
            Some(&serde_json::json!("rate_limited"))
        );
        let retry_after = limited
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("retry-after"))
            .and_then(|(_, v)| v.parse::<u64>().ok())
            .ok_or("missing Retry-After header on 429")?;
        assert!((1..=60).contains(&retry_after));

        // Next minute window resets cleanly.
        let next_window = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(auth),
            now_ms: NOW_MS + RATE_WINDOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(next_window.status, 200);

        // 2. Unauthenticated IP throttle on /v2/owner/claim (CLAIM_IP_PER_MIN = 10).
        for _ in 0..CLAIM_IP_PER_MIN {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/owner/claim".to_owned(),
                authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
                client_ip: Some("198.51.100.77".to_owned()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 401);
        }
        let ip_limited = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: Some("198.51.100.77".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ip_limited.status, 429);
        assert!(ip_limited
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

        // A different IP is not blocked, and the original IP resets on the next minute window.
        let other_ip = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: Some("198.51.100.88".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(other_ip.status, 401);

        let reset_ip = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: Some("198.51.100.77".to_owned()),
            now_ms: NOW_MS + RATE_WINDOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reset_ip.status, 401);
        Ok(())
    }

    #[test]
    fn expired_device_challenges_are_purged_and_do_not_accumulate(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let svc = single_owner_service(store);
        let d1 = DeviceKeys::generate()?;

        let req_challenge = |ts: i64| -> core::result::Result<(), Box<dyn std::error::Error>> {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/device/challenge".to_owned(),
                origin: "https://sync.example.com".to_owned(),
                client_ip: Some("198.51.100.9".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "device": d1.id().as_str(),
                }))?,
                now_ms: ts,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
            Ok(())
        };

        req_challenge(NOW_MS)?;
        req_challenge(NOW_MS + 1_000)?;
        assert_eq!(svc.store().pending_device_challenge_count()?, 2);

        // After DEVICE_CHALLENGE_TTL_MS both earlier challenges are expired; issuing a new one purges them.
        req_challenge(NOW_MS + DEVICE_CHALLENGE_TTL_MS + 2_000)?;
        assert_eq!(svc.store().pending_device_challenge_count()?, 1);
        Ok(())
    }

    struct CountingVerifier {
        calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait(?Send)]
    impl Ed25519Verifier for CountingVerifier {
        async fn verify_strict(
            &self,
            pub_key: &[u8; 32],
            msg: &[u8],
            sig: &[u8; 64],
        ) -> Result<bool> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            DalekVerifier.verify_strict(pub_key, msg, sig).await
        }

        async fn webauthn_spki_importable(
            &self,
            alg: crate::crypto::WebAuthnAlg,
            spki: &[u8],
        ) -> Result<bool> {
            DalekVerifier.webauthn_spki_importable(alg, spki).await
        }

        async fn verify_webauthn_spki(
            &self,
            alg: crate::crypto::WebAuthnAlg,
            spki: &[u8],
            msg: &[u8],
            sig: &[u8],
        ) -> Result<bool> {
            DalekVerifier
                .verify_webauthn_spki(alg, spki, msg, sig)
                .await
        }
    }

    #[test]
    fn device_session_runs_dummy_ed25519_verify_on_unknown_revoked_and_missing_challenge(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        // Verify the dummy key and dummy signature pass strict canonical pre-checks so both
        // DalekVerifier and WebCrypto execute full Ed25519 curve verification.
        assert!(crate::crypto::check_strict_ed25519_inputs(
            &DUMMY_VERIFY_KEY,
            &DUMMY_SIGNATURE
        ));

        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d_active = DeviceKeys::generate()?;
        let d_revoked = DeviceKeys::generate()?;
        let d_unknown = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d_active);
        let enr = make_enroll_entry("alice", 2, root.hash(), &d_active, &d_revoked);
        let rev = make_revoke_entry("alice", 3, enr.hash(), &d_active, &d_revoked);
        store.seed_roster_entry(&scope, root)?;
        store.seed_roster_entry(&scope, enr)?;
        store.seed_roster_entry(&scope, rev)?;

        let calls = Arc::new(AtomicUsize::new(0));
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::with_verifier(
            store,
            cfg,
            CountingVerifier {
                calls: Arc::clone(&calls),
            },
        );

        let dummy_ch = HEXLOWER.encode(&[0x55u8; 32]);
        let dummy_sig = HEXLOWER.encode(&[0x66u8; 64]);

        // 1. Unknown device with missing challenge -> still invokes verify_strict once.
        let r1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.20".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d_unknown.id().as_str(),
                "challenge": dummy_ch,
                "signature": dummy_sig,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r1.status, 401);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 2. Revoked device with real unexpired challenge -> still invokes verify_strict once.
        let ch_resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.20".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d_revoked.id().as_str(),
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ch_resp.status, 200);
        let ch_hex = serde_json::from_slice::<serde_json::Value>(&ch_resp.body)?
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?
            .to_owned();

        let r2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.20".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d_revoked.id().as_str(),
                "challenge": ch_hex,
                "signature": dummy_sig,
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(r2.status, 401);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        Ok(())
    }

    #[test]
    fn roster_post_body_cap_allows_16k_whitespace_while_enforcing_8k_entry_cap(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, root.clone())?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Body padded with whitespace to ~12 KiB (> 9 KiB, <= 16 KiB) with valid small entry succeeds.
        let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let compact = serde_json::to_string(&serde_json::json!({ "entry": enroll_d2 }))?;
        let padded = format!("{}{}", " ".repeat(11_000), compact);
        assert!(padded.len() > MAX_ROSTER_ENTRY_BYTES + 1024);
        assert!(padded.len() <= ROSTER_POST_MAX_BODY_BYTES);
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(auth.clone()),
            body: padded.into_bytes(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);

        // 2. Body exceeding 16 KiB -> 413 body_too_large.
        let over_raw = vec![b' '; ROSTER_POST_MAX_BODY_BYTES + 1];
        let r_raw = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(auth.clone()),
            body: over_raw,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_raw.status, 413);

        // 3. Raw body under 16 KiB whose serialized `entry` exceeds 8 KiB -> 413 body_too_large.
        let bloated_entry = serde_json::to_vec(&serde_json::json!({
            "entry": { "padding": "a".repeat(MAX_ROSTER_ENTRY_BYTES + 64) }
        }))?;
        assert!(bloated_entry.len() <= ROSTER_POST_MAX_BODY_BYTES);
        let r_entry = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(auth),
            body: bloated_entry,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_entry.status, 413);
        Ok(())
    }

    #[test]
    fn roster_negative_cases_signer_revoked_key_reuse_device_present_seq_gap_prev_hash_and_too_many_devices(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d3 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
        store.seed_roster_entry(&scope, root)?;
        store.seed_roster_entry(&scope, enr_d2)?;
        store.seed_roster_entry(&scope, rev_d2.clone())?;

        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        let post_entry = |entry: &RosterEntry| -> core::result::Result<(u16, String), Box<dyn std::error::Error>> {
            let resp = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/roster".to_owned(),
                authorization: Some(auth.clone()),
                body: serde_json::to_vec(&serde_json::json!({ "entry": entry }))?,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            let code = serde_json::from_slice::<serde_json::Value>(&resp.body)?
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            Ok((resp.status, code))
        };

        // 1. seq_gap (seq = 5 when head is 3) -> 422 seq_gap.
        let gap = make_enroll_entry("alice", 5, rev_d2.hash(), &d1, &d3);
        assert_eq!(post_entry(&gap)?, (422, "seq_gap".to_owned()));

        // 2. prev_hash_mismatch -> 422 prev_hash_mismatch.
        let bad_prev = make_enroll_entry("alice", 4, [0x99u8; 32], &d1, &d3);
        assert_eq!(
            post_entry(&bad_prev)?,
            (422, "prev_hash_mismatch".to_owned())
        );

        // 3. signer_revoked (d2 was revoked at seq 3) -> 422 signer_revoked.
        let rev_signer = make_enroll_entry("alice", 4, rev_d2.hash(), &d2, &d3);
        assert_eq!(post_entry(&rev_signer)?, (422, "signer_revoked".to_owned()));

        // 4. device_present (re-enrolling already-present/revoked d2) -> 422 device_present.
        let dup_dev = make_enroll_entry("alice", 4, rev_d2.hash(), &d1, &d2);
        assert_eq!(post_entry(&dup_dev)?, (422, "device_present".to_owned()));

        // 5. key_reuse (new device reusing d1's sign_key with fresh enc_key) -> 422 key_reuse.
        let fresh_enc = [0x77u8; 32];
        let mut reuse_entry = RosterEntry {
            account: "alice".to_owned(),
            seq: 4,
            prev_hash: rev_d2.hash(),
            action: Action::Enroll,
            device: DeviceId::derive(&d1.sign_public(), &fresh_enc),
            sign_key: d1.sign_public(),
            enc_key: fresh_enc,
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [1u8; 16],
                nonce_approver: [2u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        reuse_entry.sign(&d1);
        reuse_entry.countersign(&d1);
        assert_eq!(post_entry(&reuse_entry)?, (422, "key_reuse".to_owned()));

        // 6. too_many_devices (fill up to MAX_ACTIVE_DEVICES = 32, then 33rd fails with 422 too_many_devices).
        let mut head_seq = 3u64;
        let mut head_hash = rev_d2.hash();
        for _ in 1..MAX_ACTIVE_DEVICES {
            let extra = DeviceKeys::generate()?;
            head_seq += 1;
            let e = make_enroll_entry("alice", head_seq, head_hash, &d1, &extra);
            head_hash = e.hash();
            svc.store().seed_roster_entry(&scope, e)?;
        }
        let overflow_dev = DeviceKeys::generate()?;
        let over_entry = make_enroll_entry("alice", head_seq + 1, head_hash, &d1, &overflow_dev);
        assert_eq!(
            post_entry(&over_entry)?,
            (422, "too_many_devices".to_owned())
        );
        Ok(())
    }

    #[test]
    fn missing_client_ip_uses_fallback_throttle_bucket_and_returns_429_with_retry_after(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let svc = single_owner_service(MemorySyncStore::new());

        for _ in 0..CLAIM_IP_PER_MIN {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/owner/claim".to_owned(),
                authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
                client_ip: None,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 401);
        }

        let limited = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some("Claim wrong-secret-0123456789abcdef".to_owned()),
            client_ip: None,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(limited.status, 429);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&limited.body)?.pointer("/error/code"),
            Some(&serde_json::json!("rate_limited"))
        );
        assert!(limited
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
        Ok(())
    }

    fn make_signed_checkpoint(
        keys: &DeviceKeys,
        account: &str,
        counter: u64,
        log_pos: (u64, Hash),
        roster_pos: (u64, Hash),
        heads_digest: Hash,
    ) -> SignedCheckpoint {
        let mut cp = SignedCheckpoint {
            account: account.to_owned(),
            device: keys.id().clone(),
            counter,
            server_seq: log_pos.0,
            chain_link: log_pos.1,
            roster_seq: roster_pos.0,
            roster_hash: roster_pos.1,
            heads_digest,
            signature: Vec::new(),
        };
        cp.signature = keys.sign(&cp.signing_bytes());
        cp
    }

    #[test]
    fn checkpoints_put_get_idempotent_and_all_refusals(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d_unknown = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
        store.seed_roster_entry(&scope, root.clone())?;
        store.seed_roster_entry(&scope, enr_d2)?;
        store.seed_roster_entry(&scope, rev_d2.clone())?;

        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // Push 2 ops so log head is at seq 2.
        let op1 = make_op(&d1, "alice", 1, "i1", b"ct-1")?;
        let op2 = make_op(&d1, "alice", 2, "i2", b"ct-2")?;
        let link1 = chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
        let link2 = chain_link(&link1, 2, &op2.envelope_hash());
        let push_res = block_on(svc.push_log(
            &scope,
            &[
                PushItem {
                    seq: 1,
                    prev_link: ZERO_HASH,
                    op: op1,
                },
                PushItem {
                    seq: 2,
                    prev_link: link1,
                    op: op2,
                },
            ],
            NOW_MS,
        ))?;
        assert_eq!(push_res.head_seq, 2);
        assert_eq!(push_res.head_link, link2);

        let post_cp = |cp: &SignedCheckpoint| -> core::result::Result<
            (u16, serde_json::Value),
            Box<dyn std::error::Error>,
        > {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/sync/checkpoints".to_owned(),
                authorization: Some(auth.clone()),
                body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            Ok((r.status, serde_json::from_slice(&r.body)?))
        };

        // 1. Valid checkpoint at seq 2, counter 2 -> 200 { accepted: true, counter: 2, floor: 2 }.
        let cp2 = make_signed_checkpoint(
            &d1,
            "alice",
            2,
            (2, link2),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, body) = post_cp(&cp2)?;
        assert_eq!(st, 200);
        assert_eq!(body.get("accepted"), Some(&serde_json::json!(true)));
        assert_eq!(body.get("counter"), Some(&serde_json::json!(2)));
        assert_eq!(body.get("floor"), Some(&serde_json::json!(2)));

        // 2. Idempotent retry of the exact same checkpoint -> 200.
        let (st_dup, _) = post_cp(&cp2)?;
        assert_eq!(st_dup, 200);

        // 3. GET /v2/sync/checkpoints returns stored checkpoint and floors map.
        let listed = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(listed.status, 200);
        let listed_json: serde_json::Value = serde_json::from_slice(&listed.body)?;
        assert_eq!(
            listed_json
                .get("checkpoints")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            listed_json
                .get("floors")
                .and_then(|f| f.get(d1.id().as_str())),
            Some(&serde_json::json!(2))
        );

        // 4. Bad signature -> 422 bad_signature.
        let mut bad_sig = cp2.clone();
        if let Some(first) = bad_sig.signature.first_mut() {
            *first ^= 0xff;
        }
        let (st, j) = post_cp(&bad_sig)?;
        assert_eq!(st, 422);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("bad_signature"))
        );

        // 5. checkpoint_stale (counter 1 < stored 2) -> 409 checkpoint_stale.
        let cp_stale = make_signed_checkpoint(
            &d1,
            "alice",
            1,
            (2, link2),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_stale)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_stale"))
        );

        // 6. checkpoint_fork (counter 2 == stored 2, different heads_digest/signature) -> 409 checkpoint_fork.
        let cp_fork = make_signed_checkpoint(
            &d1,
            "alice",
            2,
            (2, link2),
            (3, rev_d2.hash()),
            [0x22u8; 32],
        );
        let (st, j) = post_cp(&cp_fork)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_fork"))
        );

        // 7. checkpoint_regression (counter 3 > 2, server_seq 1 < stored floor 2) -> 409 checkpoint_regression.
        let cp_reg = make_signed_checkpoint(
            &d1,
            "alice",
            3,
            (1, link1),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_reg)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_regression"))
        );

        // 8. checkpoint_ahead_of_log (server_seq 5 > head 2) -> 409 checkpoint_ahead_of_log.
        let cp_ahead = make_signed_checkpoint(
            &d1,
            "alice",
            3,
            (5, link2),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_ahead)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_ahead_of_log"))
        );

        // 9. checkpoint_chain_mismatch -> 409 checkpoint_chain_mismatch.
        let cp_chain = make_signed_checkpoint(
            &d1,
            "alice",
            3,
            (2, [0x99u8; 32]),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_chain)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_chain_mismatch"))
        );

        // 10. checkpoint_roster_mismatch -> 409 checkpoint_roster_mismatch.
        let cp_roster =
            make_signed_checkpoint(&d1, "alice", 3, (2, link2), (3, [0x88u8; 32]), [0x11u8; 32]);
        let (st, j) = post_cp(&cp_roster)?;
        assert_eq!(st, 409);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_roster_mismatch"))
        );

        // 11. Revoked device refused -> 422 device_revoked.
        let cp_rev = make_signed_checkpoint(
            &d2,
            "alice",
            1,
            (2, link2),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_rev)?;
        assert_eq!(st, 422);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );

        // 12. Unknown device refused -> 422 device_unknown.
        let cp_unk = make_signed_checkpoint(
            &d_unknown,
            "alice",
            1,
            (2, link2),
            (3, rev_d2.hash()),
            [0x11u8; 32],
        );
        let (st, j) = post_cp(&cp_unk)?;
        assert_eq!(st, 422);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("device_unknown"))
        );

        // 13. Account mismatch -> 422 account_mismatch.
        let cp_acct =
            make_signed_checkpoint(&d1, "bob", 3, (2, link2), (3, rev_d2.hash()), [0x11u8; 32]);
        let (st, j) = post_cp(&cp_acct)?;
        assert_eq!(st, 422);
        assert_eq!(
            j.pointer("/error/code"),
            Some(&serde_json::json!("account_mismatch"))
        );
        Ok(())
    }

    #[test]
    fn pairing_mailbox_full_lifecycle_errors_expiry_and_rate_limits(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope_a = Scope::for_authenticated_principal("ward", "alice")?;
        let scope_b = Scope::for_authenticated_principal("ward", "bob")?;
        let d_a = DeviceKeys::generate()?;
        let d_b = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope_a, RosterEntry::bootstrap("alice", &d_a))?;
        store.seed_roster_entry(&scope_b, RosterEntry::bootstrap("bob", &d_b))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth_a = bearer("alice", "ward", Some(d_a.id()))?;
        let auth_b = bearer("bob", "ward", Some(d_b.id()))?;

        let slot = "0123456789abcdef0123456789abcdef";
        let secret_bytes = [0x42u8; 16];
        let secret_hex = HEXLOWER.encode(&secret_bytes);
        let wrong_secret_hex = HEXLOWER.encode(&[0x99u8; 16]);
        let secret_hash_hex = {
            let mut h = Sha256::new();
            h.update(secret_bytes);
            let d: [u8; 32] = h.finalize().into();
            HEXLOWER.encode(&d)
        };
        let other_hash_hex = HEXLOWER.encode(&[0xaa; 32]);

        // 1. Approver opens slot -> 201 { expiresAt }.
        let open = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth_a.clone()),
            client_ip: Some("198.51.100.1".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open.status, 201);
        let open_exp = serde_json::from_slice::<serde_json::Value>(&open.body)?
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing expiresAt")?;
        assert_eq!(open_exp, NOW_MS + PAIR_TTL_MS);

        // 2. Idempotent repeat open by same approver -> 200; different approver/hash -> 409 slot_taken.
        let open_retry = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth_a.clone()),
            client_ip: Some("198.51.100.1".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(open_retry.status, 200);

        let open_taken = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth_b.clone()),
            client_ip: Some("198.51.100.2".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": other_hash_hex }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(open_taken.status, 409);

        // 3. Wrong invitation secret -> 401 invalid_secret; wrong account approver -> 403 slot_forbidden.
        let bad_sec = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {wrong_secret_hex}")),
            client_ip: Some("198.51.100.3".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "request",
                "body": "hello",
            }))?,
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_sec.status, 401);

        let bad_acct = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth_b),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_acct.status, 403);

        // 4. New device posts `request` -> 201 { n: 1 }; second `request` -> 409 request_exists.
        let req1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.3".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "request",
                "body": "req-payload",
            }))?,
            now_ms: NOW_MS + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(req1.status, 201);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&req1.body)?.get("n"),
            Some(&serde_json::json!(1))
        );

        let req2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.3".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "request",
                "body": "req-payload-2",
            }))?,
            now_ms: NOW_MS + 2_100,
            ..HttpRequest::default()
        }));
        assert_eq!(req2.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&req2.body)?.pointer("/error/code"),
            Some(&serde_json::json!("request_exists"))
        );

        // 5. Approver polls (sees only new device's message), replies with `offer` and `bundle`.
        let poll_a = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            query: Some("after=0".to_owned()),
            authorization: Some(auth_a.clone()),
            now_ms: NOW_MS + 3_000,
            ..HttpRequest::default()
        }));
        assert_eq!(poll_a.status, 200);
        let poll_a_json: serde_json::Value = serde_json::from_slice(&poll_a.body)?;
        assert_eq!(
            poll_a_json
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        let bundle_post = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth_a.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "bundle",
                "body": "sealed-bundle",
            }))?,
            now_ms: NOW_MS + 4_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bundle_post.status, 201);

        // 6. New device polls `bundle` -> sees only approver's message AND expiresAt shortens to now + PAIR_LINGER_MS.
        let poll_new = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.3".to_owned()),
            now_ms: NOW_MS + 5_000,
            ..HttpRequest::default()
        }));
        assert_eq!(poll_new.status, 200);
        let poll_new_json: serde_json::Value = serde_json::from_slice(&poll_new.body)?;
        assert_eq!(
            poll_new_json.get("expiresAt"),
            Some(&serde_json::json!(NOW_MS + 5_000 + PAIR_LINGER_MS))
        );

        // 7. After linger expiry, reading returns 410 pair_expired, and opening another slot sweeps it.
        let expired = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.3".to_owned()),
            now_ms: NOW_MS + 5_000 + PAIR_LINGER_MS + 1,
            ..HttpRequest::default()
        }));
        assert_eq!(expired.status, 410);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&expired.body)?.pointer("/error/code"),
            Some(&serde_json::json!("pair_expired"))
        );

        // Open a second slot after expiry -> sweeps the expired slot so only 1 remains, then test mailbox_full + delete.
        let slot2 = "fedcba9876543210fedcba9876543210";
        let open2_ts = NOW_MS + 5_000 + PAIR_LINGER_MS + 10_000;
        let open2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot2}"),
            authorization: Some(auth_a.clone()),
            client_ip: Some("198.51.100.1".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: open2_ts,
            ..HttpRequest::default()
        }));
        assert_eq!(open2.status, 201);
        assert_eq!(svc.store().pending_pair_slot_count()?, 1);

        for i in 0..PAIR_MAX_MESSAGES {
            let p = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot2}/messages"),
                authorization: Some(auth_a.clone()),
                body: serde_json::to_vec(&serde_json::json!({
                    "from": "approver",
                    "kind": "offer",
                    "body": format!("m-{i}"),
                }))?,
                now_ms: open2_ts + 100,
                ..HttpRequest::default()
            }));
            assert_eq!(p.status, 201);
        }
        let full = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot2}/messages"),
            authorization: Some(auth_a.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "offer",
                "body": "overflow",
            }))?,
            now_ms: open2_ts + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(full.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&full.body)?.pointer("/error/code"),
            Some(&serde_json::json!("mailbox_full"))
        );

        let del = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: format!("/v2/pair/{slot2}"),
            authorization: Some(auth_a.clone()),
            now_ms: open2_ts + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(del.status, 200);
        assert_eq!(svc.store().pending_pair_slot_count()?, 0);

        // 8. Rate limit on POST /v2/pair/{slot} (PAIR_OPEN_PER_ACCOUNT = 10/min -> 11th returns 429 + Retry-After).
        let rl_ts = open2_ts + RATE_WINDOW_MS * 2;
        for i in 0..PAIR_OPEN_PER_ACCOUNT {
            let s = format!("{i:032x}");
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{s}"),
                authorization: Some(auth_a.clone()),
                client_ip: Some("198.51.100.77".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
                now_ms: rl_ts,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let rl = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/pair/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            authorization: Some(auth_a),
            client_ip: Some("198.51.100.77".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: rl_ts,
            ..HttpRequest::default()
        }));
        assert_eq!(rl.status, 429);
        assert!(rl
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
        Ok(())
    }

    #[test]
    fn recovery_full_flow_replay_purge_non_canonical_and_no_lockout_dos(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        const ORIGIN: &str = "https://sync.example.com";
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let rec_v1 = DeviceKeys::generate()?;
        let rec_v2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, root.clone())?;

        let calls = Arc::new(AtomicUsize::new(0));
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::with_verifier(
            store,
            cfg,
            CountingVerifier {
                calls: Arc::clone(&calls),
            },
        );
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Register rejects non-canonical on-curve y = p + 3 verifier (400).
        let non_canonical_y_p_plus_3 = [
            0xf0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0x7f,
        ];
        let bad_reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&non_canonical_y_p_plus_3),
                "meta": { "v": 1 },
                "generation": 1,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_reg.status, 400);

        // 2. Register valid recovery verifier at generation 1 -> 200 { generation: 1 }.
        let reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
                "meta": { "v": 1, "salt": "aa" },
                "generation": 1,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&reg.body)?.get("generation"),
            Some(&serde_json::json!(1))
        );

        // Regressed generation -> 409; huge step -> 422.
        let reg_low = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
                "meta": { "v": 1 },
                "generation": 0,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg_low.status, 409);

        let reg_high = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec_v1.sign_public()),
                "meta": { "v": 1 },
                "generation": 1 + RECOVERY_MAX_STEP + 1,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg_high.status, 422);

        // 3. Wrong proof on missing challenge still runs constant-timing dummy verify!
        let lookup = HEXLOWER.encode(&[0x33u8; 32]);
        let before_calls = calls.load(Ordering::SeqCst);
        let miss = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.40".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
                "challenge": HEXLOWER.encode(&[0x11u8; 32]),
                "signature": HEXLOWER.encode(&[0x22u8; 64]),
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(miss.status, 401);
        assert_eq!(calls.load(Ordering::SeqCst), before_calls + 1);

        // 4. Stranger floods 25 failed proofs across distinct IPs: failures are counted per account,
        //    but NEVER lock out or block the owner from fetching a challenge or opening a valid session!
        for i in 1..=25u32 {
            let f = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/session".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some(format!("198.51.101.{i}")),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "lookup": lookup,
                    "challenge": HEXLOWER.encode(&[0x11u8; 32]),
                    "signature": HEXLOWER.encode(&[0x22u8; 64]),
                }))?,
                now_ms: NOW_MS + i64::from(i) * 10,
                ..HttpRequest::default()
            }));
            assert_eq!(f.status, 401);
        }
        assert_eq!(svc.store().recovery_failure_count(&scope)?, 26);

        // 5. Immediately in the same minute, the owner's valid recovery kit STILL succeeds (200)!
        let owner_ts = NOW_MS + 1_000;
        let ch = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.41".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
            }))?,
            now_ms: owner_ts,
            ..HttpRequest::default()
        }));
        assert_eq!(ch.status, 200);
        let ch_json: serde_json::Value = serde_json::from_slice(&ch.body)?;
        let ch_hex = ch_json
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?
            .to_owned();
        let ch_exp = ch_json
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing expiresAt")?;
        let proof_msg = format!(
            "{RECOVERY_PROOF_DOMAIN}rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}"
        );
        let proof_sig = rec_v1.sign(proof_msg.as_bytes());
        let sess_body = serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&proof_sig),
        }))?;
        let sess = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.41".to_owned()),
            body: sess_body.clone(),
            now_ms: owner_ts + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(sess.status, 200);
        assert_eq!(svc.store().recovery_failure_count(&scope)?, 0);
        let sess_json: serde_json::Value = serde_json::from_slice(&sess.body)?;
        assert_eq!(sess_json.get("scope"), Some(&serde_json::json!("recovery")));
        let rec_token = sess_json
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token")?
            .to_owned();

        // Single IP flooding > RECOVERY_IP_PER_MIN is still throttled with 429 + Retry-After.
        for _ in 0..RECOVERY_IP_PER_MIN {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/challenge".to_owned(),
                origin: ORIGIN.to_owned(),
                client_ip: Some("198.51.100.99".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "lookup": lookup,
                }))?,
                now_ms: owner_ts + 1_050,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
        }
        let ip_limited = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.99".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
            }))?,
            now_ms: owner_ts + 1_050,
            ..HttpRequest::default()
        }));
        assert_eq!(ip_limited.status, 429);
        assert!(ip_limited
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

        // Replaying the consumed challenge fails with 401.
        let replay = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.41".to_owned()),
            body: sess_body,
            now_ms: owner_ts + 1_100,
            ..HttpRequest::default()
        }));
        assert_eq!(replay.status, 401);

        // Fetch bundle with recovery session token -> 200.
        let bundle = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/recovery/bundle".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.41".to_owned()),
            now_ms: owner_ts + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bundle.status, 200);
        let bundle_json: serde_json::Value = serde_json::from_slice(&bundle.body)?;
        assert_eq!(bundle_json.get("generation"), Some(&serde_json::json!(1)));
        assert_eq!(
            bundle_json
                .get("roster")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        // Enroll rejects non-canonical y = p + 3 newVerifier (400) and reused verifier (422).
        let enroll_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let bad_nv = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/enroll".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.41".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "entry": enroll_d2,
                "statement": { "recovered": true },
                "newVerifier": HEXLOWER.encode(&non_canonical_y_p_plus_3),
            }))?,
            now_ms: owner_ts + 3_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_nv.status, 400);

        let reuse_nv = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/enroll".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.41".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "entry": enroll_d2,
                "statement": { "recovered": true },
                "newVerifier": HEXLOWER.encode(&rec_v1.sign_public()),
            }))?,
            now_ms: owner_ts + 3_100,
            ..HttpRequest::default()
        }));
        assert_eq!(reuse_nv.status, 422);

        // Valid recovery enroll -> 201 { outcome: "appended", generation: 2 } and old session token is deleted!
        let enrolled = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/enroll".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.41".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "entry": enroll_d2,
                "statement": { "recovered": true },
                "newVerifier": HEXLOWER.encode(&rec_v2.sign_public()),
            }))?,
            now_ms: owner_ts + 3_200,
            ..HttpRequest::default()
        }));
        assert_eq!(enrolled.status, 201);
        let enr_json: serde_json::Value = serde_json::from_slice(&enrolled.body)?;
        assert_eq!(
            enr_json.get("outcome"),
            Some(&serde_json::json!("appended"))
        );
        assert_eq!(enr_json.get("generation"), Some(&serde_json::json!(2)));

        let old_tok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/recovery/bundle".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.41".to_owned()),
            now_ms: owner_ts + 3_300,
            ..HttpRequest::default()
        }));
        assert_eq!(old_tok.status, 401);

        // Expired challenges are purged when a later challenge is issued.
        let ch_old_ts = owner_ts + RECOVERY_CHALLENGE_TTL_MS + 10_000;
        let _ = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.42".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
            }))?,
            now_ms: ch_old_ts,
            ..HttpRequest::default()
        }));
        assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
        let _ = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("198.51.100.42".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
            }))?,
            now_ms: ch_old_ts + RECOVERY_CHALLENGE_TTL_MS + 5_000,
            ..HttpRequest::default()
        }));
        assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn recovery_webauthn_decoy_and_es256_session_sign_count_flow(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
        use p256::pkcs8::EncodePublicKey as _;

        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let rec_v = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::new(store, cfg);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Before any authenticator is registered, webauthn/challenge returns a deterministic decoy ID.
        let decoy1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.50".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(decoy1.status, 200);
        let decoy_ids = serde_json::from_slice::<serde_json::Value>(&decoy1.body)?
            .get("credentialIds")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or("missing credentialIds")?;
        assert_eq!(decoy_ids.len(), 1);

        // 2. Register a real P-256 ES256 WebAuthn authenticator.
        let sk = SigningKey::from_slice(&[0x5au8; 32])?;
        let spki = sk.verifying_key().to_public_key_der()?;
        let spki_b64 = BASE64URL_NOPAD.encode(spki.as_bytes());
        let cred_id = "cred-es256-real-1";
        let rp_id = "vault.example.com";
        let rp_origin = "https://vault.example.com";

        let reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec_v.sign_public()),
                "meta": { "v": 1 },
                "generation": 1,
                "webauthn": [{
                    "id": cred_id,
                    "publicKey": spki_b64,
                    "alg": -7,
                    "rpId": rp_id,
                    "origin": rp_origin,
                }],
            }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);

        // 3. Challenge returns the real credential ID.
        let issue_wa = |ts: i64| -> core::result::Result<String, Box<dyn std::error::Error>> {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/webauthn/challenge".to_owned(),
                origin: "https://sync.example.com".to_owned(),
                client_ip: Some("198.51.100.51".to_owned()),
                body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
                now_ms: ts,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
            let j: serde_json::Value = serde_json::from_slice(&r.body)?;
            assert_eq!(j.get("credentialIds"), Some(&serde_json::json!([cred_id])));
            Ok(j.get("challenge")
                .and_then(serde_json::Value::as_str)
                .ok_or("missing challenge")?
                .to_owned())
        };

        let make_wa_assertion =
            |ch_hex: &str,
             sign_count: u32|
             -> core::result::Result<serde_json::Value, Box<dyn std::error::Error>> {
                let ch_bytes = HEXLOWER.decode(ch_hex.as_bytes())?;
                let cdj = serde_json::to_vec(&serde_json::json!({
                    "type": "webauthn.get",
                    "challenge": BASE64URL_NOPAD.encode(&ch_bytes),
                    "origin": rp_origin,
                }))?;
                let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
                let mut auth_data = Vec::with_capacity(37);
                auth_data.extend_from_slice(&rp_hash);
                auth_data.push(0x05);
                auth_data.extend_from_slice(&sign_count.to_be_bytes());
                let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
                let mut msg = Vec::with_capacity(auth_data.len() + 32);
                msg.extend_from_slice(&auth_data);
                msg.extend_from_slice(&cdj_hash);
                let sig: P256Sig = sk.sign(&msg);
                let raw_bytes: [u8; 64] = sig
                    .to_bytes()
                    .as_slice()
                    .try_into()
                    .map_err(|_| "bad p256 sig len")?;
                let der_sig = crate::webauthn::encode_der_p256(&raw_bytes);
                Ok(serde_json::json!({
                    "id": cred_id,
                    "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                    "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                    "signature": BASE64URL_NOPAD.encode(&der_sig),
                }))
            };

        // 4. Valid assertion with signCount = 10 -> 200 { token, scope: "recovery" } and persists signCount = 10.
        let ch1 = issue_wa(NOW_MS + 1_000)?;
        let s1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.51".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": ch1,
                "assertion": make_wa_assertion(&ch1, 10)?,
            }))?,
            now_ms: NOW_MS + 1_500,
            ..HttpRequest::default()
        }));
        assert_eq!(s1.status, 200);

        // 5. Next assertion with non-advancing signCount = 10 -> refused 401 recovery_failed!
        let ch2 = issue_wa(NOW_MS + 2_000)?;
        let s2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.51".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": ch2,
                "assertion": make_wa_assertion(&ch2, 10)?,
            }))?,
            now_ms: NOW_MS + 2_500,
            ..HttpRequest::default()
        }));
        assert_eq!(s2.status, 401);

        // 6. Advancing signCount = 11 -> 200!
        let ch3 = issue_wa(NOW_MS + 3_000)?;
        let s3 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.51".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": ch3,
                "assertion": make_wa_assertion(&ch3, 11)?,
            }))?,
            now_ms: NOW_MS + 3_500,
            ..HttpRequest::default()
        }));
        assert_eq!(s3.status, 200);
        Ok(())
    }

    #[test]
    fn recovery_webauthn_challenge_fails_closed_503_when_jwt_secret_empty(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new("", apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::new(MemorySyncStore::new(), cfg);

        let resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.60".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(resp.status, 503);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&resp.body)?.pointer("/error/code"),
            Some(&serde_json::json!("auth_not_configured"))
        );
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn recovery_webauthn_survives_stranger_failure_flood_and_runs_dummy_verify(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
        use p256::pkcs8::EncodePublicKey as _;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let rec_v = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

        let calls = Arc::new(AtomicUsize::new(0));
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::with_verifier(
            store,
            cfg,
            CountingVerifier {
                calls: Arc::clone(&calls),
            },
        );
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        let sk = SigningKey::from_slice(&[0x7cu8; 32])?;
        let spki = sk.verifying_key().to_public_key_der()?;
        let cred_id = "cred-dos-test-1";
        let rp_id = "vault.example.com";
        let rp_origin = "https://vault.example.com";
        let reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec_v.sign_public()),
                "meta": { "v": 1 },
                "generation": 1,
                "webauthn": [{
                    "id": cred_id,
                    "publicKey": BASE64URL_NOPAD.encode(spki.as_bytes()),
                    "alg": -7,
                    "rpId": rp_id,
                    "origin": rp_origin,
                }],
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);

        // Stranger floods 25 failed WebAuthn sessions across distinct IPs; each missing challenge
        // executes dummy verify_strict and increments per-account failure count.
        let calls_before = calls.load(Ordering::SeqCst);
        let fake_assertion = serde_json::json!({
            "id": "unknown-cred",
            "clientDataJSON": "e30",
            "authenticatorData": "AAAA",
            "signature": "AAAA",
        });
        for i in 1..=25u32 {
            let f = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v2/recovery/webauthn/session".to_owned(),
                origin: "https://sync.example.com".to_owned(),
                client_ip: Some(format!("198.51.102.{i}")),
                body: serde_json::to_vec(&serde_json::json!({
                    "account": "alice",
                    "challenge": HEXLOWER.encode(&[0x44u8; 32]),
                    "assertion": fake_assertion,
                }))?,
                now_ms: NOW_MS + i64::from(i) * 10,
                ..HttpRequest::default()
            }));
            assert_eq!(f.status, 401);
        }
        assert_eq!(calls.load(Ordering::SeqCst), calls_before + 25);
        assert_eq!(svc.store().recovery_failure_count(&scope)?, 25);

        // Unknown credential on a real consumed challenge ALSO runs dummy verify_strict.
        let ch_unk = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.61".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: NOW_MS + 500,
            ..HttpRequest::default()
        }));
        assert_eq!(ch_unk.status, 200);
        let ch_unk_hex = serde_json::from_slice::<serde_json::Value>(&ch_unk.body)?
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?
            .to_owned();
        let unk_resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.61".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": ch_unk_hex,
                "assertion": fake_assertion,
            }))?,
            now_ms: NOW_MS + 600,
            ..HttpRequest::default()
        }));
        assert_eq!(unk_resp.status, 401);
        assert_eq!(calls.load(Ordering::SeqCst), calls_before + 26);

        // Immediately after 26 failures, the owner's valid passkey STILL opens a recovery session (200)!
        let ch_ok = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.62".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: NOW_MS + 700,
            ..HttpRequest::default()
        }));
        assert_eq!(ch_ok.status, 200);
        let ch_ok_hex = serde_json::from_slice::<serde_json::Value>(&ch_ok.body)?
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?
            .to_owned();
        let ch_bytes = HEXLOWER.decode(ch_ok_hex.as_bytes())?;
        let cdj = serde_json::to_vec(&serde_json::json!({
            "type": "webauthn.get",
            "challenge": BASE64URL_NOPAD.encode(&ch_bytes),
            "origin": rp_origin,
        }))?;
        let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
        let mut auth_data = Vec::with_capacity(37);
        auth_data.extend_from_slice(&rp_hash);
        auth_data.push(0x05);
        auth_data.extend_from_slice(&1u32.to_be_bytes());
        let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
        let mut msg = Vec::with_capacity(auth_data.len() + 32);
        msg.extend_from_slice(&auth_data);
        msg.extend_from_slice(&cdj_hash);
        let sig: P256Sig = sk.sign(&msg);
        let raw_bytes: [u8; 64] = sig
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| "bad p256 sig len")?;
        let der_sig = crate::webauthn::encode_der_p256(&raw_bytes);

        let ok = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/session".to_owned(),
            origin: "https://sync.example.com".to_owned(),
            client_ip: Some("198.51.100.62".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "challenge": ch_ok_hex,
                "assertion": {
                    "id": cred_id,
                    "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                    "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                    "signature": BASE64URL_NOPAD.encode(&der_sig),
                },
            }))?,
            now_ms: NOW_MS + 800,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        assert_eq!(svc.store().recovery_failure_count(&scope)?, 0);
        Ok(())
    }

    struct StaleCheckpointStore(MemorySyncStore);

    #[async_trait(?Send)]
    impl SyncStore for StaleCheckpointStore {
        async fn load_roster(&self, scope: &Scope) -> Result<Option<rightkit_vault_sync::Roster>> {
            self.0.load_roster(scope).await
        }
        async fn load_admission_snapshot(
            &self,
            scope: &Scope,
            caller_device: Option<&DeviceId>,
            check_owner: bool,
            rate_window_start: i64,
            rate_cost: u64,
        ) -> Result<crate::store::AdmissionSnapshot> {
            self.0
                .load_admission_snapshot(
                    scope,
                    caller_device,
                    check_owner,
                    rate_window_start,
                    rate_cost,
                )
                .await
        }
        async fn bump_throttle(&self, s: &str, k: &str, w: i64) -> Result<u64> {
            self.0.bump_throttle(s, k, w).await
        }
        async fn claim_owner(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
            hash: &Hash,
            entry_json: &str,
            now_ms: i64,
        ) -> Result<ClaimOwnerResult> {
            self.0
                .claim_owner(scope, entry, hash, entry_json, now_ms)
                .await
        }
        async fn list_roster_page(
            &self,
            scope: &Scope,
            after: u64,
            limit: usize,
        ) -> Result<crate::store::RosterPage> {
            self.0.list_roster_page(scope, after, limit).await
        }
        async fn load_roster_append_snapshot(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
        ) -> Result<crate::store::RosterAppendSnapshot> {
            self.0.load_roster_append_snapshot(scope, entry).await
        }
        async fn append_roster_entry(
            &self,
            scope: &Scope,
            guard: RosterWriteGuard<'_>,
            entry: &RosterEntry,
            hash: &Hash,
            entry_json: &str,
            now_ms: i64,
        ) -> Result<AppendRosterResult> {
            self.0
                .append_roster_entry(scope, guard, entry, hash, entry_json, now_ms)
                .await
        }
        async fn store_device_challenge(
            &self,
            scope: &Scope,
            challenge_hex: &str,
            device: &DeviceId,
            created_at: i64,
            expires_at: i64,
        ) -> Result<()> {
            self.0
                .store_device_challenge(scope, challenge_hex, device, created_at, expires_at)
                .await
        }
        async fn consume_device_challenge(
            &self,
            scope: &Scope,
            challenge_hex: &str,
            device: &DeviceId,
            now_ms: i64,
            check_owner: bool,
        ) -> Result<crate::store::DeviceSessionLookup> {
            self.0
                .consume_device_challenge(scope, challenge_hex, device, now_ms, check_owner)
                .await
        }
        async fn load_log_snapshot(
            &self,
            scope: &Scope,
            candidate_op_ids: &[String],
        ) -> Result<LogSnapshot> {
            self.0.load_log_snapshot(scope, candidate_op_ids).await
        }
        async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
            self.0.load_log_head(scope).await
        }
        async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
            self.0.load_floors(scope).await
        }
        async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
            self.0.load_link_at(scope, seq).await
        }
        async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
            self.0.find_op_by_id(scope, op_id).await
        }
        async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
            self.0.append_log_row(scope, row).await
        }
        async fn read_log_page(
            &self,
            scope: &Scope,
            after: u64,
            limit: usize,
        ) -> Result<Vec<crate::store::StoredLogRow>> {
            self.0.read_log_page(scope, after, limit).await
        }
        async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
            self.0.load_erased_at(scope).await
        }
        async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
            self.0.has_any_device(scope).await
        }
        async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
            self.0.load_deployment_owner().await
        }
        async fn load_checkpoint_prefetch(
            &self,
            scope: &Scope,
            cp: &SignedCheckpoint,
        ) -> Result<crate::store::CheckpointPrefetch> {
            self.0.load_checkpoint_prefetch(scope, cp).await
        }
        async fn put_checkpoint(
            &self,
            _scope: &Scope,
            _cp: &SignedCheckpoint,
            _body_json: &str,
            _erase_cutoff_ms: i64,
            _now_ms: i64,
        ) -> Result<PutCheckpointResult> {
            Ok(PutCheckpointResult::Stale)
        }
        async fn list_checkpoints(
            &self,
            scope: &Scope,
        ) -> Result<Vec<crate::store::StoredCheckpointRow>> {
            self.0.list_checkpoints(scope).await
        }
        async fn open_pair_slot(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            slot: &str,
            secret_hash: &Hash,
            now_ms: i64,
            expires_at: i64,
        ) -> Result<OpenPairSlotResult> {
            self.0
                .open_pair_slot(scope, caller, slot, secret_hash, now_ms, expires_at)
                .await
        }
        async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
            self.0.get_pair_slot(slot).await
        }
        async fn post_pair_message(
            &self,
            input: PostPairMessageInput<'_>,
        ) -> Result<PostPairMessageResult> {
            self.0.post_pair_message(input).await
        }
        async fn get_pair_slot_and_messages(
            &self,
            slot: &str,
            after: u64,
            limit: u64,
        ) -> Result<(Option<PairSlotRow>, Vec<crate::store::PairMessageRow>)> {
            self.0.get_pair_slot_and_messages(slot, after, limit).await
        }
        async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
            self.0.shorten_pair_slot_expiry(slot, new_expires_at).await
        }
        async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
            self.0.delete_pair_slot(slot).await
        }
        async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
            self.0.record_recovery_failure(scope, now_ms).await
        }
        async fn store_recovery_challenge(
            &self,
            scope: &Scope,
            kind: &str,
            challenge_hex: &str,
            lookup: &str,
            created_at: i64,
            expires_at: i64,
        ) -> Result<Option<String>> {
            self.0
                .store_recovery_challenge(
                    scope,
                    kind,
                    challenge_hex,
                    lookup,
                    created_at,
                    expires_at,
                )
                .await
        }
        async fn consume_recovery_challenge(
            &self,
            scope: &Scope,
            kind: &str,
            challenge_hex: &str,
            lookup: &str,
            now_ms: i64,
        ) -> Result<Option<crate::store::RecoveryChallengeConsumed>> {
            self.0
                .consume_recovery_challenge(scope, kind, challenge_hex, lookup, now_ms)
                .await
        }
        async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
            self.0.update_recovery_webauthn(scope, webauthn_json).await
        }
        async fn store_recovery_session(
            &self,
            scope: &Scope,
            token_hash_hex: &str,
            generation: u64,
            now_ms: i64,
            expires_at: i64,
        ) -> Result<bool> {
            self.0
                .store_recovery_session(scope, token_hash_hex, generation, now_ms, expires_at)
                .await
        }
        async fn lookup_recovery_session(
            &self,
            app: &str,
            token_hash_hex: &str,
            now_ms: i64,
        ) -> Result<Option<crate::store::RecoverySessionRow>> {
            self.0
                .lookup_recovery_session(app, token_hash_hex, now_ms)
                .await
        }
        async fn load_recovery_bundle(
            &self,
            scope: &Scope,
        ) -> Result<crate::store::RecoveryBundleData> {
            self.0.load_recovery_bundle(scope).await
        }
        async fn load_recovery_row(
            &self,
            scope: &Scope,
        ) -> Result<Option<crate::store::RecoveryRow>> {
            self.0.load_recovery_row(scope).await
        }
        async fn claim_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            now_ms: i64,
        ) -> Result<bool> {
            self.0
                .claim_recovery_enroll(scope, generation, now_ms)
                .await
        }
        async fn release_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            claimed_at: i64,
        ) -> Result<()> {
            self.0
                .release_recovery_enroll(scope, generation, claimed_at)
                .await
        }
        async fn complete_recovery_enroll(
            &self,
            scope: &Scope,
            input: CompleteRecoveryEnrollInput<'_>,
        ) -> Result<u64> {
            self.0.complete_recovery_enroll(scope, input).await
        }
        async fn register_recovery(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            input: RegisterRecoveryInput<'_>,
        ) -> Result<RegisterRecoveryResult> {
            self.0.register_recovery(scope, caller, input).await
        }
        async fn load_erase_state(&self, scope: &Scope) -> Result<crate::store::EraseState> {
            self.0.load_erase_state(scope).await
        }
        async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
            self.0.mark_account_erased(scope, now_ms).await
        }
        async fn delete_account_rows(&self, scope: &Scope) -> Result<crate::store::EraseDbCounts> {
            self.0.delete_account_rows(scope).await
        }
        async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
            self.0.clear_erase_pending(scope, erase_gen).await
        }
        async fn prune_housekeeping(
            &self,
            now_ms: i64,
            erase_marker_ttl_ms: i64,
        ) -> Result<PruneReport> {
            self.0.prune_housekeeping(now_ms, erase_marker_ttl_ms).await
        }
        async fn charge_rate_limit(
            &self,
            scope: &Scope,
            window_start: i64,
            cost: u64,
        ) -> Result<u64> {
            self.0.charge_rate_limit(scope, window_start, cost).await
        }
        async fn prepare_zone(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            zone: &str,
            max_zones: u64,
            now_ms: i64,
        ) -> Result<PrepareZoneResult> {
            self.0
                .prepare_zone(scope, caller, zone, max_zones, now_ms)
                .await
        }
        async fn fetch_zone_changes(
            &self,
            scope: &Scope,
            zone: &str,
            since: u64,
            limit: usize,
        ) -> Result<Option<(crate::store::ZoneInfo, Vec<StoredV1Record>)>> {
            self.0.fetch_zone_changes(scope, zone, since, limit).await
        }
        async fn fetch_zone_record(
            &self,
            scope: &Scope,
            zone: &str,
            name: &str,
        ) -> Result<Option<(crate::store::ZoneInfo, Option<StoredV1Record>)>> {
            self.0.fetch_zone_record(scope, zone, name).await
        }
        async fn load_zone_save_prefetch(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> Result<crate::store::ZoneSavePrefetch> {
            self.0.load_zone_save_prefetch(scope, zone, names).await
        }
        async fn commit_zone_writes(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            zone: &str,
            writes: &[PendingZoneWrite],
            now_ms: i64,
        ) -> Result<ZoneCommitResult> {
            self.0
                .commit_zone_writes(scope, caller, zone, writes, now_ms)
                .await
        }
        async fn load_zone_records_by_names(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> Result<BTreeMap<String, StoredV1Record>> {
            self.0.load_zone_records_by_names(scope, zone, names).await
        }
        async fn select_compactable_tombstones(
            &self,
            cutoff_ms: i64,
            limit: usize,
        ) -> Result<Vec<crate::store::TombstoneCandidate>> {
            self.0.select_compactable_tombstones(cutoff_ms, limit).await
        }
        async fn apply_tombstone_compaction(
            &self,
            candidates: &[crate::store::TombstoneCandidate],
            now_ms: i64,
        ) -> Result<crate::store::CompactBatchResult> {
            self.0.apply_tombstone_compaction(candidates, now_ms).await
        }
    }

    #[test]
    fn checkpoint_counter_zero_and_store_stale_race_mapping(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let inner = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        inner.seed_roster_entry(&scope, root.clone())?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::new(
            StaleCheckpointStore(inner),
            ServiceConfig::new(SECRET, apps),
        );
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. counter == 0 refused with 400 bad_checkpoint.
        let cp0 = make_signed_checkpoint(
            &d1,
            "alice",
            0,
            (0, ZERO_HASH),
            (1, root.hash()),
            [0x11u8; 32],
        );
        let r0 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp0 }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r0.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r0.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_checkpoint"))
        );

        // 2. Concurrent store race (`PutCheckpointResult::Stale`) maps to 409 checkpoint_stale.
        let cp1 = make_signed_checkpoint(
            &d1,
            "alice",
            1,
            (0, ZERO_HASH),
            (1, root.hash()),
            [0x11u8; 32],
        );
        let r1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp1 }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r1.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&r1.body)?.pointer("/error/code"),
            Some(&serde_json::json!("checkpoint_stale"))
        );
        Ok(())
    }

    #[test]
    fn pair_and_route_validation_errors_and_utf8_byte_limit(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        let slot = "0123456789abcdef0123456789abcdef";
        let secret_bytes = [0x31u8; 16];
        let secret_hex = HEXLOWER.encode(&secret_bytes);
        let secret_hash_hex = {
            let mut h = Sha256::new();
            h.update(secret_bytes);
            let d: [u8; 32] = h.finalize().into();
            HEXLOWER.encode(&d)
        };
        let open = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth.clone()),
            client_ip: Some("198.51.100.70".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open.status, 201);

        let error_code =
            |resp: &HttpResponse| -> core::result::Result<String, Box<dyn std::error::Error>> {
                Ok(serde_json::from_slice::<serde_json::Value>(&resp.body)?
                    .pointer("/error/code")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned())
            };

        // 1. bad_slot (non-hex and wrong length).
        for bad_path in ["/v2/pair/not-a-valid-slot", "/v2/pair/abcd/messages"] {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: bad_path.to_owned(),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 400);
            assert_eq!(error_code(&r)?, "bad_slot");
        }

        // 2. bad_kind (unknown kind AND approver sending kind="request").
        let r_unk = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "bogus",
                "body": "x",
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_unk.status, 400);
        assert_eq!(error_code(&r_unk)?, "bad_kind");

        let r_req_approver = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "request",
                "body": "x",
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_req_approver.status, 400);
        assert_eq!(error_code(&r_req_approver)?, "bad_kind");

        // 3. bad_sender (approver sends from="new" AND new device sends from="approver").
        let r_sender1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "offer",
                "body": "x",
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_sender1.status, 400);
        assert_eq!(error_code(&r_sender1)?, "bad_sender");

        let r_sender2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.71".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "offer",
                "body": "x",
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_sender2.status, 400);
        assert_eq!(error_code(&r_sender2)?, "bad_sender");

        // 4. bad_cursor on pairing, log, and roster routes.
        for path in [
            format!("/v2/pair/{slot}/messages"),
            "/v2/sync/log".to_owned(),
            "/v2/sync/roster".to_owned(),
        ] {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path,
                query: Some("after=notanumber".to_owned()),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 400);
            assert_eq!(error_code(&r)?, "bad_cursor");
        }

        // 5. body_too_large on multi-byte UTF-8 pair body: 200,000 '€' chars = 200,000 UTF-16 units
        //    (<= 512 KiB) but 600,000 UTF-8 bytes (> PAIR_MAX_BODY_BYTES = 524,288) -> 413 body_too_large!
        let multibyte = "€".repeat(200_000);
        assert!(multibyte.encode_utf16().count() <= PAIR_MAX_BODY_BYTES);
        assert!(multibyte.len() > PAIR_MAX_BODY_BYTES);
        let r_utf8 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "offer",
                "body": multibyte,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_utf8.status, 413);
        assert_eq!(error_code(&r_utf8)?, "body_too_large");

        // 6. body_too_large on raw request bodies exceeding route caps.
        let r_cp_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            body: vec![b' '; CHECKPOINT_POST_MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_cp_big.status, 413);
        assert_eq!(error_code(&r_cp_big)?, "body_too_large");

        let r_open_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/pair/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            authorization: Some(auth),
            client_ip: Some("198.51.100.72".to_owned()),
            body: vec![b' '; PAIR_OPEN_MAX_BODY_BYTES + 1],
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(r_open_big.status, 413);
        assert_eq!(error_code(&r_open_big)?, "body_too_large");
        Ok(())
    }

    #[test]
    fn pair_rate_limits_enforce_ip_open_and_request_caps(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let mut auths = Vec::new();
        for idx in 0..30u32 {
            let acct = format!("user{idx}");
            let scope = Scope::for_authenticated_principal("ward", &acct)?;
            let d = DeviceKeys::generate()?;
            store.seed_roster_entry(&scope, RosterEntry::bootstrap(&acct, &d))?;
            let token = bearer(&acct, "ward", Some(d.id()))?;
            auths.push((acct, token));
        }
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        let secret_bytes = [0x55u8; 16];
        let secret_hex = HEXLOWER.encode(&secret_bytes);
        let secret_hash_hex = {
            let mut h = Sha256::new();
            h.update(secret_bytes);
            let d: [u8; 32] = h.finalize().into();
            HEXLOWER.encode(&d)
        };
        let open_body = serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?;

        // 1. PAIR_OPEN_PER_IP (20/min) across distinct accounts from one IP -> 21st returns 429.
        for i in 0..PAIR_OPEN_PER_IP {
            let idx = usize::try_from(i)?;
            let (_, auth) = auths.get(idx).ok_or("missing auth")?;
            let slot = format!("{:032x}", 0x1000 + i);
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot}"),
                authorization: Some(auth.clone()),
                client_ip: Some("198.51.100.80".to_owned()),
                body: open_body.clone(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let (_, auth20) = auths.get(20).ok_or("missing auth 20")?;
        let open_ip_429 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{:032x}", 0x1999u32),
            authorization: Some(auth20.clone()),
            client_ip: Some("198.51.100.80".to_owned()),
            body: open_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open_ip_429.status, 429);

        // 2. PAIR_OPEN_PER_ACCOUNT (10/min) across distinct IPs for one account -> 11th returns 429.
        let (_, acct_auth) = auths.get(21).ok_or("missing auth 21")?;
        for i in 0..PAIR_OPEN_PER_ACCOUNT {
            let slot = format!("{:032x}", 0x2000 + i);
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot}"),
                authorization: Some(acct_auth.clone()),
                client_ip: Some(format!("198.51.110.{i}")),
                body: open_body.clone(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let open_acct_429 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{:032x}", 0x2999u32),
            authorization: Some(acct_auth.clone()),
            client_ip: Some("198.51.110.99".to_owned()),
            body: open_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open_acct_429.status, 429);

        // 3. PAIR_IP_PER_MIN (120/min) for unauthenticated `Pair` calls from one IP -> 121st returns 429.
        let poll_slot = format!("{:032x}", 0x2000u32);
        for _ in 0..PAIR_IP_PER_MIN {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: format!("/v2/pair/{poll_slot}/messages"),
                authorization: Some(format!("Pair {secret_hex}")),
                client_ip: Some("198.51.100.81".to_owned()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
        }
        let pair_ip_429 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{poll_slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.81".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(pair_ip_429.status, 429);

        // 4. PAIR_REQUEST_PER_IP (10/min) across distinct accounts/slots from one IP -> 11th returns 429.
        let req_body = serde_json::to_vec(&serde_json::json!({
            "from": "new",
            "kind": "request",
            "body": "hello",
        }))?;
        for i in 0..PAIR_REQUEST_PER_IP {
            let slot = format!("{:032x}", 0x1000 + i);
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot}/messages"),
                authorization: Some(format!("Pair {secret_hex}")),
                client_ip: Some("198.51.100.82".to_owned()),
                body: req_body.clone(),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let req_ip_429 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{:032x}/messages", 0x1000 + PAIR_REQUEST_PER_IP),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.100.82".to_owned()),
            body: req_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(req_ip_429.status, 429);

        // 5. PAIR_REQUEST_PER_ACCOUNT (10/min) across distinct IPs for one account's slots -> 11th returns 429.
        //    Open 11th slot for user21 in a fresh minute window, then send 11 requests from distinct IPs in that window.
        let t2 = NOW_MS + RATE_WINDOW_MS * 2;
        let (_, acct22_auth) = auths.get(22).ok_or("missing auth 22")?;
        // Open 10 slots in window t2 + 1 slot in window t2 + RATE_WINDOW_MS so all 11 slots are live!
        for i in 0..PAIR_OPEN_PER_ACCOUNT {
            let slot = format!("{:032x}", 0x3000 + i);
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot}"),
                authorization: Some(acct22_auth.clone()),
                client_ip: Some(format!("198.51.120.{i}")),
                body: open_body.clone(),
                now_ms: t2,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let t3 = t2 + RATE_WINDOW_MS;
        let slot11 = format!("{:032x}", 0x3000 + PAIR_OPEN_PER_ACCOUNT);
        let r11 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot11}"),
            authorization: Some(acct22_auth.clone()),
            client_ip: Some("198.51.120.99".to_owned()),
            body: open_body,
            now_ms: t3,
            ..HttpRequest::default()
        }));
        assert_eq!(r11.status, 201);

        for i in 0..PAIR_REQUEST_PER_ACCOUNT {
            let slot = format!("{:032x}", 0x3000 + i);
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v2/pair/{slot}/messages"),
                authorization: Some(format!("Pair {secret_hex}")),
                client_ip: Some(format!("198.51.121.{i}")),
                body: req_body.clone(),
                now_ms: t3 + 100,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 201);
        }
        let req_acct_429 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot11}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("198.51.121.99".to_owned()),
            body: req_body,
            now_ms: t3 + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(req_acct_429.status, 429);
        assert!(req_acct_429
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
        Ok(())
    }

    #[test]
    fn sealed_files_upload_download_list_idempotent_quota_conflict_bad_file_delete_and_unavailable(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::MemoryBlobStore;

        let d1 = DeviceKeys::generate()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let auth = bearer("alice", "ward", Some(d1.id()))?;
        let id1 = "00000000000000000000000000000001";
        let id2 = "00000000000000000000000000000002";
        let body1 = b"sealed-ciphertext-alpha".to_vec();
        let sha1_hex = HEXLOWER.encode(Sha256::digest(&body1).as_slice());

        // 1. Without a blob store (`NoopBlobStore`), every /v2/files route returns 503 blob_store_unavailable.
        let noop_store = MemorySyncStore::new();
        noop_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let noop_svc = test_service(noop_store, DEFAULT_STORAGE_CAP_BYTES);
        for (method, path, body, cl, sha) in [
            ("GET", "/v2/files", Vec::new(), None, None),
            (
                "GET",
                "/v2/files/00000000000000000000000000000001",
                Vec::new(),
                None,
                None,
            ),
            (
                "POST",
                "/v2/files/00000000000000000000000000000001",
                body1.clone(),
                Some(body1.len().to_string()),
                Some(sha1_hex.clone()),
            ),
            (
                "POST",
                "/v2/files/delete",
                serde_json::to_vec(&serde_json::json!({ "ids": [id1] }))?,
                None,
                None,
            ),
        ] {
            let r = block_on(noop_svc.handle_request(HttpRequest {
                method: method.to_owned(),
                path: path.to_owned(),
                authorization: Some(auth.clone()),
                content_length: cl,
                x_rightkit_sha256: sha,
                body,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 503);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&r.body)?.pointer("/error/code"),
                Some(&serde_json::json!("blob_store_unavailable"))
            );
        }

        // 2. With MemoryBlobStore and file_cap_bytes = body1.len() (exact tight quota):
        let store = MemorySyncStore::new();
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.file_cap_bytes = u64::try_from(body1.len())?;
        let svc =
            SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

        // Missing headers -> 400 bad_request.
        let bad_hdr = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            body: body1.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_hdr.status, 400);

        // Declared size > MAX_FILE_BYTES -> 413 body_too_large before reading body.
        let too_big = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some((MAX_FILE_BYTES + 1).to_string()),
            x_rightkit_sha256: Some(sha1_hex.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(too_big.status, 413);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&too_big.body)?.pointer("/error/code"),
            Some(&serde_json::json!("body_too_large"))
        );

        // SHA-256 mismatch -> 400 bad_file (not stored).
        let bad_sha = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(HEXLOWER.encode(&[0xaa; 32])),
            body: body1.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_sha.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bad_sha.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_file"))
        );

        // Truncated body (len != content-length) -> 400 bad_file (not stored).
        let trunc = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(sha1_hex.clone()),
            body: b"short".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(trunc.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&trunc.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_file"))
        );

        // Valid upload -> 200 { stored: true }.
        let put1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(sha1_hex.clone()),
            body: body1.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(put1.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&put1.body)?,
            serde_json::json!({ "stored": true })
        );

        // Idempotent retry of same id + sha256 EVEN AT QUOTA -> 200 { stored: true }.
        let put1_retry = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(sha1_hex),
            body: body1.clone(),
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(put1_retry.status, 200);

        // Same id with different sha256 -> 409 file_exists.
        let conflict = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(3.to_string()),
            x_rightkit_sha256: Some(HEXLOWER.encode(Sha256::digest(b"xyz").as_slice())),
            body: b"xyz".to_vec(),
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(conflict.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&conflict.body)?.pointer("/error/code"),
            Some(&serde_json::json!("file_exists"))
        );

        // New id past byte quota -> 413 quota_exceeded.
        let over_quota = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id2}"),
            authorization: Some(auth.clone()),
            content_length: Some(1.to_string()),
            x_rightkit_sha256: Some(HEXLOWER.encode(Sha256::digest(b"a").as_slice())),
            body: b"a".to_vec(),
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(over_quota.status, 413);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&over_quota.body)?.pointer("/error/code"),
            Some(&serde_json::json!("quota_exceeded"))
        );

        // Download -> 200 raw bytes + exact security headers.
        let got = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(got.status, 200);
        assert_eq!(got.body, body1);
        assert!(got
            .headers
            .iter()
            .any(|(k, v)| k == "content-type" && v == "application/octet-stream"));
        assert!(got
            .headers
            .iter()
            .any(|(k, v)| k == "x-content-type-options" && v == "nosniff"));
        assert!(got
            .headers
            .iter()
            .any(|(k, v)| k == "cache-control" && v == "no-store"));

        // List -> 200 { files: [{ id, size, uploaded }] }.
        let listed = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/files".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(listed.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&listed.body)?,
            serde_json::json!({
                "files": [{
                    "id": id1,
                    "size": body1.len(),
                    "uploaded": NOW_MS,
                }]
            })
        );

        // Delete -> 200 { deleted: 1 } and subsequent GET -> 404 file_missing.
        let del = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/delete".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "ids": [id1] }))?,
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(del.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&del.body)?,
            serde_json::json!({ "deleted": 1 })
        );
        let gone = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 400,
            ..HttpRequest::default()
        }));
        assert_eq!(gone.status, 404);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&gone.body)?.pointer("/error/code"),
            Some(&serde_json::json!("file_missing"))
        );

        // 3. MAX_FILES (1000) cap enforcement.
        let store_many = MemorySyncStore::new();
        store_many.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let blobs_many = MemoryBlobStore::new();
        let tiny_sha: [u8; 32] = Sha256::digest(b"x").into();
        for i in 0..MAX_FILES {
            let key = format!("ward/alice/v2-files/{i:032x}");
            let _ = block_on(blobs_many.put_if_absent(&key, b"x".to_vec(), 1, &tiny_sha, NOW_MS))?;
        }
        let mut apps2 = BTreeSet::new();
        apps2.insert("ward".to_owned());
        let svc_many = SyncService::with_verifier_and_blobs(
            store_many,
            ServiceConfig::new(SECRET, apps2),
            DalekVerifier,
            blobs_many,
        );
        let over_count = block_on(svc_many.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/ffffffffffffffffffffffffffffffff".to_owned(),
            authorization: Some(auth),
            content_length: Some(1.to_string()),
            x_rightkit_sha256: Some(HEXLOWER.encode(&tiny_sha)),
            body: b"x".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(over_count.status, 413);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&over_count.body)?.pointer("/error/code"),
            Some(&serde_json::json!("quota_exceeded"))
        );
        Ok(())
    }

    #[test]
    fn strict_single_origin_cors_allowlisting_preflight_and_fail_closed_parsing(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        // 1. Bare origin parser rules.
        assert_eq!(
            parse_allowed_origin("https://vault.example.com").as_deref(),
            Some("https://vault.example.com")
        );
        assert_eq!(
            parse_allowed_origin("https://vault.example.com:8443").as_deref(),
            Some("https://vault.example.com:8443")
        );
        assert_eq!(
            parse_allowed_origin("http://localhost:5173").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(
            parse_allowed_origin("http://127.0.0.1:3000").as_deref(),
            Some("http://127.0.0.1:3000")
        );
        assert_eq!(
            parse_allowed_origin("http://[::1]:8080").as_deref(),
            Some("http://[::1]:8080")
        );
        for bad in [
            "",
            "*",
            "null",
            "http://vault.example.com",
            "https://vault.example.com/",
            "https://vault.example.com/path",
            "https://vault.example.com?q=1",
            "https://vault.example.com#frag",
            "https://user:pass@vault.example.com",
            "https://vault.example.com:443",
            "http://localhost:80",
            "https://VAULT.example.com",
        ] {
            assert_eq!(parse_allowed_origin(bad), None, "must reject {bad}");
        }

        // Single-owner fails closed on >1 origin or any invalid entry.
        assert!(parse_web_origins(
            Some("https://vault1.example.com,https://vault2.example.com"),
            true
        )
        .is_empty());
        assert!(parse_web_origins(Some("*"), true).is_empty());
        assert!(parse_web_origins(Some("http://vault.example.com"), true).is_empty());
        assert_eq!(
            parse_web_origins(Some("https://vault.example.com"), true).len(),
            1
        );

        // 2. End-to-end CORS headers across 2xx, 4xx, OPTIONS preflight, mismatch, same-origin, and /v1/.
        let cfg = ServiceConfig::from_env_lookup(|k| match k {
            "SYNC_JWT_SECRET" => Some(SECRET.to_owned()),
            "ALLOWED_APPS" => Some("ward".to_owned()),
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            "WEB_ORIGINS" => Some("https://vault.example.com".to_owned()),
            _ => None,
        })?;
        let svc = SyncService::new(MemorySyncStore::new(), cfg);
        let header = |resp: &HttpResponse, name: &str| -> Option<String> {
            resp.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
        };

        // Matching origin on GET /v2/sync/health -> ACAO + Vary, no ACAC.
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            origin: "https://api.example.com".to_owned(),
            origin_header: Some("https://vault.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        assert_eq!(
            header(&ok, "access-control-allow-origin").as_deref(),
            Some("https://vault.example.com")
        );
        assert_eq!(header(&ok, "vary").as_deref(), Some("Origin"));
        assert_eq!(header(&ok, "access-control-allow-credentials"), None);

        // Matching origin on 401 error response STILL gets ACAO + Vary.
        let err = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            origin: "https://api.example.com".to_owned(),
            origin_header: Some("https://vault.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(err.status, 401);
        assert_eq!(
            header(&err, "access-control-allow-origin").as_deref(),
            Some("https://vault.example.com")
        );
        assert_eq!(header(&err, "vary").as_deref(), Some("Origin"));

        // OPTIONS preflight from allowlisted origin -> 204 BEFORE auth.
        let pre = block_on(svc.handle_request(HttpRequest {
            method: "OPTIONS".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            origin: "https://api.example.com".to_owned(),
            origin_header: Some("https://vault.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(pre.status, 204);
        assert!(pre.body.is_empty());
        assert_eq!(
            header(&pre, "access-control-allow-origin").as_deref(),
            Some("https://vault.example.com")
        );
        assert_eq!(
            header(&pre, "access-control-allow-methods").as_deref(),
            Some("GET, POST, DELETE")
        );
        assert_eq!(
            header(&pre, "access-control-allow-headers").as_deref(),
            Some("authorization, content-type, x-rightkit-sha256")
        );
        assert_eq!(
            header(&pre, "access-control-max-age").as_deref(),
            Some("600")
        );

        // Non-matching origin -> NO ACAO, STILL Vary: Origin; OPTIONS does NOT return 204.
        let evil = block_on(svc.handle_request(HttpRequest {
            method: "OPTIONS".to_owned(),
            path: "/v2/sync/health".to_owned(),
            origin: "https://api.example.com".to_owned(),
            origin_header: Some("https://evil.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(evil.status, 405);
        assert_eq!(header(&evil, "access-control-allow-origin"), None);
        assert_eq!(header(&evil, "vary").as_deref(), Some("Origin"));

        // Same origin as API -> NO ACAO, STILL Vary: Origin.
        let same = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/health".to_owned(),
            origin: "https://vault.example.com".to_owned(),
            origin_header: Some("https://vault.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(same.status, 200);
        assert_eq!(header(&same, "access-control-allow-origin"), None);
        assert_eq!(header(&same, "vary").as_deref(), Some("Origin"));

        // Non-/v2/ path gets NO CORS headers and NO Vary.
        let v1 = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            origin: "https://api.example.com".to_owned(),
            origin_header: Some("https://vault.example.com".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(v1.status, 401);
        assert_eq!(header(&v1, "access-control-allow-origin"), None);
        assert_eq!(header(&v1, "vary"), None);
        Ok(())
    }

    #[test]
    fn account_erase_removes_all_state_and_blobs_revokes_tokens_and_keeps_owner_claim_locked(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_test_jwt;
        use crate::blobs::MemoryBlobStore;

        const CLAIM_SECRET: &str = "slice3-erase-claim-secret-0123456789abcdef";
        let store = MemorySyncStore::new();
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        cfg.recovery_app = "ward".to_owned();
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        let svc =
            SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d3 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);

        // 1. Claim single-owner deployment.
        let claim = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            client_ip: Some("198.51.100.90".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim.status, 201);
        let d1_tok = serde_json::from_slice::<serde_json::Value>(&claim.body)?
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token")?
            .to_owned();
        let d1_auth = format!("Bearer {d1_tok}");

        // Enrol & revoke d2, push 1 op, open 1 pair slot, upload 1 sealed file.
        let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        svc.store().seed_roster_entry(&scope, enr_d2)?;
        svc.store().seed_roster_entry(&scope, rev_d2)?;
        let op1 = make_op(&d1, "alice", 1, "i1", b"ct-erase")?;
        let push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1,
            }],
            NOW_MS + 100,
        ))?;
        assert_eq!(push.head_seq, 1);

        let file_body = b"sealed-blob-before-erase".to_vec();
        let file_sha = HEXLOWER.encode(Sha256::digest(&file_body).as_slice());
        let up = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/00000000000000000000000000000001".to_owned(),
            authorization: Some(d1_auth.clone()),
            content_length: Some(file_body.len().to_string()),
            x_rightkit_sha256: Some(file_sha),
            body: file_body,
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(up.status, 200);

        let pair_open = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/pair/0123456789abcdef0123456789abcdef".to_owned(),
            authorization: Some(d1_auth.clone()),
            client_ip: Some("198.51.100.90".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "secretHash": HEXLOWER.encode(&[0x11u8; 32]),
            }))?,
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(pair_open.status, 201);

        // 2. Missing confirm header -> 400 confirmation_required.
        let no_confirm = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d1_auth.clone()),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(no_confirm.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&no_confirm.body)?.pointer("/error/code"),
            Some(&serde_json::json!("confirmation_required"))
        );

        // 3. Revoked device token cannot erase -> 401 device_revoked.
        let d2_auth = bearer("alice", "ward", Some(d2.id()))?;
        let rev_erase = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d2_auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(rev_erase.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&rev_erase.body)?.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );

        // 4. `act: "erase"` token is refused on non-erase routes with 403 erase_only.
        let erase_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "act": "erase",
                "iat": NOW_MS / 1000,
                "exp": NOW_MS / 1000 + 600,
            }),
        )?;
        let erase_auth = format!("Bearer {erase_jwt}");
        let non_erase = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(erase_auth.clone()),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(non_erase.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&non_erase.body)?.pointer("/error/code"),
            Some(&serde_json::json!("erase_only"))
        );

        // 5. Erase succeeds with active device token -> 200 { erased: { records: 0, zones: 0, blobs: 1, log_ops: 1 } }.
        let erased = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d1_auth.clone()),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(erased.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&erased.body)?,
            serde_json::json!({
                "erased": {
                    "records": 0,
                    "zones": 0,
                    "blobs": 1,
                    "log_ops": 1,
                }
            })
        );
        assert_eq!(svc.store().pending_pair_slot_count()?, 0);

        // 6. Old sync token is revoked (`401 token_revoked`).
        let after_log = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(d1_auth.clone()),
            now_ms: NOW_MS + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(after_log.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&after_log.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );

        // 7. Idempotent retry works with BOTH the original device token and an `act: "erase"` token.
        let retry1 = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d1_auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(retry1.status, 200);

        let retry2 = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(erase_auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 2_100,
            ..HttpRequest::default()
        }));
        assert_eq!(retry2.status, 200);

        // 8. CRITICAL POLICY: `POST /v2/owner/claim` stays LOCKED after erase -> 409 deployment_already_claimed!
        let new_root = RosterEntry::bootstrap("mallory", &d3);
        let hijack = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            client_ip: Some("198.51.100.91".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": new_root }))?,
            now_ms: NOW_MS + 3_000,
            ..HttpRequest::default()
        }));
        assert_eq!(hijack.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&hijack.body)?.pointer("/error/code"),
            Some(&serde_json::json!("deployment_already_claimed"))
        );
        Ok(())
    }

    #[test]
    fn scheduled_housekeeping_prunes_expired_rows_and_preserves_live_rows(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        let now = NOW_MS + 10 * 24 * 3_600_000;
        let old_hour = now - 2 * 3_600_000;
        let fresh_hour = now - 60_000;
        let old_erase = now - ERASE_MARKER_TTL_MS - 1_000;

        // Seed expired & live rows across all housekeeping tables.
        let _ = block_on(
            svc.store()
                .load_admission_snapshot(&scope, None, false, old_hour, 1),
        )?;
        let _ = block_on(
            svc.store()
                .load_admission_snapshot(&scope, None, false, fresh_hour, 1),
        )?;
        let caller = CallerGuard {
            erase_cutoff_ms: old_hour,
            device: Some(d1.id()),
        };
        let _ = block_on(svc.store().open_pair_slot(
            &scope,
            caller,
            "00000000000000000000000000000001",
            &[1u8; 32],
            old_hour,
            now - 1_000,
        ))?;
        let _ = block_on(svc.store().open_pair_slot(
            &scope,
            caller,
            "00000000000000000000000000000002",
            &[2u8; 32],
            fresh_hour,
            now + 60_000,
        ))?;
        let erase_gen = block_on(svc.store().mark_account_erased(&scope, old_erase))?;
        block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;
        block_on(svc.store().store_device_challenge(
            &scope,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            d1.id(),
            old_hour,
            now - 1_000,
        ))?;
        block_on(svc.store().store_device_challenge(
            &scope,
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            d1.id(),
            fresh_hour,
            now + 60_000,
        ))?;
        let _ = block_on(svc.store().bump_throttle("ip_device", "k1", old_hour))?;
        let _ = block_on(svc.store().bump_throttle("ip_device", "k2", fresh_hour))?;
        let _ = block_on(
            svc.store()
                .record_recovery_failure(&scope, now - 2 * 86_400_000),
        )?;

        let report = block_on(svc.prune_housekeeping(now))?;
        assert_eq!(report.rate_windows, 1);
        assert_eq!(report.erase_markers, 1);
        assert_eq!(report.pair_slots, 1);
        assert_eq!(report.recovery_tokens, 1);
        assert_eq!(report.throttle_rows, 2);

        // Live rows survive.
        assert_eq!(svc.store().pending_pair_slot_count()?, 1);
        assert_eq!(svc.store().pending_device_challenge_count()?, 1);
        assert_eq!(block_on(svc.store().load_erased_at(&scope))?, None);
        Ok(())
    }

    #[test]
    fn files_cross_account_isolation_and_bad_file_cut_short_and_wrong_hash(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::MemoryBlobStore;

        let store = MemorySyncStore::new();
        let alice_scope = Scope::for_authenticated_principal("ward", "alice")?;
        let bob_scope = Scope::for_authenticated_principal("ward", "bob")?;
        let da = DeviceKeys::generate()?;
        let db = DeviceKeys::generate()?;
        store.seed_roster_entry(&alice_scope, RosterEntry::bootstrap("alice", &da))?;
        store.seed_roster_entry(&bob_scope, RosterEntry::bootstrap("bob", &db))?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::with_verifier_and_blobs(
            store,
            ServiceConfig::new(SECRET, apps),
            DalekVerifier,
            MemoryBlobStore::new(),
        );
        let auth_a = bearer("alice", "ward", Some(da.id()))?;
        let auth_b = bearer("bob", "ward", Some(db.id()))?;
        let shared_id = "0123456789abcdef0123456789abcdef";

        // Alice uploads her sealed file.
        let body_a = b"alice-private-sealed-attachment".to_vec();
        let sha_a = HEXLOWER.encode(Sha256::digest(&body_a).as_slice());
        let up_a = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{shared_id}"),
            authorization: Some(auth_a.clone()),
            content_length: Some(body_a.len().to_string()),
            x_rightkit_sha256: Some(sha_a),
            body: body_a.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(up_a.status, 200);

        // Bob cannot read Alice's file under the identical file_id.
        let bob_get = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{shared_id}"),
            authorization: Some(auth_b.clone()),
            now_ms: NOW_MS + 10,
            ..HttpRequest::default()
        }));
        assert_eq!(bob_get.status, 404);

        // Bob uploads his own bytes under the identical file_id (isolated namespace, never overwrites Alice).
        let body_b = b"bob-independent-blob".to_vec();
        let sha_b = HEXLOWER.encode(Sha256::digest(&body_b).as_slice());
        let up_b = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{shared_id}"),
            authorization: Some(auth_b.clone()),
            content_length: Some(body_b.len().to_string()),
            x_rightkit_sha256: Some(sha_b),
            body: body_b,
            now_ms: NOW_MS + 20,
            ..HttpRequest::default()
        }));
        assert_eq!(up_b.status, 200);

        // Bob deletes the shared_id -> Alice's file is completely unaffected.
        let del_b = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/delete".to_owned(),
            authorization: Some(auth_b),
            body: serde_json::to_vec(&serde_json::json!({ "ids": [shared_id] }))?,
            now_ms: NOW_MS + 30,
            ..HttpRequest::default()
        }));
        assert_eq!(del_b.status, 200);
        let alice_get = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{shared_id}"),
            authorization: Some(auth_a.clone()),
            now_ms: NOW_MS + 40,
            ..HttpRequest::default()
        }));
        assert_eq!(alice_get.status, 200);
        assert_eq!(alice_get.body, body_a);

        // Cut-short body (declared length 20, only 10 bytes delivered) -> 400 bad_file, nothing stored.
        let cut_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let short_body = b"ten-bytes!".to_vec();
        let short_sha = HEXLOWER.encode(Sha256::digest(&short_body).as_slice());
        let cut_resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{cut_id}"),
            authorization: Some(auth_a.clone()),
            content_length: Some("20".to_owned()),
            x_rightkit_sha256: Some(short_sha),
            body: short_body.clone(),
            now_ms: NOW_MS + 50,
            ..HttpRequest::default()
        }));
        assert_eq!(cut_resp.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&cut_resp.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_file"))
        );
        assert_eq!(
            block_on(svc.blobs().head(&format!("ward/alice/v2-files/{cut_id}")))?,
            None
        );

        // Wrong-hash body -> 400 bad_file, nothing stored.
        let bad_hash_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let bad_hash_resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{bad_hash_id}"),
            authorization: Some(auth_a),
            content_length: Some(short_body.len().to_string()),
            x_rightkit_sha256: Some(HEXLOWER.encode([0x33u8; 32].as_slice())),
            body: short_body,
            now_ms: NOW_MS + 60,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_hash_resp.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bad_hash_resp.body)?
                .pointer("/error/code"),
            Some(&serde_json::json!("bad_file"))
        );
        assert_eq!(
            block_on(
                svc.blobs()
                    .head(&format!("ward/alice/v2-files/{bad_hash_id}"))
            )?,
            None
        );
        Ok(())
    }

    #[test]
    fn upload_racing_erase_deletes_blob_and_returns_token_revoked(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
        use std::sync::Arc;

        struct SharedMemoryStore(Arc<MemorySyncStore>);

        #[async_trait(?Send)]
        impl SyncStore for SharedMemoryStore {
            async fn load_roster(
                &self,
                scope: &Scope,
            ) -> Result<Option<rightkit_vault_sync::Roster>> {
                self.0.load_roster(scope).await
            }
            async fn load_admission_snapshot(
                &self,
                scope: &Scope,
                caller_device: Option<&DeviceId>,
                check_owner: bool,
                rate_window_start: i64,
                rate_cost: u64,
            ) -> Result<crate::store::AdmissionSnapshot> {
                self.0
                    .load_admission_snapshot(
                        scope,
                        caller_device,
                        check_owner,
                        rate_window_start,
                        rate_cost,
                    )
                    .await
            }
            async fn bump_throttle(
                &self,
                scope_name: &str,
                key: &str,
                window_start: i64,
            ) -> Result<u64> {
                self.0.bump_throttle(scope_name, key, window_start).await
            }
            async fn claim_owner(
                &self,
                scope: &Scope,
                entry: &RosterEntry,
                hash: &Hash,
                entry_json: &str,
                now_ms: i64,
            ) -> Result<ClaimOwnerResult> {
                self.0
                    .claim_owner(scope, entry, hash, entry_json, now_ms)
                    .await
            }
            async fn list_roster_page(
                &self,
                scope: &Scope,
                after: u64,
                limit: usize,
            ) -> Result<crate::store::RosterPage> {
                self.0.list_roster_page(scope, after, limit).await
            }
            async fn load_roster_append_snapshot(
                &self,
                scope: &Scope,
                entry: &RosterEntry,
            ) -> Result<crate::store::RosterAppendSnapshot> {
                self.0.load_roster_append_snapshot(scope, entry).await
            }
            async fn append_roster_entry(
                &self,
                scope: &Scope,
                guard: RosterWriteGuard<'_>,
                entry: &RosterEntry,
                hash: &Hash,
                entry_json: &str,
                now_ms: i64,
            ) -> Result<AppendRosterResult> {
                self.0
                    .append_roster_entry(scope, guard, entry, hash, entry_json, now_ms)
                    .await
            }
            async fn store_device_challenge(
                &self,
                scope: &Scope,
                challenge_hex: &str,
                device: &DeviceId,
                created_at: i64,
                expires_at: i64,
            ) -> Result<()> {
                self.0
                    .store_device_challenge(scope, challenge_hex, device, created_at, expires_at)
                    .await
            }
            async fn consume_device_challenge(
                &self,
                scope: &Scope,
                challenge_hex: &str,
                device: &DeviceId,
                now_ms: i64,
                check_owner: bool,
            ) -> Result<crate::store::DeviceSessionLookup> {
                self.0
                    .consume_device_challenge(scope, challenge_hex, device, now_ms, check_owner)
                    .await
            }
            async fn load_log_snapshot(
                &self,
                scope: &Scope,
                candidate_op_ids: &[String],
            ) -> Result<LogSnapshot> {
                self.0.load_log_snapshot(scope, candidate_op_ids).await
            }
            async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
                self.0.load_log_head(scope).await
            }
            async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
                self.0.load_floors(scope).await
            }
            async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
                self.0.load_link_at(scope, seq).await
            }
            async fn find_op_by_id(
                &self,
                scope: &Scope,
                op_id: &str,
            ) -> Result<Option<(u64, Hash)>> {
                self.0.find_op_by_id(scope, op_id).await
            }
            async fn append_log_row(
                &self,
                scope: &Scope,
                row: &NewLogRow,
            ) -> Result<AppendRowResult> {
                self.0.append_log_row(scope, row).await
            }
            async fn read_log_page(
                &self,
                scope: &Scope,
                after: u64,
                limit: usize,
            ) -> Result<Vec<crate::store::StoredLogRow>> {
                self.0.read_log_page(scope, after, limit).await
            }
            async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
                self.0.load_erased_at(scope).await
            }
            async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
                self.0.has_any_device(scope).await
            }
            async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
                self.0.load_deployment_owner().await
            }
            async fn load_checkpoint_prefetch(
                &self,
                scope: &Scope,
                cp: &SignedCheckpoint,
            ) -> Result<crate::store::CheckpointPrefetch> {
                self.0.load_checkpoint_prefetch(scope, cp).await
            }
            async fn put_checkpoint(
                &self,
                scope: &Scope,
                cp: &SignedCheckpoint,
                body_json: &str,
                erase_cutoff_ms: i64,
                now_ms: i64,
            ) -> Result<PutCheckpointResult> {
                self.0
                    .put_checkpoint(scope, cp, body_json, erase_cutoff_ms, now_ms)
                    .await
            }
            async fn list_checkpoints(
                &self,
                scope: &Scope,
            ) -> Result<Vec<crate::store::StoredCheckpointRow>> {
                self.0.list_checkpoints(scope).await
            }
            async fn open_pair_slot(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                slot: &str,
                secret_hash: &Hash,
                now_ms: i64,
                expires_at: i64,
            ) -> Result<OpenPairSlotResult> {
                self.0
                    .open_pair_slot(scope, caller, slot, secret_hash, now_ms, expires_at)
                    .await
            }
            async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
                self.0.get_pair_slot(slot).await
            }
            async fn post_pair_message(
                &self,
                input: PostPairMessageInput<'_>,
            ) -> Result<PostPairMessageResult> {
                self.0.post_pair_message(input).await
            }
            async fn get_pair_slot_and_messages(
                &self,
                slot: &str,
                after: u64,
                limit: u64,
            ) -> Result<(Option<PairSlotRow>, Vec<crate::store::PairMessageRow>)> {
                self.0.get_pair_slot_and_messages(slot, after, limit).await
            }
            async fn shorten_pair_slot_expiry(
                &self,
                slot: &str,
                new_expires_at: i64,
            ) -> Result<()> {
                self.0.shorten_pair_slot_expiry(slot, new_expires_at).await
            }
            async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
                self.0.delete_pair_slot(slot).await
            }
            async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
                self.0.record_recovery_failure(scope, now_ms).await
            }
            async fn store_recovery_challenge(
                &self,
                scope: &Scope,
                kind: &str,
                challenge_hex: &str,
                lookup: &str,
                created_at: i64,
                expires_at: i64,
            ) -> Result<Option<String>> {
                self.0
                    .store_recovery_challenge(
                        scope,
                        kind,
                        challenge_hex,
                        lookup,
                        created_at,
                        expires_at,
                    )
                    .await
            }
            async fn consume_recovery_challenge(
                &self,
                scope: &Scope,
                kind: &str,
                challenge_hex: &str,
                lookup: &str,
                now_ms: i64,
            ) -> Result<Option<crate::store::RecoveryChallengeConsumed>> {
                self.0
                    .consume_recovery_challenge(scope, kind, challenge_hex, lookup, now_ms)
                    .await
            }
            async fn update_recovery_webauthn(
                &self,
                scope: &Scope,
                webauthn_json: &str,
            ) -> Result<()> {
                self.0.update_recovery_webauthn(scope, webauthn_json).await
            }
            async fn store_recovery_session(
                &self,
                scope: &Scope,
                token_hash_hex: &str,
                generation: u64,
                now_ms: i64,
                expires_at: i64,
            ) -> Result<bool> {
                self.0
                    .store_recovery_session(scope, token_hash_hex, generation, now_ms, expires_at)
                    .await
            }
            async fn lookup_recovery_session(
                &self,
                app: &str,
                token_hash_hex: &str,
                now_ms: i64,
            ) -> Result<Option<crate::store::RecoverySessionRow>> {
                self.0
                    .lookup_recovery_session(app, token_hash_hex, now_ms)
                    .await
            }
            async fn load_recovery_bundle(
                &self,
                scope: &Scope,
            ) -> Result<crate::store::RecoveryBundleData> {
                self.0.load_recovery_bundle(scope).await
            }
            async fn load_recovery_row(
                &self,
                scope: &Scope,
            ) -> Result<Option<crate::store::RecoveryRow>> {
                self.0.load_recovery_row(scope).await
            }
            async fn claim_recovery_enroll(
                &self,
                scope: &Scope,
                generation: u64,
                now_ms: i64,
            ) -> Result<bool> {
                self.0
                    .claim_recovery_enroll(scope, generation, now_ms)
                    .await
            }
            async fn release_recovery_enroll(
                &self,
                scope: &Scope,
                generation: u64,
                claimed_at: i64,
            ) -> Result<()> {
                self.0
                    .release_recovery_enroll(scope, generation, claimed_at)
                    .await
            }
            async fn complete_recovery_enroll(
                &self,
                scope: &Scope,
                input: CompleteRecoveryEnrollInput<'_>,
            ) -> Result<u64> {
                self.0.complete_recovery_enroll(scope, input).await
            }
            async fn register_recovery(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                input: RegisterRecoveryInput<'_>,
            ) -> Result<RegisterRecoveryResult> {
                self.0.register_recovery(scope, caller, input).await
            }
            async fn load_erase_state(&self, scope: &Scope) -> Result<crate::store::EraseState> {
                self.0.load_erase_state(scope).await
            }
            async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
                self.0.mark_account_erased(scope, now_ms).await
            }
            async fn delete_account_rows(
                &self,
                scope: &Scope,
            ) -> Result<crate::store::EraseDbCounts> {
                self.0.delete_account_rows(scope).await
            }
            async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
                self.0.clear_erase_pending(scope, erase_gen).await
            }
            async fn prune_housekeeping(
                &self,
                now_ms: i64,
                erase_marker_ttl_ms: i64,
            ) -> Result<PruneReport> {
                self.0.prune_housekeeping(now_ms, erase_marker_ttl_ms).await
            }
            async fn charge_rate_limit(
                &self,
                scope: &Scope,
                window_start: i64,
                cost: u64,
            ) -> Result<u64> {
                self.0.charge_rate_limit(scope, window_start, cost).await
            }
            async fn prepare_zone(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                zone: &str,
                max_zones: u64,
                now_ms: i64,
            ) -> Result<PrepareZoneResult> {
                self.0
                    .prepare_zone(scope, caller, zone, max_zones, now_ms)
                    .await
            }
            async fn fetch_zone_changes(
                &self,
                scope: &Scope,
                zone: &str,
                since: u64,
                limit: usize,
            ) -> Result<Option<(crate::store::ZoneInfo, Vec<StoredV1Record>)>> {
                self.0.fetch_zone_changes(scope, zone, since, limit).await
            }
            async fn fetch_zone_record(
                &self,
                scope: &Scope,
                zone: &str,
                name: &str,
            ) -> Result<Option<(crate::store::ZoneInfo, Option<StoredV1Record>)>> {
                self.0.fetch_zone_record(scope, zone, name).await
            }
            async fn load_zone_save_prefetch(
                &self,
                scope: &Scope,
                zone: &str,
                names: &[String],
            ) -> Result<crate::store::ZoneSavePrefetch> {
                self.0.load_zone_save_prefetch(scope, zone, names).await
            }
            async fn commit_zone_writes(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                zone: &str,
                writes: &[PendingZoneWrite],
                now_ms: i64,
            ) -> Result<ZoneCommitResult> {
                self.0
                    .commit_zone_writes(scope, caller, zone, writes, now_ms)
                    .await
            }
            async fn load_zone_records_by_names(
                &self,
                scope: &Scope,
                zone: &str,
                names: &[String],
            ) -> Result<BTreeMap<String, StoredV1Record>> {
                self.0.load_zone_records_by_names(scope, zone, names).await
            }
            async fn select_compactable_tombstones(
                &self,
                cutoff_ms: i64,
                limit: usize,
            ) -> Result<Vec<crate::store::TombstoneCandidate>> {
                self.0.select_compactable_tombstones(cutoff_ms, limit).await
            }
            async fn apply_tombstone_compaction(
                &self,
                candidates: &[crate::store::TombstoneCandidate],
                now_ms: i64,
            ) -> Result<crate::store::CompactBatchResult> {
                self.0.apply_tombstone_compaction(candidates, now_ms).await
            }
        }

        /// Simulates an erase completing right during `put_if_absent` (after admission passed).
        struct EraseDuringPutBlobs {
            inner: MemoryBlobStore,
            store: Arc<MemorySyncStore>,
            scope: Scope,
            erase_at_ms: i64,
        }

        #[async_trait(?Send)]
        impl BlobStore for EraseDuringPutBlobs {
            type PutSource = Vec<u8>;
            async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
                self.inner.head(key).await
            }
            async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
                self.inner.get(key).await
            }
            async fn put_if_absent(
                &self,
                key: &str,
                source: Vec<u8>,
                declared_size: u64,
                sha256: &[u8; 32],
                now_ms: i64,
            ) -> Result<PutBlobResult> {
                let res = self
                    .inner
                    .put_if_absent(key, source, declared_size, sha256, now_ms)
                    .await?;
                // Erase races in immediately after the blob lands.
                let _ = self
                    .store
                    .mark_account_erased(&self.scope, self.erase_at_ms)
                    .await?;
                Ok(res)
            }
            async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
                self.inner.delete_keys(keys).await
            }
            async fn list_prefix(
                &self,
                prefix: &str,
                limit: usize,
                cursor: Option<&str>,
            ) -> Result<BlobListPage> {
                self.inner.list_prefix(prefix, limit, cursor).await
            }
        }

        let shared_store = Arc::new(MemorySyncStore::new());
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        shared_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

        let blobs = EraseDuringPutBlobs {
            inner: MemoryBlobStore::new(),
            store: Arc::clone(&shared_store),
            scope: scope.clone(),
            erase_at_ms: NOW_MS + 50,
        };
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::with_verifier_and_blobs(
            SharedMemoryStore(shared_store),
            ServiceConfig::new(SECRET, apps),
            DalekVerifier,
            blobs,
        );
        let auth = bearer("alice", "ward", Some(d1.id()))?;
        let payload = b"racing-upload-payload".to_vec();
        let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());

        let resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/0123456789abcdef0123456789abcdef".to_owned(),
            authorization: Some(auth),
            content_length: Some(payload.len().to_string()),
            x_rightkit_sha256: Some(sha_hex),
            body: payload,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(resp.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&resp.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );
        // The just-written blob MUST have been deleted so 0 orphan blobs remain.
        let left = block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?;
        assert!(left.objects.is_empty());
        Ok(())
    }

    #[test]
    fn parallel_uploads_racing_quota_and_max_files_never_exceed_cap(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
        use std::sync::{Arc, Barrier};

        /// Synchronizes two concurrent uploaders right AFTER both pre-put checks pass and both
        /// blobs have been written, forcing the post-put re-list race guard to trigger.
        struct BarrierBlobStore {
            inner: Arc<MemoryBlobStore>,
            before_put: Arc<Barrier>,
            after_put: Arc<Barrier>,
        }

        #[async_trait(?Send)]
        impl BlobStore for BarrierBlobStore {
            type PutSource = Vec<u8>;
            async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
                self.inner.head(key).await
            }
            async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
                self.inner.get(key).await
            }
            async fn put_if_absent(
                &self,
                key: &str,
                source: Vec<u8>,
                declared_size: u64,
                sha256: &[u8; 32],
                now_ms: i64,
            ) -> Result<PutBlobResult> {
                self.before_put.wait();
                let res = self
                    .inner
                    .put_if_absent(key, source, declared_size, sha256, now_ms)
                    .await?;
                self.after_put.wait();
                Ok(res)
            }
            async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
                self.inner.delete_keys(keys).await
            }
            async fn list_prefix(
                &self,
                prefix: &str,
                limit: usize,
                cursor: Option<&str>,
            ) -> Result<BlobListPage> {
                self.inner.list_prefix(prefix, limit, cursor).await
            }
        }

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. Byte-quota race: cap = 100 bytes; two 60-byte files individually fit, together = 120 > 100.
        let shared_blobs = Arc::new(MemoryBlobStore::new());
        let before_b = Arc::new(Barrier::new(2));
        let after_b = Arc::new(Barrier::new(2));
        let make_svc = |cap: u64,
                        blobs: Arc<MemoryBlobStore>,
                        b1: Arc<Barrier>,
                        b2: Arc<Barrier>|
         -> Result<_> {
            let store = MemorySyncStore::new();
            store.seed_roster_entry(&scope, root.clone())?;
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.file_cap_bytes = cap;
            Ok(SyncService::with_verifier_and_blobs(
                store,
                cfg,
                DalekVerifier,
                BarrierBlobStore {
                    inner: blobs,
                    before_put: b1,
                    after_put: b2,
                },
            ))
        };
        let svc1 = make_svc(
            100,
            Arc::clone(&shared_blobs),
            Arc::clone(&before_b),
            Arc::clone(&after_b),
        )?;
        let svc2 = make_svc(
            100,
            Arc::clone(&shared_blobs),
            Arc::clone(&before_b),
            Arc::clone(&after_b),
        )?;
        let body1 = vec![0x11u8; 60];
        let body2 = vec![0x22u8; 60];
        let sha1 = HEXLOWER.encode(Sha256::digest(&body1).as_slice());
        let sha2 = HEXLOWER.encode(Sha256::digest(&body2).as_slice());
        let (r1, r2) = std::thread::scope(|s| {
            let a1 = auth.clone();
            let t1 = s.spawn(move || {
                block_on(svc1.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/files/00000000000000000000000000000001".to_owned(),
                    authorization: Some(a1),
                    content_length: Some("60".to_owned()),
                    x_rightkit_sha256: Some(sha1),
                    body: body1,
                    now_ms: NOW_MS,
                    ..HttpRequest::default()
                }))
            });
            let a2 = auth.clone();
            let t2 = s.spawn(move || {
                block_on(svc2.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/files/00000000000000000000000000000002".to_owned(),
                    authorization: Some(a2),
                    content_length: Some("60".to_owned()),
                    x_rightkit_sha256: Some(sha2),
                    body: body2,
                    now_ms: NOW_MS,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });
        let resp1 = r1.map_err(|_| "quota thread 1 panicked")?;
        let resp2 = r2.map_err(|_| "quota thread 2 panicked")?;
        let mut statuses = [resp1.status, resp2.status];
        statuses.sort_unstable();
        assert_eq!(statuses, [200, 413]);
        assert_eq!(resp1.status, 200);
        assert_eq!(resp2.status, 413);
        let stored_page =
            block_on(shared_blobs.list_prefix("ward/alice/v2-files/", MAX_FILES, None))?;
        let stored_bytes = stored_page
            .objects
            .iter()
            .fold(0u64, |acc, o| acc.saturating_add(o.size));
        assert_eq!(stored_bytes, 60);

        // 2. MAX_FILES race: 999 files already stored; two 1-byte concurrent uploads push count to 1001 > 1000.
        let many_blobs = Arc::new(MemoryBlobStore::new());
        let tiny_sha: [u8; 32] = Sha256::digest(b"x").into();
        for i in 0..(MAX_FILES - 1) {
            let key = format!("ward/alice/v2-files/{i:032x}");
            let _ = block_on(many_blobs.put_if_absent(&key, b"x".to_vec(), 1, &tiny_sha, NOW_MS))?;
        }
        let before_m = Arc::new(Barrier::new(2));
        let after_m = Arc::new(Barrier::new(2));
        let m1 = make_svc(
            DEFAULT_FILE_STORAGE_CAP_BYTES,
            Arc::clone(&many_blobs),
            Arc::clone(&before_m),
            Arc::clone(&after_m),
        )?;
        let m2 = make_svc(
            DEFAULT_FILE_STORAGE_CAP_BYTES,
            Arc::clone(&many_blobs),
            Arc::clone(&before_m),
            Arc::clone(&after_m),
        )?;
        let tiny_hex = HEXLOWER.encode(tiny_sha.as_slice());
        let (mr1, mr2) = std::thread::scope(|s| {
            let a1 = auth.clone();
            let h1 = tiny_hex.clone();
            let t1 = s.spawn(move || {
                block_on(m1.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/files/fffffffffffffffffffffffffffffffe".to_owned(),
                    authorization: Some(a1),
                    content_length: Some("1".to_owned()),
                    x_rightkit_sha256: Some(h1),
                    body: b"x".to_vec(),
                    now_ms: NOW_MS,
                    ..HttpRequest::default()
                }))
            });
            let a2 = auth.clone();
            let h2 = tiny_hex;
            let t2 = s.spawn(move || {
                block_on(m2.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/files/ffffffffffffffffffffffffffffffff".to_owned(),
                    authorization: Some(a2),
                    content_length: Some("1".to_owned()),
                    x_rightkit_sha256: Some(h2),
                    body: b"x".to_vec(),
                    now_ms: NOW_MS,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });
        let mresp1 = mr1.map_err(|_| "max_files thread 1 panicked")?;
        let mresp2 = mr2.map_err(|_| "max_files thread 2 panicked")?;
        let mut mstatuses = [mresp1.status, mresp2.status];
        mstatuses.sort_unstable();
        assert_eq!(mstatuses, [200, 413]);
        assert_eq!(mresp1.status, 200);
        assert_eq!(mresp2.status, 413);
        let final_many =
            block_on(many_blobs.list_prefix("ward/alice/v2-files/", MAX_FILES + 5, None))?;
        assert_eq!(final_many.objects.len(), MAX_FILES);
        Ok(())
    }

    #[test]
    fn half_done_erase_blocks_new_tokens_until_retry_completes(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::MemoryBlobStore;

        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc =
            SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());
        let d1_auth = bearer("alice", "ward", Some(d1.id()))?;

        // Upload one blob before erase starts.
        let payload = b"leftover-blob".to_vec();
        let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
        let up = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/files/0123456789abcdef0123456789abcdef".to_owned(),
            authorization: Some(d1_auth.clone()),
            content_length: Some(payload.len().to_string()),
            x_rightkit_sha256: Some(sha_hex),
            body: payload,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(up.status, 200);

        // Simulate a half-done erase: step 1 marked erased + erase_pending, then worker crashed.
        let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 1_000))?;

        // Brand-new token issued AFTER erased_at is STILL blocked with 409 erase_in_progress!
        let fresh_iat = (NOW_MS + 5_000) / 1000;
        let fresh_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "dev": d1.id().as_str(),
                "iat": fresh_iat,
                "exp": fresh_iat + 3600,
            }),
        )?;
        let fresh_auth = format!("Bearer {fresh_jwt}");
        let blocked = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(fresh_auth),
            now_ms: NOW_MS + 5_500,
            ..HttpRequest::default()
        }));
        assert_eq!(blocked.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&blocked.body)?.pointer("/error/code"),
            Some(&serde_json::json!("erase_in_progress"))
        );

        // Retrying DELETE /v1/sync/account completes the remaining cleanup and clears erase_pending.
        let retry = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d1_auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 6_000,
            ..HttpRequest::default()
        }));
        assert_eq!(retry.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&retry.body)?.pointer("/erased/blobs"),
            Some(&serde_json::json!(1))
        );
        assert!(!block_on(svc.store().load_erase_state(&scope))?.erase_pending);
        assert!(block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?
            .objects
            .is_empty());

        // After completion, a fresh non-device token issued past the 60s skew window after retry_now succeeds.
        let post_iat = (NOW_MS + 6_000) / 1000 + crate::auth::CLOCK_SKEW_S + 2;
        let post_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": post_iat,
                "exp": post_iat + 3600,
            }),
        )?;
        let after = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {post_jwt}")),
            now_ms: post_iat * 1000 + 500,
            ..HttpRequest::default()
        }));
        assert_eq!(after.status, 200);
        Ok(())
    }

    #[test]
    fn pair_open_and_recovery_register_atomic_guards_refuse_erased_and_revoked_caller(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let rec_key = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let enr_d2 = make_enroll_entry("alice", 2, root.hash(), &d1, &d2);
        store.seed_roster_entry(&scope, root)?;
        store.seed_roster_entry(&scope, enr_d2.clone())?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc = SyncService::new(store, cfg);
        let d1_auth = bearer("alice", "ward", Some(d1.id()))?;
        let d2_auth = bearer("alice", "ward", Some(d2.id()))?;

        // 1. Admit BOTH routes for d2 while d2 is active, then revoke d2 before execute_route.
        let admitted_pair_rev = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/pair/0123456789abcdef0123456789abcdef",
            RouteHeaders {
                authorization: Some(&d2_auth),
                client_ip: Some("198.51.100.70"),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let admitted_rec_rev = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/recovery/register",
            RouteHeaders {
                authorization: Some(&d2_auth),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let rev_d2 = make_revoke_entry("alice", 3, enr_d2.hash(), &d1, &d2);
        svc.store().seed_roster_entry(&scope, rev_d2)?;

        let pair_body = serde_json::to_vec(&serde_json::json!({
            "secretHash": HEXLOWER.encode([0x44u8; 32].as_slice()),
        }))?;
        let rec_body = serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
            "meta": { "v": 1 },
            "generation": 1,
        }))?;
        let pair_rev_res = block_on(svc.execute_route(
            admitted_pair_rev,
            None,
            "https://api.example.com",
            &pair_body,
            NOW_MS + 10,
        ));
        assert!(matches!(
            pair_rev_res,
            Err(ServerError::Refused {
                status: 401,
                code: "device_revoked",
                ..
            })
        ));
        let rec_rev_res = block_on(svc.execute_route(
            admitted_rec_rev,
            None,
            "https://api.example.com",
            &rec_body,
            NOW_MS + 10,
        ));
        assert!(matches!(
            rec_rev_res,
            Err(ServerError::Refused {
                status: 401,
                code: "device_revoked",
                ..
            })
        ));
        assert_eq!(svc.store().pending_pair_slot_count()?, 0);
        assert_eq!(block_on(svc.store().load_recovery_row(&scope))?, None);

        // 2. Admit BOTH routes for active d1, then erase account before execute_route -> 401 token_revoked, 0 rows written.
        let admitted_pair_er = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/pair/abcdef0123456789abcdef0123456789",
            RouteHeaders {
                authorization: Some(&d1_auth),
                client_ip: Some("198.51.100.71"),
                ..RouteHeaders::default()
            },
            NOW_MS + 20,
        ))?;
        let admitted_rec_er = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/recovery/register",
            RouteHeaders {
                authorization: Some(&d1_auth),
                ..RouteHeaders::default()
            },
            NOW_MS + 20,
        ))?;
        let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 30))?;

        let pair_er_res = block_on(svc.execute_route(
            admitted_pair_er,
            None,
            "https://api.example.com",
            &pair_body,
            NOW_MS + 40,
        ));
        assert!(matches!(
            pair_er_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        let rec_er_res = block_on(svc.execute_route(
            admitted_rec_er,
            None,
            "https://api.example.com",
            &rec_body,
            NOW_MS + 40,
        ));
        assert!(matches!(
            rec_er_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert_eq!(svc.store().pending_pair_slot_count()?, 0);
        assert_eq!(block_on(svc.store().load_recovery_row(&scope))?, None);
        Ok(())
    }

    #[test]
    fn roster_bootstrap_and_account_writes_admitted_before_erase_refuse_atomically(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // 1. Bootstrap (`seq == 1`) with deviceless token admitted BEFORE erase, then erased -> 401 token_revoked, 0 roster/device rows!
        let deviceless_auth = bearer("alice", "ward", None)?;
        let admitted_boot = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/sync/roster",
            RouteHeaders {
                authorization: Some(&deviceless_auth),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 10))?;
        block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

        let boot_body = serde_json::to_vec(&serde_json::json!({ "entry": root }))?;
        let boot_res = block_on(svc.execute_route(
            admitted_boot,
            None,
            "https://api.example.com",
            &boot_body,
            NOW_MS + 20,
        ));
        assert!(matches!(
            boot_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert!(block_on(svc.store().load_roster(&scope))?.is_none());
        assert!(!block_on(svc.store().has_any_device(&scope))?);

        // 2. Push log, put checkpoint, and approver post pair message admitted before erase -> 401 token_revoked!
        let store2 = MemorySyncStore::new();
        let scope2 = Scope::for_authenticated_principal("ward", "bob")?;
        let db = DeviceKeys::generate()?;
        let root_b = RosterEntry::bootstrap("bob", &db);
        store2.seed_roster_entry(&scope2, root_b.clone())?;
        let svc2 = test_service(store2, DEFAULT_STORAGE_CAP_BYTES);
        let bob_auth = bearer("bob", "ward", Some(db.id()))?;

        // Open a pair slot while bob is active so we can admit an approver message before erase.
        let slot = "0123456789abcdef0123456789abcdef";
        let open_resp = block_on(svc2.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(bob_auth.clone()),
            client_ip: Some("198.51.100.80".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "secretHash": HEXLOWER.encode([0x55u8; 32].as_slice()),
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open_resp.status, 201);

        let admitted_push = block_on(svc2.admit_route_with_headers(
            "POST",
            "/v2/sync/log/push",
            RouteHeaders {
                authorization: Some(&bob_auth),
                ..RouteHeaders::default()
            },
            NOW_MS + 10,
        ))?;
        let admitted_cp = block_on(svc2.admit_route_with_headers(
            "POST",
            "/v2/sync/checkpoints",
            RouteHeaders {
                authorization: Some(&bob_auth),
                ..RouteHeaders::default()
            },
            NOW_MS + 10,
        ))?;
        let admitted_msg = block_on(svc2.admit_route_with_headers(
            "POST",
            &format!("/v2/pair/{slot}/messages"),
            RouteHeaders {
                authorization: Some(&bob_auth),
                client_ip: Some("198.51.100.80"),
                ..RouteHeaders::default()
            },
            NOW_MS + 10,
        ))?;

        let _ = block_on(svc2.store().mark_account_erased(&scope2, NOW_MS + 20))?;

        let op = make_op(&db, "bob", 1, "i1", b"hello")?;
        let push_body = serde_json::to_vec(&serde_json::json!({
            "ops": [PushItem { seq: 1, prev_link: ZERO_HASH, op }],
        }))?;
        let push_res = block_on(svc2.execute_route(
            admitted_push,
            None,
            "https://api.example.com",
            &push_body,
            NOW_MS + 30,
        ));
        assert!(matches!(
            push_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert_eq!(block_on(svc2.store().load_log_head(&scope2))?.seq, 0);

        let cp =
            make_signed_checkpoint(&db, "bob", 1, (0, ZERO_HASH), (1, root_b.hash()), ZERO_HASH);
        let cp_body = serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?;
        let cp_res = block_on(svc2.execute_route(
            admitted_cp,
            None,
            "https://api.example.com",
            &cp_body,
            NOW_MS + 30,
        ));
        assert!(matches!(
            cp_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));

        let msg_body = serde_json::to_vec(&serde_json::json!({
            "from": "approver",
            "kind": "offer",
            "body": "encrypted",
        }))?;
        let msg_res = block_on(svc2.execute_route(
            admitted_msg,
            None,
            "https://api.example.com",
            &msg_body,
            NOW_MS + 30,
        ));
        assert!(matches!(
            msg_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn rank_based_quota_preserves_acknowledged_file_on_abc_retry_sequence(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
        use std::sync::{Arc, Mutex};

        /// Controls exact interleaving:
        /// 1. Request A writes K (uploaded_ms = NOW_MS + 100), then pauses before post-put list.
        /// 2. Request C writes M (uploaded_ms = NOW_MS + 200), pushing total to 120 > 100.
        /// 3. Retry B calls POST /v2/files/K -> gets 200 { stored: true } (K is rank 1!).
        /// 4. Request A resumes -> K is rank 1 -> gets 200 { stored: true }, K is NOT deleted!
        /// 5. Request C runs post-put check -> M is rank 2 (120 > 100) -> M is deleted & 413!
        struct HookedQuotaBlobs {
            inner: Arc<MemoryBlobStore>,
            on_after_put: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        }

        #[async_trait(?Send)]
        impl BlobStore for HookedQuotaBlobs {
            type PutSource = Vec<u8>;
            async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
                self.inner.head(key).await
            }
            async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
                self.inner.get(key).await
            }
            async fn put_if_absent(
                &self,
                key: &str,
                source: Vec<u8>,
                declared_size: u64,
                sha256: &[u8; 32],
                now_ms: i64,
            ) -> Result<PutBlobResult> {
                let res = self
                    .inner
                    .put_if_absent(key, source, declared_size, sha256, now_ms)
                    .await?;
                let hook = self
                    .on_after_put
                    .lock()
                    .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?
                    .take();
                if let Some(f) = hook {
                    f();
                }
                Ok(res)
            }
            async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
                self.inner.delete_keys(keys).await
            }
            async fn list_prefix(
                &self,
                prefix: &str,
                limit: usize,
                cursor: Option<&str>,
            ) -> Result<BlobListPage> {
                self.inner.list_prefix(prefix, limit, cursor).await
            }
        }

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let auth = bearer("alice", "ward", Some(d1.id()))?;
        let shared_blobs = Arc::new(MemoryBlobStore::new());

        let key_k = "000000000000000000000000000000aa";
        let key_m = "000000000000000000000000000000bb";
        let body_k = vec![0xAAu8; 60];
        let body_m = vec![0xBBu8; 60];
        let sha_k_arr: [u8; 32] = Sha256::digest(&body_k).into();
        let sha_m_arr: [u8; 32] = Sha256::digest(&body_m).into();
        let sha_k_hex = HEXLOWER.encode(sha_k_arr.as_slice());
        let sha_m_hex = HEXLOWER.encode(sha_m_arr.as_slice());

        // Helper to build a service over shared_blobs with cap = 100.
        let make_plain_svc = |blobs: Arc<MemoryBlobStore>| -> Result<_> {
            let store = MemorySyncStore::new();
            store.seed_roster_entry(&scope, root.clone())?;
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.file_cap_bytes = 100;
            Ok(SyncService::with_verifier_and_blobs(
                store,
                cfg,
                DalekVerifier,
                HookedQuotaBlobs {
                    inner: blobs,
                    on_after_put: Mutex::new(None),
                },
            ))
        };

        let retry_b_status = Arc::new(Mutex::new(0u16));
        let retry_m_status = Arc::new(Mutex::new(0u16));
        let blobs_for_hook = Arc::clone(&shared_blobs);
        let auth_for_hook = auth.clone();
        let body_k_for_hook = body_k.clone();
        let sha_k_for_hook = sha_k_hex.clone();
        let body_m_for_hook = body_m.clone();
        let sha_m_for_hook = sha_m_hex.clone();
        let retry_b_out = Arc::clone(&retry_b_status);
        let retry_m_out = Arc::clone(&retry_m_status);
        let root_for_hook = root.clone();
        let scope_for_hook = scope.clone();

        let store_a = MemorySyncStore::new();
        store_a.seed_roster_entry(&scope, root.clone())?;
        let mut apps_a = BTreeSet::new();
        apps_a.insert("ward".to_owned());
        let mut cfg_a = ServiceConfig::new(SECRET, apps_a);
        cfg_a.file_cap_bytes = 100;
        let svc_a = SyncService::with_verifier_and_blobs(
            store_a,
            cfg_a,
            DalekVerifier,
            HookedQuotaBlobs {
                inner: Arc::clone(&shared_blobs),
                on_after_put: Mutex::new(Some(Box::new(move || {
                    // Step C: concurrent uploader lands M at NOW_MS + 200 (after K at NOW_MS + 100),
                    // pushing total to 120 > 100 BEFORE A runs its post-put check.
                    let full_m = format!("ward/alice/v2-files/{key_m}");
                    let _ = block_on(blobs_for_hook.put_if_absent(
                        &full_m,
                        body_m_for_hook.clone(),
                        60,
                        &sha_m_arr,
                        NOW_MS + 200,
                    ));

                    // Step B: retry of K arrives while BOTH K and M exist -> K is rank 1 -> 200!
                    let store_b = MemorySyncStore::new();
                    let _ = store_b.seed_roster_entry(&scope_for_hook, root_for_hook);
                    let mut apps_b = BTreeSet::new();
                    apps_b.insert("ward".to_owned());
                    let mut cfg_b = ServiceConfig::new(SECRET, apps_b);
                    cfg_b.file_cap_bytes = 100;
                    let svc_b = SyncService::with_verifier_and_blobs(
                        store_b,
                        cfg_b,
                        DalekVerifier,
                        HookedQuotaBlobs {
                            inner: Arc::clone(&blobs_for_hook),
                            on_after_put: Mutex::new(None),
                        },
                    );
                    let b_resp = block_on(svc_b.handle_request(HttpRequest {
                        method: "POST".to_owned(),
                        path: format!("/v2/files/{key_k}"),
                        authorization: Some(auth_for_hook.clone()),
                        content_length: Some("60".to_owned()),
                        x_rightkit_sha256: Some(sha_k_for_hook),
                        body: body_k_for_hook,
                        now_ms: NOW_MS + 250,
                        ..HttpRequest::default()
                    }));
                    if let Ok(mut slot) = retry_b_out.lock() {
                        *slot = b_resp.status;
                    }

                    // Meanwhile, retrying out-of-rank M MUST NOT acknowledge 200; it deletes M and returns 413!
                    let m_resp = block_on(svc_b.handle_request(HttpRequest {
                        method: "POST".to_owned(),
                        path: format!("/v2/files/{key_m}"),
                        authorization: Some(auth_for_hook),
                        content_length: Some("60".to_owned()),
                        x_rightkit_sha256: Some(sha_m_for_hook),
                        body: body_m_for_hook,
                        now_ms: NOW_MS + 260,
                        ..HttpRequest::default()
                    }));
                    if let Ok(mut slot) = retry_m_out.lock() {
                        *slot = m_resp.status;
                    }
                }))),
            },
        );

        // Request A runs and resumes after B & C.
        let resp_a = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{key_k}"),
            authorization: Some(auth.clone()),
            content_length: Some("60".to_owned()),
            x_rightkit_sha256: Some(sha_k_hex),
            body: body_k.clone(),
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(resp_a.status, 200);
        let b_code = *retry_b_status
            .lock()
            .map_err(|_| "retry_b_status lock poisoned")?;
        let m_code = *retry_m_status
            .lock()
            .map_err(|_| "retry_m_status lock poisoned")?;
        assert_eq!(b_code, 200);
        assert_eq!(m_code, 413);

        // Verify K is still readable (200) and M was deleted (404)!
        let svc_check = make_plain_svc(Arc::clone(&shared_blobs))?;
        let get_k = block_on(svc_check.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{key_k}"),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(get_k.status, 200);
        assert_eq!(get_k.body, body_k);
        let get_m = block_on(svc_check.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{key_m}"),
            authorization: Some(auth),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(get_m.status, 404);
        Ok(())
    }

    #[test]
    fn external_deviceless_token_enforces_clock_skew_margin_across_all_erase_guards(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::MemoryBlobStore;

        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = "ward".to_owned();
        let svc =
            SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, MemoryBlobStore::new());

        // Backend token minted with +45s clock skew (within CLOCK_SKEW_S = 60s), BEFORE erase at NOW_MS!
        let skewed_iat = NOW_S + 45;
        let skewed_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": skewed_iat,
                "exp": skewed_iat + 3600,
            }),
        )?;
        let skewed_auth = format!("Bearer {skewed_jwt}");

        // Admit routes BEFORE erase happens at NOW_MS (succeeds because iat <= NOW_S + 60).
        let payload = b"skewed-file-bytes".to_vec();
        let payload_len = payload.len().to_string();
        let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
        let admitted_file = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/files/0123456789abcdef0123456789abcdef",
            RouteHeaders {
                authorization: Some(&skewed_auth),
                content_length: Some(payload_len.as_str()),
                x_rightkit_sha256: Some(&sha_hex),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let admitted_pair = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/pair/0123456789abcdef0123456789abcdef",
            RouteHeaders {
                authorization: Some(&skewed_auth),
                client_ip: Some("198.51.100.81"),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let admitted_rec = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/recovery/register",
            RouteHeaders {
                authorization: Some(&skewed_auth),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;
        let admitted_roster = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/sync/roster",
            RouteHeaders {
                authorization: Some(&skewed_auth),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;

        // Account erase completes at NOW_MS (erased_at = NOW_MS < skewed_iat * 1000, but >= skewed_iat * 1000 - 60_000!).
        let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS))?;
        block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

        // 1. Admission guard refuses the skewed backend token -> 401 token_revoked.
        let adm_refused = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(skewed_auth),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(adm_refused.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&adm_refused.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );

        // 2. Post-put file guard refuses AND deletes the uploaded blob -> 401 token_revoked.
        let file_res = block_on(svc.execute_route(
            admitted_file,
            None,
            "https://api.example.com",
            &payload,
            NOW_MS + 1_000,
        ));
        assert!(matches!(
            file_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert!(block_on(svc.blobs().list_prefix("ward/alice/", 100, None))?
            .objects
            .is_empty());

        // 3. CallerGuard SQL writes (open_pair_slot, register_recovery, append_roster_entry) ALL refuse!
        let pair_body = serde_json::to_vec(&serde_json::json!({
            "secretHash": HEXLOWER.encode([0x11u8; 32].as_slice()),
        }))?;
        assert!(matches!(
            block_on(svc.execute_route(
                admitted_pair,
                None,
                "https://api.example.com",
                &pair_body,
                NOW_MS + 1_000,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));

        let rec_key = DeviceKeys::generate()?;
        let rec_body = serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
            "meta": { "v": 1 },
            "generation": 1,
        }))?;
        assert!(matches!(
            block_on(svc.execute_route(
                admitted_rec,
                None,
                "https://api.example.com",
                &rec_body,
                NOW_MS + 1_000,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));

        let d1 = DeviceKeys::generate()?;
        let root_body = serde_json::to_vec(&serde_json::json!({
            "entry": RosterEntry::bootstrap("alice", &d1),
        }))?;
        assert!(matches!(
            block_on(svc.execute_route(
                admitted_roster,
                None,
                "https://api.example.com",
                &root_body,
                NOW_MS + 1_000,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));

        // 4. Server-minted device token (device: Some) needs NO 60s skew margin: iat = NOW_S + 1 succeeds!
        svc.store()
            .seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let dev_jwt = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_S + 1)?;
        let dev_ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {dev_jwt}")),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(dev_ok.status, 200);
        Ok(())
    }

    #[test]
    fn concurrent_erases_generation_token_prevents_early_clear_of_pending_guard(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = MemorySyncStore::new();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let svc = test_service(store, DEFAULT_STORAGE_CAP_BYTES);

        // Erase 1 starts -> gen 1. Erase 2 starts concurrently -> gen 2.
        let gen1 = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 100))?;
        let gen2 = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 200))?;
        assert!(gen2 > gen1);

        // Erase 1 finishes first and attempts to clear with gen 1 -> MUST NOT clear Erase 2's guard!
        block_on(svc.store().clear_erase_pending(&scope, gen1))?;
        assert!(block_on(svc.store().load_erase_state(&scope))?.erase_pending);

        // A freshly minted device token issued after gen2 is STILL blocked with 409 erase_in_progress.
        let fresh_jwt = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_S + 5)?;
        let blocked = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {fresh_jwt}")),
            now_ms: NOW_MS + 5_500,
            ..HttpRequest::default()
        }));
        assert_eq!(blocked.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&blocked.body)?.pointer("/error/code"),
            Some(&serde_json::json!("erase_in_progress"))
        );

        // Erase 2 finishes and clears with gen 2 -> erase_pending is now cleared.
        block_on(svc.store().clear_erase_pending(&scope, gen2))?;
        assert!(!block_on(svc.store().load_erase_state(&scope))?.erase_pending);
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {fresh_jwt}")),
            now_ms: NOW_MS + 6_000,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        Ok(())
    }

    #[test]
    fn post_put_storage_error_keeps_blob_and_retry_answers_accurately(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::{BlobHead, BlobListPage, MemoryBlobStore};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        struct FailSecondListBlobs {
            inner: Arc<MemoryBlobStore>,
            fail_next_after_put: AtomicBool,
            did_put: AtomicBool,
        }

        #[async_trait(?Send)]
        impl BlobStore for FailSecondListBlobs {
            type PutSource = Vec<u8>;
            async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
                self.inner.head(key).await
            }
            async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
                self.inner.get(key).await
            }
            async fn put_if_absent(
                &self,
                key: &str,
                source: Vec<u8>,
                declared_size: u64,
                sha256: &[u8; 32],
                now_ms: i64,
            ) -> Result<PutBlobResult> {
                let res = self
                    .inner
                    .put_if_absent(key, source, declared_size, sha256, now_ms)
                    .await?;
                self.did_put.store(true, Ordering::SeqCst);
                Ok(res)
            }
            async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
                self.inner.delete_keys(keys).await
            }
            async fn list_prefix(
                &self,
                prefix: &str,
                limit: usize,
                cursor: Option<&str>,
            ) -> Result<BlobListPage> {
                if self.did_put.load(Ordering::SeqCst)
                    && self.fail_next_after_put.swap(false, Ordering::SeqCst)
                {
                    return Err(ServerError::Storage(
                        "transient post-put list error".to_owned(),
                    ));
                }
                self.inner.list_prefix(prefix, limit, cursor).await
            }
        }

        struct FailOnceEraseStateStore {
            inner: Arc<MemorySyncStore>,
            fail_erase_read: AtomicBool,
        }

        #[async_trait(?Send)]
        impl SyncStore for FailOnceEraseStateStore {
            async fn load_roster(
                &self,
                scope: &Scope,
            ) -> Result<Option<rightkit_vault_sync::Roster>> {
                self.inner.load_roster(scope).await
            }
            async fn load_admission_snapshot(
                &self,
                scope: &Scope,
                caller_device: Option<&DeviceId>,
                check_owner: bool,
                rate_window_start: i64,
                rate_cost: u64,
            ) -> Result<crate::store::AdmissionSnapshot> {
                self.inner
                    .load_admission_snapshot(
                        scope,
                        caller_device,
                        check_owner,
                        rate_window_start,
                        rate_cost,
                    )
                    .await
            }
            async fn bump_throttle(&self, s: &str, k: &str, w: i64) -> Result<u64> {
                self.inner.bump_throttle(s, k, w).await
            }
            async fn claim_owner(
                &self,
                scope: &Scope,
                entry: &RosterEntry,
                hash: &Hash,
                entry_json: &str,
                now_ms: i64,
            ) -> Result<ClaimOwnerResult> {
                self.inner
                    .claim_owner(scope, entry, hash, entry_json, now_ms)
                    .await
            }
            async fn list_roster_page(
                &self,
                scope: &Scope,
                after: u64,
                limit: usize,
            ) -> Result<crate::store::RosterPage> {
                self.inner.list_roster_page(scope, after, limit).await
            }
            async fn load_roster_append_snapshot(
                &self,
                scope: &Scope,
                entry: &RosterEntry,
            ) -> Result<crate::store::RosterAppendSnapshot> {
                self.inner.load_roster_append_snapshot(scope, entry).await
            }
            async fn append_roster_entry(
                &self,
                scope: &Scope,
                guard: RosterWriteGuard<'_>,
                entry: &RosterEntry,
                hash: &Hash,
                entry_json: &str,
                now_ms: i64,
            ) -> Result<AppendRosterResult> {
                self.inner
                    .append_roster_entry(scope, guard, entry, hash, entry_json, now_ms)
                    .await
            }
            async fn store_device_challenge(
                &self,
                scope: &Scope,
                challenge_hex: &str,
                device: &DeviceId,
                created_at: i64,
                expires_at: i64,
            ) -> Result<()> {
                self.inner
                    .store_device_challenge(scope, challenge_hex, device, created_at, expires_at)
                    .await
            }
            async fn consume_device_challenge(
                &self,
                scope: &Scope,
                challenge_hex: &str,
                device: &DeviceId,
                now_ms: i64,
                check_owner: bool,
            ) -> Result<crate::store::DeviceSessionLookup> {
                self.inner
                    .consume_device_challenge(scope, challenge_hex, device, now_ms, check_owner)
                    .await
            }
            async fn load_log_snapshot(
                &self,
                scope: &Scope,
                candidate_op_ids: &[String],
            ) -> Result<LogSnapshot> {
                self.inner.load_log_snapshot(scope, candidate_op_ids).await
            }
            async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
                self.inner.load_log_head(scope).await
            }
            async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
                self.inner.load_floors(scope).await
            }
            async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
                self.inner.load_link_at(scope, seq).await
            }
            async fn find_op_by_id(
                &self,
                scope: &Scope,
                op_id: &str,
            ) -> Result<Option<(u64, Hash)>> {
                self.inner.find_op_by_id(scope, op_id).await
            }
            async fn append_log_row(
                &self,
                scope: &Scope,
                row: &NewLogRow,
            ) -> Result<AppendRowResult> {
                self.inner.append_log_row(scope, row).await
            }
            async fn read_log_page(
                &self,
                scope: &Scope,
                after: u64,
                limit: usize,
            ) -> Result<Vec<crate::store::StoredLogRow>> {
                self.inner.read_log_page(scope, after, limit).await
            }
            async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
                self.inner.load_erased_at(scope).await
            }
            async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
                self.inner.has_any_device(scope).await
            }
            async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
                self.inner.load_deployment_owner().await
            }
            async fn load_checkpoint_prefetch(
                &self,
                scope: &Scope,
                cp: &SignedCheckpoint,
            ) -> Result<crate::store::CheckpointPrefetch> {
                self.inner.load_checkpoint_prefetch(scope, cp).await
            }
            async fn put_checkpoint(
                &self,
                scope: &Scope,
                cp: &SignedCheckpoint,
                body_json: &str,
                erase_cutoff_ms: i64,
                now_ms: i64,
            ) -> Result<PutCheckpointResult> {
                self.inner
                    .put_checkpoint(scope, cp, body_json, erase_cutoff_ms, now_ms)
                    .await
            }
            async fn list_checkpoints(
                &self,
                scope: &Scope,
            ) -> Result<Vec<crate::store::StoredCheckpointRow>> {
                self.inner.list_checkpoints(scope).await
            }
            async fn open_pair_slot(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                slot: &str,
                secret_hash: &Hash,
                now_ms: i64,
                expires_at: i64,
            ) -> Result<OpenPairSlotResult> {
                self.inner
                    .open_pair_slot(scope, caller, slot, secret_hash, now_ms, expires_at)
                    .await
            }
            async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
                self.inner.get_pair_slot(slot).await
            }
            async fn post_pair_message(
                &self,
                input: PostPairMessageInput<'_>,
            ) -> Result<PostPairMessageResult> {
                self.inner.post_pair_message(input).await
            }
            async fn get_pair_slot_and_messages(
                &self,
                slot: &str,
                after: u64,
                limit: u64,
            ) -> Result<(Option<PairSlotRow>, Vec<crate::store::PairMessageRow>)> {
                self.inner
                    .get_pair_slot_and_messages(slot, after, limit)
                    .await
            }
            async fn shorten_pair_slot_expiry(
                &self,
                slot: &str,
                new_expires_at: i64,
            ) -> Result<()> {
                self.inner
                    .shorten_pair_slot_expiry(slot, new_expires_at)
                    .await
            }
            async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
                self.inner.delete_pair_slot(slot).await
            }
            async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
                self.inner.record_recovery_failure(scope, now_ms).await
            }
            async fn store_recovery_challenge(
                &self,
                scope: &Scope,
                kind: &str,
                challenge_hex: &str,
                lookup: &str,
                created_at: i64,
                expires_at: i64,
            ) -> Result<Option<String>> {
                self.inner
                    .store_recovery_challenge(
                        scope,
                        kind,
                        challenge_hex,
                        lookup,
                        created_at,
                        expires_at,
                    )
                    .await
            }
            async fn consume_recovery_challenge(
                &self,
                scope: &Scope,
                kind: &str,
                challenge_hex: &str,
                lookup: &str,
                now_ms: i64,
            ) -> Result<Option<crate::store::RecoveryChallengeConsumed>> {
                self.inner
                    .consume_recovery_challenge(scope, kind, challenge_hex, lookup, now_ms)
                    .await
            }
            async fn update_recovery_webauthn(
                &self,
                scope: &Scope,
                webauthn_json: &str,
            ) -> Result<()> {
                self.inner
                    .update_recovery_webauthn(scope, webauthn_json)
                    .await
            }
            async fn store_recovery_session(
                &self,
                scope: &Scope,
                token_hash_hex: &str,
                generation: u64,
                now_ms: i64,
                expires_at: i64,
            ) -> Result<bool> {
                self.inner
                    .store_recovery_session(scope, token_hash_hex, generation, now_ms, expires_at)
                    .await
            }
            async fn lookup_recovery_session(
                &self,
                app: &str,
                token_hash_hex: &str,
                now_ms: i64,
            ) -> Result<Option<crate::store::RecoverySessionRow>> {
                self.inner
                    .lookup_recovery_session(app, token_hash_hex, now_ms)
                    .await
            }
            async fn load_recovery_bundle(
                &self,
                scope: &Scope,
            ) -> Result<crate::store::RecoveryBundleData> {
                self.inner.load_recovery_bundle(scope).await
            }
            async fn load_recovery_row(
                &self,
                scope: &Scope,
            ) -> Result<Option<crate::store::RecoveryRow>> {
                self.inner.load_recovery_row(scope).await
            }
            async fn claim_recovery_enroll(
                &self,
                scope: &Scope,
                generation: u64,
                now_ms: i64,
            ) -> Result<bool> {
                self.inner
                    .claim_recovery_enroll(scope, generation, now_ms)
                    .await
            }
            async fn release_recovery_enroll(
                &self,
                scope: &Scope,
                generation: u64,
                claimed_at: i64,
            ) -> Result<()> {
                self.inner
                    .release_recovery_enroll(scope, generation, claimed_at)
                    .await
            }
            async fn complete_recovery_enroll(
                &self,
                scope: &Scope,
                input: CompleteRecoveryEnrollInput<'_>,
            ) -> Result<u64> {
                self.inner.complete_recovery_enroll(scope, input).await
            }
            async fn register_recovery(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                input: RegisterRecoveryInput<'_>,
            ) -> Result<RegisterRecoveryResult> {
                self.inner.register_recovery(scope, caller, input).await
            }
            async fn load_erase_state(&self, scope: &Scope) -> Result<crate::store::EraseState> {
                if self.fail_erase_read.swap(false, Ordering::SeqCst) {
                    return Err(ServerError::Storage(
                        "transient post-put erase-state error".to_owned(),
                    ));
                }
                self.inner.load_erase_state(scope).await
            }
            async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
                self.inner.mark_account_erased(scope, now_ms).await
            }
            async fn delete_account_rows(
                &self,
                scope: &Scope,
            ) -> Result<crate::store::EraseDbCounts> {
                self.inner.delete_account_rows(scope).await
            }
            async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
                self.inner.clear_erase_pending(scope, erase_gen).await
            }
            async fn prune_housekeeping(
                &self,
                now_ms: i64,
                erase_marker_ttl_ms: i64,
            ) -> Result<PruneReport> {
                self.inner
                    .prune_housekeeping(now_ms, erase_marker_ttl_ms)
                    .await
            }
            async fn charge_rate_limit(
                &self,
                scope: &Scope,
                window_start: i64,
                cost: u64,
            ) -> Result<u64> {
                self.inner
                    .charge_rate_limit(scope, window_start, cost)
                    .await
            }
            async fn prepare_zone(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                zone: &str,
                max_zones: u64,
                now_ms: i64,
            ) -> Result<PrepareZoneResult> {
                self.inner
                    .prepare_zone(scope, caller, zone, max_zones, now_ms)
                    .await
            }
            async fn fetch_zone_changes(
                &self,
                scope: &Scope,
                zone: &str,
                since: u64,
                limit: usize,
            ) -> Result<Option<(crate::store::ZoneInfo, Vec<StoredV1Record>)>> {
                self.inner
                    .fetch_zone_changes(scope, zone, since, limit)
                    .await
            }
            async fn fetch_zone_record(
                &self,
                scope: &Scope,
                zone: &str,
                name: &str,
            ) -> Result<Option<(crate::store::ZoneInfo, Option<StoredV1Record>)>> {
                self.inner.fetch_zone_record(scope, zone, name).await
            }
            async fn load_zone_save_prefetch(
                &self,
                scope: &Scope,
                zone: &str,
                names: &[String],
            ) -> Result<crate::store::ZoneSavePrefetch> {
                self.inner.load_zone_save_prefetch(scope, zone, names).await
            }
            async fn commit_zone_writes(
                &self,
                scope: &Scope,
                caller: CallerGuard<'_>,
                zone: &str,
                writes: &[PendingZoneWrite],
                now_ms: i64,
            ) -> Result<ZoneCommitResult> {
                self.inner
                    .commit_zone_writes(scope, caller, zone, writes, now_ms)
                    .await
            }
            async fn load_zone_records_by_names(
                &self,
                scope: &Scope,
                zone: &str,
                names: &[String],
            ) -> Result<BTreeMap<String, StoredV1Record>> {
                self.inner
                    .load_zone_records_by_names(scope, zone, names)
                    .await
            }
            async fn select_compactable_tombstones(
                &self,
                cutoff_ms: i64,
                limit: usize,
            ) -> Result<Vec<crate::store::TombstoneCandidate>> {
                self.inner
                    .select_compactable_tombstones(cutoff_ms, limit)
                    .await
            }
            async fn apply_tombstone_compaction(
                &self,
                candidates: &[crate::store::TombstoneCandidate],
                now_ms: i64,
            ) -> Result<crate::store::CompactBatchResult> {
                self.inner
                    .apply_tombstone_compaction(candidates, now_ms)
                    .await
            }
        }

        let shared_store = Arc::new(MemorySyncStore::new());
        let shared_blobs = Arc::new(MemoryBlobStore::new());
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        shared_store.seed_roster_entry(&scope, RosterEntry::bootstrap("alice", &d1))?;
        let auth = bearer("alice", "ward", Some(d1.id()))?;

        // 1. One-shot post-put `list_prefix` error -> 500 with blob kept -> retry returns 200 { stored: true }.
        let mut apps1 = BTreeSet::new();
        apps1.insert("ward".to_owned());
        let svc_list_err = SyncService::with_verifier_and_blobs(
            FailOnceEraseStateStore {
                inner: Arc::clone(&shared_store),
                fail_erase_read: AtomicBool::new(false),
            },
            ServiceConfig::new(SECRET, apps1),
            DalekVerifier,
            FailSecondListBlobs {
                inner: Arc::clone(&shared_blobs),
                fail_next_after_put: AtomicBool::new(true),
                did_put: AtomicBool::new(false),
            },
        );
        let id1 = "11111111111111111111111111111111";
        let body1 = b"keep-on-list-500".to_vec();
        let sha1 = HEXLOWER.encode(Sha256::digest(&body1).as_slice());
        let first1 = block_on(svc_list_err.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(sha1.clone()),
            body: body1.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(first1.status, 500);
        // Blob was NOT deleted on transient 500.
        assert!(block_on(shared_blobs.head(&format!("ward/alice/v2-files/{id1}")))?.is_some());
        // Retry succeeds with 200 { stored: true }.
        let retry1 = block_on(svc_list_err.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id1}"),
            authorization: Some(auth.clone()),
            content_length: Some(body1.len().to_string()),
            x_rightkit_sha256: Some(sha1),
            body: body1,
            now_ms: NOW_MS + 10,
            ..HttpRequest::default()
        }));
        assert_eq!(retry1.status, 200);

        // 2. One-shot post-put `load_erase_state` error -> 500 with blob kept -> erase happens -> retry returns 401 and deletes blob!
        let mut apps2 = BTreeSet::new();
        apps2.insert("ward".to_owned());
        let svc_erase_err = SyncService::with_verifier_and_blobs(
            FailOnceEraseStateStore {
                inner: Arc::clone(&shared_store),
                fail_erase_read: AtomicBool::new(true),
            },
            ServiceConfig::new(SECRET, apps2),
            DalekVerifier,
            FailSecondListBlobs {
                inner: Arc::clone(&shared_blobs),
                fail_next_after_put: AtomicBool::new(false),
                did_put: AtomicBool::new(false),
            },
        );
        let id2 = "22222222222222222222222222222222";
        let body2 = b"keep-on-erase-500".to_vec();
        let sha2 = HEXLOWER.encode(Sha256::digest(&body2).as_slice());
        let first2 = block_on(svc_erase_err.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{id2}"),
            authorization: Some(auth.clone()),
            content_length: Some(body2.len().to_string()),
            x_rightkit_sha256: Some(sha2.clone()),
            body: body2.clone(),
            now_ms: NOW_MS + 20,
            ..HttpRequest::default()
        }));
        assert_eq!(first2.status, 500);
        assert!(block_on(shared_blobs.head(&format!("ward/alice/v2-files/{id2}")))?.is_some());

        // Admit retry right before erase, then erase, then execute -> 401 token_revoked AND blob deleted!
        let body2_len = body2.len().to_string();
        let admitted_retry2 = block_on(svc_erase_err.admit_route_with_headers(
            "POST",
            &format!("/v2/files/{id2}"),
            RouteHeaders {
                authorization: Some(&auth),
                content_length: Some(body2_len.as_str()),
                x_rightkit_sha256: Some(&sha2),
                ..RouteHeaders::default()
            },
            NOW_MS + 30,
        ))?;
        let _ = block_on(shared_store.mark_account_erased(&scope, NOW_MS + 40))?;
        let retry2 = block_on(svc_erase_err.execute_route(
            admitted_retry2,
            None,
            "https://api.example.com",
            &body2,
            NOW_MS + 50,
        ));
        assert!(matches!(
            retry2,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert!(block_on(shared_blobs.head(&format!("ward/alice/v2-files/{id2}")))?.is_none());
        Ok(())
    }

    #[test]
    fn v1_health_returns_protocol_and_rejects_non_get(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let svc = test_service(MemorySyncStore::new(), DEFAULT_STORAGE_CAP_BYTES);
        let ok = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/health".to_owned(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ok.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&ok.body)?;
        assert_eq!(
            body,
            serde_json::json!({
                "ok": true,
                "protocol": "rightkit-sync-http/1",
                "max_save_records": 35,
            })
        );

        let bad_method = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/health".to_owned(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad_method.status, 405);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bad_method.body)?.pointer("/error/code"),
            Some(&serde_json::json!("method_not_allowed"))
        );
        Ok(())
    }

    #[test]
    fn max_push_ops_defaults_follow_deployment_mode_and_plan(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let single_free = ServiceConfig::from_env_lookup(|k| match k {
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            _ => None,
        })?;
        assert_eq!(single_free.effective_max_push_ops(), 35);

        let multi_free = ServiceConfig::from_env_lookup(|_| None)?;
        assert_eq!(multi_free.effective_max_push_ops(), 40);

        let single_paid = ServiceConfig::from_env_lookup(|k| match k {
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            "CF_PLAN" => Some("paid".to_owned()),
            _ => None,
        })?;
        assert_eq!(single_paid.effective_max_push_ops(), 100);

        let explicit = ServiceConfig::from_env_lookup(|k| match k {
            "DEPLOYMENT_MODE" => Some("single-owner".to_owned()),
            "MAX_SAVE_RECORDS" => Some("22".to_owned()),
            _ => None,
        })?;
        assert_eq!(explicit.effective_max_push_ops(), 22);

        let v1_cfg = ServiceConfig::from_env_lookup(|k| match k {
            "BLOB_SPILL_BYTES" => Some("1024".to_owned()),
            "TOMBSTONE_COMPACT_DAYS" => Some("30".to_owned()),
            "CF_PLAN" => Some("paid".to_owned()),
            _ => None,
        })?;
        assert_eq!(v1_cfg.blob_spill_bytes, 1024);
        assert_eq!(v1_cfg.tombstone_compact_days, 30);
        assert_eq!(v1_cfg.query_budget, PAID_QUERY_BUDGET);
        Ok(())
    }

    #[test]
    fn v1_zone_prepare_limit_and_isolation() -> core::result::Result<(), Box<dyn std::error::Error>>
    {
        let mut apps = BTreeSet::new();
        apps.insert("prana".to_owned());
        apps.insert("ward".to_owned());
        let svc = SyncService::new(MemorySyncStore::new(), ServiceConfig::new(SECRET, apps));
        let alice = bearer("alice", "prana", None)?;
        let bob = bearer("bob", "prana", None)?;
        let alice_ward = bearer("alice", "ward", None)?;

        // Bad zone name -> 400 bad_zone.
        let bad = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/bad%20zone".to_owned(),
            authorization: Some(alice.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bad.status, 400);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bad.body)?.pointer("/error/code"),
            Some(&serde_json::json!("bad_zone"))
        );

        // Idempotent prepare: created true then false.
        let first = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/notes".to_owned(),
            authorization: Some(alice.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(first.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&first.body)?,
            serde_json::json!({ "zone": "notes", "created": true })
        );
        let second = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/notes".to_owned(),
            authorization: Some(alice.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(second.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&second.body)?,
            serde_json::json!({ "zone": "notes", "created": false })
        );

        // Cross-account and cross-app isolation: bob and alice/ward do not see alice/prana's zone.
        let bob_changes = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/notes/changes".to_owned(),
            authorization: Some(bob),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bob_changes.status, 404);
        let ward_changes = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/notes/changes".to_owned(),
            authorization: Some(alice_ward),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ward_changes.status, 404);

        // Create remaining 15 zones (total 16), then 17th fails with 403 zone_limit.
        for i in 1..16u64 {
            let r = block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: format!("/v1/sync/zones/z-{i}"),
                authorization: Some(alice.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(r.status, 200);
        }
        let over = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/z-overflow".to_owned(),
            authorization: Some(alice),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(over.status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&over.body)?.pointer("/error/code"),
            Some(&serde_json::json!("zone_limit"))
        );
        Ok(())
    }

    #[test]
    fn v1_save_changes_get_record_conflicts_and_validation(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let mut apps = BTreeSet::new();
        apps.insert("prana".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.storage_cap_bytes = 64;
        let svc = SyncService::new(MemorySyncStore::new(), cfg);
        let auth = bearer("alice", "prana", None)?;

        // Before prepare -> 404 zone_missing.
        let missing = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(missing.status, 404);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&missing.body)?.pointer("/error/code"),
            Some(&serde_json::json!("zone_missing"))
        );

        let prep = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(prep.status, 200);

        // Save with mixed valid, duplicate name, bad base64, and quota_exceeded.
        let enc_a = BASE64.encode(b"hello-world");
        let enc_big = BASE64.encode(&[b'x'; 80]);
        let save1 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "if_server_unchanged",
                "records": [
                    { "name": "rec:1", "type": "Note", "updated_at": NOW_MS, "enc": enc_a },
                    { "name": "rec:1", "type": "Note", "updated_at": NOW_MS, "enc": enc_a },
                    { "name": "rec:bad", "type": "Note", "updated_at": NOW_MS, "enc": "!!!not-base64!!!" },
                    { "name": "rec:cap", "type": "Note", "updated_at": NOW_MS, "enc": enc_big }
                ]
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(save1.status, 200);
        let body1: serde_json::Value = serde_json::from_slice(&save1.body)?;
        let out1 = body1
            .get("outcomes")
            .and_then(serde_json::Value::as_array)
            .ok_or("missing outcomes")?;
        assert_eq!(out1.len(), 4);
        assert_eq!(
            out1.first().and_then(|v| v.get("status")),
            Some(&serde_json::json!("ok"))
        );
        assert_eq!(
            out1.first().and_then(|v| v.get("change_tag")),
            Some(&serde_json::json!("1"))
        );
        assert_eq!(
            out1.get(1).and_then(|v| v.get("code")),
            Some(&serde_json::json!("invalid_record"))
        );
        assert_eq!(
            out1.get(2).and_then(|v| v.get("code")),
            Some(&serde_json::json!("invalid_record"))
        );
        assert_eq!(
            out1.get(3).and_then(|v| v.get("code")),
            Some(&serde_json::json!("quota_exceeded"))
        );

        // Stale if_server_unchanged -> conflict returning server_record.
        let save_conflict = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "if_server_unchanged",
                "records": [
                    { "name": "rec:1", "type": "Note", "updated_at": NOW_MS + 1, "enc": BASE64.encode(b"conflict") }
                ]
            }))?,
            now_ms: NOW_MS + 1,
            ..HttpRequest::default()
        }));
        assert_eq!(save_conflict.status, 200);
        let conflict_body: serde_json::Value = serde_json::from_slice(&save_conflict.body)?;
        assert_eq!(
            conflict_body.pointer("/outcomes/0/status"),
            Some(&serde_json::json!("conflict"))
        );
        assert_eq!(
            conflict_body.pointer("/outcomes/0/server_record/change_tag"),
            Some(&serde_json::json!("1"))
        );
        assert_eq!(
            conflict_body.pointer("/outcomes/0/server_record/enc"),
            Some(&serde_json::json!(enc_a))
        );

        // Matching change_tag -> succeeds and increments version to "2".
        let enc_v2 = BASE64.encode(b"updated-v2");
        let save2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "if_server_unchanged",
                "records": [
                    { "name": "rec:1", "type": "Note", "change_tag": "1", "updated_at": NOW_MS + 2, "enc": enc_v2 },
                    { "name": "rec:2", "type": "Note", "updated_at": NOW_MS + 2, "enc": BASE64.encode(b"second") }
                ]
            }))?,
            now_ms: NOW_MS + 2,
            ..HttpRequest::default()
        }));
        assert_eq!(save2.status, 200);
        let body2: serde_json::Value = serde_json::from_slice(&save2.body)?;
        assert_eq!(
            body2.pointer("/outcomes/0/change_tag"),
            Some(&serde_json::json!("2"))
        );
        assert_eq!(
            body2.pointer("/outcomes/1/status"),
            Some(&serde_json::json!("ok"))
        );

        // GET single record (percent-encoded colon) and absent record.
        let got = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/records/rec%3A1".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 3,
            ..HttpRequest::default()
        }));
        assert_eq!(got.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&got.body)?.pointer("/record/enc"),
            Some(&serde_json::json!(enc_v2))
        );
        let absent = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/records/nope".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 3,
            ..HttpRequest::default()
        }));
        assert_eq!(absent.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&absent.body)?,
            serde_json::json!({ "record": null })
        );

        // Changes pagination (limit=1) + 410 token_expired on ahead / malformed cursor.
        let page1 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some("since=0&limit=1".to_owned()),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 4,
            ..HttpRequest::default()
        }));
        assert_eq!(page1.status, 200);
        let p1_json: serde_json::Value = serde_json::from_slice(&page1.body)?;
        assert_eq!(p1_json.get("more_coming"), Some(&serde_json::json!(true)));
        let tok1 = p1_json
            .get("new_token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing new_token")?
            .to_owned();

        let page2 = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some(format!("since={tok1}&limit=10")),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 4,
            ..HttpRequest::default()
        }));
        assert_eq!(page2.status, 200);
        let p2_json: serde_json::Value = serde_json::from_slice(&page2.body)?;
        assert_eq!(p2_json.get("more_coming"), Some(&serde_json::json!(false)));

        let expired_ahead = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some("since=9999".to_owned()),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 4,
            ..HttpRequest::default()
        }));
        assert_eq!(expired_ahead.status, 410);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&expired_ahead.body)?
                .pointer("/error/code"),
            Some(&serde_json::json!("token_expired"))
        );

        let expired_bad = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some("since=not-a-number".to_owned()),
            authorization: Some(auth),
            now_ms: NOW_MS + 4,
            ..HttpRequest::default()
        }));
        assert_eq!(expired_bad.status, 410);
        Ok(())
    }

    #[test]
    fn v1_save_rate_limit_charges_by_record_count(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let mut apps = BTreeSet::new();
        apps.insert("prana".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.rate_limit_per_minute = 5;
        let svc = SyncService::new(MemorySyncStore::new(), cfg);
        let auth = bearer("alice", "prana", None)?;

        // Prepare costs 1 (total 1/5).
        let prep = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(prep.status, 200);

        // Save 5 records costs 5 (total 6/5 -> 429 rate_limited).
        let enc = BASE64.encode(b"x");
        let records: Vec<serde_json::Value> = (0..5)
            .map(|i| {
                serde_json::json!({
                    "name": format!("r{i}"),
                    "type": "Note",
                    "updated_at": NOW_MS,
                    "enc": enc,
                })
            })
            .collect();
        let save = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "overwrite",
                "records": records,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(save.status, 429);
        assert!(save
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));
        Ok(())
    }

    #[test]
    fn v1_blob_spill_compaction_floor_and_erase_counts(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let mut apps = BTreeSet::new();
        apps.insert("prana".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps.clone());
        cfg.blob_spill_bytes = 32;
        cfg.tombstone_compact_days = 10;

        // Without blob store, large record returns per-record `blob_store_unavailable`.
        let svc_no_blobs = SyncService::new(MemorySyncStore::new(), cfg.clone());
        let auth = bearer("alice", "prana", None)?;
        assert_eq!(
            block_on(svc_no_blobs.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v1/sync/zones/main".to_owned(),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }))
            .status,
            200
        );
        let big_payload = vec![b'B'; 64];
        let no_blob_res = block_on(svc_no_blobs.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "overwrite",
                "records": [
                    { "name": "big", "type": "Blob", "updated_at": NOW_MS, "enc": BASE64.encode(&big_payload) }
                ]
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(no_blob_res.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&no_blob_res.body)?
                .pointer("/outcomes/0/code"),
            Some(&serde_json::json!("blob_store_unavailable"))
        );

        // With MemoryBlobStore: spill, fetch, overwrite cleans old blob, compact drops tombstone r2_key & raises floor.
        let svc = SyncService::with_verifier_and_blobs(
            MemorySyncStore::new(),
            cfg,
            DalekVerifier,
            MemoryBlobStore::new(),
        );
        assert_eq!(
            block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v1/sync/zones/main".to_owned(),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }))
            .status,
            200
        );
        let inline_tomb = BASE64.encode(b"tiny-tomb");
        let big_tomb = vec![b'T'; 80];
        let save = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "overwrite",
                "records": [
                    { "name": "live-big", "type": "Blob", "updated_at": NOW_MS, "enc": BASE64.encode(&big_payload) },
                    { "name": "tomb-inline", "type": "Note", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": inline_tomb },
                    { "name": "tomb-spilled", "type": "Blob", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": BASE64.encode(&big_tomb) }
                ]
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(save.status, 200);
        assert_eq!(
            block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
                .objects
                .len(),
            2
        );

        // Overwrite live-big with new bytes -> old spilled blob is cleaned up.
        let big_payload_v2 = vec![b'C'; 70];
        let save_v2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "overwrite",
                "records": [
                    { "name": "live-big", "type": "Blob", "updated_at": NOW_MS + 1, "enc": BASE64.encode(&big_payload_v2) }
                ]
            }))?,
            now_ms: NOW_MS + 1,
            ..HttpRequest::default()
        }));
        assert_eq!(save_v2.status, 200);
        assert_eq!(
            block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
                .objects
                .len(),
            2
        );

        // Run scheduled compaction 11 days later (> 10 day threshold).
        let later_ms = NOW_MS + 11 * DAY_MS;
        let sched = block_on(svc.run_scheduled(later_ms))?;
        assert_eq!(sched.compacted.compacted, 2);
        assert_eq!(sched.compacted.zones_raised, 1);
        assert_eq!(sched.compacted.blobs_deleted, 1);
        assert!(!sched.compacted.budget_exhausted);
        // Only live-big's blob remains.
        assert_eq!(
            block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
                .objects
                .len(),
            1
        );

        // Cursor below floor_seq (since=1 < seq 3) -> 410 token_expired; replay (since=0) succeeds!
        let stale = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some("since=1".to_owned()),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 2,
            ..HttpRequest::default()
        }));
        assert_eq!(stale.status, 410);

        let replay = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            query: Some("since=0".to_owned()),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 2,
            ..HttpRequest::default()
        }));
        assert_eq!(replay.status, 200);
        let replay_json: serde_json::Value = serde_json::from_slice(&replay.body)?;
        let recs = replay_json
            .get("records")
            .and_then(serde_json::Value::as_array)
            .ok_or("missing records")?;
        // Inline tombstone keeps its `enc`; spilled tombstone now has `enc: null`; live-big has v2 bytes.
        let tomb_inline_rec = recs
            .iter()
            .find(|r| r.get("name") == Some(&serde_json::json!("tomb-inline")))
            .ok_or("missing tomb-inline")?;
        assert_eq!(
            tomb_inline_rec.get("enc"),
            Some(&serde_json::json!(inline_tomb))
        );
        let tomb_spilled_rec = recs
            .iter()
            .find(|r| r.get("name") == Some(&serde_json::json!("tomb-spilled")))
            .ok_or("missing tomb-spilled")?;
        assert_eq!(tomb_spilled_rec.get("enc"), Some(&serde_json::Value::Null));
        let live_rec = recs
            .iter()
            .find(|r| r.get("name") == Some(&serde_json::json!("live-big")))
            .ok_or("missing live-big")?;
        assert_eq!(
            live_rec.get("enc"),
            Some(&serde_json::json!(BASE64.encode(&big_payload_v2)))
        );

        // DELETE /v1/sync/account reports exact v1 records/zones/blobs counts and leaves 0 blobs.
        let erase = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 3,
            ..HttpRequest::default()
        }));
        assert_eq!(erase.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&erase.body)?,
            serde_json::json!({
                "erased": {
                    "records": 3,
                    "zones": 1,
                    "blobs": 1,
                    "log_ops": 0,
                }
            })
        );
        assert!(
            block_on(svc.blobs().list_prefix("prana/alice/", 100, None))?
                .objects
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn v1_compaction_respects_query_budget() -> core::result::Result<(), Box<dyn std::error::Error>>
    {
        let mut apps = BTreeSet::new();
        apps.insert("prana".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.blob_spill_bytes = 16;
        cfg.tombstone_compact_days = 1;
        // 6 queries for prune + 4 left for compaction -> limit = (4 - 1) / 2 = 1 per round,
        // and each spilled tombstone consumes 1 (select) + 1 (floor) + 1 (update) = 3, leaving 1 -> stops!
        cfg.query_budget = 10;
        let svc = SyncService::with_verifier_and_blobs(
            MemorySyncStore::new(),
            cfg,
            DalekVerifier,
            MemoryBlobStore::new(),
        );
        let auth = bearer("alice", "prana", None)?;
        assert_eq!(
            block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v1/sync/zones/main".to_owned(),
                authorization: Some(auth.clone()),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }))
            .status,
            200
        );
        let big = BASE64.encode(&[b'Z'; 40]);
        assert_eq!(
            block_on(svc.handle_request(HttpRequest {
                method: "POST".to_owned(),
                path: "/v1/sync/zones/main/save".to_owned(),
                authorization: Some(auth),
                body: serde_json::to_vec(&serde_json::json!({
                    "policy": "overwrite",
                    "records": [
                        { "name": "t1", "type": "Blob", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": big },
                        { "name": "t2", "type": "Blob", "updated_at": NOW_MS, "deleted_at": NOW_MS, "enc": big }
                    ]
                }))?,
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }))
            .status,
            200
        );
        let later = NOW_MS + 2 * DAY_MS;
        let run1 = block_on(svc.run_scheduled(later))?;
        assert_eq!(run1.compacted.compacted, 1);
        assert!(run1.compacted.budget_exhausted);
        let run2 = block_on(svc.run_scheduled(later))?;
        assert_eq!(run2.compacted.compacted, 1);
        Ok(())
    }
}
