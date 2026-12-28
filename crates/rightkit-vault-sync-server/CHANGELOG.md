# Changelog

## Unreleased

- Add native single-binary self-host server behind optional `selfhost` feature (`rightkit-vault-sync-server` binary over `axum 0.8` + `tokio`, `${SELFHOST_DATA_DIR}/shard-0.sqlite`, `${SELFHOST_DATA_DIR}/blobs`, scheduled housekeeping loop, and graceful `SIGINT`/`SIGTERM` shutdown with WAL checkpoint).
- Preserve `GET /v1/sync/health` alongside `DELETE /v1/sync/account`; legacy `/v1/sync/zones/...` routes are intentionally omitted because no application calls them.
- Complete SQLite schema parity with `packages/sync-worker/migrations/0001..0005.sql` (including `zones.floor_seq`, `records.compacted_at`, and all indexes) so existing TypeScript self-host databases open cleanly with zero data loss.
- Initial Step 1 vertical slice of the portable Rust `rightkit-sync-v2/1` server core: `?Send` `SyncStore` trait, HS256 JWT auth, `GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`, `MemorySyncStore`, and optional `sqlite` `SqliteSyncStore` over the `0003_account_log.sql` schema.
