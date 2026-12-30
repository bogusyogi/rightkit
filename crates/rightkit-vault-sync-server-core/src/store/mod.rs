//! Async `?Send` storage abstraction (`SyncStore`) and in-memory reference implementation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use async_trait::async_trait;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{
    Action, DeviceId, Hash, OpKind, Roster, RosterEntry, SignedCheckpoint, SignedOp, ZERO_HASH,
};
use serde::{Deserialize, Serialize};

use crate::auth::Scope;
use crate::compaction::{CompactionStore, LogMeta};
use crate::error::{Result, ServerError};
use crate::worker_auth::{
    AuthStore, WorkerAuthRecord, PROOF_LEVEL_MEMORY_MS, PROOF_MAX_BLOCK_MS, PROOF_MAX_FAILURES,
    PROOF_WINDOW_MS,
};

mod memory;
pub use memory::MemorySyncStore;

/// Current tip of an account's hash-chained operation log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogHead {
    pub seq: u64,
    pub link: Hash,
    pub bytes_cum: u64,
}

impl Default for LogHead {
    fn default() -> Self {
        Self {
            seq: 0,
            link: ZERO_HASH,
            bytes_cum: 0,
        }
    }
}

/// One validated operation row ready to append to `v2_log`.
#[derive(Clone, Debug)]
pub struct NewLogRow {
    pub seq: u64,
    pub op_id: String,
    pub link: Hash,
    pub prev_link: Hash,
    pub device: DeviceId,
    pub size_bytes: u64,
    pub bytes_cum: u64,
    /// `SignedOp` metadata JSON without `ciphertext`.
    pub op_meta_json: String,
    /// Raw ciphertext bytes (empty for tombstones, stored as `NULL` in SQL).
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
    /// Caller's effective erase cutoff (unix ms) enforced atomically against `erased_accounts`.
    pub erase_cutoff_ms: i64,
}

/// Outcome of an atomic conditional append to `v2_log`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppendRowResult {
    Accepted,
    Duplicate { server_seq: u64, link: Hash },
    DeviceRevoked,
    TokenRevoked,
    EraseInProgress,
    ChainMismatch { head: LogHead },
}

/// One stored row read back from `v2_log`.
#[derive(Clone, Debug)]
pub struct StoredLogRow {
    pub seq: u64,
    pub op: SignedOp,
}

/// Hex serialization helpers matching `rightkit-vault-sync` wire encoding.
mod hex_32 {
    use data_encoding::HEXLOWER;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&HEXLOWER.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> core::result::Result<[u8; 32], D::Error> {
        let text = String::deserialize(d)?;
        let bytes = HEXLOWER
            .decode(text.as_bytes())
            .map_err(|_| serde::de::Error::custom("expected lower-case hex"))?;
        bytes
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected 32 bytes"))
    }
}

mod hex_vec {
    use data_encoding::HEXLOWER;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&HEXLOWER.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> core::result::Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        HEXLOWER
            .decode(text.as_bytes())
            .map_err(|_| serde::de::Error::custom("expected lower-case hex"))
    }
}

/// `SignedOp` metadata stored in `v2_log.op` (everything except `ciphertext`, matching TS `v2/log.ts`).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredOpMeta {
    op_id: String,
    account: String,
    device: DeviceId,
    counter: u64,
    collection: String,
    item: String,
    revision: String,
    parents: Vec<String>,
    kind: OpKind,
    key_epoch: u64,
    roster_seq: u64,
    #[serde(with = "hex_32")]
    ciphertext_hash: Hash,
    #[serde(with = "hex_vec")]
    signature: Vec<u8>,
}

