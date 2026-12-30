//! Real two-device `rightkit-sync` `HttpBackend` integration test over loopback HTTP
//! against the native Rust `rightkit-vault-sync-server` (`selfhost` feature).

#![cfg(all(feature = "selfhost", not(target_arch = "wasm32")))]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

use data_encoding::BASE64URL_NOPAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use rightkit_http::{AddressPolicy, Client as HttpClient, ClientConfig as HttpClientConfig};
use rightkit_sync::http::{HttpBackend, HttpBackendConfig, TokenSource};
use rightkit_sync::{field, Backend, FieldValue, RawRecord, SavePolicy, SyncError, SyncResult};
use rightkit_vault_sync_server::{serve_selfhost_with_clock, ClockFn, SelfHostConfig};
use sha2::Sha256;

const SECRET: &str = "v1-http-backend-test-jwt-secret-0123456789abcdef";
const PUBLIC_ORIGIN: &str = "https://api.example.com";
const NOW_MS: i64 = 1_700_000_000_000;
const DAY_MS: i64 = 86_400_000;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

type HmacSha256 = Hmac<Sha256>;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> core::result::Result<Self, Box<dyn std::error::Error>> {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rk-sync-v1-http-{label}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct StaticTokenSource {
    token: Arc<std::sync::Mutex<String>>,
}

impl StaticTokenSource {
    fn new(token: String) -> Self {
        Self {
            token: Arc::new(std::sync::Mutex::new(token)),
        }
    }

    fn set(&self, next: String) {
        if let Ok(mut guard) = self.token.lock() {
            *guard = next;
        }
    }
}

impl TokenSource for StaticTokenSource {
    fn bearer(&self) -> SyncResult<Option<String>> {
        let guard = self
            .token
            .lock()
            .map_err(|_| SyncError::Persistence("token lock poisoned".to_owned()))?;
        Ok(Some(guard.clone()))
    }

    fn account_scope(&self) -> Option<String> {
        Some("prana-alice-v1-test".to_owned())
    }
}

fn mint_v1_jwt(
    secret: &str,
    app: &str,
    account: &str,
    iat_secs: i64,
) -> core::result::Result<String, Box<dyn std::error::Error>> {
    let header = BASE64URL_NOPAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let exp = iat_secs.saturating_add(3_600);
    let payload_json = serde_json::to_vec(&serde_json::json!({
        "sub": account,
        "app": app,
        "aud": "rightkit-sync",
        "scp": "sync",
        "iat": iat_secs,
        "exp": exp,
    }))?;
    let payload = BASE64URL_NOPAD.encode(&payload_json);
    let signing_input = format!("{header}.{payload}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())?;
    mac.update(signing_input.as_bytes());
    let sig = BASE64URL_NOPAD.encode(&mac.finalize().into_bytes());
    Ok(format!("{signing_input}.{sig}"))
}

fn sealed_record(
    record_type: &str,
    name: &str,
    updated_at_ms: i64,
    deleted_at_ms: Option<i64>,
    enc: Vec<u8>,
    change_tag: Option<&str>,
) -> RawRecord {
    let mut rec = RawRecord::new(record_type, name);
    rec.change_tag = change_tag.map(str::to_owned);
    rec.set(field::UPDATED_AT, FieldValue::Date(updated_at_ms));
    if let Some(d) = deleted_at_ms {
        rec.set(field::DELETED_AT, FieldValue::Date(d));
    }
    rec.set("enc", FieldValue::Bytes(enc));
    rec
}

fn loopback_http_client() -> HttpClient {
    HttpClient::new(
        HttpClientConfig::default()
            .https_only(false)
            .address_policy(AddressPolicy::default().allow_loopback()),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_device_rightkit_sync_http_backend_full_lifecycle(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("two-device")?;
    let clock_val = Arc::new(AtomicI64::new(NOW_MS));
    let clock_ref = Arc::clone(&clock_val);
    let clock: ClockFn = Arc::new(move || clock_ref.load(Ordering::SeqCst));

    let mut env = BTreeMap::new();
    env.insert(
        "SELFHOST_DATA_DIR".to_owned(),
        tmp.path.to_string_lossy().into_owned(),
    );
    env.insert("SELFHOST_HOST".to_owned(), "127.0.0.1".to_owned());
    env.insert("SELFHOST_PORT".to_owned(), "0".to_owned());
    env.insert(
        "SELFHOST_PUBLIC_ORIGIN".to_owned(),
        PUBLIC_ORIGIN.to_owned(),
    );
    env.insert("SYNC_JWT_SECRET".to_owned(), SECRET.to_owned());
    env.insert("ALLOWED_APPS".to_owned(), "prana".to_owned());
    env.insert("BLOB_SPILL_BYTES".to_owned(), "64".to_owned());
    let cfg = SelfHostConfig::from_env_lookup(|k| env.get(k).cloned())?;
    let running = serve_selfhost_with_clock(cfg, clock).await?;
    let base_url = format!("http://{}", running.addr());

    let tok_src = Arc::new(StaticTokenSource::new(mint_v1_jwt(
        SECRET,
        "prana",
        "alice",
        NOW_MS / 1000,
    )?));
    let dev_a = Arc::new(HttpBackend::new(
        loopback_http_client(),
        Arc::clone(&tok_src) as Arc<dyn TokenSource>,
        HttpBackendConfig::new(&base_url, "notes"),
    ));
    let dev_b = Arc::new(HttpBackend::new(
        loopback_http_client(),
        Arc::clone(&tok_src) as Arc<dyn TokenSource>,
        HttpBackendConfig::new(&base_url, "notes"),
    ));

    // 1. Health check + ZoneMissing before prepare + idempotent prepare from both devices.
    {
        let a = Arc::clone(&dev_a);
        let b = Arc::clone(&dev_b);
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            a.health().map_err(|e| e.to_string())?;
            let missing = a.fetch_changes(None);
            if !matches!(missing, Err(SyncError::ZoneMissing)) {
                return Err(format!("expected ZoneMissing, got {missing:?}"));
            }
            a.prepare().map_err(|e| e.to_string())?;
            b.prepare().map_err(|e| e.to_string())?;
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // 2. Device A creates an inline record and a large spilled record (> 64 bytes).
    let small_bytes = b"sealed-small-note-v1".to_vec();
    let large_bytes = vec![0x7au8; 256];
    {
        let a = Arc::clone(&dev_a);
        let small = small_bytes.clone();
        let large = large_bytes.clone();
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            let outcomes = a
                .save_records(
                    &[
                        sealed_record("Note", "note:1", NOW_MS, None, small, None),
                        sealed_record("Note", "note:large", NOW_MS, None, large, None),
                    ],
                    SavePolicy::IfServerUnchanged,
                )
                .map_err(|e| e.to_string())?;
            if outcomes.len() != 2 || outcomes.iter().any(|o| o.result.is_err()) {
                return Err(format!("unexpected save outcomes: {outcomes:?}"));
            }
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // 3. Device B pulls both records, reads spilled record directly, hits CAS conflict, then updates cleanly.
    let updated_bytes = b"sealed-small-note-v2-from-b".to_vec();
    let token_before_compaction: Vec<u8> = {
        let b = Arc::clone(&dev_b);
        let expected_large = large_bytes.clone();
        let next_small = updated_bytes.clone();
        tokio::task::spawn_blocking(move || -> core::result::Result<Vec<u8>, String> {
            let page = b.fetch_changes(None).map_err(|e| e.to_string())?;
            if page.records.len() != 2 || page.more_coming {
                return Err(format!("unexpected initial page: {page:?}"));
            }
            let fetched_large = b
                .fetch_record("note:large")
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "missing note:large".to_owned())?;
            if fetched_large.get("enc") != Some(&FieldValue::Bytes(expected_large)) {
                return Err("spilled record bytes mismatch".to_owned());
            }

            // Stale CAS insert (change_tag = None when record already exists) -> Conflict with server_record.
            let conflict_out = b
                .save_records(
                    &[sealed_record(
                        "Note",
                        "note:1",
                        NOW_MS + 10,
                        None,
                        next_small.clone(),
                        None,
                    )],
                    SavePolicy::IfServerUnchanged,
                )
                .map_err(|e| e.to_string())?;
            let first = conflict_out
                .first()
                .ok_or_else(|| "missing conflict outcome".to_owned())?;
            if !matches!(first.result, Err(SyncError::Conflict)) {
                return Err(format!("expected Conflict, got {first:?}"));
            }
            let tag = first
                .server_record
                .as_ref()
                .and_then(|r| r.change_tag.as_deref())
                .ok_or_else(|| "missing server_record change_tag".to_owned())?
                .to_owned();

            // Retry with server's change_tag -> succeeds!
            let retry_out = b
                .save_records(
                    &[sealed_record(
                        "Note",
                        "note:1",
                        NOW_MS + 11,
                        None,
                        next_small,
                        Some(&tag),
                    )],
                    SavePolicy::IfServerUnchanged,
                )
                .map_err(|e| e.to_string())?;
            if retry_out.first().is_none_or(|o| o.result.is_err()) {
                return Err(format!("expected retry ok, got {retry_out:?}"));
            }
            page.new_token
                .ok_or_else(|| "missing change token".to_owned())
        })
        .await?
        .map_err(std::io::Error::other)?
    };

    // 4. Device A pulls Device B's update and writes inline + spilled tombstones;
    //    Device B also deletes a record (`note:large`) and Device A observes B's deletion!
    let inline_tomb_bytes = b"sealed-tombstone-inline".to_vec();
    let spilled_tomb_bytes = vec![0x55u8; 200];
    let b_delete_tomb_bytes = b"sealed-delete-of-large-from-b".to_vec();
    let token_after_a_tombs: Vec<u8> = {
        let a = Arc::clone(&dev_a);
        let expected_v2 = updated_bytes.clone();
        let inline_tomb = inline_tomb_bytes.clone();
        let spilled_tomb = spilled_tomb_bytes.clone();
        let since = token_before_compaction.clone();
        tokio::task::spawn_blocking(move || -> core::result::Result<Vec<u8>, String> {
            let delta = a.fetch_changes(Some(&since)).map_err(|e| e.to_string())?;
            let rec = delta
                .records
                .iter()
                .find(|r| r.record_name == "note:1")
                .ok_or_else(|| "missing updated note:1 in delta".to_owned())?;
            if rec.get("enc") != Some(&FieldValue::Bytes(expected_v2)) {
                return Err("delta note:1 bytes mismatch".to_owned());
            }

            let tomb_out = a
                .save_records(
                    &[
                        sealed_record(
                            "Note",
                            "tomb:inline",
                            NOW_MS,
                            Some(NOW_MS),
                            inline_tomb,
                            None,
                        ),
                        sealed_record(
                            "Note",
                            "tomb:spilled",
                            NOW_MS,
                            Some(NOW_MS),
                            spilled_tomb,
                            None,
                        ),
                    ],
                    SavePolicy::Overwrite,
                )
                .map_err(|e| e.to_string())?;
            if tomb_out.iter().any(|o| o.result.is_err()) {
                return Err(format!("tombstone save failed: {tomb_out:?}"));
            }
            let after_a = a.fetch_changes(None).map_err(|e| e.to_string())?;
            after_a
                .new_token
                .ok_or_else(|| "missing token after A tombstones".to_owned())
        })
        .await?
        .map_err(std::io::Error::other)?
    };

    // Device B deletes `note:large` and Device A receives that deletion via incremental fetch_changes!
    {
        let b = Arc::clone(&dev_b);
        let a = Arc::clone(&dev_a);
        let del_bytes = b_delete_tomb_bytes.clone();
        let since_a = token_after_a_tombs;
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            let cur = b
                .fetch_record("note:large")
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "missing note:large before B delete".to_owned())?;
            let tag = cur
                .change_tag
                .as_deref()
                .ok_or_else(|| "missing change_tag on note:large".to_owned())?;
            let del_out = b
                .save_records(
                    &[sealed_record(
                        "Note",
                        "note:large",
                        NOW_MS + 20,
                        Some(NOW_MS + 20),
                        del_bytes.clone(),
                        Some(tag),
                    )],
                    SavePolicy::IfServerUnchanged,
                )
                .map_err(|e| e.to_string())?;
            if del_out.first().is_none_or(|o| o.result.is_err()) {
                return Err(format!("Device B delete failed: {del_out:?}"));
            }

            let delta_a = a.fetch_changes(Some(&since_a)).map_err(|e| e.to_string())?;
            let deleted_on_a = delta_a
                .records
                .iter()
                .find(|r| r.record_name == "note:large")
                .ok_or_else(|| {
                    "Device A did not receive Device B's deletion of note:large".to_owned()
                })?;
            if deleted_on_a.get(field::DELETED_AT) != Some(&FieldValue::Date(NOW_MS + 20)) {
                return Err(format!("missing deleted_at on Device A: {deleted_on_a:?}"));
            }
            if deleted_on_a.get("enc") != Some(&FieldValue::Bytes(del_bytes)) {
                return Err("Device B tombstone enc mismatch on Device A".to_owned());
            }
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // 5. Advance clock +365 days far in the future and run scheduled housekeeping:
    //    both inline AND spilled tombstones MUST keep their sealed `enc` intact on replay!
    let later_ms = NOW_MS + 365 * DAY_MS;
    clock_val.store(later_ms, Ordering::SeqCst);
    let _pruned = running.run_scheduled().await?;

    // Refresh JWT for later_ms, then verify Device B's full replay returns BOTH inline and spilled
    // tombstone `enc` payloads intact, and verify `floor_seq` enforcement still returns 410 TokenExpired!
    tok_src.set(mint_v1_jwt(SECRET, "prana", "alice", later_ms / 1000)?);
    {
        let b = Arc::clone(&dev_b);
        let expected_inline_tomb = inline_tomb_bytes;
        let expected_spilled_tomb = spilled_tomb_bytes;
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            let replay = b.fetch_changes(None).map_err(|e| e.to_string())?;
            let inline_rec = replay
                .records
                .iter()
                .find(|r| r.record_name == "tomb:inline")
                .ok_or_else(|| "missing tomb:inline in replay".to_owned())?;
            if inline_rec.get("enc") != Some(&FieldValue::Bytes(expected_inline_tomb)) {
                return Err("inline tombstone enc was altered after run_scheduled".to_owned());
            }
            let spilled_rec = replay
                .records
                .iter()
                .find(|r| r.record_name == "tomb:spilled")
                .ok_or_else(|| "missing tomb:spilled in replay".to_owned())?;
            if spilled_rec.get("enc") != Some(&FieldValue::Bytes(expected_spilled_tomb)) {
                return Err(
                    "spilled tombstone enc MUST remain intact after run_scheduled".to_owned(),
                );
            }
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // Verify `zones.floor_seq` enforcement still answers `410 token_expired` (`SyncError::TokenExpired`)
    // when a zone carries a raised floor (e.g., opened from an existing database with floor_seq > 0).
    {
        let db_path = tmp.path.join("shard-0.sqlite");
        let conn = rightkit_db::rusqlite::Connection::open(&db_path)?;
        conn.execute(
            "UPDATE zones SET floor_seq = last_seq WHERE app = 'prana' AND account_id = 'alice' AND zone = 'notes'",
            [],
        )?;
        drop(conn);

        let b = Arc::clone(&dev_b);
        let old_tok = token_before_compaction;
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            let stale = b.fetch_changes(Some(&old_tok));
            if !matches!(stale, Err(SyncError::TokenExpired)) {
                return Err(format!(
                    "expected TokenExpired for cursor below floor_seq, got {stale:?}"
                ));
            }
            let replay = b.fetch_changes(None).map_err(|e| e.to_string())?;
            if replay.records.is_empty() {
                return Err("expected full replay to succeed after 410 TokenExpired".to_owned());
            }
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // 6. Erase account via `HttpBackend::erase_account()` and confirm old token is now refused!
    {
        let a = Arc::clone(&dev_a);
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            a.erase_account().map_err(|e| e.to_string())?;
            let after_erase = a.fetch_changes(None);
            if after_erase.is_ok() {
                return Err("expected fetch_changes after erase_account to fail".to_owned());
            }
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    running.shutdown().await?;
    Ok(())
}

/// Deterministic BOTH-orders test for concurrent spilled-body overwrites on real SQLite + `FsBlobStore`:
/// - Request X rewrites record `rec:race` with the SAME spilled body `A` (overwrite).
/// - Request Y rewrites record `rec:race` with a NEW spilled body `B` (overwrite), deleting `prev_r2_key` (`K0`) after commit.
/// Because every spill key includes 128 random bits and `put_if_absent` is always executed, X's key
/// `KX` never aliases `K0` and Y deleting `K0` never breaks X's row in either commit order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v1_spilled_overwrite_race_both_orders_on_sqlite(
) -> core::result::Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use data_encoding::BASE64;
    use rightkit_vault_sync::{DeviceId, Hash, Roster, RosterEntry, SignedCheckpoint};
    use rightkit_vault_sync_server::{
        AdmissionSnapshot, AppendRosterResult, AppendRowResult, CallerGuard, CheckpointPrefetch,
        ClaimOwnerResult, CompleteRecoveryEnrollInput, DalekVerifier, DeviceSessionLookup,
        EraseDbCounts, EraseState, FsBlobStore, HttpRequest, LogHead, LogSnapshot, NewLogRow,
        OpenPairSlotResult, PairMessageRow, PairSlotRow, PendingZoneWrite, PostPairMessageInput,
        PostPairMessageResult, PrepareZoneResult, PruneReport, PutCheckpointResult,
        RecoveryBundleData, RecoveryChallengeConsumed, RecoveryRow, RecoverySessionRow,
        RegisterRecoveryInput, RegisterRecoveryResult, Result as ServerResult,
        RosterAppendSnapshot, RosterPage, RosterWriteGuard, Scope, ServiceConfig, SqliteSyncStore,
        StoredCheckpointRow, StoredLogRow, StoredV1Record, SyncService, SyncStore,
        ZoneCommitResult, ZoneInfo, ZoneSavePrefetch,
    };
    use rightkit_vault_sync_server::{AuthStore, CompactionStore, LogMeta, WorkerAuthRecord};
    use tokio::sync::Notify;

    /// Wraps `SqliteSyncStore` so a designated writer pauses right after prefetch (and `put_if_absent`)
    /// until the rival writer has committed and deleted `prev_r2_key`.
    struct HookedSqliteStore {
        inner: SqliteSyncStore,
        gate: Mutex<Option<CommitGate>>,
        lose_answer: std::sync::atomic::AtomicBool,
    }

    struct CommitGate {
        target_len: u64,
        hit_commit: Arc<Notify>,
        allow_commit: Arc<Notify>,
    }

    impl HookedSqliteStore {
        fn new(inner: SqliteSyncStore) -> Self {
            Self {
                inner,
                gate: Mutex::new(None),
                lose_answer: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn arm(&self, target_len: u64) -> (Arc<Notify>, Arc<Notify>) {
            let hit = Arc::new(Notify::new());
            let allow = Arc::new(Notify::new());
            if let Ok(mut g) = self.gate.lock() {
                *g = Some(CommitGate {
                    target_len,
                    hit_commit: Arc::clone(&hit),
                    allow_commit: Arc::clone(&allow),
                });
            }
            (hit, allow)
        }
    }

    #[async_trait(?Send)]
    impl AuthStore for HookedSqliteStore {
        async fn load_worker_auth(&self, scope: &Scope) -> ServerResult<Option<WorkerAuthRecord>> {
            self.inner.load_worker_auth(scope).await
        }
        async fn put_worker_auth(
            &self,
            scope: &Scope,
            record: &WorkerAuthRecord,
            expected: Option<&[u8; 32]>,
            now_ms: i64,
        ) -> ServerResult<bool> {
            self.inner
                .put_worker_auth(scope, record, expected, now_ms)
                .await
        }
        async fn insert_once(&self, id: &str, expires_at_ms: i64) -> ServerResult<bool> {
            self.inner.insert_once(id, expires_at_ms).await
        }
        async fn take_once(&self, id: &str, now_ms: i64) -> ServerResult<Option<i64>> {
            self.inner.take_once(id, now_ms).await
        }
        async fn count_proof_attempt(&self, key: &str, now_ms: i64) -> ServerResult<i64> {
            self.inner.count_proof_attempt(key, now_ms).await
        }
        async fn clear_proof_attempts(&self, key: &str) -> ServerResult<()> {
            self.inner.clear_proof_attempts(key).await
        }
        async fn load_vault_header(&self, scope: &Scope) -> ServerResult<Option<String>> {
            self.inner.load_vault_header(scope).await
        }
        async fn put_vault_header(
            &self,
            scope: &Scope,
            header: &str,
            now_ms: i64,
        ) -> ServerResult<()> {
            self.inner.put_vault_header(scope, header, now_ms).await
        }
    }

    #[async_trait(?Send)]
    impl CompactionStore for HookedSqliteStore {
        async fn record_log_reader(&self, scope: &Scope, device: &DeviceId) -> ServerResult<()> {
            self.inner.record_log_reader(scope, device).await
        }
        async fn load_log_readers(&self, scope: &Scope) -> ServerResult<BTreeSet<DeviceId>> {
            self.inner.load_log_readers(scope).await
        }
        async fn load_log_meta(
            &self,
            scope: &Scope,
            after: u64,
            through: u64,
            limit: usize,
        ) -> ServerResult<Vec<LogMeta>> {
            self.inner.load_log_meta(scope, after, through, limit).await
        }
        async fn compact_log_rows(&self, scope: &Scope, seqs: &[u64]) -> ServerResult<()> {
            self.inner.compact_log_rows(scope, seqs).await
        }
        async fn load_freed_bytes(&self, scope: &Scope) -> ServerResult<u64> {
            self.inner.load_freed_bytes(scope).await
        }
    }

    #[async_trait(?Send)]
    impl SyncStore for HookedSqliteStore {
        fn file_ledger(&self) -> &dyn rightkit_vault_sync_server::FileLedger {
            self.inner.file_ledger()
        }
        async fn load_roster(&self, scope: &Scope) -> ServerResult<Option<Roster>> {
            self.inner.load_roster(scope).await
        }
        async fn load_admission_snapshot(
            &self,
            scope: &Scope,
            caller_device: Option<&DeviceId>,
            check_owner: bool,
            rate_window_start: i64,
            rate_cost: u64,
        ) -> ServerResult<AdmissionSnapshot> {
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
        async fn bump_throttle(
            &self,
            scope_name: &str,
            key: &str,
            window_start: i64,
        ) -> ServerResult<u64> {
            self.inner
                .bump_throttle(scope_name, key, window_start)
                .await
        }
        async fn claim_owner(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
            hash: &Hash,
            entry_json: &str,
            now_ms: i64,
        ) -> ServerResult<ClaimOwnerResult> {
            self.inner
                .claim_owner(scope, entry, hash, entry_json, now_ms)
                .await
        }
        async fn list_roster_page(
            &self,
            scope: &Scope,
            after: u64,
            limit: usize,
        ) -> ServerResult<RosterPage> {
            self.inner.list_roster_page(scope, after, limit).await
        }
        async fn load_roster_append_snapshot(
            &self,
            scope: &Scope,
            entry: &RosterEntry,
        ) -> ServerResult<RosterAppendSnapshot> {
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
        ) -> ServerResult<AppendRosterResult> {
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
        ) -> ServerResult<()> {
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
        ) -> ServerResult<DeviceSessionLookup> {
            self.inner
                .consume_device_challenge(scope, challenge_hex, device, now_ms, check_owner)
                .await
        }
        async fn load_log_snapshot(
            &self,
            scope: &Scope,
            candidate_op_ids: &[String],
        ) -> ServerResult<LogSnapshot> {
            self.inner.load_log_snapshot(scope, candidate_op_ids).await
        }
        async fn load_log_head(&self, scope: &Scope) -> ServerResult<LogHead> {
            self.inner.load_log_head(scope).await
        }
        async fn load_floors(&self, scope: &Scope) -> ServerResult<BTreeMap<DeviceId, u64>> {
            self.inner.load_floors(scope).await
        }
        async fn load_link_at(&self, scope: &Scope, seq: u64) -> ServerResult<Option<Hash>> {
            self.inner.load_link_at(scope, seq).await
        }
        async fn find_op_by_id(
            &self,
            scope: &Scope,
            op_id: &str,
        ) -> ServerResult<Option<(u64, Hash)>> {
            self.inner.find_op_by_id(scope, op_id).await
        }
        async fn append_log_row(
            &self,
            scope: &Scope,
            row: &NewLogRow,
        ) -> ServerResult<AppendRowResult> {
            self.inner.append_log_row(scope, row).await
        }
        async fn read_log_page(
            &self,
            scope: &Scope,
            after_seq: u64,
            limit: usize,
        ) -> ServerResult<Vec<StoredLogRow>> {
            self.inner.read_log_page(scope, after_seq, limit).await
        }
        async fn load_erased_at(&self, scope: &Scope) -> ServerResult<Option<i64>> {
            self.inner.load_erased_at(scope).await
        }
        async fn has_any_device(&self, scope: &Scope) -> ServerResult<bool> {
            self.inner.has_any_device(scope).await
        }
        async fn load_deployment_owner(&self) -> ServerResult<Option<(String, String)>> {
            self.inner.load_deployment_owner().await
        }
        async fn load_or_create_jwt_secret(
            &self,
            candidate: &str,
            now_ms: i64,
        ) -> ServerResult<String> {
            self.inner
                .load_or_create_jwt_secret(candidate, now_ms)
                .await
        }
        async fn load_checkpoint_prefetch(
            &self,
            scope: &Scope,
            cp: &SignedCheckpoint,
        ) -> ServerResult<CheckpointPrefetch> {
            self.inner.load_checkpoint_prefetch(scope, cp).await
        }
        async fn put_checkpoint(
            &self,
            scope: &Scope,
            cp: &SignedCheckpoint,
            body_json: &str,
            erase_cutoff_ms: i64,
            now_ms: i64,
        ) -> ServerResult<PutCheckpointResult> {
            self.inner
                .put_checkpoint(scope, cp, body_json, erase_cutoff_ms, now_ms)
                .await
        }
        async fn list_checkpoints(&self, scope: &Scope) -> ServerResult<Vec<StoredCheckpointRow>> {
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
        ) -> ServerResult<OpenPairSlotResult> {
            self.inner
                .open_pair_slot(scope, caller, slot, secret_hash, now_ms, expires_at)
                .await
        }
        async fn get_pair_slot(&self, slot: &str) -> ServerResult<Option<PairSlotRow>> {
            self.inner.get_pair_slot(slot).await
        }
        async fn post_pair_message(
            &self,
            input: PostPairMessageInput<'_>,
        ) -> ServerResult<PostPairMessageResult> {
            self.inner.post_pair_message(input).await
        }
        async fn get_pair_slot_and_messages(
            &self,
            slot: &str,
            after: u64,
            limit: u64,
        ) -> ServerResult<(Option<PairSlotRow>, Vec<PairMessageRow>)> {
            self.inner
                .get_pair_slot_and_messages(slot, after, limit)
                .await
        }
        async fn shorten_pair_slot_expiry(
            &self,
            slot: &str,
            new_expires_at: i64,
        ) -> ServerResult<()> {
            self.inner
                .shorten_pair_slot_expiry(slot, new_expires_at)
                .await
        }
        async fn delete_pair_slot(&self, slot: &str) -> ServerResult<()> {
            self.inner.delete_pair_slot(slot).await
        }
        async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> ServerResult<u64> {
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
        ) -> ServerResult<Option<String>> {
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
        ) -> ServerResult<Option<RecoveryChallengeConsumed>> {
            self.inner
                .consume_recovery_challenge(scope, kind, challenge_hex, lookup, now_ms)
                .await
        }
        async fn update_recovery_webauthn(
            &self,
            scope: &Scope,
            webauthn_json: &str,
        ) -> ServerResult<()> {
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
        ) -> ServerResult<bool> {
            self.inner
                .store_recovery_session(scope, token_hash_hex, generation, now_ms, expires_at)
                .await
        }
        async fn lookup_recovery_session(
            &self,
            app: &str,
            token_hash_hex: &str,
            now_ms: i64,
        ) -> ServerResult<Option<RecoverySessionRow>> {
            self.inner
                .lookup_recovery_session(app, token_hash_hex, now_ms)
                .await
        }
        async fn load_recovery_bundle(&self, scope: &Scope) -> ServerResult<RecoveryBundleData> {
            self.inner.load_recovery_bundle(scope).await
        }
        async fn load_recovery_row(&self, scope: &Scope) -> ServerResult<Option<RecoveryRow>> {
            self.inner.load_recovery_row(scope).await
        }
        async fn claim_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            now_ms: i64,
        ) -> ServerResult<bool> {
            self.inner
                .claim_recovery_enroll(scope, generation, now_ms)
                .await
        }
        async fn release_recovery_enroll(
            &self,
            scope: &Scope,
            generation: u64,
            claimed_at: i64,
        ) -> ServerResult<()> {
            self.inner
                .release_recovery_enroll(scope, generation, claimed_at)
                .await
        }
        async fn complete_recovery_enroll(
            &self,
            scope: &Scope,
            input: CompleteRecoveryEnrollInput<'_>,
        ) -> ServerResult<u64> {
            self.inner.complete_recovery_enroll(scope, input).await
        }
        async fn register_recovery(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            input: RegisterRecoveryInput<'_>,
        ) -> ServerResult<RegisterRecoveryResult> {
            self.inner.register_recovery(scope, caller, input).await
        }
        async fn load_erase_state(&self, scope: &Scope) -> ServerResult<EraseState> {
            self.inner.load_erase_state(scope).await
        }
        async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> ServerResult<u64> {
            self.inner.mark_account_erased(scope, now_ms).await
        }
        async fn delete_account_rows(&self, scope: &Scope) -> ServerResult<EraseDbCounts> {
            self.inner.delete_account_rows(scope).await
        }
        async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> ServerResult<()> {
            self.inner.clear_erase_pending(scope, erase_gen).await
        }
        async fn prune_housekeeping(
            &self,
            now_ms: i64,
            erase_marker_ttl_ms: i64,
        ) -> ServerResult<PruneReport> {
            self.inner
                .prune_housekeeping(now_ms, erase_marker_ttl_ms)
                .await
        }
        async fn charge_rate_limit(
            &self,
            scope: &Scope,
            window_start: i64,
            cost: u64,
        ) -> ServerResult<u64> {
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
        ) -> ServerResult<PrepareZoneResult> {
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
        ) -> ServerResult<Option<(ZoneInfo, Vec<StoredV1Record>)>> {
            self.inner
                .fetch_zone_changes(scope, zone, since, limit)
                .await
        }
        async fn fetch_zone_record(
            &self,
            scope: &Scope,
            zone: &str,
            name: &str,
        ) -> ServerResult<Option<(ZoneInfo, Option<StoredV1Record>)>> {
            self.inner.fetch_zone_record(scope, zone, name).await
        }
        async fn load_zone_save_prefetch(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> ServerResult<ZoneSavePrefetch> {
            self.inner.load_zone_save_prefetch(scope, zone, names).await
        }
        async fn commit_zone_writes(
            &self,
            scope: &Scope,
            caller: CallerGuard<'_>,
            zone: &str,
            writes: &[PendingZoneWrite],
            now_ms: i64,
        ) -> ServerResult<ZoneCommitResult> {
            let pause = {
                let mut g = self
                    .gate
                    .lock()
                    .map_err(|_| rightkit_vault_sync_server::ServerError::Corrupt)?;
                let matches = g.as_ref().is_some_and(|gate| {
                    writes
                        .first()
                        .is_some_and(|w| w.size_bytes == gate.target_len)
                });
                if matches {
                    g.take()
                } else {
                    None
                }
            };
            if let Some(gate) = pause {
                gate.hit_commit.notify_one();
                gate.allow_commit.notified().await;
            }
            let done = self
                .inner
                .commit_zone_writes(scope, caller, zone, writes, now_ms)
                .await;
            if self.lose_answer.swap(false, Ordering::SeqCst) {
                return Err(rightkit_vault_sync_server::ServerError::Storage(
                    "the answer to the commit was lost".to_owned(),
                ));
            }
            done
        }
        async fn load_zone_records_by_names(
            &self,
            scope: &Scope,
            zone: &str,
            names: &[String],
        ) -> ServerResult<BTreeMap<String, StoredV1Record>> {
            self.inner
                .load_zone_records_by_names(scope, zone, names)
                .await
        }
    }

    let tmp = TempDir::new("spill-race-sqlite")?;
    let db_path = tmp.path.join("shard-0.sqlite");
    let blobs_dir = tmp.path.join("blobs");
    let store = HookedSqliteStore::new(SqliteSyncStore::open(&db_path)?);
    let blobs = FsBlobStore::open(&blobs_dir)?;

    let mut apps = BTreeSet::new();
    apps.insert("prana".to_owned());
    let mut cfg = ServiceConfig::new(SECRET, apps);
    cfg.blob_spill_bytes = 32;
    let svc = Arc::new(SyncService::with_verifier_and_blobs(
        store,
        cfg,
        DalekVerifier,
        blobs,
    ));
    let auth = format!(
        "Bearer {}",
        mint_v1_jwt(SECRET, "prana", "alice", NOW_MS / 1000)?
    );

    assert_eq!(
        svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        })
        .await
        .status,
        200
    );

    let body_a = vec![b'A'; 128];
    let body_b = vec![b'B'; 160];
    let body_a_b64 = BASE64.encode(&body_a);
    let body_b_b64 = BASE64.encode(&body_b);

    let make_save = |payload_b64: &str,
                     ts: i64|
     -> core::result::Result<HttpRequest, Box<dyn std::error::Error>> {
        Ok(HttpRequest {
            method: "POST".to_owned(),
            path: "/v1/sync/zones/main/save".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "policy": "overwrite",
                "records": [{
                    "name": "rec:race",
                    "type": "Blob",
                    "updated_at": ts,
                    "enc": payload_b64,
                }]
            }))?,
            now_ms: ts,
            ..HttpRequest::default()
        })
    };

    // Seed initial spilled record with body A (key K0).
    assert_eq!(
        svc.handle_request(make_save(&body_a_b64, NOW_MS)?)
            .await
            .status,
        200
    );

    // Order 1: X (same body A) prefetches K0 and stages fresh key KX, pauses before commit;
    //          Y (new body B) runs completely (commits KY and deletes K0!);
    //          X resumes and commits KX (winning the row!).
    //          Under deterministic keys, X skipped put and row now points to deleted K0.
    //          Under 128-bit random keys + always-put, KX != K0 so changes & get succeed with body A!
    let (hit_x, allow_x) = svc.store().arm(u64::try_from(body_a.len())?);
    let req_x1 = make_save(&body_a_b64, NOW_MS + 1)?;
    let req_y1 = make_save(&body_b_b64, NOW_MS + 2)?;
    let fut_x1 = svc.handle_request(req_x1);
    let fut_y1 = async {
        hit_x.notified().await;
        let resp_y = svc.handle_request(req_y1).await;
        allow_x.notify_one();
        resp_y
    };
    let (resp_x1, resp_y1) = tokio::join!(fut_x1, fut_y1);
    assert_eq!(resp_x1.status, 200);
    assert_eq!(resp_y1.status, 200);

    let changes_1 = svc
        .handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 3,
            ..HttpRequest::default()
        })
        .await;
    assert_eq!(
        changes_1.status, 200,
        "changes page must not fail after Order 1 race"
    );
    let ch1_json: serde_json::Value = serde_json::from_slice(&changes_1.body)?;
    assert_eq!(
        ch1_json.pointer("/records/0/enc"),
        Some(&serde_json::json!(body_a_b64))
    );

    // Order 2 (reverse): Y (new body B) prefetches KX and stages KY, pauses before commit;
    //                    X (same body A) runs completely (commits KX2 and deletes KX!);
    //                    Y resumes and commits KY (winning the row!).
    //                    Changes & get must succeed with body B!
    let (hit_y, allow_y) = svc.store().arm(u64::try_from(body_b.len())?);
    let req_y2 = make_save(&body_b_b64, NOW_MS + 4)?;
    let req_x2 = make_save(&body_a_b64, NOW_MS + 5)?;
    let fut_y2 = svc.handle_request(req_y2);
    let fut_x2 = async {
        hit_y.notified().await;
        let resp_x = svc.handle_request(req_x2).await;
        allow_y.notify_one();
        resp_x
    };
    let (resp_y2, resp_x2) = tokio::join!(fut_y2, fut_x2);
    assert_eq!(resp_y2.status, 200);
    assert_eq!(resp_x2.status, 200);

    let changes_2 = svc
        .handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 6,
            ..HttpRequest::default()
        })
        .await;
    assert_eq!(
        changes_2.status, 200,
        "changes page must not fail after Order 2 race"
    );
    let ch2_json: serde_json::Value = serde_json::from_slice(&changes_2.body)?;
    assert_eq!(
        ch2_json.pointer("/records/0/enc"),
        Some(&serde_json::json!(body_b_b64))
    );

    let get_2 = svc
        .handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/records/rec%3Arace".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS + 7,
            ..HttpRequest::default()
        })
        .await;
    assert_eq!(get_2.status, 200);
    let get2_json: serde_json::Value = serde_json::from_slice(&get_2.body)?;
    assert_eq!(
        get2_json.pointer("/record/enc"),
        Some(&serde_json::json!(body_b_b64))
    );

    // The database commits body A but its answer is lost: the row names the new body, so it must stay.
    svc.store().lose_answer.store(true, Ordering::SeqCst);
    let lost = svc
        .handle_request(make_save(&body_a_b64, NOW_MS + 8)?)
        .await;
    assert_eq!(lost.status, 500);
    let changes_3 = svc
        .handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v1/sync/zones/main/changes".to_owned(),
            authorization: Some(auth),
            now_ms: NOW_MS + 9,
            ..HttpRequest::default()
        })
        .await;
    assert_eq!(changes_3.status, 200);
    let ch3_json: serde_json::Value = serde_json::from_slice(&changes_3.body)?;
    assert_eq!(
        ch3_json.pointer("/records/0/enc"),
        Some(&serde_json::json!(body_a_b64))
    );
    Ok(())
}
