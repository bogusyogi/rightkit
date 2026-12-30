use super::*;

/// In-memory `SyncStore` for unit tests and protocol conformance checks.
#[derive(Default)]
pub struct MemorySyncStore {
    inner: Mutex<MemoryState>,
    files: crate::ledger::MemoryFileLedger,
}

#[derive(Default)]
struct MemoryState {
    rosters: BTreeMap<Scope, Vec<RosterEntry>>,
    devices: BTreeMap<Scope, BTreeMap<DeviceId, DeviceRecord>>,
    checkpoints: BTreeMap<Scope, BTreeMap<DeviceId, MemoryCheckpoint>>,
    floors: BTreeMap<Scope, BTreeMap<DeviceId, u64>>,
    logs: BTreeMap<Scope, Vec<MemoryLogRow>>,
    erased: BTreeMap<Scope, i64>,
    erase_pending: BTreeMap<Scope, u64>,
    owner: Option<(String, String)>,
    deployment_jwt_secret: Option<String>,
    rate_limits: BTreeMap<(Scope, i64), u64>,
    throttles: BTreeMap<(String, String, i64), u64>,
    device_challenges: BTreeMap<String, MemoryDeviceChallenge>,
    worker_auth: BTreeMap<Scope, WorkerAuthRecord>,
    auth_once: BTreeMap<String, i64>,
    proof_attempts: BTreeMap<String, MemoryAttempts>,
    vault_headers: BTreeMap<Scope, String>,
    log_readers: BTreeMap<Scope, BTreeSet<DeviceId>>,
    pair_slots: BTreeMap<String, PairSlotRow>,
    pair_messages: BTreeMap<String, Vec<PairMessageRow>>,
    recovery: BTreeMap<Scope, MemoryRecoveryRow>,
    recovery_tokens: BTreeMap<String, MemoryRecoveryToken>,
    recovery_failures: BTreeMap<Scope, (u64, i64)>,
    zones: BTreeMap<(Scope, String), ZoneInfo>,
    records: BTreeMap<(Scope, String, String), StoredV1Record>,
}

#[derive(Clone, Default)]
struct MemoryCheckpoint {
    ck_counter: u64,
    ck_seq: u64,
    ck_body: Option<String>,
}

#[derive(Clone)]
struct MemoryRecoveryRow {
    row: RecoveryRow,
    claimed_at: Option<i64>,
}

#[derive(Clone)]
struct MemoryRecoveryToken {
    kind: String,
    scope: Scope,
    lookup: String,
    generation: u64,
    expires_at: i64,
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
    size_bytes: u64,
}

/// One row of `v2_proof_throttle`.
#[derive(Clone, Copy)]
struct MemoryAttempts {
    window_start: i64,
    failures: u64,
    level: u32,
    blocked_until: i64,
}

impl MemorySyncStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> Result<std::sync::MutexGuard<'_, MemoryState>> {
        self.inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))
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

    #[doc(hidden)]
    pub fn pending_device_challenge_count(&self) -> Result<usize> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.device_challenges.len())
    }

    #[doc(hidden)]
    pub fn pending_pair_slot_count(&self) -> Result<usize> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.pair_slots.len())
    }

    #[doc(hidden)]
    pub fn pending_recovery_token_count(&self, kind: &str) -> Result<usize> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard
            .recovery_tokens
            .values()
            .filter(|t| t.kind == kind)
            .count())
    }

    #[doc(hidden)]
    pub fn recovery_failure_count(&self, scope: &Scope) -> Result<u64> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.recovery_failures.get(scope).map_or(0, |&(n, _)| n))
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
impl AuthStore for MemorySyncStore {
    async fn load_worker_auth(&self, scope: &Scope) -> Result<Option<WorkerAuthRecord>> {
        Ok(self.state()?.worker_auth.get(scope).cloned())
    }

    async fn put_worker_auth(
        &self,
        scope: &Scope,
        record: &WorkerAuthRecord,
        expected: Option<&[u8; 32]>,
        _now_ms: i64,
    ) -> Result<bool> {
        let mut guard = self.state()?;
        if guard.worker_auth.get(scope).map(|r| &r.public_key) != expected {
            return Ok(false);
        }
        guard.worker_auth.insert(scope.clone(), record.clone());
        Ok(true)
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        let mut guard = self.state()?;
        if guard.auth_once.contains_key(id) {
            return Ok(false);
        }
        guard.auth_once.insert(id.to_owned(), expires_at_ms);
        Ok(true)
    }

    async fn take_once(&self, id: &str, now_ms: i64) -> Result<Option<i64>> {
        let mut guard = self.state()?;
        match guard.auth_once.get(id) {
            Some(&expires_at) if expires_at >= now_ms => {
                guard.auth_once.remove(id);
                Ok(Some(expires_at))
            }
            _ => Ok(None),
        }
    }

