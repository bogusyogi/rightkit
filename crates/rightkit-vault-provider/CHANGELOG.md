# Changelog

## 0.2.8 (unreleased)

- Needs `rightkit-passkeys` 0.3.0.

## 0.2.7

- `phone::seeds_kept`: the vault keeps the device's encryption seed in a local record, sealed under the root key and moved with it. A host that still holds the seed gives it once and may then remove it.

## 0.2.6

- `phone::sync_by`: the AutoFill extension runs a pass of its own (`Runner::AutoFill`). It and the app take turns with a lease, and it leaves a changed vault header to the app.
- `phone::Early`: what the next pass reads is downloaded before the person is verified, with the signing seed alone.
- `sync_by` takes the mark of `Early::read_ahead`: what was read is used only for the state it was read for. A turn lasts 90 s and is renewed before each request, and a new root key is returned even when the turn was lost.

## 0.2.5

- `signin::is_recovery_code` and `items::password_strength`: the recovery code's form and the `strength` op's scoring, with no vault.
- `items`: a `save` draft takes `favorite` (absent keeps it); `browse` rows and `item` answer it.
- A phone pass answers `waiting_to_upload`. `phone::blocked_by` words why a pass did not finish.
- Requires `rightkit-vault-sync` 0.3.9.

## 0.2.4

- A passkey assertion that saves a counter takes the vault's write lock and reads the vault again under it; after a sign-out it answers `no_vault` and writes nothing.
- A damaged vault opened with the right password answers `vault_format`, not `unlock_failed` (`rightkit-password-vault` 0.4.7).
- A wipe keeps the empty `<vault>.lock`, so every writer locks one and the same file; a signal for a vault that is gone writes nothing.

## 0.2.3

- `ops::login_update_candidate` and `ops::update_login`: the password of the one login of a site with a given user name can be replaced, keeping the old one in its history. Refused as `item_changed` (`Status::ItemChanged`, 14) when it is no longer what was offered.
- `phone::wipe_if_sent`: wipes only when the server has everything the vault holds, under one hold of the write lock. A pass writes no sync state for a vault that was removed meanwhile.
- Requires `rightkit-vault-sync` 0.3.8.

## 0.2.2

- An open app locks after 5 minutes away or unused (the time away was 15 seconds).

## 0.2.1

- `import_preview` and `import` answer `notes`: what the file holds that was left out, such as rows in the reserved agent folder.

## 0.2.0

- `items`: a phone can now work with every item as the web vault does. It can browse, read, save and edit, trash, restore and delete, import another app's export, score a password and check the whole vault. Only `reveal` answers a secret, and the reserved agent collection is never touched.
- `purge_due` deletes for good what has been in the trash for its time; the host asks after a finished sync.

## 0.1.5

- `signin::site_begin` and `site_finish`: level-1 sign-in at the site, in the person's own browser. An account without a vault is refused before a master password is asked for. `signin::current` gives each try of the master password a ticket of its own.
- A wrong master password is the refusal `wrong_password`.
- `pairing::PhoneJoin::begin_as`: a pairing for an account that is signed in already.

## 0.1.4

- `pairing`: joining from an invitation, one implementation for iOS and Android. A refused step of an open pairing says which screen it is on.
- Cloudflare sign-in: the address, the pending record and the return are made and checked here.
- Added `sync` feature (`signin`, `phone`) for phone level-2 sign-in, Contracts 1.2 recovery (`GET /v2/auth/header`, `POST /v2/auth/recover`, signed `POST /v2/auth/rotate`) with single-use `RPR1-` recovery code rotation (R9), and sync passes over `rightkit-account-client` 0.1.0, `rightkit-vault-sync` 0.3.0, and `rightkit-password-vault` 0.4.0.
- Wired per-site password rules (`options_for_rules`) into `ops::generate` and set synced passkeys to `Backup::Synced { backed_up: true }`.

## 0.1.3

- Additive: `Status::RecoveryRequired` (`13`) and `"recovery_required"` error mapping for hot DELETE rollback journals on the record store or chooser index, failing closed with `RECOVERY_REQUIRED_REASON` without touching or recovering the database.
- Requires `rightkit-password-vault` 0.3.7.

## 0.1.2

- Additive: `feature = "record-store"`, bounded nominated/indexed login candidate lookups (`ops::list_nominated_logins`, `ops::list_indexed_web_logins`), and path-based `session::{password_fill_at, password_candidates_at}`.
- Requires `rightkit-password-vault` 0.3.6.

## 0.1.1

- `Layout::standard()`: the names an installed vault is written with. Moved from RightPass. Not compiled.

## 0.1.0

- First release: the logic a vault's Android and Apple providers share, in one safe-Rust library with no JNI and no C ABI.
- `Session`: open with a root key (this process's claim for writing, or read-only with no write method), and the AutoFill copy's `identities_json`, `password_fill_json` and `passkey_assert_json`. A claim held by another thread is waited for, up to ten seconds; one held by the same thread answers `locked`.
- `ops`: list and reveal logins for a verified target, save a login, list, create and sign passkeys, the relying party and app binding decisions, `enrol` (the root key once, for the platform key store to seal), `generate`, `fill_items`, `card_fill` and `address_fill`.
- A reply that holds a secret is a zeroing buffer of its exact length, never a `serde_json::Value`; `ops::envelope_secret` wraps it for the host.
- `Layout`: the host's folder, file and field names; the crate names no product. `Status` and `Failure`: the stable numbers and codes a host branches on.
