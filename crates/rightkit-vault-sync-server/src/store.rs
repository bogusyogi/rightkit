//! Async `?Send` storage abstraction (`SyncStore`) and in-memory reference implementation.

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{
    Action, DeviceId, Hash, OpKind, Roster, RosterEntry, SignedOp, ZERO_HASH,
};
use serde::{Deserialize, Serialize};

use crate::auth::Scope;
use crate::error::{Result, ServerError};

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
    /// `SignedOp` metadata JSON without `ciphertext` (matches `packages/sync-worker/src/v2/log.ts`).
    pub op_meta_json: String,
    /// Raw ciphertext bytes (empty for tombstones, stored as `NULL` in SQL).
    pub ciphertext: Vec<u8>,
    pub created_at: i64,
}

/// Outcome of an atomic conditional append to `v2_log`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppendRowResult {
    Accepted,
    Duplicate { server_seq: u64, link: Hash },
    DeviceRevoked,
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

/// Single-round-trip admission snapshot returned by [`SyncStore::load_admission_snapshot`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdmissionSnapshot {
    pub owner: Option<(String, String)>,
    pub erased_at: Option<i64>,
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

/// Portable async storage backend for `rightkit-sync-v2/1`.
///
/// Uses `?Send` so Cloudflare Workers `wasm32` futures (which wrap `!Send` `JsFuture`) and native
/// SQLite backends implement one identical trait.
#[async_trait(?Send)]
pub trait SyncStore {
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
}

/// In-memory `SyncStore` for unit tests and protocol conformance checks.
#[derive(Default)]
pub struct MemorySyncStore {
    inner: Mutex<MemoryState>,
}

#[derive(Default)]
struct MemoryState {
    rosters: BTreeMap<Scope, Vec<RosterEntry>>,
    devices: BTreeMap<Scope, BTreeMap<DeviceId, DeviceRecord>>,
    floors: BTreeMap<Scope, BTreeMap<DeviceId, u64>>,
    logs: BTreeMap<Scope, Vec<MemoryLogRow>>,
    erased: BTreeMap<Scope, i64>,
    owner: Option<(String, String)>,
    rate_limits: BTreeMap<(Scope, i64), u64>,
    throttles: BTreeMap<(String, String, i64), u64>,
    device_challenges: BTreeMap<String, MemoryDeviceChallenge>,
}

#[derive(Clone)]
struct MemoryDeviceChallenge {
    scope: Scope,
    device: DeviceId,
    expires_at: i64,
}

#[derive(Clone)]
struct MemoryLogRow {
    seq: u64,
    op_id: String,
    link: Hash,
    bytes_cum: u64,
    op_meta_json: String,
    ciphertext: Vec<u8>,
}

