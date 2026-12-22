# Changelog

## 0.3.0

- Sealed attachments (`/v2/files`, `src/v2/files.ts`, RP-C51): list, fetch, store and delete by random id, checked against the SHA-256 the client names, under the account's own prefix so an account erase removes them. New setting `FILE_STORAGE_CAP_BYTES` (1 GiB). Self-host: the blob directory has `head`, sizes and times.
- Device sign-in (`POST /v2/device/challenge`, `POST /v2/device/session`, `src/v2/device.ts`, RP-C08): an enrolled, unrevoked device signs a single-use challenge with its own key and gets a sync token of 10 minutes, so no long-lived token has to be kept on it. The token names its device and stops working on every route when that device is revoked. Every failure is `401 device_refused`. The per-minute limit counts one device, so an account id alone cannot use it up. No migration.
- `/v2/files` and `POST /v2/recovery/register` refuse a token of the account backend once the account has a device list (`401 device_token_needed`). One registration raises the recovery generation by at most 10,000 (`422 generation_too_high`).
- Docs: corrected the `sync-worker` README signature paragraph (RP-C10/C11, #2357). A runtime without Ed25519 refuses writes with `503 ed25519_unavailable` by default, and signatures are only recorded when `REQUIRE_ED25519=false`.
- Decision record `docs/ADR-SYNC-WORKER-STORAGE.md` (RP-C70): the Worker stays on sharded D1 with R2 for large bodies, not a Durable Object per account. It states the code facts (shard choice, atomic batch, unique op ids, per-account keys, caps, rate limits), what would change the decision, that `SHARD_COUNT` cannot change without a data move, and that `REQUIRE_ED25519=false` is for local development only.
- Refusal (RP-C11): while `REQUIRE_ED25519=false`, every v2 write addressed to a host other than `localhost`, `127.0.0.1` or `[::1]` answers `503 dev_signatures_refused` (`src/v2/dev-host.ts`). Reads and health are unchanged.
- Self-hosted build (`src/selfhost/`, RP-C11): the same Worker on one Node process, with a D1-compatible adapter over the built-in `node:sqlite` (`prepare`, `bind`, `first`, `all`, `run`, `batch` as one transaction), a directory-backed R2 stand-in whose file names are SHA-256 hashes of the object keys, a migration runner that records applied migrations per shard, an HTTP front bound to `127.0.0.1` by default, and the scheduled compaction on a timer. Configured by `SELFHOST_*` variables and refuses unsafe settings. Build with `pnpm build:selfhost`; run `node dist/selfhost/main.js`. No new dependency.
- Tests (`pnpm test:selfhost`, `test/selfhost/`): `node:test` suites over the self-hosted adapter, offline and on synthetic data. They cover account and app isolation, the storage and rate caps at and past the limit, one order for concurrent appends, duplicate op ids, roster atomicity, bad signatures, recovery proofs that are expired, replayed, forged or locked out, the development-host refusal and the compaction run.

## 0.2.0

- `/v2/sync` (`rightkit-sync-v2/1`) for `rightkit-vault-sync` (RightPass): a per-account, hash-chained, gap-free operation log (`POST /v2/sync/log/push`, `GET /v2/sync/log`), a signed device roster stored as opaque entries plus device id, public signing key and revoked flag (`GET`/`POST /v2/sync/roster`), and signed checkpoints with a per-device rollback floor (`GET`/`POST /v2/sync/checkpoints`). `GET /v2/sync/health` reports limits and whether signatures are verified.
- Append accepts an op only at `seq = head + 1` with `prev` equal to the stored head link, enforced inside one INSERT; op ids are deduplicated (a retry returns the original position); ciphertext only, at most 512 KiB per op and 2 MiB per push, counted against `ACCOUNT_STORAGE_CAP_BYTES`.
- Ops from a device that is not in the roster are refused (retryable) and from a revoked device refused for good. Ed25519 signatures of ops, roster entries and checkpoints are verified with WebCrypto where the runtime has it, otherwise recorded only (health: `signature_verify`).
- `GET /v2/sync/log` answers 409 `log_behind_checkpoint` when the head is below any device's acknowledged checkpoint.
- Migration `0003_account_log.sql` (additive): `v2_roster`, `v2_devices`, `v2_log`. Apply to every shard before deploying.
- Account erase also deletes the v2 rows (6 statements per shard instead of 3; `SHARD_COUNT` at most 7 on the free plan) and reports `log_ops`.
- `/v2/pair/*` and `/v2/recovery/*` for the RightPass enroll client (W3-07): pairing mailboxes (10 minute slots, at most 8 opaque messages, one `request`, deleted on completion or expiry; the approver opens one with its sync token, the new device uses the invitation secret, of which only a SHA-256 is stored) and recovery sign-in (verifier only, never the code; single-use 2 minute challenges with audience; Ed25519 proof checked against the stored verifier; uniform `401 recovery_failed`; per-account lockout that doubles; 15 minute recovery token accepted by `bundle` and `enroll` only; exactly one `enroll` per use of the code, which must name a new verifier; WebAuthn assertions verified in full with WebCrypto). Every route has a per-address and per-account budget and a body size limit. Additive routes outside the client contract: `POST /v2/pair/{slot}` (open), `DELETE /v2/pair/{slot}` and `POST /v2/recovery/register`.
- Migration `0004_pair_and_recovery.sql` (additive): `v2_pair_slots`, `v2_pair_messages`, `v2_recovery`, `v2_recovery_tokens`, `v2_throttle`. Apply to every shard before deploying. Daily housekeeping also prunes the expired rows (6 statements per shard).
- Account erase deletes the new tables' rows too (11 statements per shard instead of 6): on the free plan `SHARD_COUNT` must now be at most 4 (was 7).
- `RECOVERY_APP` (default `rightpass`) names the app of `/v2/recovery`; it must be in `ALLOWED_APPS`.
- Optional `WEB_ORIGINS` (exact-match origin allowlist): CORS for `/v2` (204 preflight, `Allow-Origin` and `Vary: Origin` on every `/v2` response). Unset: no CORS headers, as before.
- `/v1` routes, schema and behavior are unchanged.
- Not yet run: no install, typecheck or test run has been done for this version.

## 0.1.0

- Docs: README records the ruling of rightkit#967 (the hosted sync service is live and supported; the `rightkit-sync` `http` feature is its client). No code change.

Initial version. Private package; deployed as a Cloudflare Worker, not published to npm.

- Server side of `rightkit-sync-http/1` (rightkit#146): multi-tenant by `(app, account_id, zone)`, opaque encrypted records only, D1 `records`/`zones` tables with a per-zone monotonic `seq` and a per-row `version` (the `change_tag`), R2 spill for bodies above 64 KiB.
- Routes: `POST /v1/sync/zones/{zone}` (prepare), `GET .../changes?since=&limit=`, `GET .../records/{name}`, `POST .../save` (`overwrite` or `if_server_unchanged`), `GET /v1/sync/health`.
- HS256 sync-token authentication scoped to one app and one account, with a previous-key slot for rotation.
- Per-account fixed-window rate limit (cost = records in a save) answering 429 with `Retry-After`, per-account storage cap, per-record size limit, zone-count limit.
- Account erase and tombstone compaction (rightkit#147): `DELETE /v1/sync/account` wipes rows and R2 bodies and revokes tokens issued before it; a daily cron strips tombstones older than `TOMBSTONE_COMPACT_DAYS` to metadata and raises the zone `floor_seq`, so older cursors get 410 `token_expired`.
- Content-free structured events: `sync.save`, `sync.conflict`, `sync.rate_limited`, `sync.account_erased`, `sync.compacted`.
- Sharding (rightkit#160): each `(app, account)` is routed by `SHA-256("app|account")` mod `SHARD_COUNT` to one of the D1 bindings `DB_0 .. DB_{SHARD_COUNT-1}` (default 1, at most 64; `wrangler.toml` ships 4 placeholders). The single `DB` binding is gone. Erase deletes rows on every shard; the cron jobs iterate every shard. Changing `SHARD_COUNT` on a populated deployment needs a data migration (README, "Sharding"). `pnpm migrate:local|remote` apply the schema to every declared shard.
- Save path uses D1 `batch()`: a save is one prefetch batch and one write batch (2 round trips, `N + 4` statements) instead of about `N + 1` round trips with `3N` statements; each write returns its row (`RETURNING`) so per-record outcomes come from the batch, and `seq` is assigned inside the batch. At most 12 bound parameters per statement (limit 100). A name may appear once per save.
- Plan-aware save size: `CF_PLAN` (`free` default, `paid`) sets the maximum records per save to 40 or 100, `MAX_SAVE_RECORDS` overrides it (1 to 100), above it answers `400 bad_batch`. Health reports `max_save_records`. Cron work (housekeeping and compaction) runs under a per-invocation D1 query budget (50 free, 1,000 paid) and resumes on the next run.
- Compaction keeps the sealed `enc` of tombstones and drops only R2 bodies, so clients can authenticate every deletion; the zone floor is raised only when a body is actually dropped.
- README documents the Cloudflare limits (checked 2026-10-16), the per-request statement cost, the sharding migration plan, the 403-as-`Unavailable` client mapping and the remaining differences from `HTTP-PROTOCOL.md`.
- Not yet run: no install, typecheck or test run has been done for this version.
