# Changelog

## 0.13.1

- Fixed: a refusal of the sign-in, sign-up and recovery steps came out as `internal`. The core's code is passed on now, among them `recovery_code_missing` and `recovery_codes_differ`.
- `sign_in_prove` fails with why the master password step failed: `wrong_master_password`, `sign_in_ended`, `too_many_attempts`, `server_unreachable` or `server_refused`.
- `sync.pass` answers `problem`: `storage_withdrawn`, `storage_unavailable`, `device_removed`, `device_refused` or null. The worker dropped it.
- `SignUpView` has `errorCode` and `progress`, which the core already sent.

## 0.13.0

- Breaking (`WASM_ABI_VERSION = 15`): needs `rightkit-vault-wasm` 0.11.0.
- `CoreErrorCode` has `password_required`.
- Turn passkey unlock on just after the password with `enrollPrfUnlocked`; the vault worker takes `passkeyEnrolment`. One start per unlock.
- A web vault locks after 30 minutes unused (was 5).

## 0.12.0

- Breaking (`WASM_ABI_VERSION = 14`): needs `rightkit-vault-wasm` 0.10.0.
- New commands `export_backup`, `restore_backup`, `import_preview` and `check_up`. `import_file` takes `folders`.
- `manage` takes `rename_folder`. Drafts, summaries and rows have `template`. The status has `firstDownloadDone`.
- A `field_invalid` error carries `field`.
- A backup is refused as `stale` in a tab that has not read what another tab saved.

## 0.11.0

- Breaking (`WASM_ABI_VERSION = 13`): needs `rightkit-vault-wasm` 0.9.0. No change of its own.

## 0.10.0

- Breaking (`WASM_ABI_VERSION = 12`): needs `rightkit-vault-wasm` 0.8.0. `totp` also answers `period`.
- `browse` takes `offset` and `limit`, and says how many items are in the trash.
- New commands `trash`, `manage`, `item_forms`, `item_form` and `password_strength`. `import_file` takes a `folder`. `delete_item` stays the deletion for good.
- `save_item` keeps what `item_form` does not show, whatever the draft says of it.
- An item leaves the trash for good after its retention time: once an unlock, after a sync that sent everything, or when the trash is opened in a vault without a server.

## 0.9.0

- Breaking (`WASM_ABI_VERSION = 11`): `recover_complete` is refused (`conflict`) before anything is sent where a vault is held, unless `replace: true`. The new `recover_local` says whose vault that is, whether it was ever synced and whether changes may be unsent. The answer has `stored` and `codeActive`: the old recovery code works until the new one has been sent (`recovery_code_active`), and no code is given that never would. `forget_vault` removes a locked vault from this browser.
- Fixed: a recovery in a browser that holds a vault changed the password on the server and then could not store the vault. The recovered vault now takes its place in one write, sync address included.
- Fixed: `sign_in_prove` is refused before anything is sent where a vault is held.

## 0.8.0

- Breaking (`WASM_ABI_VERSION = 10`): `sign_in_session`, `recover_bind_session` and the sign-up action `session` use the session of the account site, on a host of its own; its cookie is sent only where the core says so. `SignUpView.fromSession`.

## 0.7.0

- Breaking (`WASM_ABI_VERSION = 9`): passkey enrolment, the Google and Apple redirect and the recovery passkey are the core's; the worker stores each step. New commands `recovery_code_pending` and `recovery_code_saved`; `change_password` reports `passwordChanged` and `syncOwed`.
- Breaking: vault format 3 (`VaultMeta.file`), no Secret Key, wasm ABI 8. `unlock(password)`. `signup` gains
  `first_sync`; `sign_in_prove`.
- Removed: pairing, recovery-code sign-in and their transport, `reset_empty_vault`, `acknowledge_revision`,
  `recovery.*`, `sync.prepare_owner_claim`, `sync.verify_ownership`, `unlockViewSources`, `needsSecretKey`.

- Removed `createCloudflareSetup` and the setup relay; `signup`, `sign_in`, `recovery_sheet`, `browse` commands.


- Breaking: `createVaultSession` takes `guard` (the wasm `LockGuard`) in place of `idleMs`; the lock rule is Rust's and
  applies while `enroll` holds keys. Wasm ABI 7.
- `createBackgroundSync`, the `import_file` command, a request for persistent storage on unlock.

## 0.6.2

- Added `reset_empty_vault`, `WorkerStatus.canResetEmptyVault` and `VaultSession.resetEmptyVault()`: a locked vault made on this browser can be erased while it holds no items, was never synced and has no passkey here. The check and the wipe are one step across tabs.

## 0.6.1

