# Changelog

## 0.11.0

- Breaking (`ABI_VERSION = 15`): the additions below. Nothing was renamed or taken away.
- A tab holding keys locks after 30 minutes unused (was 5).
- `openAt` and `PrfEnrollmentMachine.beginUnlocked`: passkey unlock is turned on without the password within 60 seconds of an unlock with it, once for that unlock, else `password_required`.
- Fixed: every write failed once the vault file was larger than 8 MiB (about 7,700 logins).

## 0.10.0

- Breaking (`ABI_VERSION = 14`): the additions below. Nothing was renamed or taken away.
- `exportBackup` and `VaultCore.restoreBackup`: the desktop's backup file. `vault_exists` and `backup_invalid`.
- `save` checks a changed value against its field: `field_invalid`, with the field's name in `field`.
- Drafts, summaries and browse rows have `template`.
- `firstDownloadDone`, and `first_download_done` in a pass report.
- `importPreview`; `importFile` takes `folders` (`keep` or `flatten`).
- `checkUp`: `[{id, issues}]`.
- `manage` takes `rename_folder`.
- `rename_folder` of a vault that syncs is refused (`folder_synced`): sync does not carry a folder's name yet. A backup too large to be restored in a browser is not made there (`memory`).

## 0.9.0

- Breaking (`ABI_VERSION = 13`): the additions below. Nothing was renamed or taken away, and every sentence is as it was.
- The sign-up view has `errorCode` beside `error`, and `progress`: the steps known to be done.
- `SignInMachine.failure()`: why the master password step failed.
- `RecoveryMachine.passkeyEnrolled`: whether the server lists a recovery passkey.
- A pass report has `problem_code`: `storage_withdrawn`, `storage_unavailable`, `device_removed` or `device_refused`.
- Recovery takes a whole pasted recovery sheet. A long text with no code is `recovery_code_missing` and one with different codes `recovery_codes_differ`.

## 0.8.2

- Fixed: the recovery sheet names the sign-in page as it is, `/login`, and the company as Orthic Labs.

## 0.8.1

- Fixed: a refused Cloudflare set-up or recovery proof said "already has a vault" or "did not answer" for refusals of another kind. Each named refusal has its own sentence now; one that leaves a permission in Cloudflare says to remove it.

## 0.8.0

- Breaking (`ABI_VERSION = 12`): `totp` also returns `period`.
- `browse` takes `offset` and `limit`, so a vault of any size can be scrolled.
- `trash` lists the trash and says how long it keeps an item. `manage` moves an item to the trash, restores it, empties the trash, deletes what is due, adds a folder and moves an item to another.
- `item_forms`: the form of every item type. `itemForm`: that of a stored item, with every value it holds named. `password_strength`: the score Check-up uses, and whether the vault would take it as a master password.
- Breaking: `importFile` takes the folder the items go to. `browse` also says how many items are in the trash.

## 0.7.0

- Breaking (`ABI_VERSION = 11`): `RecoveryMachine.accountId` names the account the Cloudflare proof is for. A sync report has `sent` (the server has everything that is here) and `header_sent` (a new recovery code works).
- Prana has one address, `prana.orthiclabs.com` (rightkit-account-client 0.1.2). Ward is unchanged.

## 0.6.0

- Fixed: leaving Cloudflare without approving no longer ends on a screen with no way on; Connect is offered again.
- Breaking (`ABI_VERSION = 10`): sign-in and sign-up from the session of the account site (`sessionRequest`, `sessionAnswer`, `session`), and `bindSessionRequest` after the Cloudflare proof. Requests say with `withSession` whether the site's cookie goes along.
- `use_app` (`useApp` in the browser) makes the core serve Prana; Ward where not called.

## 0.5.0

- Breaking (`ABI_VERSION = 9`): `PrfEnrollmentMachine`, `providerBegin`, `providerReturned`, `recoveryPasskeyBegin`, `recoveryPasskeyFinish`, `unshownRecoveryCode`, `recoveryCodeShown`. `changePassword` runs in steps and answers `more` until the last.
- Recovery wraps carry a rising number and the newest is published, whichever browser syncs.
- Sign-up and sign-in are `rightkit-account-service`'s client (verifier in hex). `/cf/provision` sends `public_key`, `salt` and `kdf` beside `owner_claim: {entry}`.

