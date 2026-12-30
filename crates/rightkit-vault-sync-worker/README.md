# rightkit-vault-sync-worker

Cloudflare Workers (`wasm32-unknown-unknown` + D1/R2) host crate over `rightkit-vault-sync-server` implementing `rightkit-sync-http/1` (v1) and `rightkit-sync-v2/1` (v2).

## Implemented Routes (Step 1 + Slice 1 + Slice 2 + Slice 3 + Slice 4c)

- Implements `SyncStore` (`D1SyncStore`) over `worker 0.10.0` `D1Database` (`DB_0`) targeting `0001`..`0005` tables (`zones`, `records`, `rate_limits`, `erased_accounts`, `v2_roster`, `v2_devices`, `v2_log`, `v2_pair_slots`, `v2_pair_messages`, `v2_recovery`, `v2_recovery_tokens`, `v2_throttle`, `v2_deployment_owner`), using single-round-trip `db.batch(...)` queries for admission (including `rate_limits`), roster prefetch/commits, checkpoint prefetch, pairing mailbox updates, recovery challenge/session/bundle operations, v1 zone/record storage, account erase, scheduled housekeeping, and log state snapshots over materialized `v2_devices` rows.
- Implements `BlobStore` (`R2BlobStore`) over the optional `BLOBS` R2 bucket binding (`env.bucket("BLOBS")`) using zero-copy streaming (`worker::Data::ReadableStream` on conditional `etag_does_not_match: "*"` upload with native R2 SHA-256 verification, and `worker::ResponseBody` on download) so 50 MiB attachments never buffer in WASM memory, plus out-of-line v1 record body spill (`> BLOB_SPILL_BYTES`). When `BLOBS` is absent, `/v2/files*` fails closed with `503 blob_store_unavailable`, large v1 record spills return per-record `blob_store_unavailable`, and account erase deletes `0` blobs cleanly.
- Implements `WebCryptoEd25519Verifier` over Cloudflare's native WebCrypto `SubtleCrypto` for Ed25519 (after the shared pure-Rust strict canonical and small-order pre-check `check_strict_ed25519_inputs`) and WebAuthn SPKI verification (ECDSA P-256 SHA-256 and RSASSA-PKCS1-v1_5 SHA-256), failing closed (`503`) if WebCrypto is unavailable.
- Exposes `#[event(fetch)]` handling strict `WEB_ORIGINS` CORS preflights (`OPTIONS /v2/*` -> `204`) before auth, authenticating, throttling, and admitting requests before reading a per-route bounded request body stream (`AdmittedRoute::max_body_bytes`), applying `Access-Control-Allow-Origin` and `Vary: Origin` across all `/v2/` responses (2xx/4xx/5xx), and routing `GET /v1/sync/health`, `/v1/sync/zones/{zone}[/changes|/save|/records/{name}]`, `DELETE /v1/sync/account`, `GET /v2/sync/health`, `POST /v2/owner/claim`, `GET/POST /v2/sync/roster`, `POST /v2/device/challenge`, `POST /v2/device/session`, `POST /v2/sync/log/push`, `GET /v2/sync/log`, `GET/POST /v2/sync/checkpoints`, `/v2/pair/{slot}` + `/v2/pair/{slot}/messages`, `/v2/recovery/*`, and `/v2/files*` through `SyncService<D1SyncStore, WebCryptoEd25519Verifier, R2BlobStore>`.
- Exposes `#[event(scheduled)]` for Cloudflare Cron Triggers (`[triggers] crons`) executing `SyncService::run_scheduled` (one batched `prune_housekeeping` pass; tombstones always retain their sealed `enc` body).
- Gates the internal `GET /__selftest/ed25519` parity harness strictly behind the opt-in Cargo feature `crypto-selftest` (plus `ENABLE_CRYPTO_SELFTEST=1`); default builds compile with zero self-test routes.
- Compiles natively as an `rlib` stub for workspace checks while targeting `wasm32-unknown-unknown` (`cdylib`) for Cloudflare Workers deployment.

## Browser Sign-In and Log Compaction