- Added: setup gives the Cloudflare OAuth access token back when it finishes, fails or is reset. It waits at most five seconds for the answer. A pasted API token is left alone.
- Added `authMethod` (`"oauth"`, `"token"` or `null`) to `CloudflareSetupState`.

## 0.6.0

- Breaking (`WASM_ABI_VERSION = 6`): requires `rightkit-vault-wasm` 0.4.0.
- Added stateless same-origin Cloudflare setup relay (`createCloudflareSetupRelay`, `matchCloudflareSetupRoute`) and browser setup client (`createCloudflareSetup`, `verifyWorkerBundleHashes`, `generatePkcePair`, `buildCloudflareTokenTemplateUrl`) with zero-secret `OWNER_ROOT_SIGN_KEY` claim, page-baked SHA-256 bundle verification, resumable unfinished setup via `health.claimed` + device challenge verification, OAuth PKCE callback surviving reload, and multi-account selection.
- Added `sync.prepare_owner_claim` (refusing already-paired/enrolled browsers), `sync.verify_ownership`, `sync.set_origin` (refusing replacement once pinned), and `sync.get_origin` worker commands.
- Changed: a sync request that failed on the network or with a 5xx is sent once more.

## 0.5.1

- Added `WORKER_TRUSTED_TYPE_POLICY` (`"rightkit-worker"`) and `createTrustedWorker(url, options)` (`src/trusted-worker.ts`, accepting `URL | string` such as Vite `?worker&url` imports) to construct dedicated workers with a cached same-origin Trusted Types `TrustedScriptURL` policy under strict `require-trusted-types-for 'script'` CSPs, with validated `URL` fallback when `trustedTypes` is absent.

## 0.5.0

- Added end-to-end WebAuthn PRF remembered-browser unlock wiring:
  - `WasmBindings.vault_open_with_prf` and `VaultWasm.openVaultWithPrf` (zeroes PRF output on every path; adds `unsupported` to `CoreErrorCode`).
  - `unlock_prf` command in `CommandMap` and `startVaultWorker` (accepts optional `enrollDatabase` or `readPrf`, refuses when revoked or mismatched with `stale_prf`, zeroes output on every path).
  - `VaultClient.call` transfers and zeroes secret `Uint8Array` buffers; `describeVaultError` accepts optional `stalePrf`.
  - `VaultSession.unlockPrf` shares the same lock-race and unfinished-recovery hold handling as `unlock`.
  - New `createPrfUnlock` page controller for the unlock screen with honest password + Secret Key fallback when PRF is unsupported, cancelled, or stale.
  - `rightkit-vault-wasm-build` now also verifies that `vault_open_with_prf` is exported.
- Added `DEFAULT_AUTO_LOCK_MS` (5 minutes) in `auto-lock.ts` and made `idleMs` optional in `AutoLockOptions` and `VaultSessionOptions`.
- Added `RevokedGate.recheck()` so other open tabs reconcile a revocation marker immediately when locked via `BroadcastChannel`.
- Fixed `startEnrollWorker` `prf_begin` on recovered browsers to read sealed `deviceKeys` from the vault store's sync records when no enroll device record exists.

## 0.4.0
- Security, not compiled: needs `rightkit-vault-wasm` 0.3.0 (ABI 5), which never reveals the secrets the vault uses itself. Kept secrets of an edited item are now carried over inside the core; the worker reads none.
- Fixed, not compiled: a code is made from `totp_seed` or `totp`.
- **Breaking:** `ItemSummary.hasCode` says an item can make a code.
- Additive: `createRevocation` takes the enroll client, `createVaultSession` takes `enroll`, `createSyncPass` takes the session's `call`, and `requireSyncOrigin(raw, sentence)` refuses a set but invalid sync origin at build time.

## 0.3.0
- Fixed (data loss): a sync in one tab deleted an item saved in another tab since this one was unlocked, before it was sent. One tab at a time now works on the stored vault, so a save waits for a running sync. A sync in a tab that missed another tab's write is refused as `stale` before it sends anything, and that page locks and says why. A tab no longer writes into a vault another tab wiped or replaced, and two tabs that enroll at once no longer mix two vaults. Not compiled.
- Breaking: `CiphertextStore.syncStep` replaces `commitSync`. An app's own `StoreBackend` needs `exclusive`; the IndexedDB one uses a Web Lock and refuses as `unavailable` in a browser without them. `isLockedError` is also true for `stale`.
- New command `rightkit-vault-wasm-build`: the reproducible build of `rightkit-vault-wasm` for a web app. It refuses a crate or `wasm-bindgen` version that differs from the exact pin, and takes the memory ceiling from `WASM_HEAP_CEILING_BYTES`.