impl MemorySyncStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed a roster entry and mirror its materialized `v2_devices` row (atomic pair).
    pub fn seed_roster_entry(&self, scope: &Scope, entry: RosterEntry) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let dev_id = entry.device.clone();
        let sign_key = entry.sign_key;
        let action = entry.action;
        guard.rosters.entry(scope.clone()).or_default().push(entry);
        let devs = guard.devices.entry(scope.clone()).or_default();
        match action {
            Action::Enroll => {
                devs.entry(dev_id).or_insert(DeviceRecord {
                    sign_key,
                    revoked: false,
                    ck_seq: 0,
                });
            }
            Action::Revoke => {
                if let Some(rec) = devs.get_mut(&dev_id) {
                    rec.revoked = true;
                } else {
                    devs.insert(
                        dev_id,
                        DeviceRecord {
                            sign_key,
                            revoked: true,
                            ck_seq: 0,
                        },
                    );
                }
            }
        }
        Ok(())
    }

    /// Seed or overwrite a materialized `v2_devices` record directly (for testing `v2_devices` lookup paths).
    pub fn seed_device_record(
        &self,
        scope: &Scope,
        device: DeviceId,
        record: DeviceRecord,
    ) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let ck_seq = record.ck_seq;
        guard
            .devices
            .entry(scope.clone())
            .or_default()
            .insert(device.clone(), record);
        guard
            .floors
            .entry(scope.clone())
            .or_default()
            .insert(device, ck_seq);
        Ok(())
    }

    /// Seed a device checkpoint floor directly (for testing rollback & floor reporting).
    pub fn seed_floor(&self, scope: &Scope, device: DeviceId, floor: u64) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(devs) = guard.devices.get_mut(scope) {
            if let Some(rec) = devs.get_mut(&device) {
                rec.ck_seq = floor;
            }
        }
        guard
            .floors
            .entry(scope.clone())
            .or_default()
            .insert(device, floor);
        Ok(())
    }

    /// Truncate the stored log to at most `keep_len` entries (for testing `log_behind_checkpoint`).
    pub fn truncate_log(&self, scope: &Scope, keep_len: usize) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(entries) = guard.logs.get_mut(scope) {
            entries.truncate(keep_len);
        }
        Ok(())
    }

    /// Seed an `erased_accounts` timestamp (unix ms) for testing `401 token_revoked`.
    pub fn seed_erased_at(&self, scope: &Scope, erased_at_ms: i64) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard.erased.insert(scope.clone(), erased_at_ms);
        Ok(())
    }

    /// Seed the `v2_deployment_owner` singleton row for testing single-owner enforcement.
    pub fn seed_deployment_owner(&self, app: &str, account_id: &str) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard.owner = Some((app.to_owned(), account_id.to_owned()));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_device_challenge_count(&self) -> Result<usize> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.device_challenges.len())
    }

    fn build_roster(scope: &Scope, entries: &[RosterEntry]) -> Result<Option<Roster>> {
        if entries.len() > MAX_ROSTER_ENTRIES {
            return Err(ServerError::Corrupt);
        }
        let mut roster: Option<Roster> = None;
        for entry in entries {
            let current =
                roster.get_or_insert_with(|| Roster::new(scope.account(), entry.device.clone()));
            current.apply(entry).map_err(|_| ServerError::Corrupt)?;
        }
        Ok(roster)
    }
}