    async fn count_proof_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        let mut guard = self.state()?;
        let Some(row) = guard.proof_attempts.get_mut(key) else {
            guard.proof_attempts.insert(
                key.to_owned(),
                MemoryAttempts {
                    window_start: now_ms,
                    failures: 1,
                    level: 0,
                    blocked_until: 0,
                },
            );
            return Ok(0);
        };
        if row.blocked_until > now_ms {
            return Ok(row.blocked_until);
        }
        let in_window = now_ms.saturating_sub(row.window_start) < PROOF_WINDOW_MS;
        if in_window && row.failures >= PROOF_MAX_FAILURES {
            let block = PROOF_WINDOW_MS
                .saturating_mul(1_i64 << row.level.min(6))
                .min(PROOF_MAX_BLOCK_MS);
            row.blocked_until = now_ms.saturating_add(block);
            row.level = row.level.saturating_add(1).min(6);
            row.window_start = now_ms;
            row.failures = 0;
        } else {
            if now_ms.saturating_sub(row.blocked_until.max(row.window_start))
                >= PROOF_LEVEL_MEMORY_MS
            {
                row.level = 0;
            }
            if in_window && row.failures < PROOF_MAX_FAILURES {
                row.failures = row.failures.saturating_add(1);
            } else {
                row.window_start = now_ms;
                row.failures = 1;
            }
        }
        Ok(row.blocked_until)
    }

    async fn clear_proof_attempts(&self, key: &str) -> Result<()> {
        self.state()?.proof_attempts.remove(key);
        Ok(())
    }

    async fn load_vault_header(&self, scope: &Scope) -> Result<Option<String>> {
        Ok(self.state()?.vault_headers.get(scope).cloned())
    }

    async fn put_vault_header(&self, scope: &Scope, header: &str, _now_ms: i64) -> Result<()> {
        self.state()?
            .vault_headers
            .insert(scope.clone(), header.to_owned());
        Ok(())
    }
}

#[async_trait(?Send)]
impl CompactionStore for MemorySyncStore {
    async fn record_log_reader(&self, scope: &Scope, device: &DeviceId) -> Result<()> {
        self.state()?
            .log_readers
            .entry(scope.clone())
            .or_default()
            .insert(device.clone());
        Ok(())
    }

    async fn load_log_readers(&self, scope: &Scope) -> Result<BTreeSet<DeviceId>> {
        Ok(self
            .state()?
            .log_readers
            .get(scope)
            .cloned()
            .unwrap_or_default())
    }

