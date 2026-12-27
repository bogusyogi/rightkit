# rightkit-vault-sync-server

Portable async server core for `rightkit-sync-v2/1`, shared by both the Cloudflare Workers (`wasm32-unknown-unknown` + D1/R2 via `rightkit-vault-sync-worker`) and native single-binary self-host (`sqlite` feature via `rightkit-db`).

## Step 1 Vertical Slice

- Async `?Send` `SyncStore` trait (compatible with Cloudflare Workers `JsFuture` and native SQLite).
- `SyncService<S>` HTTP router and handlers for:
  - `GET /v2/sync/health`
  - `POST /v2/sync/log/push`
  - `GET /v2/sync/log`
- HS256 JWT bearer authentication (`authenticate`) with key rotation (`SYNC_JWT_SECRET` / `SYNC_JWT_SECRET_PREVIOUS`).
- Exact wire JSON and `0003_account_log.sql` table parity (`v2_roster`, `v2_devices`, `v2_log`) with `packages/sync-worker`.
- `MemorySyncStore` (always available) and `SqliteSyncStore` (behind optional `sqlite` feature).