/// Encode `SignedOp` metadata (without `ciphertext`) for the `v2_log.op` column.
pub fn encode_stored_op_meta(op: &SignedOp) -> Result<String> {
    let meta = StoredOpMeta {
        op_id: op.op_id.clone(),
        account: op.account.clone(),
        device: op.device.clone(),
        counter: op.counter,
        collection: op.collection.clone(),
        item: op.item.clone(),
        revision: op.revision.clone(),
        parents: op.parents.clone(),
        kind: op.kind,
        key_epoch: op.key_epoch,
        roster_seq: op.roster_seq,
        ciphertext_hash: op.ciphertext_hash,
        signature: op.signature.clone(),
    };
    serde_json::to_string(&meta).map_err(|e| ServerError::Encoding(e.to_string()))
}

/// Reassemble a [`SignedOp`] from the `v2_log.op` JSON text and nullable `v2_log.ciphertext` blob.
pub fn decode_stored_op(op_json: &str, ciphertext: Option<Vec<u8>>) -> Result<SignedOp> {
    let meta: StoredOpMeta =
        serde_json::from_str(op_json).map_err(|e| ServerError::Encoding(e.to_string()))?;
    Ok(SignedOp {
        op_id: meta.op_id,
        account: meta.account,
        device: meta.device,
        counter: meta.counter,
        collection: meta.collection,
        item: meta.item,
        revision: meta.revision,
        parents: meta.parents,
        kind: meta.kind,
        key_epoch: meta.key_epoch,
        roster_seq: meta.roster_seq,
        ciphertext_hash: meta.ciphertext_hash,
        ciphertext: ciphertext.unwrap_or_default(),
        signature: meta.signature,
    })
}

/// Decode a 64-char lower-case hex hash stored in SQLite/D1.
pub fn decode_hash_hex(hex: &str) -> Result<Hash> {
    let bytes = HEXLOWER
        .decode(hex.as_bytes())
        .map_err(|_| ServerError::Corrupt)?;
    bytes.try_into().map_err(|_| ServerError::Corrupt)
}

/// Encode a 32-byte hash as 64 lower-case hex characters.
pub fn encode_hash_hex(hash: &Hash) -> String {
    HEXLOWER.encode(hash)
}

pub const MAX_ROSTER_ENTRIES: usize = 1_024;

/// Admission state of the caller's device in `v2_devices`.
///
/// `v2_devices` is trusted only because every row is written alongside a verified
/// `v2_roster` entry in the same atomic transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerDeviceState {
    Active,
    RevokedOrUnknown,
}

/// Materialized per-device public signing key, revocation state, and checkpoint floor from `v2_devices`.
///
/// `v2_devices` is trusted only because every row is written alongside a verified
/// `v2_roster` entry in the same atomic transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRecord {
    pub sign_key: [u8; 32],
    pub revoked: bool,
    pub ck_seq: u64,
}

/// Primary-store erase state checked on admission and after blob writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EraseState {
    pub erased_at: Option<i64>,
    pub erase_pending: bool,
}

/// Authenticated caller identity enforced atomically inside SQL write guards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallerGuard<'a> {
    pub erase_cutoff_ms: i64,
    pub device: Option<&'a DeviceId>,
}

/// Atomic write guard enforced inside [`SyncStore::append_roster_entry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RosterWriteGuard<'a> {
    /// Normal `POST /v2/sync/roster`: require not erased, no `erase_pending`, and active caller device.
    Caller(CallerGuard<'a>),
    /// `POST /v2/recovery/enroll`: require no `erase_pending` and claimed `v2_recovery` row at `generation`.
    Recovery { generation: u64 },
}

/// Single-round-trip admission snapshot returned by [`SyncStore::load_admission_snapshot`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdmissionSnapshot {
    pub owner: Option<(String, String)>,
    pub erased_at: Option<i64>,
    pub erase_pending: bool,
    pub has_any_device: bool,
    pub caller_device_state: Option<CallerDeviceState>,
    /// Updated request count in `rate_limits` for the current minute window.
    pub rate_count: u64,
}