- New page controllers: `createItemPane` (its `clearError` drops a shown failure), `createItemEditor`, `createSyncPass`, `createPrfPanel`, `createRevokedGate`, and the adapters that give `@rightkit/vault-ui` the web worker (`describedGuard`, `generatorVault`, `unlockViewSources`, `searchSource`, `totpReader`, `secretReader`, `itemReader`, `firstCollection`).
- New `describeVaultError` and `describeEnrollError`: the app gives one sentence per code.
- `createPairing` holds the typed fields, gates each screen and submits it; `leave` ends the worker. `createRecovery` has `leave` too.
- `EnrollClient` stops on `pagehide`, and `createVaultSession` takes `onLock`.
- `buildItemDraft` refuses an empty title, and an edited item keeps its stored kind.
- New `createVaultSession`, `runSyncPass`, `buildItemDraft`, `enrollPrf`, `createPairing`, `createRecovery` and `createRecoveryFinishing`.
- New `hold`: the automatic locks also apply while an unfinished recovery is held after an unlock, a first-time recovery included, and to an unlock still under way. A failed recovery check locks the worker again.
- `EnrollClient.stop` settles a call that waits for the worker to start.

## 0.2.0

- **Breaking:** `openIndexedDb` takes the database name and the wording, and the lock channel name is a parameter. An app keeps its current names, or its browsers lose their stored vault.
- New: pairing, recovery sign-in, the enrollment store, passkey enrollment and revocation, with their worker (`startEnrollWorker`, `EnrollClient`, `RecoveryAttempt`, `finishRecovery`, `createRevocation`), and `startAutoLock`.
- New `parseHttpsOrigins` and `syncRefusal`. `sync.pass` says whether the server refused the sign-in (`serverRefused`): an outage no longer reads as a refusal.
- Needs the wasm core at ABI 4. `sync.pass` carries the verified `roster`, and `Revocation.reconcilePass` wipes and locks only on a verified revocation of this device.
- Fixed: a browser that joined by pairing had no sync records, so it could not sync. One paired earlier has to be set up again.

## 0.1.0 (unpublished)

- First release. The vault client moved out of `web/src` of the RightPass app, behaviour kept: `crypto/{client,protocol,types,wasm,worker}.ts` and `storage/store.ts`, with no copy, theme or UI.
- `bindVaultWasm(load)`: the wasm operations bound to an app-supplied loader. The package does not import the module. An ABI mismatch is refused.
- `startVaultWorker(deps)`: the worker's command set, with `acknowledge_revision`. The enrollment, pairing, recovery, passkey unlock and sync transport commands stay in the app.
- `VaultClient`: the UI-thread handle; the app supplies the worker factory.
- `CiphertextStore` over a `StoreBackend`: IndexedDB (`openIndexedDb`) in a browser, `MemoryBackend` for tests. Every write is one transaction. A queued revision keeps its row until its operation is acknowledged, and the store refuses a delete of a queued revision.
- `encodeForCore`, `decodeDelta`, `decodePersisted`: the base64 JSON boundary. Only the known envelope byte fields are decoded.
- Shape guards in `types.ts` refuse any field a storage record does not name. Offline rule: storage holds sealed bytes and public metadata only.
- Sync and recovery in the worker, on ABI 3 (`WASM_ABI_VERSION` is now 3; `WasmBindings` adds `VaultSync` and `RecoveryNew`):
  - `sync.pass`: one pass with the server, refused while another runs (`busy`) and after a rollback until the vault is
    locked and unlocked (`rollback`). The state and the vault are written in one storage write.
  - `recovery.prepare`: writes the header, device keys, pin and recovery record, then returns the entry. The new code is not
    returned here, and is stored only sealed.
  - `recovery.finish`: repeatable. Returns the new code on every finished call, after a restart too: it is kept sealed in
    the recovery record. `missingKeys` counts keys that cannot be opened; `acceptMissing` goes on without them.
  - `recovery.saved`: the person has the new code, so the record is dropped.
- `createSyncFetch(origin)` (`sync-fetch.ts`): the synchronous XHR the core waits on. Only `/v1/` and `/v2/` paths, answers
  only from the configured origin, 32 MiB cap, 10 s timeout where allowed, `null` for any failure.
- Storage: IndexedDB version 2 adds the `sync` store (`syncState`, `deviceKeys`, `pin`, `recoveryRecord`). The upgrade creates
  only missing stores and keeps every record. `wipe` clears the `sync` store too.
- `startVaultWorker` deps: `syncOrigin`, `makeSyncFetch` and `nowMs` are optional; without `syncOrigin` the sync and
  recovery commands refuse.
- Error codes added to `CoreErrorCode`: `pair_order`, `recovery_invalid`, `bundle_invalid`, `roster_invalid`, `rollback`,
  `sync`, `busy`.
- Tests added: `sync-fetch.test.ts`, `sync-store.test.ts`, `sync-worker.test.ts`.
