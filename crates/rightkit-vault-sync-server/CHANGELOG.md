# Changelog

## Unreleased

- Add native single-binary self-host server behind optional `selfhost` feature (`rightkit-vault-sync-server` binary over `axum 0.8` + `tokio`, `${SELFHOST_DATA_DIR}/shard-0.sqlite`, `${SELFHOST_DATA_DIR}/blobs`, exclusive `.selfhost.lock`, `0o700`/`0o600` Unix permissions, header-read/idle timeouts, concurrent file-upload cap, scheduled housekeeping loop, and bounded `10 s` graceful `SIGINT`/`SIGTERM` shutdown with WAL checkpoint).
- Match `single-owner` free-plan `max_push_ops = 35` default (`40` multi-tenant free, `100` paid), refuse legacy multi-shard / TypeScript `DirBlobStore` directories on startup, and reject newer SQLite `PRAGMA user_version > 5` databases fail-closed.
- Preserve `GET /v1/sync/health` alongside `DELETE /v1/sync/account`; `/v1/sync/zones/...` routes are not yet ported (planned for the next slice for `rightkit-sync` `HttpBackend` / Prana).
- Complete SQLite schema parity with `packages/sync-worker/migrations/0001..0005.sql` (including `zones.floor_seq`, `records.compacted_at`, and all indexes) so existing single-shard TypeScript self-host databases open cleanly with zero data loss.
- Initial Step 1 vertical slice of the portable Rust `rightkit-sync-v2/1` server core: `?Send` `SyncStore` trait, HS256 JWT auth, `GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`, `MemorySyncStore`, and optional `sqlite` `SqliteSyncStore` over the `0003_account_log.sql` schema.
