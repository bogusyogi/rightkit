# rightkit-vault-sync-server

Portable async server core for `rightkit-sync-v2/1`, shared by both the Cloudflare Workers (`wasm32-unknown-unknown` + D1/R2 via `rightkit-vault-sync-worker`) and native single-binary self-host (`sqlite` feature via `rightkit-db`).

## Implemented Routes (Step 1 + Slice 1 + Slice 2 + Slice 3 + Slice 4a + Slice 4c)

- Async `?Send` `SyncStore` trait (compatible with Cloudflare Workers `JsFuture` and native SQLite) with batched `load_admission_snapshot` (including `rate_limits`), `load_log_snapshot`, checkpoint prefetch, pairing mailbox, recovery, v1 zone/record storage, account erase, and scheduled housekeeping queries over materialized `v2_devices` rows (avoiding per-request `v2_roster` replays).
- Async `?Send` `BlobStore` trait with `NoopBlobStore` (fails closed `503 blob_store_unavailable`, deletes `0` blobs on erase), `MemoryBlobStore` (tests), and `FsBlobStore` (native atomic temp-file + hard-link no-overwrite commit, strict key/prefix path-traversal rejection, SHA-256 verification), shared by `/v2/files*` attachments and large v1 spilled records (`> BLOB_SPILL_BYTES`).
- Async `?Send` `Ed25519Verifier` trait with shared strict canonical + small-order input pre-checks (`check_strict_ed25519_pubkey` / `check_strict_ed25519_inputs`), native `DalekVerifier` (Ed25519 via `ed25519-dalek` plus WebAuthn SPKI ES256/RS256 via `p256`/`rsa`), and shared parity test vectors (`ed25519_strict_vectors`).
- `SyncService<S, V, B>` two-phase admission + execution router (`admit_route` / `admit_route_with_headers` before body read, then `execute_route`) plus strict single-origin CORS (`WEB_ORIGINS`) and scheduled housekeeping (`run_scheduled`) for:
  - `GET /v1/sync/health` (unauthenticated health probe returning `rightkit-sync-http/1` and `max_save_records`)
  - `POST /v1/sync/zones/{zone}`, `GET /v1/sync/zones/{zone}/changes?since=&limit=`, `GET /v1/sync/zones/{zone}/records/{name}`, & `POST /v1/sync/zones/{zone}/save` (full `rightkit-sync-http/1` zone & record store for `rightkit-sync` `HttpBackend` / Prana and `rightkit-vault-sync` key wraps, with 16-zone cap, CAS `if_server_unchanged` / `overwrite`, per-record rate-limit accounting, large-body `BlobStore` spill with unique 128-bit random keys, and `zones.floor_seq` `410 token_expired` enforcement; tombstones always retain their sealed `enc` body)
  - `GET /v2/sync/health`
  - `POST /v2/owner/claim` (single-owner first-device enrolment with constant-time `ENROLMENT_CLAIM_SECRET` check, IP throttling, and atomic `v2_deployment_owner` + `v2_roster` + `v2_devices` commit)
  - `GET /v2/sync/roster` & `POST /v2/sync/roster` (paged roster listing and atomic verified `v2_roster` + `v2_devices` enrol/revoke)
  - `POST /v2/device/challenge` & `POST /v2/device/session` (single-use challenges in `v2_recovery_tokens`, constant-timing Ed25519 verification over `session_bytes`, HS256 device JWT minting)
  - `POST /v2/sync/log/push` & `GET /v2/sync/log`
  - `GET /v2/sync/checkpoints` & `POST /v2/sync/checkpoints` (device checkpoint verification and monotonic conditional `v2_devices` floor updates)
  - `POST /v2/pair/{slot}`, `POST /v2/pair/{slot}/messages`, `GET /v2/pair/{slot}/messages`, & `DELETE /v2/pair/{slot}` (opaque pairing relay mailboxes with constant-time invitation secret checks, single-request enforcement, post-bundle linger shortening, and expired-slot sweeping)
  - `POST /v2/recovery/register`, `POST /v2/recovery/challenge`, `POST /v2/recovery/webauthn/challenge`, `POST /v2/recovery/session`, `POST /v2/recovery/webauthn/session`, `GET /v2/recovery/bundle`, & `POST /v2/recovery/enroll` (recovery code proof + WebAuthn ES256/RS256 SPKI assertions with decoy credential IDs, monotonic `signCount`, per-IP throttling with verify-first per-account failure counting so failed third-party attempts never block valid proofs, single-use challenges/sessions, and atomic claim-and-enroll)
  - `GET /v2/files`, `GET /v2/files/{id}`, `POST /v2/files/{id}`, & `POST /v2/files/delete` (sealed file storage with 50 MiB + framing cap, `x-rightkit-sha256` verification, idempotent upload even at quota, `409 file_exists` conflict detection, and `FILE_STORAGE_CAP_BYTES` / 1000-file quotas)
  - `DELETE /v1/sync/account` (confirmed idempotent account erase supporting `act: "erase"` tokens, double blob sweep, atomic database row deletion, and `erased_accounts` token revocation)