    async fn load_log_meta(
        &self,
        scope: &Scope,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<Vec<LogMeta>> {
        let guard = self.state()?;
        let rows = guard.logs.get(scope).map(Vec::as_slice).unwrap_or_default();
        rows.iter()
            .filter(|r| r.seq > after && r.seq <= through)
            .take(limit)
            .map(|r| {
                Ok(LogMeta {
                    seq: r.seq,
                    op: decode_stored_op(&r.op_meta_json, None)?,
                    has_body: !r.ciphertext.is_empty(),
                })
            })
            .collect()
    }

    async fn compact_log_rows(&self, scope: &Scope, seqs: &[u64]) -> Result<()> {
        let mut guard = self.state()?;
        if let Some(rows) = guard.logs.get_mut(scope) {
            for row in rows.iter_mut().filter(|r| seqs.contains(&r.seq)) {
                row.ciphertext = Vec::new();
            }
        }
        Ok(())
    }

    async fn load_freed_bytes(&self, scope: &Scope) -> Result<u64> {
        Ok(self.state()?.logs.get(scope).map_or(0, |rows| {
            rows.iter()
                .filter(|r| r.ciphertext.is_empty())
                .map(|r| r.size_bytes)
                .fold(0, u64::saturating_add)
        }))
    }
}

#[async_trait(?Send)]
impl SyncStore for MemorySyncStore {
    fn file_ledger(&self) -> &dyn crate::ledger::FileLedger {
        &self.files
    }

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
            erase_pending: guard.erase_pending.contains_key(scope),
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
        if guard.owner.is_some()
            || any_roster
            || any_device
            || guard.erase_pending.contains_key(scope)
        {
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
                    && (r.sign_key == entry.sign_key || r.enc_key == entry.enc_key)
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
        write_guard: RosterWriteGuard<'_>,
        entry: &RosterEntry,
        hash: &Hash,
        _entry_json: &str,
        _now_ms: i64,
    ) -> Result<AppendRosterResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        match write_guard {
            RosterWriteGuard::Caller(caller) => {
                if guard
                    .erased
                    .get(scope)
                    .is_some_and(|&t| t >= caller.erase_cutoff_ms)
                {
                    return Ok(AppendRosterResult::TokenRevoked);
                }
                if guard.erase_pending.contains_key(scope) {
                    return Ok(AppendRosterResult::EraseInProgress);
                }
                let devs = guard.devices.get(scope);
                match caller.device {
                    Some(dev) => {
                        let active = devs.and_then(|m| m.get(dev)).is_some_and(|r| !r.revoked);
                        if !active {
                            return Ok(AppendRosterResult::DeviceRevoked);
                        }
                    }
                    None => {
                        if devs.is_some_and(|m| !m.is_empty()) {
                            return Ok(AppendRosterResult::DeviceTokenNeeded);
                        }
                    }
                }
            }
            RosterWriteGuard::Recovery { generation } => {
                if guard.erase_pending.contains_key(scope) {
                    return Ok(AppendRosterResult::EraseInProgress);
                }
                let claimed = guard
                    .recovery
                    .get(scope)
                    .is_some_and(|r| r.row.state == "claimed" && r.row.generation == generation);
                if !claimed {
                    return Ok(AppendRosterResult::RecoveryNotClaimed);
                }
            }
        }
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
        if guard.erase_pending.contains_key(scope) {
            return Ok(());
        }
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
        let freed_bytes = guard.logs.get(scope).map_or(0, |rows| {
            rows.iter()
                .filter(|r| r.ciphertext.is_empty())
                .map(|r| r.size_bytes)
                .fold(0, u64::saturating_add)
        });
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
            freed_bytes,
            compaction_tried: false,
            appended: false,
            defer_rest: false,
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

        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= row.erase_cutoff_ms)
        {
            return Ok(AppendRowResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(AppendRowResult::EraseInProgress);
        }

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
            size_bytes: row.size_bytes,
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

    async fn load_or_create_jwt_secret(&self, candidate: &str, _now_ms: i64) -> Result<String> {
        if candidate.len() < 32 {
            return Err(ServerError::Encoding(
                "candidate SYNC_JWT_SECRET must be at least 32 characters".to_owned(),
            ));
        }
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(existing) = &guard.deployment_jwt_secret {
            return Ok(existing.clone());
        }
        guard.deployment_jwt_secret = Some(candidate.to_owned());
        Ok(candidate.to_owned())
    }

    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let device = guard
            .devices
            .get(scope)
            .and_then(|devs| devs.get(&cp.device))
            .map(|rec| {
                let ck = guard.checkpoints.get(scope).and_then(|m| m.get(&cp.device));
                CheckpointDeviceState {
                    revoked: rec.revoked,
                    sign_key: rec.sign_key,
                    ck_counter: ck.map_or(0, |c| c.ck_counter),
                    ck_seq: ck.map_or(rec.ck_seq, |c| c.ck_seq),
                    ck_body: ck.and_then(|c| c.ck_body.clone()),
                }
            });
        let log_head_seq = guard
            .logs
            .get(scope)
            .and_then(|rows| rows.last())
            .map_or(0, |last| last.seq);
        let log_link_at_seq = if cp.server_seq == 0 {
            Some(ZERO_HASH)
        } else {
            guard
                .logs
                .get(scope)
                .and_then(|rows| rows.iter().find(|r| r.seq == cp.server_seq))
                .map(|r| r.link)
        };
        let roster_hash_at_seq = if cp.roster_seq == 0 {
            Some(ZERO_HASH)
        } else {
            guard
                .rosters
                .get(scope)
                .and_then(|rows| rows.iter().find(|r| r.seq == cp.roster_seq))
                .map(RosterEntry::hash)
        };
        Ok(CheckpointPrefetch {
            device,
            log_head_seq,
            log_link_at_seq,
            roster_hash_at_seq,
        })
    }

