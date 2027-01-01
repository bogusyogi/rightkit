# Changelog

## 0.9.3 (unreleased)

- Needs `rightkit-vault-sync` 0.4.0.

## 0.9.2

- The live line is set up only for a sync server that has it, so this can be deployed before or after a website with the new server. 0.9.1 must not be deployed before it.

## 0.9.1

- A vault's Worker is set up with the live line (`LIVE`), so that its devices hear of each other's changes at once.

## 0.9.0
- `/cf/cleanup` tries again to revoke a Cloudflare permission that could not be revoked. It is kept in memory for up to 15 minutes (`HeldPermissions`; the native server only). A `revoke_failed` answer says so with `cleanup_expires_at`, and after `/cf/provision` also says what became of the set-up.
- `/cf/provision` answers `cloudflare_account_name` when Cloudflare gave one.
- `choose_account` lists the vaults to choose from. Recovery answers carry `email_masked` for an email sign-in.
- A new table, `vault_created` (`migrations/0002_vault_created.sql`), keeps when a new vault was set up.
- Running the set-up again keeps a file bucket that is bound to the vault.

## 0.8.0

- A new vault is set up without a file bucket. Cloudflare gives a bucket only to an account that has been through a checkout, so a set-up in a new free account always failed. Items sync as before; the vault's Worker refuses files with `blob_store_unavailable` until a bucket is bound.

## 0.7.0

- `/login/again`: another access ticket for a sign-in that is still current, so a mistyped master password does not send the person back to the website.
- Fixed: the name of the session cookie is compared by the browser's own rules.

## 0.6.0

- `/session/app` and `/login/app`: a person signed in at the shop lets a desktop or phone app in. The code is for the app that began, for one use, for a minute.
- Breaking: only the owner of the Cloudflare account sets a vault up or proves it, and only of the account the vault was set up in. `AccountStore::set_worker` and `by_worker` carry that account's id, `ProvisionRequest` names it, and the `accounts` table has a new column. No database of an earlier version is upgraded: none is in use.
- `AccountConfig::site_sign_in_only` (`SITE_SIGN_IN_ONLY=yes`) closes the other sign-in routes.

## 0.5.1

- A shop customer id that is not a UUID is refused: a counted one could be another person's in another store.

## 0.5.0

- Breaking: a shop customer's account is named for the app, not for the store's slug, so that the store can be renamed. No service with accounts of the old form is known. `Sessions::store` is gone.

## 0.4.0

- Breaking: `BUNDLE_DIR`, and the Worker host's `BUNDLE` bucket, hold the `dist` of `@rightkit/cloudflare-workers` as published. The hand-made `manifest.json` of one Worker is no longer read.

## 0.3.0

- The `server` feature and the program `rightkit-account-service`: the service on a server of its own, with SQLite, a ticket key made at the first start, and the vault Worker bundle in a folder. The settings have the Worker host's names.

## 0.2.0

- Breaking: `AccountConfig::app` and `ProvisionRequest::app` name the app served (`WARD` or `PRANA`). Tickets, password checks, the vault claim and the Cloudflare names all come from it, and one app's sessions are refused by another's service. The Worker host requires the `APP_PROFILE` setting. `VAULT_APP` is gone.
- `/session` also returns the signed-in `email`; `Sessions::customer` returns a `Customer`.
- The Worker host gives up on any outgoing call after 30 seconds. Both Cloudflare tokens are given back even when one fails.
- A `level1_session` ends when the account's sign-in changes. `AccountStore::set_login` takes the login it replaces, so of two changes at once only the first is kept.

## 0.1.0

- Request limits count per network (IPv6 by /64) and per IPv6 /48, with a tight limit per network and login on the email routes; a successful sign-in does not clear them.
- Contracts 1.1: `client` feature with `account_pw_verifier`; hex only; `/cf/provision` takes `public_key`, `salt`, `kdf`; `/login/bind`; the Worker host runs the set-up with `apply_over`.
- First version: email, Google and Apple sign-in; access and recovery tickets; Cloudflare provisioning seam and ownership proof.