- HS256 JWT bearer authentication (`authenticate`) with key rotation (`SYNC_JWT_SECRET` / `SYNC_JWT_SECRET_PREVIOUS`), `act: "erase"` scope isolation (`403 erase_only` on non-erase routes), `erased_accounts` revocation check, device-token enforcement once `v2_devices` is populated, `DEPLOYMENT_MODE=single-owner` owner binding (`v2_deployment_owner`), and fixed-window per-account (`rate_limits`) and per-IP/account (`v2_throttle`) rate limits returning `429 rate_limited` + `Retry-After`.
- Strict CORS (`WEB_ORIGINS`) on `/v2/` routes only: accepts bare `https://` origins (or `http://` loopback only), fails closed to empty in `single-owner` mode when more than one origin or any invalid origin is supplied, never reflects arbitrary `Origin` or emits `*` / `Access-Control-Allow-Credentials`, never emits `Access-Control-Allow-Origin` for the API's own origin, adds `Vary: Origin` whenever `WEB_ORIGINS` is configured, and answers matching `OPTIONS /v2/*` preflights with `204` before authentication.
- Canonical wire JSON and `0001`..`0005` table schema (`zones`, `records`, `rate_limits`, `erased_accounts`, `v2_roster`, `v2_devices`, `v2_log`, `v2_pair_slots`, `v2_pair_messages`, `v2_recovery`, `v2_recovery_tokens`, `v2_throttle`, `v2_deployment_owner`) shared with `rightkit-vault-sync-worker/migrations/`.
- `MemorySyncStore` (always available) and `SqliteSyncStore` (behind optional `sqlite` feature).

## Post-Erase Single-Owner Lock & Half-Done Erase Policy

- `DELETE /v1/sync/account` atomically writes both `erased_accounts` and an `erase_pending` marker before deleting blobs and database rows, and clears `erase_pending` **only** after both database deletion and the second blob sweep succeed.
- If an erase is interrupted mid-way (for example, Worker timeout or transient blob error), `erase_pending` persists (and is never removed by scheduled housekeeping), refusing all non-erase traffic—even newly minted tokens (`iat > erased_at`)—with `409 erase_in_progress`. Retrying `DELETE /v1/sync/account` finishes any remaining cleanup and clears `erase_pending`.
- `DELETE /v1/sync/account` **deliberately leaves `v2_deployment_owner` intact**. A single-owner deployment remains locked against `POST /v2/owner/claim` (`409 deployment_already_claimed`) after an API erase; reopening claim requires an explicit local operator database reset.

## Ed25519 Canonical Encoding Rules

- `check_strict_ed25519_pubkey` and `check_strict_ed25519_inputs` are intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215 point acceptance: in addition to rejecting off-curve points, small-order torsion keys/R points, and non-canonical scalars (`S >= L`), they also reject non-canonical compressed Edwards y-coordinates (`y >= p`, such as the on-curve point `y = p + 3`).
- Running the same pre-check in both `DalekVerifier` and `WebCryptoEd25519Verifier` keeps native and Cloudflare Workers verification behavior identical.
- `POST /v2/owner/claim`, `POST /v2/sync/roster`, `POST /v2/recovery/register`, and `POST /v2/recovery/enroll` all enforce `check_strict_ed25519_pubkey` so no non-canonical `y >= p` key can ever be enrolled or stored as a recovery verifier.