    async fn put_checkpoint(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
        body_json: &str,
        erase_cutoff_ms: i64,
        _now_ms: i64,
    ) -> Result<PutCheckpointResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= erase_cutoff_ms)
        {
            return Ok(PutCheckpointResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(PutCheckpointResult::EraseInProgress);
        }
        let active = guard
            .devices
            .get(scope)
            .and_then(|devs| devs.get(&cp.device))
            .is_some_and(|rec| !rec.revoked);
        if !active {
            return Ok(PutCheckpointResult::Stale);
        }
        let ck_entry = guard
            .checkpoints
            .entry(scope.clone())
            .or_default()
            .entry(cp.device.clone())
            .or_default();
        if ck_entry.ck_counter < cp.counter && ck_entry.ck_seq <= cp.server_seq {
            ck_entry.ck_counter = cp.counter;
            ck_entry.ck_seq = cp.server_seq;
            ck_entry.ck_body = Some(body_json.to_owned());
            if let Some(devs) = guard.devices.get_mut(scope) {
                if let Some(rec) = devs.get_mut(&cp.device) {
                    rec.ck_seq = cp.server_seq;
                }
            }
            guard
                .floors
                .entry(scope.clone())
                .or_default()
                .insert(cp.device.clone(), cp.server_seq);
            return Ok(PutCheckpointResult::Updated);
        }
        let sig_hex = HEXLOWER.encode(&cp.signature);
        if ck_entry.ck_counter == cp.counter
            && ck_entry.ck_body.as_deref().is_some_and(|raw| {
                serde_json::from_str::<serde_json::Value>(raw)
                    .ok()
                    .and_then(|v| {
                        v.get("signature")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .as_deref()
                    == Some(sig_hex.as_str())
            })
        {
            return Ok(PutCheckpointResult::Idempotent {
                floor: ck_entry.ck_seq,
            });
        }
        Ok(PutCheckpointResult::Stale)
    }

    async fn list_checkpoints(&self, scope: &Scope) -> Result<Vec<StoredCheckpointRow>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let mut out = Vec::new();
        if let Some(cks) = guard.checkpoints.get(scope) {
            for (dev, ck) in cks {
                if ck.ck_counter > 0 {
                    if let Some(raw) = ck.ck_body.as_deref() {
                        let val: serde_json::Value = serde_json::from_str(raw)
                            .map_err(|e| ServerError::Encoding(e.to_string()))?;
                        out.push(StoredCheckpointRow {
                            device: dev.as_str().to_owned(),
                            ck_seq: ck.ck_seq,
                            ck_body: val,
                        });
                    }
                }
            }
        }
        Ok(out)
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
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= caller.erase_cutoff_ms)
        {
            return Ok(OpenPairSlotResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(OpenPairSlotResult::EraseInProgress);
        }
        let devs = guard.devices.get(scope);
        match caller.device {
            Some(dev) => {
                let active = devs.and_then(|m| m.get(dev)).is_some_and(|r| !r.revoked);
                if !active {
                    return Ok(OpenPairSlotResult::DeviceRevoked);
                }
            }
            None => {
                if devs.is_some_and(|m| !m.is_empty()) {
                    return Ok(OpenPairSlotResult::DeviceTokenNeeded);
                }
            }
        }
        let expired_keys: Vec<String> = guard
            .pair_slots
            .iter()
            .filter(|(_, s)| s.expires_at <= now_ms)
            .map(|(k, _)| k.clone())
            .collect();
        for k in expired_keys {
            guard.pair_slots.remove(&k);
            guard.pair_messages.remove(&k);
        }
        if let Some(existing) = guard.pair_slots.get(slot) {
            if existing.app == scope.app()
                && existing.account_id == scope.account()
                && existing.secret_hash == *secret_hash
            {
                return Ok(OpenPairSlotResult::AlreadyOpenSame {
                    expires_at: existing.expires_at,
                });
            }
            return Ok(OpenPairSlotResult::Taken);
        }
        guard.pair_slots.insert(
            slot.to_owned(),
            PairSlotRow {
                slot: slot.to_owned(),
                app: scope.app().to_owned(),
                account_id: scope.account().to_owned(),
                secret_hash: *secret_hash,
                expires_at,
                next_n: 1,
                has_request: false,
            },
        );
        Ok(OpenPairSlotResult::Opened { expires_at })
    }

    async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.pair_slots.get(slot).cloned())
    }

    async fn post_pair_message(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let Some((slot_app, slot_acct)) = guard
            .pair_slots
            .get(input.slot)
            .map(|r| (r.app.clone(), r.account_id.clone()))
        else {
            return Ok(PostPairMessageResult::UnknownSlot);
        };
        if let Ok(slot_scope) = Scope::for_authenticated_principal(&slot_app, &slot_acct) {
            if let Some(cutoff) = input.approver_erase_cutoff_ms {
                if guard.erased.get(&slot_scope).is_some_and(|&t| t >= cutoff) {
                    return Ok(PostPairMessageResult::TokenRevoked);
                }
            }
            if guard.erase_pending.contains_key(&slot_scope) {
                return Ok(PostPairMessageResult::EraseInProgress);
            }
        }
        let Some(slot_row) = guard.pair_slots.get_mut(input.slot) else {
            return Ok(PostPairMessageResult::UnknownSlot);
        };
        if slot_row.expires_at <= input.now_ms {
            return Ok(PostPairMessageResult::Expired);
        }
        if input.kind == "request" && slot_row.has_request {
            return Ok(PostPairMessageResult::RequestExists);
        }
        if slot_row.next_n > input.max_messages {
            return Ok(PostPairMessageResult::MailboxFull);
        }
        let n = slot_row.next_n;
        slot_row.next_n = slot_row.next_n.saturating_add(1);
        if input.kind == "request" {
            slot_row.has_request = true;
        }
        guard
            .pair_messages
            .entry(input.slot.to_owned())
            .or_default()
            .push(PairMessageRow {
                n,
                sender: input.role.to_owned(),
                kind: input.kind.to_owned(),
                body: input.body.to_owned(),
            });
        Ok(PostPairMessageResult::Posted { n })
    }

    async fn get_pair_slot_and_messages(
        &self,
        slot: &str,
        after: u64,
        limit: u64,
    ) -> Result<(Option<PairSlotRow>, Vec<PairMessageRow>)> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let slot_row = guard.pair_slots.get(slot).cloned();
        let limit_usize = usize::try_from(limit).unwrap_or(usize::MAX);
        let msgs = guard
            .pair_messages
            .get(slot)
            .map(|v| {
                v.iter()
                    .filter(|m| m.n > after)
                    .take(limit_usize)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        Ok((slot_row, msgs))
    }

    async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(s) = guard.pair_slots.get_mut(slot) {
            if new_expires_at < s.expires_at {
                s.expires_at = new_expires_at;
            }
        }
        Ok(())
    }

    async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard.pair_messages.remove(slot);
        guard.pair_slots.remove(slot);
        Ok(())
    }

    async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let entry = guard
            .recovery_failures
            .entry(scope.clone())
            .or_insert((0, now_ms));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now_ms;
        Ok(entry.0)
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
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard
            .recovery_tokens
            .retain(|_, t| t.kind != kind || t.expires_at > created_at);
        if !guard.erase_pending.contains_key(scope) {
            guard.recovery_tokens.insert(
                challenge_hex.to_owned(),
                MemoryRecoveryToken {
                    kind: kind.to_owned(),
                    scope: scope.clone(),
                    lookup: lookup.to_owned(),
                    generation: 0,
                    expires_at,
                },
            );
        }
        Ok(guard.recovery.get(scope).map(|r| r.row.webauthn.clone()))
    }

    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let expires_at = match guard.recovery_tokens.get(challenge_hex) {
            Some(tok)
                if tok.kind == kind
                    && &tok.scope == scope
                    && tok.lookup == lookup
                    && tok.expires_at > now_ms =>
            {
                let exp = tok.expires_at;
                guard.recovery_tokens.remove(challenge_hex);
                Some(exp)
            }
            _ => None,
        };
        let Some(exp) = expires_at else {
            return Ok(None);
        };
        let Some(rec) = guard.recovery.get(scope) else {
            return Ok(None);
        };
        if rec.row.state != "active" {
            return Ok(None);
        }
        Ok(Some(RecoveryChallengeConsumed {
            expires_at: exp,
            row: rec.row.clone(),
        }))
    }

    async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(rec) = guard.recovery.get_mut(scope) {
            rec.row.webauthn = webauthn_json.to_owned();
        }
        Ok(())
    }

    async fn store_recovery_session(
        &self,
        scope: &Scope,
        token_hash_hex: &str,
        generation: u64,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<bool> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        guard
            .recovery_tokens
            .retain(|_, t| t.kind != "session" || t.expires_at > now_ms);
        let active_recovery = guard
            .recovery
            .get(scope)
            .is_some_and(|r| r.row.state == "active" && r.row.generation == generation);
        if guard.erase_pending.contains_key(scope) || !active_recovery {
            return Ok(false);
        }
        guard.recovery_tokens.insert(
            token_hash_hex.to_owned(),
            MemoryRecoveryToken {
                kind: "session".to_owned(),
                scope: scope.clone(),
                lookup: String::new(),
                generation,
                expires_at,
            },
        );
        guard.recovery_failures.remove(scope);
        Ok(true)
    }

    async fn lookup_recovery_session(
        &self,
        app: &str,
        token_hash_hex: &str,
        now_ms: i64,
    ) -> Result<Option<RecoverySessionRow>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard
            .recovery_tokens
            .get(token_hash_hex)
            .filter(|t| t.kind == "session" && t.scope.app() == app && t.expires_at > now_ms)
            .map(|t| RecoverySessionRow {
                account_id: t.scope.account().to_owned(),
                generation: t.generation,
            }))
    }

    async fn load_recovery_bundle(&self, scope: &Scope) -> Result<RecoveryBundleData> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let row = guard.recovery.get(scope).map(|r| r.row.clone());
        let mut roster_entries = Vec::new();
        if let Some(list) = guard.rosters.get(scope) {
            for e in list.iter().take(MAX_ROSTER_ENTRIES) {
                roster_entries.push(
                    serde_json::to_string(e)
                        .map_err(|err| ServerError::Encoding(err.to_string()))?,
                );
            }
        }
        Ok(RecoveryBundleData {
            row,
            roster_entries,
        })
    }

    async fn load_recovery_row(&self, scope: &Scope) -> Result<Option<RecoveryRow>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(guard.recovery.get(scope).map(|r| r.row.clone()))
    }

    async fn claim_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<bool> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard.erase_pending.contains_key(scope) {
            return Ok(false);
        }
        let Some(rec) = guard.recovery.get_mut(scope) else {
            return Ok(false);
        };
        if rec.row.state != "active" || rec.row.generation != generation {
            return Ok(false);
        }
        rec.row.state = "claimed".to_owned();
        rec.claimed_at = Some(now_ms);
        Ok(true)
    }

    async fn release_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        claimed_at: i64,
    ) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if let Some(rec) = guard.recovery.get_mut(scope) {
            if rec.row.state == "claimed"
                && rec.row.generation == generation
                && rec.claimed_at == Some(claimed_at)
            {
                rec.row.state = "active".to_owned();
                rec.claimed_at = None;
            }
        }
        Ok(())
    }

    async fn complete_recovery_enroll(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let next_gen = input.generation.saturating_add(1);
        if !guard.erase_pending.contains_key(scope) {
            if let Some(rec) = guard.recovery.get_mut(scope) {
                if rec.row.state == "claimed" && rec.row.generation == input.generation {
                    rec.row.verifier = *input.new_verifier;
                    rec.row.generation = next_gen;
                    rec.row.state = "active".to_owned();
                    rec.row.statements = input.statements_json.to_owned();
                    rec.claimed_at = None;
                }
            }
        }
        guard.recovery_tokens.remove(input.session_token_hash);
        Ok(next_gen)
    }

    async fn register_recovery(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= caller.erase_cutoff_ms)
        {
            return Ok(RegisterRecoveryResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(RegisterRecoveryResult::EraseInProgress);
        }
        let devs = guard.devices.get(scope);
        match caller.device {
            Some(dev) => {
                let active = devs.and_then(|m| m.get(dev)).is_some_and(|r| !r.revoked);
                if !active {
                    return Ok(RegisterRecoveryResult::DeviceRevoked);
                }
            }
            None => {
                if devs.is_some_and(|m| !m.is_empty()) {
                    return Ok(RegisterRecoveryResult::DeviceTokenNeeded);
                }
            }
        }
        let held_gen = guard.recovery.get(scope).map_or(0, |r| r.row.generation);
        if input.generation > held_gen.saturating_add(input.max_step) {
            return Ok(RegisterRecoveryResult::GenerationTooHigh);
        }
        if let Some(existing) = guard.recovery.get_mut(scope) {
            if input.generation < existing.row.generation {
                return Ok(RegisterRecoveryResult::GenerationRegressed);
            }
            existing.row.verifier = *input.verifier;
            existing.row.generation = input.generation;
            existing.row.state = "active".to_owned();
            existing.row.meta = input.meta_json.to_owned();
            if input.replace_webauthn {
                existing.row.webauthn = input.webauthn_json.to_owned();
            }
            existing.claimed_at = None;
        } else {
            guard.recovery.insert(
                scope.clone(),
                MemoryRecoveryRow {
                    row: RecoveryRow {
                        verifier: *input.verifier,
                        generation: input.generation,
                        state: "active".to_owned(),
                        meta: input.meta_json.to_owned(),
                        statements: "[]".to_owned(),
                        webauthn: input.webauthn_json.to_owned(),
                    },
                    claimed_at: None,
                },
            );
        }
        Ok(RegisterRecoveryResult::Registered {
            generation: input.generation,
        })
    }

    async fn load_erase_state(&self, scope: &Scope) -> Result<EraseState> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        Ok(EraseState {
            erased_at: guard.erased.get(scope).copied(),
            erase_pending: guard.erase_pending.contains_key(scope),
        })
    }

    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let entry = guard.erased.entry(scope.clone()).or_insert(now_ms);
        if now_ms > *entry {
            *entry = now_ms;
        }
        let gen = guard.erase_pending.entry(scope.clone()).or_insert(0);
        *gen = gen.saturating_add(1);
        Ok(*gen)
    }

    async fn delete_account_rows(&self, scope: &Scope) -> Result<EraseDbCounts> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let log_ops = guard
            .logs
            .remove(scope)
            .map_or(0, |rows| u64::try_from(rows.len()).unwrap_or(0));
        self.files.erase(scope)?;
        guard.worker_auth.remove(scope);
        guard.log_readers.remove(scope);
        guard.vault_headers.remove(scope);
        guard.rosters.remove(scope);
        guard.devices.remove(scope);
        guard.checkpoints.remove(scope);
        guard.floors.remove(scope);
        guard.rate_limits.retain(|(s, _), _| s != scope);
        let pair_slots_removed: Vec<String> = guard
            .pair_slots
            .iter()
            .filter(|(_, r)| r.app == scope.app() && r.account_id == scope.account())
            .map(|(slot, _)| slot.clone())
            .collect();
        for slot in pair_slots_removed {
            guard.pair_slots.remove(&slot);
            guard.pair_messages.remove(&slot);
        }
        guard.recovery.remove(scope);
        guard
            .recovery_tokens
            .retain(|_, t| !(t.scope.app() == scope.app() && t.scope.account() == scope.account()));
        guard.device_challenges.retain(|_, c| c.scope != *scope);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let acct_prefix = format!("{acct_key}|");
        guard
            .throttles
            .retain(|(_, key, _), _| key != &acct_key && !key.starts_with(&acct_prefix));
        guard.recovery_failures.remove(scope);
        let before_records = guard.records.len();
        guard.records.retain(|(s, _, _), _| s != scope);
        let records =
            u64::try_from(before_records.saturating_sub(guard.records.len())).unwrap_or(0);
        let before_zones = guard.zones.len();
        guard.zones.retain(|(s, _), _| s != scope);
        let zones = u64::try_from(before_zones.saturating_sub(guard.zones.len())).unwrap_or(0);
        // Deliberately leaves `guard.owner` (`v2_deployment_owner`) and `guard.erase_pending`
        // untouched; `clear_erase_pending` clears the pending marker only after the final blob sweep.
        Ok(EraseDbCounts {
            records,
            zones,
            log_ops,
        })
    }

    async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard.erase_pending.get(scope) == Some(&erase_gen) {
            guard.erase_pending.remove(scope);
        }
        Ok(())
    }

    async fn prune_housekeeping(
        &self,
        now_ms: i64,
        erase_marker_ttl_ms: i64,
    ) -> Result<PruneReport> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let hour_cutoff = now_ms.saturating_sub(3_600_000);
        let day_cutoff = now_ms.saturating_sub(86_400_000);
        let erase_cutoff = now_ms.saturating_sub(erase_marker_ttl_ms);

        let before_rate = guard.rate_limits.len();
        guard.rate_limits.retain(|(_, w), _| *w >= hour_cutoff);
        let rate_windows =
            u64::try_from(before_rate.saturating_sub(guard.rate_limits.len())).unwrap_or(0);

        let before_erase = guard.erased.len();
        guard.erased.retain(|_, ts| *ts >= erase_cutoff);
        let erase_markers =
            u64::try_from(before_erase.saturating_sub(guard.erased.len())).unwrap_or(0);

        let expired_slots: Vec<String> = guard
            .pair_slots
            .iter()
            .filter(|(_, r)| r.expires_at < now_ms)
            .map(|(slot, _)| slot.clone())
            .collect();
        let pair_slots = u64::try_from(expired_slots.len()).unwrap_or(0);
        for slot in expired_slots {
            guard.pair_slots.remove(&slot);
            guard.pair_messages.remove(&slot);
        }

        let before_rec_toks = guard.recovery_tokens.len();
        guard.recovery_tokens.retain(|_, t| t.expires_at >= now_ms);
        let rec_removed = before_rec_toks.saturating_sub(guard.recovery_tokens.len());

        let before_dev_ch = guard.device_challenges.len();
        guard
            .device_challenges
            .retain(|_, c| c.expires_at >= now_ms);
        let dev_removed = before_dev_ch.saturating_sub(guard.device_challenges.len());
        let recovery_tokens = u64::try_from(rec_removed.saturating_add(dev_removed)).unwrap_or(0);

        let before_th = guard.throttles.len();
        guard.throttles.retain(|(_, _, w), _| *w >= hour_cutoff);
        let th_removed = before_th.saturating_sub(guard.throttles.len());

        guard
            .auth_once
            .retain(|_, expires_at| *expires_at >= now_ms);
        let level_cutoff = now_ms.saturating_sub(PROOF_LEVEL_MEMORY_MS);
        guard
            .proof_attempts
            .retain(|_, a| a.window_start >= level_cutoff || a.blocked_until >= level_cutoff);

        let before_rf = guard.recovery_failures.len();
        guard
            .recovery_failures
            .retain(|_, (_, last_ms)| *last_ms >= day_cutoff);
        let rf_removed = before_rf.saturating_sub(guard.recovery_failures.len());
        let throttle_rows = u64::try_from(th_removed.saturating_add(rf_removed)).unwrap_or(0);

        Ok(PruneReport {
            rate_windows,
            erase_markers,
            pair_slots,
            recovery_tokens,
            throttle_rows,
        })
    }

    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let entry = guard
            .rate_limits
            .entry((scope.clone(), window_start))
            .or_insert(0);
        *entry = entry.saturating_add(cost);
        Ok(*entry)
    }

    async fn prepare_zone(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        _now_ms: i64,
    ) -> Result<PrepareZoneResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= caller.erase_cutoff_ms)
        {
            return Ok(PrepareZoneResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(PrepareZoneResult::EraseInProgress);
        }
        let devs = guard.devices.get(scope);
        match caller.device {
            Some(dev) => {
                if !devs.is_some_and(|m| m.get(dev).is_some_and(|r| !r.revoked)) {
                    return Ok(PrepareZoneResult::DeviceRevoked);
                }
            }
            None => {
                if devs.is_some_and(|m| !m.is_empty()) {
                    return Ok(PrepareZoneResult::DeviceTokenNeeded);
                }
            }
        }
        let key = (scope.clone(), zone.to_owned());
        if guard.zones.contains_key(&key) {
            return Ok(PrepareZoneResult::AlreadyExists);
        }
        let count = u64::try_from(guard.zones.keys().filter(|(s, _)| s == scope).count())
            .unwrap_or(u64::MAX);
        if count >= max_zones {
            return Ok(PrepareZoneResult::ZoneLimit);
        }
        guard.zones.insert(key, ZoneInfo::default());
        Ok(PrepareZoneResult::Created)
    }

    async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        since: u64,
        limit: usize,
    ) -> Result<Option<(ZoneInfo, Vec<StoredV1Record>)>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let Some(&info) = guard.zones.get(&(scope.clone(), zone.to_owned())) else {
            return Ok(None);
        };
        let mut rows: Vec<StoredV1Record> = guard
            .records
            .iter()
            .filter(|((s, z, _), r)| s == scope && z == zone && r.seq > since)
            .map(|(_, r)| r.clone())
            .collect();
        rows.sort_by_key(|r| r.seq);
        rows.truncate(limit);
        Ok(Some((info, rows)))
    }

    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let Some(&info) = guard.zones.get(&(scope.clone(), zone.to_owned())) else {
            return Ok(None);
        };
        let row = guard
            .records
            .get(&(scope.clone(), zone.to_owned(), name.to_owned()))
            .cloned();
        Ok(Some((info, row)))
    }

    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let info = guard.zones.get(&(scope.clone(), zone.to_owned())).copied();
        let used_bytes = guard
            .records
            .iter()
            .filter(|((s, _, _), _)| s == scope)
            .fold(0u64, |acc, (_, r)| acc.saturating_add(r.size_bytes));
        let mut existing = BTreeMap::new();
        for name in names {
            if let Some(row) = guard
                .records
                .get(&(scope.clone(), zone.to_owned(), name.clone()))
            {
                existing.insert(name.clone(), row.clone());
            }
        }
        Ok(ZoneSavePrefetch {
            zone: info,
            used_bytes,
            existing,
        })
    }

    async fn commit_zone_writes(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        writes: &[PendingZoneWrite],
        _now_ms: i64,
    ) -> Result<ZoneCommitResult> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        if guard
            .erased
            .get(scope)
            .is_some_and(|&t| t >= caller.erase_cutoff_ms)
        {
            return Ok(ZoneCommitResult::TokenRevoked);
        }
        if guard.erase_pending.contains_key(scope) {
            return Ok(ZoneCommitResult::EraseInProgress);
        }
        let devs = guard.devices.get(scope);
        match caller.device {
            Some(dev) => {
                if !devs.is_some_and(|m| m.get(dev).is_some_and(|r| !r.revoked)) {
                    return Ok(ZoneCommitResult::DeviceRevoked);
                }
            }
            None => {
                if devs.is_some_and(|m| !m.is_empty()) {
                    return Ok(ZoneCommitResult::DeviceTokenNeeded);
                }
            }
        }
        let zone_key = (scope.clone(), zone.to_owned());
        let Some(base_seq) = guard.zones.get(&zone_key).map(|z| z.last_seq) else {
            return Ok(ZoneCommitResult::ZoneMissing);
        };
        let mut outcomes = Vec::with_capacity(writes.len());
        for (idx, w) in writes.iter().enumerate() {
            let offset = u64::try_from(idx.saturating_add(1)).unwrap_or(1);
            let seq = base_seq.saturating_add(offset);
            let rec_key = (scope.clone(), zone.to_owned(), w.name.clone());
            let cur = guard.records.get(&rec_key).cloned();
            let outcome = match w.policy {
                ZoneSavePolicy::Overwrite => {
                    let version = cur.as_ref().map_or(1, |r| r.version.saturating_add(1));
                    guard.records.insert(
                        rec_key,
                        StoredV1Record {
                            name: w.name.clone(),
                            record_type: w.record_type.clone(),
                            seq,
                            version,
                            updated_at: w.updated_at,
                            deleted_at: w.deleted_at,
                            enc: w.enc.clone(),
                            r2_key: w.r2_key.clone(),
                            size_bytes: w.size_bytes,
                            compacted_at: None,
                        },
                    );
                    ZoneWriteOutcome::Saved { version, seq }
                }
                ZoneSavePolicy::IfServerUnchanged => match w.expected_version {
                    None => {
                        if cur.is_some() {
                            ZoneWriteOutcome::Lost
                        } else {
                            guard.records.insert(
                                rec_key,
                                StoredV1Record {
                                    name: w.name.clone(),
                                    record_type: w.record_type.clone(),
                                    seq,
                                    version: 1,
                                    updated_at: w.updated_at,
                                    deleted_at: w.deleted_at,
                                    enc: w.enc.clone(),
                                    r2_key: w.r2_key.clone(),
                                    size_bytes: w.size_bytes,
                                    compacted_at: None,
                                },
                            );
                            ZoneWriteOutcome::Saved { version: 1, seq }
                        }
                    }
                    Some(exp) => {
                        if cur.as_ref().is_some_and(|r| r.version == exp) {
                            let version = exp.saturating_add(1);
                            guard.records.insert(
                                rec_key,
                                StoredV1Record {
                                    name: w.name.clone(),
                                    record_type: w.record_type.clone(),
                                    seq,
                                    version,
                                    updated_at: w.updated_at,
                                    deleted_at: w.deleted_at,
                                    enc: w.enc.clone(),
                                    r2_key: w.r2_key.clone(),
                                    size_bytes: w.size_bytes,
                                    compacted_at: None,
                                },
                            );
                            ZoneWriteOutcome::Saved { version, seq }
                        } else {
                            ZoneWriteOutcome::Lost
                        }
                    }
                },
            };
            outcomes.push(outcome);
        }
        if let Some(z) = guard.zones.get_mut(&zone_key) {
            let count = u64::try_from(writes.len()).unwrap_or(0);
            z.last_seq = z.last_seq.saturating_add(count);
        }
        Ok(ZoneCommitResult::Committed(outcomes))
    }

    async fn load_zone_records_by_names(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory store lock poisoned".to_owned()))?;
        let mut out = BTreeMap::new();
        for name in names {
            if let Some(row) = guard
                .records
                .get(&(scope.clone(), zone.to_owned(), name.clone()))
            {
                out.insert(name.clone(), row.clone());
            }
        }
        Ok(out)
    }
}
