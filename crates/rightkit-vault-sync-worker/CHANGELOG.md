# Changelog

## Unreleased

- Migration `0006_file_ledger.sql`: file ledger with reservations, backfilled lazily; expired files are refused and removed.
- Fix (from `rightkit-vault-sync-server`, no new migration): reserving an id that is already committed leaves its ledger row as it is.

- Initial Step 1 vertical slice of the Cloudflare Workers (`worker 0.10.0` + D1) host over `rightkit-vault-sync-server`: `D1SyncStore` over `v2_roster`/`v2_devices`/`v2_log` and `#[event(fetch)]` entrypoint for `GET /v2/sync/health`, `POST /v2/sync/log/push`, and `GET /v2/sync/log`.
