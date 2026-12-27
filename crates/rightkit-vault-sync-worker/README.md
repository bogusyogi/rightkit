# rightkit-vault-sync-worker

Cloudflare Workers (`wasm32-unknown-unknown` + D1) host crate over `rightkit-vault-sync-server` implementing `rightkit-sync-v2/1`.

## Step 1 Vertical Slice

- Implements `SyncStore` (`D1SyncStore`) over `worker 0.10.0` `D1Database` targeting the existing `0003_account_log.sql` tables (`v2_roster`, `v2_devices`, `v2_log`).
- Exposes `#[event(fetch)]` routing `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log` through `SyncService<D1SyncStore>`.
- Compiles natively as an `rlib` stub for workspace checks while targeting `wasm32-unknown-unknown` (`cdylib`) for Cloudflare Workers deployment.
