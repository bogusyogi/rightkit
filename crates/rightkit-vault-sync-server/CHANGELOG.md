# Changelog

## Unreleased

- Initial Step 1 vertical slice of the portable Rust `rightkit-sync-v2/1` server core: `?Send` `SyncStore` trait, HS256 JWT auth, `GET /v2/sync/health`, `POST /v2/sync/log/push`, `GET /v2/sync/log`, `MemorySyncStore`, and optional `sqlite` `SqliteSyncStore` over the `0003_account_log.sql` schema.