- Breaking: vault format 3 (no Secret Key). The browser stores the whole sealed file in its header record; every write
  replaces it. ABI 8.
- Sign-up creates the vault (contract C1) with the level-1 account id, a recovery code that opens it, and the Worker
  claim. `Core::recover`, `SignInMachine` (level 2 proof), `takeVault`.
- Removed: Secret Key pairing and recovery, the revision queue and `acknowledge`.

- ABI 7. `browse`, `account_login_request`, `account_login_read`.

- `SignUpMachine`, `LockGuard`, `SyncTimer`, `recovery_sheet`, `recovery_sheet_pdf`, `VaultCore.importFile`.
- Sync calls carry a whole URL built in Rust on the pinned origin.
- Creating a vault through `SignUpMachine` refuses until contract C1 (vault format 3) is in the vault crate.

## 0.4.0

- Breaking (`ABI_VERSION = 6`): added `Core::prepare_owner_claim` / `VaultCore.prepareOwnerClaim` (generates or reopens the vault's root `DeviceKeys` in Rust core and signs the root `RosterEntry` for single-owner claim, refusing half-pair inputs) and `verify_device_ownership` / `VaultSync.verifyOwnership` (proves enrollment on a sync origin via `/v2/device/challenge` and `/v2/device/session`).

## 0.3.2

- Requires `rightkit-vault-sync` 0.2.0.

## 0.3.1

- Tests: added native unit coverage in `session_tests.rs` for `seal_for_prf`, `Core::open_with_prf`, `canary_seal`/`canary_open`, purpose separation, `PairOrder` refusal on non-password-opened cores, `UnlockFailed` on wrong PRF output/context, and `StalePrf` on mismatched collection wraps.

## 0.3.0

- Security, not compiled: `reveal` refuses the secrets the vault uses itself (one-time code seeds, the passkey record, attachment keys), by the same rule as the native engine.
- Fixed, not compiled: `totp` accepts the same seed fields as the native engine (`totp_seed`, else `totp`).
- **Breaking:** the ABI is 5. A draft takes `keepSecrets`, the stored secrets of the item to carry over, read inside the core. An item's view has `hasCode`.

## 0.2.0

- **Breaking:** the ABI is 4. A pass report carries `roster`: the verified entries as JSON after an `ok` or `self_revoked` pass, otherwise null.

## 0.1.6

- Recovery works (RP-C08): `RecoveryNew.start(code, account)`, `acceptBundle` and `prepare` replace the stub, and `VaultSync.finishRecovery` takes the collection keys over from the old code's device and replaces that device by the new code's. A recovery that is cut at any request is finished by the next tab from the sealed `record`, which also holds the new code: `finishRecovery(core, record, acceptMissing, fetch, nowMs)` returns it as `newRecoveryCode` once `finished` is true. `missingKeys` says how many collection keys the old code can no longer open; the recovery waits for them unless `acceptMissing` is true. The used code's device stays active until `finished`.
- `VaultSync`: the browser syncs as a device of the account with the engine the desktop runs (`rightkit-vault-sync` `mirror` and `wire`), signing in with its own key. New error code `sync`.
- `abi_version` is 3. No specialist review of the recovery construction.

## 0.1.5

- Fixes RP-C03: a head replaced while a queued sync operation still names it is no longer deleted. The core keeps the set of queued revisions (`build_delta` adds on enqueue, `acknowledge` removes) and rebuilds it on `open` and `open_with_prf` from the stored queue.
- New `VaultCore.acknowledge(revisionId)` (native `Core::acknowledge`): returns `{putCollections, putRevisions, deleteRevisionIds, enqueue, dequeue}` as JSON. It dequeues the operation, and deletes the revision only when it is no longer a head. It refuses a revision that is not queued.
- `PersistedWire` gains `queue` (optional, so a store written before this version opens with none). A queued revision missing its row refuses the open.
- `DeltaWire` gains `dequeue`. `abi_version` is 2: a web build that needs `acknowledge` refuses an older core.
- Tests in `src/session_tests.rs`: save twice and three times before sending, delete after save, acknowledge out of order, reopen between steps, refusals.

## 0.1.4

- Requires `rightkit-password-vault` 0.3.0.

## 0.1.3

- Fix-forward for 0.1.2 (Reviewer BLOCK 7677763704, patch 7677786309): `RecoveryKeys` keeps its redacted `Debug` impl, and `recovery.rs` rejects ids that `valid_id` rejects (such as `a@b`) before delegating to `rightkit_vault_sync::recovery`, as `session.rs` and `pairing.rs` do. Regression test added.

## 0.1.2

- Deduplicated `recovery.rs` and `totp.rs` into thin adapters over `rightkit_vault_sync::recovery` (0.1.2) and `rightkit_password_vault::totp` (0.2.4) (RightPass RP-C07, RP-C21).

## 0.1.1

- The enrollment bundle and its transcript come from `rightkit_vault_sync::enroll` (0.1.1), shared with the desktop engine; bytes unchanged. `Transcript` is an alias of `EnrollTranscript`.

## 0.1.0

- First release (RightPass W3-06): the WebAssembly binding of the vault core, with the exact surface of `web/src/crypto/pkg.d.ts` ABI 1: `abi_version`, `kdf_capacity_kib`, `generate_password` and the `VaultCore` class (`create`, `open`, `list`, `get`, `reveal`, `totp`, `save`, `remove`, `collections`, `importRevision`, `exportRevision`, `heapBytes`, `free`).
- The vault runs in memory over `rightkit-password-vault` with no default features. The browser holds ciphertext only (header, collection wraps, one revision envelope per head); `open` rebuilds the vault from it and re-verifies every revision.
- Every write returns a `PersistDelta` (new head envelopes, replaced heads, queued sync operations). A failure after the vault changed poisons the instance so memory and storage cannot diverge.
- Secrets cross only as the return value of `reveal`, `totp`, `generate_password` and the one-time `create` result. Inputs that carry secrets are taken by value and zeroed; the same key and plaintext types are zeroed on lock and drop.
- A native build of the same API (`Core`) with `to_bytes` and `from_bytes` for the vault's own ciphertext file form.
- Builds on `rightkit-password-vault` 0.2.1 (sync support and the in-memory vault). Proven natively by the registry consumer recipe; the wasm32 exports are built by the web app, not by the recipe.
- Enrollment surface of `web/src/enroll/pkg-enroll.d.ts` (RightPass W3-07): `PairingNew` (the browser as the new device: device keys generated inside the core, short-code attempt budget with `pair_burned` after three wrong, `countersign`, `acceptEnrollment` replaying the roster with `Roster::apply` from the root the confirmed offer named and opening the sealed bundle, `finishJoin` unwrapping the header's root key and requiring it to equal the bundle's), `RecoveryProof`, `roster_verify`, the passkey (PRF) record (`VaultCore.sealForPrf`, `accountId`, `prf_canary_seal`, `prf_canary_open`, `vault_open_with_prf`) and a `RecoveryNew` that throws `unsupported`.
- Native only: `Core::enrollment_bundle` (the approver's half of the sealed bundle) and `Core::open_with_prf`.
- `Core::open` and `Core::from_bytes` export the Account Root Key from the unlocked vault (`rightkit-password-vault` 0.2.2, feature `root-key`) and keep it, so a core opened with the password and Secret Key can seal a passkey record or a bundle. `open_with_prf` and the paired device's `finish_join` use the vault's own `unlock_with_root_key` and `unlock`; no key derivation is repeated in this crate. The stored header is the vault's own, so `to_bytes` is unchanged.
- Depends on `rightkit-vault-sync` 0.1.1 (no HTTP stack) and the RustCrypto crates it and the vault already use. The sealed enrollment bundle and its transcript are `rightkit_vault_sync::enroll`, shared with the RightPass desktop engine; the byte layout is unchanged, and `Transcript` is now an alias of `EnrollTranscript`.
