# Changelog

## 0.2.3 (unreleased)

- Needs `rightkit-vault-sync` 0.4.0.

## 0.2.2

- `POST /v2/sync/batch`: the calls of one sync pass in one request. Each is admitted and answered by its own route.
- `GET /v2/sync/live`: a request that waits until the account changes. The hosts answer it (`live_answer`, `AdmittedRoute::changes`).
- A batch holds at most one write. A push of which nothing was taken wakes nobody.

## 0.2.1

- `ServiceConfig::app`, read from `APP_PROFILE` (Ward where unset, an unknown value refused): whose tickets and proofs a Worker accepts.

## 0.2.0

- Breaking (`SyncStore`): added `AuthStore`, `CompactionStore`, browser sign-in/recovery routes (`/v2/auth/challenge`, `/prove`, `/rotate`, `/header`, `/recover`, `/enroll`), `ACCESS_TICKET_PUBLIC_KEY` fail-closed verification for `ward`, and S12 log compaction.

## 0.1.0

- First release: the protocol core (auth, signatures, service, blobs, ledger, migrations and the `SyncStore` trait) split out of `rightkit-vault-sync-server` 0.2.0.
