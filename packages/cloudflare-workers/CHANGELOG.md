# Changelog

## 0.2.1

`vault-sync` is `rightkit-vault-sync-worker` 0.3.1. `relay` and `signal` have the same source as in 0.2.0.

- A device that is open is told at once when another one changed something (`GET /v2/sync/live`), and a pass reads all it needs in one request (`POST /v2/sync/batch`).
- New binding `LIVE`, the Durable Object `LiveLine`, with its migration `v1`; both are in `manifest.json`. A set-up that leaves them out works as before: devices then ask now and then.

## 0.2.0

`relay` and `signal` have the same source as in 0.1.0. `vault-sync` is `rightkit-vault-sync-worker` 0.3.0; do not set up a vault with 0.1.0, whose Worker has no sign-in for a new browser.

- New routes for signing in with the master password, publishing the vault's header, adding a browser, recovery and changing the password: `/v2/auth/challenge`, `/prove`, `/rotate`, `/header`, `/recover`, `/enroll`.
- New vars, set by the account service's set-up; another installer must set them. `ACCESS_TICKET_PUBLIC_KEY`: the key of the account service whose tickets are accepted. A malformed one makes every route answer `503`, device sync included. `APP_PROFILE`: `ward` (the default) or `prana`; any other value refuses to start.
- Removed for a vault with accounts (`ward`, or an app named in `APP_PROFILE`): recovery by the code alone. The older `/v2/recovery/*` routes, except `register`, answer `404` with the ticket key and `503` without it. Recovery now needs the account service's proof and the recovery code or passkey.
- **After an upgrade, open the vault at once on an updated device that already has it.** That device publishes what recovery needs; until it has, no recovery works, and someone who loses every device in between loses the vault. No app yet registers the sign-in key on a vault claimed before this version, so a new browser cannot sign in to it with the master password alone.
- Migrations `0008` to `0011` (file tombstones, sign-in, log compaction, vault header). They are in the Worker, which applies them on its first request after an upload. No new binding.
- An existing vault is upgraded by running the Cloudflare set-up again: the database and bucket stay.

## 0.1.0

- Initial release packaging Gate-built `relay`, `signal`, and `vault-sync` Cloudflare Workers with `dist/manifest.json` and per-file SHA-256 verification.
