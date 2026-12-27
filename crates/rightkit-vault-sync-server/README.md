# rightkit-vault-sync-server

Portable async server core for `rightkit-sync-v2/1`, shared by both the Cloudflare Workers (`wasm32-unknown-unknown` + D1/R2 via `rightkit-vault-sync-worker`) and native single-binary self-host (`sqlite` feature via `rightkit-db`).

## Step 1 Vertical Slice

- Async `?Send` `SyncStore` trait (compatible with Cloudflare Workers `JsFuture` and native SQLite) with batched `load_admission_snapshot` and `load_log_snapshot` queries over materialized `v2_devices` rows (avoiding per-request `v2_roster` replays).
- Async `?Send` `Ed25519Verifier` trait with shared strict canonical + small-order input pre-checks (`check_strict_ed25519_pubkey` / `check_strict_ed25519_inputs`), native `DalekVerifier`, and shared parity test vectors (`ed25519_strict_vectors`).
- `SyncService<S, V>` two-phase admission + execution router (`admit_route` before body read, then `execute_route`) for:
  - `GET /v2/sync/health`
  - `POST /v2/sync/log/push`
  - `GET /v2/sync/log`
- HS256 JWT bearer authentication (`authenticate`) with key rotation (`SYNC_JWT_SECRET` / `SYNC_JWT_SECRET_PREVIOUS`), `erased_accounts` revocation check, device-token enforcement once `v2_devices` is populated, and `DEPLOYMENT_MODE=single-owner` owner binding (`v2_deployment_owner`).
- Exact wire JSON and `0003_account_log.sql` / `0005_single_owner_claim.sql` table parity (`v2_roster`, `v2_devices`, `v2_log`, `erased_accounts`, `v2_deployment_owner`) with `packages/sync-worker`.
- `MemorySyncStore` (always available) and `SqliteSyncStore` (behind optional `sqlite` feature).

## Ed25519 Canonical Encoding Rules

- `check_strict_ed25519_pubkey` and `check_strict_ed25519_inputs` are intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215 point acceptance: in addition to rejecting off-curve points, small-order torsion keys/R points, and non-canonical scalars (`S >= L`), they also reject non-canonical compressed Edwards y-coordinates (`y >= p`, such as the on-curve point `y = p + 3`).
- Running the same pre-check in both `DalekVerifier` and `WebCryptoEd25519Verifier` keeps native and Cloudflare Workers verification behavior identical.
- Device enrolment (`POST /v2/sync/roster` in Slice 1) **must** also enforce `check_strict_ed25519_pubkey` so no device can enrol with a `y >= p` key and subsequently be unable to push.

## Scope & Deliberate Omissions

- **v2-only storage quota:** Account storage quota tracks `v2_log.bytes_cum` only; legacy v1 `records` table quota accounting is intentionally omitted.
- **Single-database routing:** Multi-shard database routing (`DB_1..DB_N`) is intentionally omitted; deployments bind a single database (`DB_0` in Cloudflare Workers or a single SQLite file in self-host).
