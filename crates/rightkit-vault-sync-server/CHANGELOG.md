# Changelog

## 0.3.3 (unreleased)

- Needs `rightkit-vault-sync` 0.4.0.

## 0.3.2

- Serves `POST /v2/sync/batch` (`rightkit-vault-sync-server-core` 0.2.2).
- The self-hosted server has the live line.

## 0.3.1

- Re-exports `AppProfile`, `PRANA`, `WARD` and the `_in` transcripts.

## 0.3.0

- Breaking (`SyncStore`): requires `AuthStore` and `CompactionStore`; `AdmittedRoute::PullLog` gained `device`, `LogSnapshot` gained `freed_bytes` and `compaction_tried`, `Principal` gained `proof`, `ServiceConfig` gained `ticket_public_key`. SQLite schema 11.
- Browser sign-in for single-owner deployments: `POST /v2/auth/challenge`, `/prove`, `/rotate`, `/header`, `/recover`, `/enroll`, access and recovery tickets (`ACCESS_TICKET_PUBLIC_KEY`), optional `worker_auth` on `POST /v2/owner/claim`, a read-only proof session, and a failed-proof throttle.
- Log compaction: a push that would pass `ACCOUNT_STORAGE_CAP_BYTES` first drops the ciphertext of superseded operations that every active device has confirmed and whose client pulls with `compacted=1`; the cap counts what is left.

## 0.2.1

- The protocol core moved to `rightkit-vault-sync-server-core`; this crate re-exports it under the same paths and keeps the SQLite store and self-host server. No API removals.

## 0.2.0

- Breaking (`SyncStore`): added required `load_or_create_jwt_secret` method and schema version 7 (`v2_deployment_secrets`) for single-owner self-generated JWT signing secrets.
- Added `ServiceConfig.owner_root_sign_key` (`OWNER_ROOT_SIGN_KEY`) for zero-secret single-owner `POST /v2/owner/claim` verification, and optional `claimed: bool` on `GET /v2/sync/health` in single-owner deployments.
- Added shared transactional `migrations` module (`MigrationBatchExecutor`, `run_migrations_once`, `split_sql_statements`) with simultaneous-first-request and Wrangler `d1_migrations` takeover tests.

## 0.1.0

- Fix: a second upload of an id that overlapped the first no longer turns the stored file's ledger row back into a reservation, so it stays listed and counted when the second upload fails.
- File uploads reserve space in a durable ledger (schema 6) instead of listing every blob; `GET /v2/files` takes `limit`/`cursor` and has no 1,000-file cap (`FILE_STORAGE_CAP_COUNT`, default 100,000); `FILE_CLASS_TTL_DAYS` expires files uploaded with `?class=`; `log_safe_point` reports the position every active device confirmed (nothing is removed yet). `is_within_quota_rank` is removed.
- Security: `rsa` 0.10, which fixes RUSTSEC-2023-0071. This crate only verifies passkey signatures, so it was not exposed. A passkey with an RSA key under 1024 bits is now refused.

- Retire legacy TypeScript `packages/sync-worker` (including its Node/SQLite self-host `backup.ts` export/restore CLI); native self-host deployments are backed up and restored by stopping `rightkit-vault-sync-server` and copying `${SELFHOST_DATA_DIR}` (`shard-0.sqlite` + `blobs/`).
- Remove `DEFAULT_RECOVERY_APP = "rightpass"`: `ServiceConfig.recovery_app` is now `Option<String>` and fails closed (`403 app_not_allowed`) when `RECOVERY_APP` is unset or empty; `POST /v2/owner/claim` returns `503 auth_not_configured` when `SYNC_JWT_SECRET` is empty before checking `ENROLMENT_CLAIM_SECRET`.
- Port full `rightkit-sync-http/1` zones & records routes (`POST /v1/sync/zones/{zone}`, `GET /v1/sync/zones/{zone}/changes`, `GET /v1/sync/zones/{zone}/records/{name}`, `POST /v1/sync/zones/{zone}/save`) across `MemorySyncStore`, `SqliteSyncStore`, and `D1SyncStore`, including CAS `if_server_unchanged` / `overwrite`, per-record rate-limit accounting, large-body `BlobStore` spill (`BLOB_SPILL_BYTES`) with unique 128-bit random keys and erase-safe rollback, and `zones.floor_seq` `410 token_expired` enforcement (tombstones always retain their sealed `enc` body).
- Harden native self-host carrier (`selfhost` feature): re-arm header-read timeout on every request of a keep-alive connection, close unauthenticated connections after `60 s` (`DEFAULT_UNAUTH_CONN_TIMEOUT`), bound `housekeeping_task` shutdown wait to the drain timeout, and check `PRAGMA user_version` read-only in `SqliteSyncStore::open` before switching to WAL mode.
- Add clock-driven HTTP tests (token/challenge expiry and verify-first recovery anti-DoS), real two-device `rightkit-sync` `HttpBackend` loopback HTTP test, and real `rightkit-vault-sync` `HttpSyncServer::with_device_session` loopback HTTP test covering bootstrap, pairing, revocation, and recovery enrolment.
- Add native single-binary self-host server behind optional `selfhost` feature (`rightkit-vault-sync-server` binary over `axum 0.8` + `tokio`, `${SELFHOST_DATA_DIR}/shard-0.sqlite`, `${SELFHOST_DATA_DIR}/blobs`, exclusive `.selfhost.lock`, `0o700`/`0o600` Unix permissions, header-read/idle timeouts, concurrent file-upload cap, scheduled housekeeping loop, and bounded `10 s` graceful `SIGINT`/`SIGTERM` shutdown with WAL checkpoint).
- Match `single-owner` free-plan `max_push_ops = 35` default (`40` multi-tenant free, `100` paid), refuse legacy multi-shard / TypeScript `DirBlobStore` directories on startup, and reject newer SQLite `PRAGMA user_version > 5` databases fail-closed.
- Complete SQLite schema parity with `packages/sync-worker/migrations/0001..0005.sql` (including `zones.floor_seq`, `records.compacted_at`, and all indexes) so existing single-shard TypeScript self-host databases open cleanly with zero data loss.
- Initial Step 1 vertical slice of the portable Rust `rightkit-sync-v2/1` server core: `?Send` `SyncStore` trait, HS256 JWT auth, `GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`, `MemorySyncStore`, and optional `sqlite` `SqliteSyncStore` over the `0003_account_log.sql` schema.