Single-owner deployments serve these for a browser with no enrolled device. `rightkit-vault-sync` (`worker_auth`, `account_device`) is the reference for the bodies.

| Route | Behind | Body or answer |
|---|---|---|
| `POST /v2/auth/challenge` | access ticket (once) or device session | `{salt, kdf, nonce, expires_at}` |
| `POST /v2/auth/prove` | the signature | `{nonce, signature}` → `{session, expires_at}` |
| `POST /v2/auth/rotate` | old key, or recovery ticket and a held key | `{nonce, signature, public_key, salt, kdf}`, plus `recovery_ticket` in recovery |
| `POST /v2/auth/header` | device session | `{header, recovery_wraps, record}` |
| `GET /v2/auth/header` | proof or device session | `{header, roster, wraps, recovery_wraps, record}` |
| `GET /v2/auth/header` | recovery ticket alone | `{recovery_wraps, nonce, expires_at}` |
| `POST /v2/auth/recover` | recovery ticket and the sign-in or an enrolled device's signature (action `recover`) | `{nonce, signature}` → the full state and a second `nonce` |

A deployment with `ACCESS_TICKET_PUBLIC_KEY` set (every Ward vault) serves none of the older `/v2/recovery/*` routes but `register`.
| `POST /v2/auth/enroll` | proof session | `{entry}` signed by the sign-in device |

Bytes are lower-case hex; `expires_at` is unix seconds; `kdf` is `{memory_kib, iterations, lanes}` with memory of at least 64 MiB. Tickets travel as `Authorization: Bearer`, except the recovery ticket on `rotate`, which is in the body.

The key is first registered by `worker_auth: {public_key, salt, kdf}` in the `POST /v2/owner/claim` body; a vault claimed earlier registers it from a device session on `rotate` with no proof. A proof session reads, and writes only the enrolment above. Five failed proofs in 60 seconds, per address and per account, block for 60 seconds, doubling up to an hour (`429` with `Retry-After`).

The log is compacted only when a push would pass `ACCOUNT_STORAGE_CAP_BYTES`, and only past the point every syncing device has confirmed by checkpoint (recovery and sign-in devices are not waited for). A client says it reads compacted rows with `GET /v2/sync/log?compacted=1`; until every syncing device has, nothing is dropped. A compacted `put` is served with an empty `ciphertext` and keeps its signature and chain link. A client that did not send `compacted=1` gets `409 client_too_old` for a page holding one.

## One Deployment Per App

The same `rightkit-vault-sync-worker` WASM bundle serves every RightKit app, but each app (for example Ward or Prana) runs its **own independent Cloudflare Worker deployment** with dedicated secrets (`SYNC_JWT_SECRET`, `ENROLMENT_CLAIM_SECRET`), D1 database (`DB_0`), R2 bucket (`BLOBS`), and `WEB_ORIGINS`.

## Bindings, CORS & Post-Erase Policy

- **Single D1 database (`DB_0`):** Deployments bind a single D1 database (`DB_0`) using `migrations/0001..0005.sql`. Multi-shard routing (`DB_1..DB_N`) is deliberately omitted.
- **Explicit `RECOVERY_APP`:** Set `RECOVERY_APP` explicitly for deployments serving `/v2/device/*`, `/v2/recovery/*`, or default-app `/v2/owner/claim`. Missing or blank `RECOVERY_APP` fails closed (`403 app_not_allowed`) with no fallback default.
- **Optional R2 bucket (`BLOBS`):** Bind an R2 bucket named `BLOBS` to enable `/v2/files`, `/v2/files/{id}`, and `/v2/files/delete` (controlled by `FILE_STORAGE_CAP_BYTES`, default 1 GiB, and 1000-file account cap).
- **Strict single-origin CORS (`WEB_ORIGINS`):** Set `WEB_ORIGINS` to one bare `https://` web app origin (e.g., `https://vault.example.com`; `http://` is permitted only for loopback `localhost`, `127.0.0.1`, or `[::1]`). In `DEPLOYMENT_MODE=single-owner`, more than one origin or any malformed origin fails closed to an empty allowlist. Wildcards (`*`), arbitrary `Origin` reflection, and `Access-Control-Allow-Credentials` are never emitted.
- **Cron Triggers (`[triggers] crons`):** Configure a periodic cron trigger (for example `"0 * * * *"`) in `wrangler.toml` so `#[event(scheduled)]` prunes expired pairing slots/messages, recovery tokens, old rate-limit windows, stale throttle entries, and erase markers older than 7 days.
- **Post-erase owner-claim lock & half-done erase completion:** `DELETE /v1/sync/account` atomically sets both `erased_accounts` and `erase_pending`, deletes R2 blobs and D1 account rows, sweeps blobs a second time, and clears `erase_pending` only once all steps succeed. An interrupted erase refuses all non-erase traffic—even newly minted tokens—with `409 erase_in_progress` until `DELETE /v1/sync/account` is retried to completion. `v2_deployment_owner` is **kept locked**: subsequent `POST /v2/owner/claim` calls still receive `409 deployment_already_claimed`; reopening claim requires an explicit local operator database reset.

