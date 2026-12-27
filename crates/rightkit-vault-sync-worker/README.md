# rightkit-vault-sync-worker

Cloudflare Workers (`wasm32-unknown-unknown` + D1) host crate over `rightkit-vault-sync-server` implementing `rightkit-sync-v2/1`.

## Step 1 Vertical Slice

- Implements `SyncStore` (`D1SyncStore`) over `worker 0.10.0` `D1Database` targeting `0003_account_log.sql` and `0005_single_owner_claim.sql` tables (`v2_roster`, `v2_devices`, `v2_log`, `erased_accounts`, `v2_deployment_owner`).
- Exposes `#[event(fetch)]` authenticating and admitting requests before reading a bounded request body stream (`MAX_BODY_BYTES`), routing `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log` through `SyncService<D1SyncStore>`.
- Compiles natively as an `rlib` stub for workspace checks while targeting `wasm32-unknown-unknown` (`cdylib`) for Cloudflare Workers deployment.

## Scope & Deliberate Omissions

- **v2-only storage quota:** Legacy v1 `records` table quota accounting is intentionally omitted; storage limits account for `v2_log.bytes_cum`.
- **Single-database binding (`DB_0`):** Multi-shard routing is intentionally omitted; single-owner deployments use one D1 database (`DB_0`).