/// Single-round-trip log + device snapshot returned by [`SyncStore::load_log_snapshot`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogSnapshot {
    pub head: LogHead,
    /// Materialized devices read from `v2_devices`.
    /// `v2_devices` is trusted only because every row is written alongside a verified
    /// `v2_roster` entry in the same atomic transaction.
    pub devices: BTreeMap<DeviceId, DeviceRecord>,
    /// Already-committed `(seq, link)` entries matching candidate `op_id`s prefetched for a push.
    pub existing_ops: BTreeMap<String, (u64, Hash)>,
    /// `size_bytes` of rows compaction has emptied; the storage cap does not count them.
    pub freed_bytes: u64,
    /// Compaction has already been tried for this batch.
    pub compaction_tried: bool,
    /// An operation of this batch has been appended.
    pub appended: bool,
    /// Compaction ran in this request; the rest of the batch is sent again.
    pub defer_rest: bool,
}

/// Current head of an account's `v2_roster` chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RosterHead {
    pub seq: u64,
    pub hash: Hash,
    pub log_seq: u64,
}

impl Default for RosterHead {
    fn default() -> Self {
        Self {
            seq: 0,
            hash: ZERO_HASH,
            log_seq: 0,
        }
    }
}

/// Paged `GET /v2/sync/roster` result returned by [`SyncStore::list_roster_page`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RosterPage {
    pub entries: Vec<serde_json::Value>,
    pub head_seq: u64,
    pub head_hash: Hash,
    pub more: bool,
}

/// Prefetch snapshot for `POST /v2/sync/roster` validation.
#[derive(Clone, Debug, Default)]
pub struct RosterAppendSnapshot {
    pub head: RosterHead,
    pub hash_at_seq: Option<Hash>,
    /// Materialized `v2_devices` rows for `[signer, subject]`.
    /// `v2_devices` is trusted only because every row is written alongside a verified
    /// `v2_roster` entry in the same atomic transaction.
    pub devices: BTreeMap<DeviceId, DeviceRecord>,
    pub log_link_at_seq: Option<Hash>,
    pub active_device_count: u64,
    pub key_reused: bool,
}

/// Outcome of an atomic `v2_roster` + `v2_devices` append.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendRosterResult {
    Appended,
    AlreadyPresent { head_seq: u64, head_hash: Hash },
    SeqTaken,
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
    RecoveryNotClaimed,
}

/// Outcome of an atomic single-owner first-device claim (`v2_deployment_owner` + `v2_roster` + `v2_devices`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOwnerResult {
    Claimed,
    AlreadyClaimed,
}

/// Batched single-use device challenge consumption + active key lookup for `POST /v2/device/session`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceSessionLookup {
    /// Expiry timestamp (unix ms) of the consumed single-use challenge, if present and unexpired.
    pub expires_at: Option<i64>,
    /// Active (non-revoked) signing key from `v2_devices`.
    /// `v2_devices` is trusted only because every row is written alongside a verified
    /// `v2_roster` entry in the same atomic transaction.
    pub active_sign_key: Option<[u8; 32]>,
    pub owner: Option<(String, String)>,
}

/// Per-device checkpoint state read from `v2_devices`.
///
/// `v2_devices` is trusted only because every row is written alongside a verified
/// `v2_roster` entry in the same atomic transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointDeviceState {
    pub revoked: bool,
    pub sign_key: [u8; 32],
    pub ck_counter: u64,
    pub ck_seq: u64,
    pub ck_body: Option<String>,
}

/// Batched prefetch for `POST /v2/sync/checkpoints`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckpointPrefetch {
    pub device: Option<CheckpointDeviceState>,
    pub log_head_seq: u64,
    pub log_link_at_seq: Option<Hash>,
    pub roster_hash_at_seq: Option<Hash>,
}

/// One stored device checkpoint returned by `GET /v2/sync/checkpoints`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCheckpointRow {
    pub device: String,
    pub ck_seq: u64,
    pub ck_body: serde_json::Value,
}

/// Outcome of an atomic conditional checkpoint update on `v2_devices`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutCheckpointResult {
    Updated,
    Idempotent { floor: u64 },
    Stale,
    TokenRevoked,
    EraseInProgress,
}

