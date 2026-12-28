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
    env.insert("TOMBSTONE_COMPACT_DAYS".to_owned(), "10".to_owned());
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

    // 4. Device A pulls Device B's update and writes inline + spilled tombstones.
    let inline_tomb_bytes = b"sealed-tombstone-inline".to_vec();
    let spilled_tomb_bytes = vec![0x55u8; 200];
    {
        let a = Arc::clone(&dev_a);
        let expected_v2 = updated_bytes.clone();
        let inline_tomb = inline_tomb_bytes.clone();
        let spilled_tomb = spilled_tomb_bytes.clone();
        let since = token_before_compaction.clone();
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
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
            Ok(())
        })
        .await?
        .map_err(std::io::Error::other)?;
    }

    // 5. Advance clock +11 days (> 10-day threshold) and run scheduled compaction!
    let later_ms = NOW_MS + 11 * DAY_MS;
    clock_val.store(later_ms, Ordering::SeqCst);
    let sched = running.run_scheduled().await?;
    assert_eq!(sched.compacted.compacted, 2);
    assert_eq!(sched.compacted.zones_raised, 1);
    assert_eq!(sched.compacted.blobs_deleted, 1);

    // Refresh JWT for later_ms, then verify Device B's old cursor returns `SyncError::TokenExpired`
    // and replaying from start returns intact inline tombstone + compacted spilled tombstone!
    tok_src.set(mint_v1_jwt(SECRET, "prana", "alice", later_ms / 1000)?);
    {
        let b = Arc::clone(&dev_b);
        let old_tok = token_before_compaction;
        let expected_inline_tomb = inline_tomb_bytes;
        tokio::task::spawn_blocking(move || -> core::result::Result<(), String> {
            let stale = b.fetch_changes(Some(&old_tok));
            if !matches!(stale, Err(SyncError::TokenExpired)) {
                return Err(format!(
                    "expected TokenExpired after compaction, got {stale:?}"
                ));
            }
            let replay = b.fetch_changes(None).map_err(|e| e.to_string())?;
            let inline_rec = replay
                .records
                .iter()
                .find(|r| r.record_name == "tomb:inline")
                .ok_or_else(|| "missing tomb:inline in replay".to_owned())?;
            if inline_rec.get("enc") != Some(&FieldValue::Bytes(expected_inline_tomb)) {
                return Err("inline tombstone enc was altered by compaction".to_owned());
            }
            let spilled_rec = replay
                .records
                .iter()
                .find(|r| r.record_name == "tomb:spilled")
                .ok_or_else(|| "missing tomb:spilled in replay".to_owned())?;
            if spilled_rec.get("enc").is_some() {
                return Err("spilled tombstone enc should be cleared after compaction".to_owned());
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
