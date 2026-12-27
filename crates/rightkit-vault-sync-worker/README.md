# rightkit-vault-sync-worker

Cloudflare Workers (`wasm32-unknown-unknown` + D1) host crate over `rightkit-vault-sync-server` implementing `rightkit-sync-v2/1`.

## Implemented Routes (Step 1 + Slice 1)

- Implements `SyncStore` (`D1SyncStore`) over `worker 0.10.0` `D1Database` targeting `0001`..`0005` tables (`rate_limits`, `erased_accounts`, `v2_roster`, `v2_devices`, `v2_log`, `v2_recovery_tokens`, `v2_throttle`, `v2_deployment_owner`), using single-round-trip `db.batch(...)` queries for admission (including `rate_limits`), roster prefetch/commits, device session challenge consumption, and log state snapshots over materialized `v2_devices` rows.
- Implements `WebCryptoEd25519Verifier` over Cloudflare's native WebCrypto `SubtleCrypto` Ed25519 after the shared pure-Rust strict canonical and small-order pre-check (`check_strict_ed25519_inputs`), failing closed (`503 ed25519_unavailable`) if WebCrypto is unavailable.
- Exposes `#[event(fetch)]` authenticating, throttling, and admitting requests before reading a per-route bounded request body stream (`AdmittedRoute::max_body_bytes`), routing `GET /v2/sync/health`, `POST /v2/owner/claim`, `GET/POST /v2/sync/roster`, `POST /v2/device/challenge`, `POST /v2/device/session`, `POST /v2/sync/log/push`, and `GET /v2/sync/log` through `SyncService<D1SyncStore, WebCryptoEd25519Verifier>`.
- Gates the internal `GET /__selftest/ed25519` parity harness strictly behind the opt-in Cargo feature `crypto-selftest` (plus `ENABLE_CRYPTO_SELFTEST=1`); default builds compile with zero self-test routes.
- Compiles natively as an `rlib` stub for workspace checks while targeting `wasm32-unknown-unknown` (`cdylib`) for Cloudflare Workers deployment.

## Ed25519 Canonical Encoding Rules

- Both native `DalekVerifier` and `WebCryptoEd25519Verifier` run `check_strict_ed25519_inputs` before cryptographic verification. This is intentionally stricter than `ed25519-dalek 3.0.0`'s ZIP-215 acceptance because it rejects non-canonical compressed Edwards coordinates (`y >= p`, e.g., on-curve `y = p + 3`) in addition to off-curve points, small-order keys/R points, and `S >= L`.
- Both `POST /v2/owner/claim` and `POST /v2/sync/roster` enforce `check_strict_ed25519_pubkey` at enrolment so no device can enrol with a `y >= p` key and then be rejected on push.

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

## Scope & Deliberate Omissions

- **v2-only storage quota:** Legacy v1 `records` table quota accounting is intentionally omitted; storage limits account for `v2_log.bytes_cum`.
- **Single-database binding (`DB_0`):** Multi-shard routing is intentionally omitted; single-owner deployments use one D1 database (`DB_0`).