/// One row of `v2_pair_slots`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairSlotRow {
    pub slot: String,
    pub app: String,
    pub account_id: String,
    pub secret_hash: Hash,
    pub expires_at: i64,
    pub next_n: u64,
    pub has_request: bool,
}

/// One row of `v2_pair_messages`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairMessageRow {
    pub n: u64,
    pub sender: String,
    pub kind: String,
    pub body: String,
}

/// Outcome of opening a pairing mailbox (`POST /v2/pair/{slot}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenPairSlotResult {
    Opened { expires_at: i64 },
    AlreadyOpenSame { expires_at: i64 },
    Taken,
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

/// Outcome of posting a pairing message (`POST /v2/pair/{slot}/messages`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostPairMessageResult {
    Posted { n: u64 },
    UnknownSlot,
    Expired,
    RequestExists,
    MailboxFull,
    TokenRevoked,
    EraseInProgress,
}

/// Parameters for posting a pairing message.
#[derive(Clone, Copy, Debug)]
pub struct PostPairMessageInput<'a> {
    pub slot: &'a str,
    pub role: &'a str,
    pub kind: &'a str,
    pub body: &'a str,
    pub now_ms: i64,
    pub max_messages: u64,
    /// When posted by an authenticated approver, enforce `erased_accounts.erased_at < cutoff`.
    pub approver_erase_cutoff_ms: Option<i64>,
}

/// One row of `v2_recovery`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryRow {
    pub verifier: [u8; 32],
    pub generation: u64,
    pub state: String,
    pub meta: String,
    pub statements: String,
    pub webauthn: String,
}

/// Result of consuming a single-use recovery challenge (`kind = 'challenge' | 'webauthn'`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryChallengeConsumed {
    pub expires_at: i64,
    pub row: RecoveryRow,
}

/// Valid recovery session token row (`v2_recovery_tokens` with `kind = 'session'`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverySessionRow {
    pub account_id: String,
    pub generation: u64,
}

/// Data loaded for `GET /v2/recovery/bundle`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryBundleData {
    pub row: Option<RecoveryRow>,
    pub roster_entries: Vec<String>,
}

/// Input for `POST /v2/recovery/register`.
#[derive(Clone, Copy, Debug)]
pub struct RegisterRecoveryInput<'a> {
    pub verifier: &'a [u8; 32],
    pub generation: u64,
    pub meta_json: &'a str,
    pub replace_webauthn: bool,
    pub webauthn_json: &'a str,
    pub now_ms: i64,
    pub max_step: u64,
}

/// Outcome of `POST /v2/recovery/register`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterRecoveryResult {
    Registered { generation: u64 },
    GenerationTooHigh,
    GenerationRegressed,
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

/// Input for completing `POST /v2/recovery/enroll`.
#[derive(Clone, Copy, Debug)]
pub struct CompleteRecoveryEnrollInput<'a> {
    pub generation: u64,
    pub new_verifier: &'a [u8; 32],
    pub statements_json: &'a str,
    pub session_token_hash: &'a str,
    pub now_ms: i64,
}

/// Retention period for `erased_accounts` markers before scheduled housekeeping removes them (7 days).
pub const ERASE_MARKER_TTL_MS: i64 = 7 * 24 * 3_600_000;

/// Database row counts removed by [`SyncStore::delete_account_rows`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EraseDbCounts {
    pub records: u64,
    pub zones: u64,
    pub log_ops: u64,
}

/// Full erase report returned in `DELETE /v1/sync/account` (`{ erased: ... }`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct EraseReport {
    pub records: u64,
    pub zones: u64,
    pub blobs: u64,
    pub log_ops: u64,
}

/// Row counts removed by scheduled housekeeping (`prune_housekeeping`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PruneReport {
    pub rate_windows: u64,
    pub erase_markers: u64,
    pub pair_slots: u64,
    pub recovery_tokens: u64,
    pub throttle_rows: u64,
}