## One Deployment Per App

The same `rightkit-vault-sync-server` core and binary (and `rightkit-vault-sync-worker` bundle) serve every RightKit app, but each app (for example Ward or Prana) runs its **own independent deployment** with dedicated secrets (`SYNC_JWT_SECRET`, `ENROLMENT_CLAIM_SECRET`), database (`DB_0` or `shard-0.sqlite`), blob store (`BLOBS` or `blobs/`), and `WEB_ORIGINS`.

## Native Self-Host Binary (`selfhost` feature)

Enabling `--features selfhost` builds the standalone `rightkit-vault-sync-server` HTTP binary over `axum 0.8` + `tokio`, `SqliteSyncStore`, `FsBlobStore`, and `DalekVerifier` without affecting the `wasm32` Cloudflare Workers build.

### Storage Layout, Permissions & TS Migration Compatibility

- Opens `${SELFHOST_DATA_DIR}/shard-0.sqlite` via `SqliteSyncStore::open` (WAL with fallback, `DurabilityProfile::Full`, `busy_timeout`, `PRAGMA user_version = 5`, refusing any database with `user_version > 5`) and `${SELFHOST_DATA_DIR}/blobs/` via `FsBlobStore::open` (with upfront hard-link support probe).
- Holds an exclusive OS lock on `${SELFHOST_DATA_DIR}/.selfhost.lock` (`0o600` on Unix) so two server processes cannot open the same data folder concurrently; enforces `0o700` on `${SELFHOST_DATA_DIR}` and `blobs/` directories and `0o600` on blob files, `.commit-order`, and `.selfhost.lock` on Unix.
- Fails closed on startup if `SHARD_COUNT` is anything other than `1`, if any `shard-<N>.sqlite` (`N >= 1`) exists in `SELFHOST_DATA_DIR`, or if `${SELFHOST_DATA_DIR}/blobs/` contains legacy TypeScript `DirBlobStore` (`*.blob` / `*.key`) files.
- Schema matches `crates/rightkit-vault-sync-worker/migrations/0001..0005.sql` (`zones`, `records`, `rate_limits`, `erased_accounts`, `v2_deployment_owner`, `v2_roster`, `v2_devices`, `v2_log`, `v2_pair_slots`, `v2_pair_messages`, `v2_recovery`, `v2_recovery_tokens`, `v2_throttle` plus all indexes), so an existing single-shard `shard-0.sqlite` database opens cleanly with all rows intact.
- **One-way handoff:** Once the Rust server has opened a data directory, the legacy TypeScript server **must not** reopen that same directory (the Rust server updates `PRAGMA user_version`, `.selfhost.lock`, and uses `FsBlobStore` layout).

### Environment Variables

