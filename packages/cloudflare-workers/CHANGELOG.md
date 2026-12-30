# Changelog

## 0.2.0

`relay` and `signal` have the same source as in 0.1.0. `vault-sync` is `rightkit-vault-sync-worker` 0.3.0; do not set up a vault with 0.1.0, whose Worker has no sign-in for a new browser.

- New routes for signing in with the master password, publishing the vault's header, adding a browser, recovery and changing the password: `/v2/auth/challenge`, `/prove`, `/rotate`, `/header`, `/recover`, `/enroll`.
- New vars. `ACCESS_TICKET_PUBLIC_KEY`: the key of the account service whose tickets are accepted; without it a vault with accounts refuses recovery by code alone. `APP_PROFILE`: `ward` (the default) or `prana`; any other value refuses to start.
- Migrations `0008` to `0011` (file tombstones, sign-in, log compaction, vault header). They are in the Worker, which applies them on its first request after an upload. No new binding.
- An existing vault is upgraded by running the Cloudflare set-up again: the database and bucket stay.

## 0.1.0

- Initial release packaging Gate-built `relay`, `signal`, and `vault-sync` Cloudflare Workers with `dist/manifest.json` and per-file SHA-256 verification.
