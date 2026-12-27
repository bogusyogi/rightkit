# rightkit-vault-sync-server

Portable async server core for `rightkit-sync-v2/1`, shared by both the Cloudflare Workers (`wasm32-unknown-unknown` + D1/R2 via `rightkit-vault-sync-worker`) and native single-binary self-host (`sqlite` feature via `rightkit-db`).

## Implemented Routes (Step 1 + Slice 1 + Slice 2)

- Async `?Send` `SyncStore` trait (compatible with Cloudflare Workers `JsFuture` and native SQLite) with batched `load_admission_snapshot` (including `rate_limits`), `load_log_snapshot`, checkpoint prefetch, pairing mailbox, and recovery queries over materialized `v2_devices` rows (avoiding per-request `v2_roster` replays).
- Async `?Send` `Ed25519Verifier` trait with shared strict canonical + small-order input pre-checks (`check_strict_ed25519_pubkey` / `check_strict_ed25519_inputs`), native `DalekVerifier` (Ed25519 via `ed25519-dalek` plus WebAuthn SPKI ES256/RS256 via `p256`/`rsa`), and shared parity test vectors (`ed25519_strict_vectors`).
- `SyncService<S, V>` two-phase admission + execution router (`admit_route` before body read, then `execute_route`) for:
  - `GET /v2/sync/health`
  - `POST /v2/owner/claim` (single-owner first-device enrolment with constant-time `ENROLMENT_CLAIM_SECRET` check, IP throttling, and atomic `v2_deployment_owner` + `v2_roster` + `v2_devices` commit)
  - `GET /v2/sync/roster` & `POST /v2/sync/roster` (paged roster listing and atomic verified `v2_roster` + `v2_devices` enrol/revoke)
  - `POST /v2/device/challenge` & `POST /v2/device/session` (single-use challenges in `v2_recovery_tokens`, constant-timing Ed25519 verification over `session_bytes`, HS256 device JWT minting)
  - `POST /v2/sync/log/push` & `GET /v2/sync/log`
  - `GET /v2/sync/checkpoints` & `POST /v2/sync/checkpoints` (device checkpoint verification and monotonic conditional `v2_devices` floor updates)
  - `POST /v2/pair/{slot}`, `POST /v2/pair/{slot}/messages`, `GET /v2/pair/{slot}/messages`, & `DELETE /v2/pair/{slot}` (opaque pairing relay mailboxes with constant-time invitation secret checks, single-request enforcement, post-bundle linger shortening, and expired-slot sweeping)
  - `POST /v2/recovery/register`, `POST /v2/recovery/challenge`, `POST /v2/recovery/webauthn/challenge`, `POST /v2/recovery/session`, `POST /v2/recovery/webauthn/session`, `GET /v2/recovery/bundle`, & `POST /v2/recovery/enroll` (recovery code proof + WebAuthn ES256/RS256 SPKI assertions with decoy credential IDs, monotonic `signCount`, per-IP throttling with verify-first per-account failure counting so failed third-party attempts never block valid proofs, single-use challenges/sessions, and atomic claim-and-enroll)
- HS256 JWT bearer authentication (`authenticate`) with key rotation (`SYNC_JWT_SECRET` / `SYNC_JWT_SECRET_PREVIOUS`), `erased_accounts` revocation check, device-token enforcement once `v2_devices` is populated, `DEPLOYMENT_MODE=single-owner` owner binding (`v2_deployment_owner`), and fixed-window per-account (`rate_limits`) and per-IP/account (`v2_throttle`) rate limits returning `429 rate_limited` + `Retry-After`.
- Exact wire JSON and `0001`..`0005` table parity (`rate_limits`, `erased_accounts`, `v2_roster`, `v2_devices`, `v2_log`, `v2_pair_slots`, `v2_pair_messages`, `v2_recovery`, `v2_recovery_tokens`, `v2_throttle`, `v2_deployment_owner`) with `packages/sync-worker`.
- `MemorySyncStore` (always available) and `SqliteSyncStore` (behind optional `sqlite` feature).

## Ed25519 Canonical Encoding Rules

- `check_strict_ed25519_pubkey` and `check_strict_ed25519_inputs` are intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215 point acceptance: in addition to rejecting off-curve points, small-order torsion keys/R points, and non-canonical scalars (`S >= L`), they also reject non-canonical compressed Edwards y-coordinates (`y >= p`, such as the on-curve point `y = p + 3`).
- Running the same pre-check in both `DalekVerifier` and `WebCryptoEd25519Verifier` keeps native and Cloudflare Workers verification behavior identical.
- `POST /v2/owner/claim`, `POST /v2/sync/roster`, `POST /v2/recovery/register`, and `POST /v2/recovery/enroll` all enforce `check_strict_ed25519_pubkey` so no non-canonical `y >= p` key can ever be enrolled or stored as a recovery verifier.

## Scope & Deliberate Omissions

- **v2-only storage quota:** Account storage quota tracks `v2_log.bytes_cum` only; legacy v1 `records` table quota accounting is intentionally omitted.
- **Single-database routing:** Multi-shard database routing (`DB_1..DB_N`) is intentionally omitted; deployments bind a single database (`DB_0` in Cloudflare Workers or a single SQLite file in self-host).