| Variable | Required | Default | Rules |
|---|---|---|---|
| `SELFHOST_DATA_DIR` | Yes | — | Directory for `shard-0.sqlite` and `blobs/` (created `0o700` on Unix). |
| `SELFHOST_PUBLIC_ORIGIN` | Yes | — | Bare origin (`https://...`, or `http://` only for `localhost`, `127.0.0.1`, `[::1]`). Recovery and device-session proofs always bind to this origin, never to `Host`. |
| `SYNC_JWT_SECRET` | Yes | — | HS256 signing secret, at least 32 characters (never echoed in error messages). |
| `ALLOWED_APPS` | Yes | — | Comma-separated app IDs matching `[A-Za-z0-9._:@-]{1,128}`. |
| `APP_PROFILE` | No | `ward` | Whose ticket and proof texts are accepted: `ward` or `prana`. Any other value stops the start. An app named here has an account service: its single-owner vault never serves code-only recovery. |
| `RECOVERY_APP` | For v2 device/recovery | — (fail-closed) | Explicit app ID enabled for `/v2/device/*`, `/v2/recovery/*`, and default-app `/v2/owner/claim`. Must be listed in `ALLOWED_APPS`; missing or empty fails closed (`403 app_not_allowed`). |
| `SELFHOST_HOST` | No | `127.0.0.1` | Bind address (loopback by default). |
| `SELFHOST_PORT` | No | `8787` | TCP port `0..=65535` (`0` picks an ephemeral port). |
| `SELFHOST_COMPACT_HOURS` | No | `24` | Scheduled housekeeping interval (`1..=744` hours; optional `SELFHOST_COMPACT_INTERVAL_MS` overrides for ops/tests). |
| `SELFHOST_CLIENT_IP_HEADER` | No | unset | Lower-case proxy header (`[a-z0-9-]{1,64}`); last comma-separated IP wins. **Set this ONLY behind a trusted reverse proxy that sets or overwrites the header itself—never when clients connect directly.** Unset uses the TCP peer address and ignores `cf-connecting-ip`. |
| `SHARD_COUNT` | No | `1` | Must be unset or `1`; multi-shard configurations fail closed. |
| `DEPLOYMENT_MODE` | No | `multi-tenant` | `multi-tenant` or `single-owner` (unknown values fail closed; free-plan `single-owner` defaults `max_push_ops` to `35`). |
| `CF_PLAN` | No | `free` | `free` (`max_push_ops = 35`/`40`) or `paid` (`max_push_ops = 100`). |
| `BLOB_SPILL_BYTES` | No | `65536` | Minimum `1`; v1 record bodies larger than this threshold spill out-of-line to `BlobStore` under a unique 128-bit random key. |
| `WEB_ORIGINS` | No | unset | Strict exact-origin `/v2/` CORS allowlist (at most 1 origin in `single-owner` mode). |

### Lifecycle, Timeouts & Graceful Shutdown

- On startup, prints one JSON ready line to stdout (`{"event":"sync.selfhost.listening","host":"...","port":<bound_port>}`) and flushes immediately.
- Enforces connection limits (`256` open sockets), per-request header-read timeout (`10 s`, re-armed on every request of a keep-alive connection), idle connection timeout (`30 s`), unauthenticated connection lifetime cap (`60 s` without an authenticated request), and a concurrent buffered file upload semaphore (`4` concurrent `POST /v2/files/{id}` uploads; excess requests return `503 server_busy`).
- Authentication, throttling, and header validation execute before reading the request body, and body reads are strictly capped at each route's `max_body_bytes()`.
- On `SIGINT` or `SIGTERM`, stops accepting new connections, cancels the periodic housekeeping loop (bounded by the drain timeout), drains in-flight requests up to a bounded `10 s` timeout (aborting stalled sockets after 10 s), checkpoints SQLite WAL (`PRAGMA wal_checkpoint(TRUNCATE)`), releases `.selfhost.lock`, and exits `0`.

### Backing Up and Restoring a Self-Host Deployment

The legacy TypeScript `backup.ts` self-host export/restore helper was removed alongside `packages/sync-worker`. To back up a native self-host deployment:

1. Stop the `rightkit-vault-sync-server` process cleanly (`SIGINT`/`SIGTERM`, which checkpoints and truncates the SQLite WAL and releases `.selfhost.lock`).
2. Copy the entire `${SELFHOST_DATA_DIR}` directory (`shard-0.sqlite` and `blobs/`, preserving `0o700`/`0o600` permissions on Unix).
3. To restore, stop the server on the target host, replace the target `${SELFHOST_DATA_DIR}` with the backed-up directory (preserving permissions), and start `rightkit-vault-sync-server`.

## Scope & Deliberate Omissions

- **Single-database routing:** Multi-shard database routing (`SHARD_COUNT=4` / `DB_1..DB_N`) is intentionally omitted; deployments bind a single database (`DB_0` in Cloudflare Workers or `${SELFHOST_DATA_DIR}/shard-0.sqlite` in self-host).