/// Summary of one `POST /v1/sync/zones/{zone}` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepareZoneResult {
    Created,
    AlreadyExists,
    ZoneLimit,
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

/// Stored metadata of one v1 sync zone (`zones` table).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ZoneInfo {
    pub last_seq: u64,
    pub floor_seq: u64,
}

/// Stored row in the v1 `records` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredV1Record {
    pub name: String,
    pub record_type: String,
    pub seq: u64,
    pub version: u64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: Option<Vec<u8>>,
    pub r2_key: Option<String>,
    pub size_bytes: u64,
    pub compacted_at: Option<i64>,
}

/// Prefetched state for one `POST /v1/sync/zones/{zone}/save` batch.
#[derive(Clone, Debug, Default)]
pub struct ZoneSavePrefetch {
    pub zone: Option<ZoneInfo>,
    pub used_bytes: u64,
    pub existing: BTreeMap<String, StoredV1Record>,
}

/// Write policy for `POST /v1/sync/zones/{zone}/save`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneSavePolicy {
    Overwrite,
    IfServerUnchanged,
}

/// One validated v1 record write staged for atomic commit.
#[derive(Clone, Debug)]
pub struct PendingZoneWrite {
    pub name: String,
    pub record_type: String,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: Option<Vec<u8>>,
    pub r2_key: Option<String>,
    pub size_bytes: u64,
    pub policy: ZoneSavePolicy,
    pub expected_version: Option<u64>,
}

/// Per-row result of [`SyncStore::commit_zone_writes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneWriteOutcome {
    Saved { version: u64, seq: u64 },
    Lost,
}

/// Batch result of [`SyncStore::commit_zone_writes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZoneCommitResult {
    Committed(Vec<ZoneWriteOutcome>),
    ZoneMissing,
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