## Ed25519 Canonical Encoding Rules

- Both native `DalekVerifier` and `WebCryptoEd25519Verifier` run `check_strict_ed25519_inputs` before cryptographic verification. This is intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215 acceptance because it rejects non-canonical compressed Edwards coordinates (`y >= p`, e.g., on-curve `y = p + 3`) in addition to off-curve points, small-order keys/R points, and `S >= L`.
- `POST /v2/owner/claim`, `POST /v2/sync/roster`, `POST /v2/recovery/register`, and `POST /v2/recovery/enroll` all enforce `check_strict_ed25519_pubkey` so no non-canonical `y >= p` key can be enrolled or stored as a recovery verifier.

## Packaging & `wasm-bindgen` Provenance

- `scripts/package-worker.mjs` (tested by `scripts/package-worker.test.mjs`) packages any Gate-built `worker 0.10.x` `wasm32-unknown-unknown` artifact into an ESM `WorkerEntrypoint` bundle (`index.js`, `index_bg.js`, `index_bg.wasm`, `worker/shim.mjs`) and verifies the Cloudflare Free Plan 3 MiB gzip limit.
- **Pinned `wasm-bindgen` provenance:** Do not rely on an unverified `wasm-bindgen` binary from ambient `PATH`. Download the official `wasm-bindgen/wasm-bindgen` release `v0.2.131` archive (`wasm-bindgen-0.2.131-<target>.tar.gz`) from GitHub Releases, verify its SHA-256 digest before extraction, and invoke the packager with an explicit path:
  ```bash
  node crates/rightkit-vault-sync-worker/scripts/package-worker.mjs \
    --wasm <gate-built.wasm> \
    --out <bundle-dir> \
    --wasm-bindgen /path/to/verified/wasm-bindgen-0.2.131/wasm-bindgen \
    --expected-version 0.2.131
  ```

## Deployment, Migrations, and Ciphertext Backup/Restore

- `migrations/0001_init.sql`..`0005_single_owner_claim.sql` define the canonical D1/SQLite schema.
- `wrangler.single-owner.toml` is the placeholder single-owner Cloudflare Free Plan profile (`compatibility_date = "2026-04-01"`, `preview_urls = false`, `DB_0`, `BLOBS`, `MAX_SAVE_RECORDS = "35"`, explicit `RECOVERY_APP`).
- Single-owner Cloudflare deployment, upgrades, and variable updates are handled directly by `rightkit-cloudflare-setup` (which supersedes `scripts/cf-deploy.mjs` and `scripts/backup.mjs` without requiring `wrangler` or Node on the user's computer). To apply migrations manually with `wrangler`, run `wrangler d1 migrations apply DB_0 --remote --config <wrangler.toml>`.

## Scope & Deliberate Omissions

- **Single-database binding (`DB_0`):** Multi-shard routing (`SHARD_COUNT=4` / `DB_1..DB_N`) is intentionally omitted; deployments use one D1 database (`DB_0`).