#[async_trait(?Send)]
impl SyncStore for MemorySyncStore {
    async fn load_roster(&self, scope: &Scope) -> Result<Option<Roster>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let Some(entries) = guard.rosters.get(scope) else {
            return Ok(None);
        };
        Self::build_roster(scope, entries)
    }

    async fn load_admission_snapshot(
        &self,
        scope: &Scope,
        caller_device: Option<&DeviceId>,
        check_owner: bool,
        rate_window_start: i64,
        rate_cost: u64,
    ) -> Result<AdmissionSnapshot> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let count_entry = guard
            .rate_limits
            .entry((scope.clone(), rate_window_start))
            .or_insert(0);
        *count_entry = count_entry.saturating_add(rate_cost);
        let rate_count = *count_entry;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let devs = guard.devices.get(scope);
        let has_any_device = devs.is_some_and(|m| !m.is_empty());
        let caller_device_state = caller_device.map(|dev| {
            let active = devs
                .and_then(|m| m.get(dev))
                .is_some_and(|rec| !rec.revoked);
            if active {
                CallerDeviceState::Active
            } else {
                CallerDeviceState::RevokedOrUnknown
            }
        });
        Ok(AdmissionSnapshot {
            owner: if check_owner {
                guard.owner.clone()
            } else {
                None
            },
            erased_at: guard.erased.get(scope).copied(),
            has_any_device,
            caller_device_state,
            rate_count,
        })
    }

    async fn bump_throttle(&self, scope_name: &str, key: &str, window_start: i64) -> Result<u64> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let entry = guard
            .throttles
            .entry((scope_name.to_owned(), key.to_owned(), window_start))
            .or_insert(0);
        *entry = entry.saturating_add(1);
        Ok(*entry)
    }

    async fn claim_owner(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        _hash: &Hash,
        _entry_json: &str,
        _now_ms: i64,
    ) -> Result<ClaimOwnerResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let any_roster = guard.rosters.values().any(|v| !v.is_empty());
        let any_device = guard.devices.values().any(|m| !m.is_empty());
        if guard.owner.is_some() || any_roster || any_device {
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }
        guard.owner = Some((scope.app().to_owned(), scope.account().to_owned()));
        guard
            .rosters
            .entry(scope.clone())
            .or_default()
            .push(entry.clone());
        guard.devices.entry(scope.clone()).or_default().insert(
            entry.device.clone(),
            DeviceRecord {
                sign_key: entry.sign_key,
                revoked: false,
                ck_seq: 0,
            },
        );
        Ok(ClaimOwnerResult::Claimed)
    }

    async fn list_roster_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterPage> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let rows = guard.rosters.get(scope);
        let total = rows.map_or(0, Vec::len);
        if total > MAX_ROSTER_ENTRIES {
            return Err(ServerError::Corrupt);
        }
        let (head_seq, head_hash) = rows
            .and_then(|v| v.last())
            .map_or((0, ZERO_HASH), |last| (last.seq, last.hash()));
        let mut entries = Vec::new();
        let mut more = false;
        if let Some(list) = rows {
            for entry in list.iter().filter(|e| e.seq > after) {
                if entries.len() >= limit {
                    more = true;
                    break;
                }
                entries.push(
                    serde_json::to_value(entry)
                        .map_err(|e| ServerError::Encoding(e.to_string()))?,
                );
            }
        }
        Ok(RosterPage {
            entries,
            head_seq,
            head_hash,
            more,
        })
    }

    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<RosterAppendSnapshot> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let roster_rows = guard.rosters.get(scope);
        let head = roster_rows
            .and_then(|v| v.last())
            .map_or(RosterHead::default(), |last| RosterHead {
                seq: last.seq,
                hash: last.hash(),
                log_seq: last.log_seq,
            });
        let hash_at_seq = roster_rows
            .and_then(|v| v.iter().find(|r| r.seq == entry.seq))
            .map(RosterEntry::hash);
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut devices = BTreeMap::new();
        let mut active_device_count = 0u64;
        if let Some(devs) = guard.devices.get(scope) {
            for (id, rec) in devs {
                if !rec.revoked {
                    active_device_count = active_device_count.saturating_add(1);
                }
                if id == &entry.signer || id == &entry.device {
                    devices.insert(id.clone(), rec.clone());
                }
            }
        }
        let log_link_at_seq = if entry.log_seq == 0 {
            Some(ZERO_HASH)
        } else {
            guard
                .logs
                .get(scope)
                .and_then(|rows| rows.iter().find(|r| r.seq == entry.log_seq))
                .map(|r| r.link)
        };
        let key_reused = roster_rows.is_some_and(|rows| {
            rows.iter().any(|r| {
                r.action == Action::Enroll
                    && (r.sign_key == entry.sign_key
                        || r.sign_key == entry.enc_key
                        || r.enc_key == entry.sign_key
                        || r.enc_key == entry.enc_key)
            })
        });
        Ok(RosterAppendSnapshot {
            head,
            hash_at_seq,
            devices,
            log_link_at_seq,
            active_device_count,
            key_reused,
        })
    }

    async fn append_roster_entry(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        hash: &Hash,
        _entry_json: &str,
        _now_ms: i64,
    ) -> Result<AppendRosterResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let rows = guard.rosters.entry(scope.clone()).or_default();
        if let Some(existing) = rows.iter().find(|r| r.seq == entry.seq) {
            if existing.hash() == *hash {
                return Ok(AppendRosterResult::AlreadyPresent {
                    head_seq: entry.seq,
                    head_hash: *hash,
                });
            }
            return Ok(AppendRosterResult::SeqTaken);
        }
        let (head_seq, head_hash) = rows
            .last()
            .map_or((0, ZERO_HASH), |last| (last.seq, last.hash()));
        if entry.seq != head_seq.saturating_add(1) || entry.prev_hash != head_hash {
            return Ok(AppendRosterResult::SeqTaken);
        }
        rows.push(entry.clone());
        let devs = guard.devices.entry(scope.clone()).or_default();
        match entry.action {
            Action::Enroll => {
                devs.entry(entry.device.clone()).or_insert(DeviceRecord {
                    sign_key: entry.sign_key,
                    revoked: false,
                    ck_seq: 0,
                });
            }
            Action::Revoke => {
                if let Some(rec) = devs.get_mut(&entry.device) {
                    rec.revoked = true;
                }
            }
        }
        Ok(AppendRosterResult::Appended)
    }

    async fn store_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard
            .device_challenges
            .retain(|_, ch| ch.expires_at > created_at);
        guard.device_challenges.insert(
            challenge_hex.to_owned(),
            MemoryDeviceChallenge {
                scope: scope.clone(),
                device: device.clone(),
                expires_at,
            },
        );
        Ok(())
    }

    async fn consume_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        now_ms: i64,
        check_owner: bool,
    ) -> Result<DeviceSessionLookup> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let expires_at = match guard.device_challenges.get(challenge_hex) {
            Some(ch) if &ch.scope == scope && &ch.device == device && ch.expires_at > now_ms => {
                let exp = ch.expires_at;
                guard.device_challenges.remove(challenge_hex);
                Some(exp)
            }
            _ => None,
        };
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let active_sign_key = guard
            .devices
            .get(scope)
            .and_then(|devs| devs.get(device))
            .filter(|rec| !rec.revoked)
            .map(|rec| rec.sign_key);
        let owner = if check_owner {
            guard.owner.clone()
        } else {
            None
        };
        Ok(DeviceSessionLookup {
            expires_at,
            active_sign_key,
            owner,
        })
    }

    async fn load_log_snapshot(
        &self,
        scope: &Scope,
        candidate_op_ids: &[String],
    ) -> Result<LogSnapshot> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let head =
            guard
                .logs
                .get(scope)
                .and_then(|rows| rows.last())
                .map_or(LogHead::default(), |last| LogHead {
                    seq: last.seq,
                    link: last.link,
                    bytes_cum: last.bytes_cum,
                });
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let devices = guard.devices.get(scope).cloned().unwrap_or_default();
        if devices.len() > MAX_ROSTER_ENTRIES {
            return Err(ServerError::Corrupt);
        }
        let mut existing_ops = BTreeMap::new();
        if !candidate_op_ids.is_empty() {
            if let Some(rows) = guard.logs.get(scope) {
                for id in candidate_op_ids {
                    if let Some(found) = rows.iter().find(|r| r.op_id == *id) {
                        existing_ops.insert(id.clone(), (found.seq, found.link));
                    }
                }
            }
        }
        Ok(LogSnapshot {
            head,
            devices,
            existing_ops,
        })
    }

    async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard
            .logs
            .get(scope)
            .and_then(|rows| rows.last())
            .map_or(LogHead::default(), |last| LogHead {
                seq: last.seq,
                link: last.link,
                bytes_cum: last.bytes_cum,
            }))
    }

    async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.floors.get(scope).cloned().unwrap_or_default())
    }

    async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
        if seq == 0 {
            return Ok(Some(ZERO_HASH));
        }
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard
            .logs
            .get(scope)
            .and_then(|rows| rows.iter().find(|r| r.seq == seq))
            .map(|r| r.link))
    }

    async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard
            .logs
            .get(scope)
            .and_then(|rows| rows.iter().find(|r| r.op_id == op_id))
            .map(|r| (r.seq, r.link)))
    }

    async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        if guard
            .devices
            .get(scope)
            .and_then(|m| m.get(&row.device))
            .is_some_and(|d| d.revoked)
        {
            return Ok(AppendRowResult::DeviceRevoked);
        }

        let log = guard.logs.entry(scope.clone()).or_default();
        if let Some(existing) = log.iter().find(|r| r.op_id == row.op_id) {
            return Ok(AppendRowResult::Duplicate {
                server_seq: existing.seq,
                link: existing.link,
            });
        }
        let head = log.last().map_or(LogHead::default(), |last| LogHead {
            seq: last.seq,
            link: last.link,
            bytes_cum: last.bytes_cum,
        });
        if row.seq != head.seq + 1 || row.prev_link != head.link {
            return Ok(AppendRowResult::ChainMismatch { head });
        }

        log.push(MemoryLogRow {
            seq: row.seq,
            op_id: row.op_id.clone(),
            link: row.link,
            bytes_cum: row.bytes_cum,
            op_meta_json: row.op_meta_json.clone(),
            ciphertext: row.ciphertext.clone(),
        });
        Ok(AppendRowResult::Accepted)
    }

    async fn read_log_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredLogRow>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let Some(rows) = guard.logs.get(scope) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for r in rows.iter().filter(|r| r.seq > after).take(limit) {
            let ct = if r.ciphertext.is_empty() {
                None
            } else {
                Some(r.ciphertext.clone())
            };
            let op = decode_stored_op(&r.op_meta_json, ct)?;
            out.push(StoredLogRow { seq: r.seq, op });
        }
        Ok(out)
    }

    async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.erased.get(scope).copied())
    }

    async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        Ok(guard.devices.get(scope).is_some_and(|m| !m.is_empty()))
    }

    async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.owner.clone())
    }
}
