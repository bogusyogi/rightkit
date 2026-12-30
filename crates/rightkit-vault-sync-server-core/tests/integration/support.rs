use async_trait::async_trait;
use data_encoding::HEXLOWER;
use rightkit_vault_sync::{
    Action, DeviceId, DeviceKeys, Hash, OpDraft, OpKind, PairingProof, RosterEntry,
    SignedCheckpoint, SignedOp, SUITE_HYBRID, ZERO_HASH,
};
use rightkit_vault_sync_server_core::auth::mint_test_jwt;
use rightkit_vault_sync_server_core::service::*;
use rightkit_vault_sync_server_core::*;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

pub(crate) const DAY_MS: i64 = 86_400_000;
pub(crate) const DUMMY_VERIFY_KEY: [u8; 32] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
];
pub(crate) const DUMMY_SIGNATURE: [u8; 64] = [
    0x58, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

pub(crate) fn decode_fixed_hex<const N: usize>(raw: &str) -> Option<[u8; N]> {
    let bytes = HEXLOWER.decode(raw.as_bytes()).ok()?;
    bytes.try_into().ok()
}

pub(crate) const SECRET: &str = "test-sync-jwt-secret-0123456789abcdef";

pub(crate) const NOW_MS: i64 = 1_700_000_000_000;

pub(crate) const NOW_S: i64 = 1_700_000_000;

pub(crate) fn test_service(store: MemorySyncStore, cap_bytes: u64) -> SyncService<MemorySyncStore> {
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.max_push_ops = 35;
    cfg.storage_cap_bytes = cap_bytes;
    SyncService::new(store, cfg)
}

pub(crate) fn bearer(account: &str, app: &str, dev: Option<&DeviceId>) -> Result<String> {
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

pub(crate) fn make_op(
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

pub(crate) struct UnavailableVerifier;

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

pub(crate) const CLAIM_SECRET: &str = "claim-secret-0123456789abcdef0123456789abcdef";

pub(crate) fn single_owner_service(store: MemorySyncStore) -> SyncService<MemorySyncStore> {
    let mut apps = BTreeSet::new();
    apps.insert("ward".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.single_owner = true;
    cfg.recovery_app = Some("ward".to_owned());
    cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
    SyncService::new(store, cfg)
}

pub(crate) fn non_canonical_y_p_plus_3() -> [u8; 32] {
    let mut pk = [0xffu8; 32];
    if let Some(first) = pk.first_mut() {
        *first = 0xf0;
    }
    if let Some(last) = pk.last_mut() {
        *last = 0x7f;
    }
    pk
}

pub(crate) fn make_enroll_entry(
    account: &str,
    seq: u64,
    prev_hash: Hash,
    approver: &DeviceKeys,
    subject: &DeviceKeys,
) -> RosterEntry {
    let mut entry = RosterEntry {
        suite: SUITE_HYBRID,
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

pub(crate) fn make_revoke_entry(
    account: &str,
    seq: u64,
    prev_hash: Hash,
    approver: &DeviceKeys,
    subject: &DeviceKeys,
) -> RosterEntry {
    let mut entry = RosterEntry {
        suite: SUITE_HYBRID,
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

pub(crate) struct CountingVerifier {
    pub(crate) calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait(?Send)]
impl Ed25519Verifier for CountingVerifier {
    async fn verify_strict(&self, pub_key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<bool> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        DalekVerifier.verify_strict(pub_key, msg, sig).await
    }

    async fn webauthn_spki_importable(
        &self,
        alg: rightkit_vault_sync_server_core::crypto::WebAuthnAlg,
        spki: &[u8],
    ) -> Result<bool> {
        DalekVerifier.webauthn_spki_importable(alg, spki).await
    }

    async fn verify_webauthn_spki(
        &self,
        alg: rightkit_vault_sync_server_core::crypto::WebAuthnAlg,
        spki: &[u8],
        msg: &[u8],
        sig: &[u8],
    ) -> Result<bool> {
        DalekVerifier
            .verify_webauthn_spki(alg, spki, msg, sig)
            .await
    }
}

pub(crate) fn make_signed_checkpoint(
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

/// Test wrapper stores pass the newer traits straight to the memory store they wrap.
macro_rules! delegate_auth_and_compaction {
    ($store:ty, $field:tt) => {
        #[async_trait::async_trait(?Send)]
        impl rightkit_vault_sync_server_core::worker_auth::AuthStore for $store {
            async fn load_worker_auth(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
            ) -> rightkit_vault_sync_server_core::Result<
                Option<rightkit_vault_sync_server_core::worker_auth::WorkerAuthRecord>,
            > {
                self.$field.load_worker_auth(scope).await
            }
            async fn put_worker_auth(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
                record: &rightkit_vault_sync_server_core::worker_auth::WorkerAuthRecord,
                expected: Option<&[u8; 32]>,
                now_ms: i64,
            ) -> rightkit_vault_sync_server_core::Result<bool> {
                self.$field
                    .put_worker_auth(scope, record, expected, now_ms)
                    .await
            }
            async fn insert_once(
                &self,
                id: &str,
                expires_at_ms: i64,
            ) -> rightkit_vault_sync_server_core::Result<bool> {
                self.$field.insert_once(id, expires_at_ms).await
            }
            async fn take_once(
                &self,
                id: &str,
                now_ms: i64,
            ) -> rightkit_vault_sync_server_core::Result<Option<i64>> {
                self.$field.take_once(id, now_ms).await
            }
            async fn count_proof_attempt(
                &self,
                key: &str,
                now_ms: i64,
            ) -> rightkit_vault_sync_server_core::Result<i64> {
                self.$field.count_proof_attempt(key, now_ms).await
            }
            async fn clear_proof_attempts(
                &self,
                key: &str,
            ) -> rightkit_vault_sync_server_core::Result<()> {
                self.$field.clear_proof_attempts(key).await
            }
            async fn load_vault_header(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
            ) -> rightkit_vault_sync_server_core::Result<Option<String>> {
                self.$field.load_vault_header(scope).await
            }
            async fn put_vault_header(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
                header: &str,
                now_ms: i64,
            ) -> rightkit_vault_sync_server_core::Result<()> {
                self.$field.put_vault_header(scope, header, now_ms).await
            }
        }

        #[async_trait::async_trait(?Send)]
        impl rightkit_vault_sync_server_core::compaction::CompactionStore for $store {
            async fn record_log_reader(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
                device: &rightkit_vault_sync::DeviceId,
            ) -> rightkit_vault_sync_server_core::Result<()> {
                self.$field.record_log_reader(scope, device).await
            }
            async fn load_log_readers(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
            ) -> rightkit_vault_sync_server_core::Result<
                std::collections::BTreeSet<rightkit_vault_sync::DeviceId>,
            > {
                self.$field.load_log_readers(scope).await
            }
            async fn load_log_meta(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
                after: u64,
                through: u64,
                limit: usize,
            ) -> rightkit_vault_sync_server_core::Result<
                Vec<rightkit_vault_sync_server_core::compaction::LogMeta>,
            > {
                self.$field
                    .load_log_meta(scope, after, through, limit)
                    .await
            }
            async fn compact_log_rows(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
                seqs: &[u64],
            ) -> rightkit_vault_sync_server_core::Result<()> {
                self.$field.compact_log_rows(scope, seqs).await
            }
            async fn load_freed_bytes(
                &self,
                scope: &rightkit_vault_sync_server_core::Scope,
            ) -> rightkit_vault_sync_server_core::Result<u64> {
                self.$field.load_freed_bytes(scope).await
            }
        }
    };
}
pub(crate) use delegate_auth_and_compaction;

pub(crate) struct StaleCheckpointStore(pub(crate) MemorySyncStore);

delegate_auth_and_compaction!(StaleCheckpointStore, 0);

#[async_trait(?Send)]
impl SyncStore for StaleCheckpointStore {
    fn file_ledger(&self) -> &dyn rightkit_vault_sync_server_core::ledger::FileLedger {
        self.0.file_ledger()
    }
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
    ) -> Result<rightkit_vault_sync_server_core::store::AdmissionSnapshot> {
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
    ) -> Result<rightkit_vault_sync_server_core::store::RosterPage> {
        self.0.list_roster_page(scope, after, limit).await
    }
    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<rightkit_vault_sync_server_core::store::RosterAppendSnapshot> {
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
    ) -> Result<rightkit_vault_sync_server_core::store::DeviceSessionLookup> {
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
    ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredLogRow>> {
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
    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
        self.0.load_or_create_jwt_secret(candidate, now_ms).await
    }
    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<rightkit_vault_sync_server_core::store::CheckpointPrefetch> {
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
    ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredCheckpointRow>> {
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
    ) -> Result<(
        Option<PairSlotRow>,
        Vec<rightkit_vault_sync_server_core::store::PairMessageRow>,
    )> {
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
            .store_recovery_challenge(scope, kind, challenge_hex, lookup, created_at, expires_at)
            .await
    }
    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryChallengeConsumed>> {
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
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoverySessionRow>> {
        self.0
            .lookup_recovery_session(app, token_hash_hex, now_ms)
            .await
    }
    async fn load_recovery_bundle(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::RecoveryBundleData> {
        self.0.load_recovery_bundle(scope).await
    }
    async fn load_recovery_row(
        &self,
        scope: &Scope,
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryRow>> {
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
    async fn load_erase_state(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::EraseState> {
        self.0.load_erase_state(scope).await
    }
    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        self.0.mark_account_erased(scope, now_ms).await
    }
    async fn delete_account_rows(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::EraseDbCounts> {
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
    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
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
    ) -> Result<
        Option<(
            rightkit_vault_sync_server_core::store::ZoneInfo,
            Vec<StoredV1Record>,
        )>,
    > {
        self.0.fetch_zone_changes(scope, zone, since, limit).await
    }
    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<
        Option<(
            rightkit_vault_sync_server_core::store::ZoneInfo,
            Option<StoredV1Record>,
        )>,
    > {
        self.0.fetch_zone_record(scope, zone, name).await
    }
    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<rightkit_vault_sync_server_core::store::ZoneSavePrefetch> {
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
}

pub(crate) struct SharedMemoryStore(pub(crate) std::sync::Arc<MemorySyncStore>);

delegate_auth_and_compaction!(SharedMemoryStore, 0);

#[async_trait(?Send)]
impl SyncStore for SharedMemoryStore {
    fn file_ledger(&self) -> &dyn rightkit_vault_sync_server_core::ledger::FileLedger {
        self.0.file_ledger()
    }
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
    ) -> Result<rightkit_vault_sync_server_core::store::AdmissionSnapshot> {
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
    async fn bump_throttle(&self, scope_name: &str, key: &str, window_start: i64) -> Result<u64> {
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
    ) -> Result<rightkit_vault_sync_server_core::store::RosterPage> {
        self.0.list_roster_page(scope, after, limit).await
    }
    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<rightkit_vault_sync_server_core::store::RosterAppendSnapshot> {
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
    ) -> Result<rightkit_vault_sync_server_core::store::DeviceSessionLookup> {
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
    ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredLogRow>> {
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
    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
        self.0.load_or_create_jwt_secret(candidate, now_ms).await
    }
    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<rightkit_vault_sync_server_core::store::CheckpointPrefetch> {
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
    ) -> Result<Vec<rightkit_vault_sync_server_core::store::StoredCheckpointRow>> {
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
    ) -> Result<(
        Option<PairSlotRow>,
        Vec<rightkit_vault_sync_server_core::store::PairMessageRow>,
    )> {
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
            .store_recovery_challenge(scope, kind, challenge_hex, lookup, created_at, expires_at)
            .await
    }
    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryChallengeConsumed>> {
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
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoverySessionRow>> {
        self.0
            .lookup_recovery_session(app, token_hash_hex, now_ms)
            .await
    }
    async fn load_recovery_bundle(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::RecoveryBundleData> {
        self.0.load_recovery_bundle(scope).await
    }
    async fn load_recovery_row(
        &self,
        scope: &Scope,
    ) -> Result<Option<rightkit_vault_sync_server_core::store::RecoveryRow>> {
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
    async fn load_erase_state(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::EraseState> {
        self.0.load_erase_state(scope).await
    }
    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        self.0.mark_account_erased(scope, now_ms).await
    }
    async fn delete_account_rows(
        &self,
        scope: &Scope,
    ) -> Result<rightkit_vault_sync_server_core::store::EraseDbCounts> {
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
    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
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
    ) -> Result<
        Option<(
            rightkit_vault_sync_server_core::store::ZoneInfo,
            Vec<StoredV1Record>,
        )>,
    > {
        self.0.fetch_zone_changes(scope, zone, since, limit).await
    }
    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<
        Option<(
            rightkit_vault_sync_server_core::store::ZoneInfo,
            Option<StoredV1Record>,
        )>,
    > {
        self.0.fetch_zone_record(scope, zone, name).await
    }
    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<rightkit_vault_sync_server_core::store::ZoneSavePrefetch> {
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
}
