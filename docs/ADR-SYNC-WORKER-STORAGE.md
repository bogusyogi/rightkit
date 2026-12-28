# ADR: sync-worker storage stays on D1, with R2 for large bodies

Status: accepted, 2026-12-22; updated 2026-12-28 (`packages/sync-worker` retired and replaced by `crates/rightkit-vault-sync-server` + `crates/rightkit-vault-sync-worker` using a single D1 database `DB_0` and R2 bucket `BLOBS` per app deployment; RP-C11 and C70).

## Decision

The Worker keeps its storage on sharded D1 databases: each `(app, account)` lives in exactly one of `SHARD_COUNT` D1
databases. Record bodies above `BLOB_SPILL_BYTES` go to R2. The Worker does **not** use one Durable Object per account.
The wire format and the cryptography are unchanged by this decision.

## Facts from the code

- **Shard choice.** `shardIndex` takes the first 32 bits (big endian) of SHA-256("app|accountId") modulo the shard count
  (`src/shards.ts`). It is a pure function: no routing table, no extra query per request. The count is capped at 64
  (`MAX_SHARDS`, `src/env.ts`), and `wrangler.toml` ships four bindings.
- **Atomic batch.** Each write path is one D1 `batch()`: a v1 save (`src/records.ts`, the write batch), a v2 log push
  (`src/v2/log.ts`, the append batch) and a roster append (`src/v2/roster.ts`, the chain batch). A batch is one
  transaction, and D1 serialises writers per database (`src/records.ts`, comment above `saveRecords`).
- **Unique op ids.** `v2_log` has `PRIMARY KEY (app, account_id, seq)` and `UNIQUE (app, account_id, op_id)`
  (`migrations/0003_account_log.sql`, lines 52 and 53). The append statement is conditional on `seq = MAX(seq) + 1` and
  on `prev` equal to the stored head link (`src/v2/log.ts`, lines 310 to 313). A repeated op id answers `duplicate`
  with its original position.
- **Per-account keys.** Every account-owned row is keyed by `(app, account_id)`. Erase deletes those keys on every
  shard (`src/erase.ts`), so a stray copy left by an interrupted move cannot survive.
- **Caps.** Per request: 40 records on the free plan and 100 on paid (`FREE_MAX_SAVE`, `PAID_MAX_SAVE`). Per record:
  1 MiB. Per v2 op: 512 KiB, and 2 MiB per push. Per account: 50 MiB of stored ciphertext by default
  (`ACCOUNT_STORAGE_CAP_BYTES`), 16 zones, 1024 roster entries, 32 active devices (`src/v2/limits.ts`).
- **Rate limits.** A fixed 60 second window per account, 1200 by default (`RATE_LIMIT_PER_MINUTE`), counted on the
  account's shard (`src/guard.ts`). Pairing and recovery use per-address and per-account counters in `v2_throttle`.
- **D1 statements.** 50 per invocation on the free plan, 1,000 on paid (`FREE_QUERY_BUDGET`). A save costs at most
  N + 7 statements. The cron run shares one budget across all shards (`src/compact.ts`).
- **Erase cost.** Erase runs 11 statements per shard (`src/erase.ts`). On the free plan that bounds `SHARD_COUNT` to 4
  (`README.md`, "Limits").
- **Signatures.** `REQUIRE_ED25519` defaults to on (`src/env.ts`, `requireEd25519`). Only the value `false` turns it
  off, and then signatures are recorded, not verified.

Cloudflare's limits (D1 size, statements per invocation, bound parameters, row size) were checked on 2026-10-16 and are
listed in `README.md`, "Limits". They are not re-measured here.

## Why not a Durable Object per account

- The Worker's correctness already rests on per-batch transactions and conditional inserts, which D1 gives per database.
  A Durable Object would need its own ordering and storage story for the same invariants.
- Account data is bounded by the 50 MiB default cap, well below one database's capacity, so a shard does not need to
  be split per account for size.
- Erase and the cron jobs work across accounts by key on every shard. Per-account objects would turn both into a
  fan-out over every account, and they would need an index of accounts that does not exist today.
- Nothing measured shows that D1 is the bottleneck. No benchmark was run for this decision.

## Consequences

- `SHARD_COUNT` is part of the data layout. It cannot change on a deployment that holds data without a data move:
  accounts are re-routed, and their data is invisible until it is copied to the shard the new count assigns
  (`README.md`, "Sharding", steps 1 to 3). No migration tool ships; it is a one-off per deployment.
- The free plan's limits bind: saves are at most 40 records and erase needs `SHARD_COUNT` at most 4.
- Isolation between accounts is by key, not by database. Accounts share shards, and the tests check that one account
  can never read, write, list, count or erase another's rows or bodies (`test/selfhost/isolation.test.mjs`).

## What would change this decision

1. Measured write throughput for one account that one D1 database cannot serve within the latency target.
2. A feature that needs an interactive transaction across several round trips per account. D1 `batch()` is one call.
3. Live fan-out to an account's devices (push or sockets) that needs per-account state held between requests.
4. An account's data or a shard's size approaching the D1 database limit (10 GB per database, from the README table).
5. Cloudflare changing the per-invocation statement limits so that the N + 7 bound on a save no longer fits.
6. Measured latency on a shard caused by other accounts on it.

Any of these is a new ADR, with measurements, before the storage layout changes.

## REQUIRE_ED25519=false is for local development only

With `REQUIRE_ED25519=false` the Worker records v2 signatures without verifying them. Two guards keep that out of
deployed accounts:

- The Worker refuses every v2 write whose request host is not `localhost`, `127.0.0.1` or `[::1]` with
  `503 dev_signatures_refused` (`src/v2/dev-host.ts`, called from `routeV2`). Reads and health still answer.
- The self-hosted build refuses to start with `REQUIRE_ED25519=false` unless its public origin is a loopback host
  (`src/selfhost/config.ts`).

Clients still verify every op, roster entry and checkpoint, so the client remains the enforcement point.
