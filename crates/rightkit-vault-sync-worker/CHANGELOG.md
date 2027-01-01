# Changelog

## 0.3.2 (unreleased)

- Needs `rightkit-vault-sync` 0.4.0.

## 0.3.1

- Serves `POST /v2/sync/batch` (`rightkit-vault-sync-server-core` 0.2.2).
- The live line is the Durable Object `LiveLine`, bound as `LIVE`. A Worker deployed without it answers 404 and works as before.

## 0.3.0

- Migrations `0009_worker_auth.sql` and `0010_log_compaction.sql`; D1 `AuthStore` and `CompactionStore`. A claimed Worker applies them on its first request after an upload.
- Migration `0011_vault_header.sql`; `/v2/auth/header` and `/v2/auth/enroll`.
- New var `ACCESS_TICKET_PUBLIC_KEY`; routes `/v2/auth/challenge`, `/prove`, `/rotate`.

## 0.2.0

- Single-owner zero-secret bootstrap: Worker embeds migrations `0001`..`0007` (`0007_deployment_secrets.sql`) and applies each in one transactional D1 `db.batch` via `run_migrations_once` on first start (with Wrangler `d1_migrations` takeover); generates, persists, and isolate-caches its own `SYNC_JWT_SECRET` in D1 when unset. Multi-tenant deployments keep their existing migration path untouched.
- Requires `rightkit-vault-sync-server` 0.2.0.

## 0.1.0

- Migration `0006_file_ledger.sql`: file ledger with reservations, backfilled lazily; expired files are refused and removed.
- Fix (from `rightkit-vault-sync-server`, no new migration): reserving an id that is already committed leaves its ledger row as it is.

- Initial Step 1 vertical slice of the Cloudflare Workers (`worker 0.10.0` + D1) host over `rightkit-vault-sync-server`: `D1SyncStore` over `v2_roster`/`v2_devices`/`v2_log` and `#[event(fetch)]` entrypoint for `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log`.