/// Portable async storage backend for `rightkit-sync-v2/1`.
///
/// Uses `?Send` so Cloudflare Workers `wasm32` futures (which wrap `!Send` `JsFuture`) and native
/// SQLite backends implement one identical trait.
#[async_trait(?Send)]
pub trait SyncStore: crate::worker_auth::AuthStore + crate::compaction::CompactionStore {
    /// The durable ledger of this backend's sealed files.
    fn file_ledger(&self) -> &dyn crate::ledger::FileLedger;
    /// Load and replay the full `v2_roster` chain (retained for roster verification; refuses > `MAX_ROSTER_ENTRIES`).
    async fn load_roster(&self, scope: &Scope) -> Result<Option<Roster>>;
    /// Batched admission snapshot: `erased_accounts`, `rate_limits` increment, `v2_devices` presence/active check, and optional `v2_deployment_owner`.
    async fn load_admission_snapshot(
        &self,
        scope: &Scope,
        caller_device: Option<&DeviceId>,
        check_owner: bool,
        rate_window_start: i64,
        rate_cost: u64,
    ) -> Result<AdmissionSnapshot>;
    /// Fixed-window counter increment in `v2_throttle` for unauthenticated routes (`owner/claim`, `device/*`).
    async fn bump_throttle(&self, scope_name: &str, key: &str, window_start: i64) -> Result<u64>;
    /// Atomically claim a fresh single-owner deployment (`v2_deployment_owner` + `v2_roster` seq 1 + `v2_devices`).
    async fn claim_owner(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<ClaimOwnerResult>;
    /// Read a page of `v2_roster` entries with `seq > after` and the current roster head.
    async fn list_roster_page(&self, scope: &Scope, after: u64, limit: usize)
        -> Result<RosterPage>;
    /// Prefetch snapshot required to validate `POST /v2/sync/roster`.
    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<RosterAppendSnapshot>;
    /// Atomically append one verified `v2_roster` entry together with its `v2_devices` insert/update.
    async fn append_roster_entry(
        &self,
        scope: &Scope,
        guard: RosterWriteGuard<'_>,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<AppendRosterResult>;
    /// Store a single-use device sign-in challenge in `v2_recovery_tokens` (`kind = 'device'`).
    async fn store_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()>;
    /// Atomically consume a matching unexpired device challenge and read the active `v2_devices.sign_key`.
    async fn consume_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        now_ms: i64,
        check_owner: bool,
    ) -> Result<DeviceSessionLookup>;
    /// Batched log-state snapshot: `v2_log` head, materialized `v2_devices` keys/floors, and optional existing `op_id`s.
    async fn load_log_snapshot(
        &self,
        scope: &Scope,
        candidate_op_ids: &[String],
    ) -> Result<LogSnapshot>;
    async fn load_log_head(&self, scope: &Scope) -> Result<LogHead>;
    async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>>;
    async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>>;
    async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>>;
    async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult>;
    async fn read_log_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredLogRow>>;
    async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>>;
    async fn has_any_device(&self, scope: &Scope) -> Result<bool>;
    async fn load_deployment_owner(&self) -> Result<Option<(String, String)>>;
    /// Atomically load the persisted deployment JWT signing secret or store `candidate` once
    /// (`singleton = 1`, `ON CONFLICT DO NOTHING`) and return the winning secret.
    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String>;
    // Checkpoints
    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch>;
    async fn put_checkpoint(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
        body_json: &str,
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<PutCheckpointResult>;
    async fn list_checkpoints(&self, scope: &Scope) -> Result<Vec<StoredCheckpointRow>>;
    // Pairing mailboxes
    async fn open_pair_slot(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        secret_hash: &Hash,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<OpenPairSlotResult>;
    async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>>;
    async fn post_pair_message(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult>;
    async fn get_pair_slot_and_messages(
        &self,
        slot: &str,
        after: u64,
        limit: u64,
    ) -> Result<(Option<PairSlotRow>, Vec<PairMessageRow>)>;
    async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()>;
    async fn delete_pair_slot(&self, slot: &str) -> Result<()>;
    // Recovery & WebAuthn
    async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64>;
    async fn store_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        created_at: i64,
        expires_at: i64,
    ) -> Result<Option<String>>;
    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>>;
    async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()>;
    async fn store_recovery_session(
        &self,
        scope: &Scope,
        token_hash_hex: &str,
        generation: u64,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<bool>;
    async fn lookup_recovery_session(
        &self,
        app: &str,
        token_hash_hex: &str,
        now_ms: i64,
    ) -> Result<Option<RecoverySessionRow>>;
    async fn load_recovery_bundle(&self, scope: &Scope) -> Result<RecoveryBundleData>;
    async fn load_recovery_row(&self, scope: &Scope) -> Result<Option<RecoveryRow>>;
    async fn claim_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<bool>;
    async fn release_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        claimed_at: i64,
    ) -> Result<()>;
    async fn complete_recovery_enroll(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64>;
    async fn register_recovery(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult>;
    // Account erase & scheduled housekeeping
    async fn load_erase_state(&self, scope: &Scope) -> Result<EraseState>;
    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64>;
    async fn delete_account_rows(&self, scope: &Scope) -> Result<EraseDbCounts>;
    async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()>;
    async fn prune_housekeeping(
        &self,
        now_ms: i64,
        erase_marker_ttl_ms: i64,
    ) -> Result<PruneReport>;
    // v1 zones & records (`rightkit-sync-http/1`)
    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64>;
    async fn prepare_zone(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        now_ms: i64,
    ) -> Result<PrepareZoneResult>;
    async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        since: u64,
        limit: usize,
    ) -> Result<Option<(ZoneInfo, Vec<StoredV1Record>)>>;
    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>>;
    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch>;
    async fn commit_zone_writes(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        writes: &[PendingZoneWrite],
        now_ms: i64,
    ) -> Result<ZoneCommitResult>;
    async fn load_zone_records_by_names(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>>;
}
