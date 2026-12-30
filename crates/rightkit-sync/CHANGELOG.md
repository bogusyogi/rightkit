# Changelog

## 0.4.10

- The engine moved to `rightkit-sync-core` and transcript sync to `rightkit-sync-transcripts`; every public path and feature name is re-exported unchanged.

## 0.4.9

- Additive: feature `archive`, a sealed transcript archive: `archive::inventory` (read-only), a byte budget that is off by default with a 2 GiB cap, sealed multipart upload and verified restore over `ArchiveStore` (`DirectoryStore` included), reconciliation, deletion markers and availability states.
- Additive: with `http` too, `archive::ServerArchiveStore` keeps the archive on the owner's sync server (`/v2/files`); devices hold no bucket key.
- Additive: `Archive::catalog`, `archive::session_roots` and `archive::settled_sessions` (new, settled sessions only).
- Fix: `Archive::upload` fails when the file is rewritten while it is being sent, instead of committing a transcript that `restore` refuses.

## 0.4.8

- Additive: `runtime::KeyedAuth::new` takes any `AuthProvider`, not only `DriveAuth`.

## 0.4.7

- Additive, moved from a host, not compiled: `HistoryRecovery::{replay_if_recorded, finish_after_synced_pass}` and `TranscriptSyncSlot::delete_everywhere_for_renderer`.
- Data loss fixed: with `infer_local_deletions`, a queued deletion was written although the row had been made again, for example while the pass was fetching; every device then erased it. The store is now listed again just before queued deletions are written: one whose row is listed is withdrawn, and when the store cannot be listed none is written. Such a host calls `note_deleted` only after the row is gone. Not compiled.
- Requires `rightkit-child-process` 0.5.20: an older version has no `run_git_read` and the build failed against it. Not compiled.
- Security: checking a memory export against its repository could start a program the repository's git config names. That read now starts none. Not compiled.
- A device whose cloud storage is full still receives. A save the zone refuses as a whole (`Unavailable`, `RetryAfter`, `Transient`) used to end the pass before the downloads, also when only the device record of a `PassHooks::outbound` was refused. Now the pass sends nothing more, applies what it fetched, queues the changes it did not send and ends with that same error and back-off. The change token does not pass a request whose answer was refused. A download that the store deferred no longer replaces a local item that was edited since.
- Data loss fixed: `infer_local_deletions` took every published row the local store did not list for one the owner had deleted here, and deleted it on every device. Now only a row this store listed itself in an earlier pass counts (`Ledger::listed`, new), and when none of those is left the store is taken for lost or emptied: nothing is inferred (event `local_deletions_held`) and only `note_deleted` deletes the rows elsewhere. So the deletion of a store's last row no longer travels by itself, and that row can come back here. A row deleted while a newer version of it waited, or after a save whose answer was lost, is now deleted everywhere instead of coming back. In the first pass after the update no deletion is inferred.
- Additive: `adapter::Rows::land`, `put` with one answer per row, so a store without room can ask for the row again later. The default calls `put` and settles every row, as before.
- `memory_rows`: an export line that cannot be read fails the pass, instead of counting as a deleted memory, and a Membrane that lost its memories is seen as lost also when the book holds refused rows.
- `swift_native_observer!`: a `NativeObserver` over a Swift library's three CloudKit wake symbols under the host's prefix (feature `transcript-host`). Moved from a host app. Additive.

- `transcript_host::TranscriptSyncSlot`: the lazily built process sync, its fail-closed answers when it cannot be built, the download notifier and the wake calls. Moved from a host app. Additive. Written, not compiled. (bogusyogi/heardright#349)
- `runtime::spawn_pass_thread` takes closures as well as function pointers, so a host that keeps its sync in one value can start it. Source compatible.
- New feature `memory-rows`, module `memory_rows` (`MemoryRows`, `MemoryHost`): Membrane memories as a sync family, with the same book file and row ids. The host gives its state folder, the Membrane locator, its secret detector and its log. Additive. Written, not compiled.

- `copy_zone` and `ZoneCopy`: copy every record of one `Backend` zone into another, for a move between sync providers. Records are matched by record name, so a repeat adds nothing; where both sides hold a record, the later `updatedAt` stays. Tombstones travel. The source is not changed. Additive.
- A record sealed with a key this device does not hold no longer stops its zone. It used to fail every pass, so nothing after it arrived: after a key was replaced, and on a device approved after a rotation. Now the other records apply, the cursor moves, the record is kept in `Ledger::unreadable` (new, event `records_unreadable`, counted in `PassReport::quarantined` when first met), is never written over by a local item or deletion, and applies once the key arrives. A device that may be behind a rotation (a record not older than its own key) still sends nothing. A server record that cannot be decoded no longer holds back newer items. New defaulted `Backend::fetch_readable_changes` and `unreadable_key`: a wrapper around an `EncryptingBackend` forwards both. New `cipher::sealed_version`: the key version a record says it is sealed under, which a replacement key has to start above. Not compiled.

## 0.4.6

- New feature and module `history-recovery` (moved from HeardRight, heardright#349): `HistoryRecovery` joins the recovery ledger to rightkit-db's encrypted lifecycle. The app gives its marker file, its clock and, when it syncs, its consent. Additive.
- `history-recovery` does not choose a SQLCipher provider: the host enables `sqlcipher-libtomcrypt` or `sqlcipher-system` on its own `rightkit-db`, and without one the build is refused.

## 0.4.5

- Document `duty_lease` as retained and authorising nothing that cannot be undone, with the consumer audit for Prana MSH-3 (C17). Documentation only: no item and no merge behaviour changes.

## 0.4.4

- Add `transcript_host::renderer_status`: `RendererSyncStatus`, `StatusCopy`, `map_status_report`, `renderer_status`, `map_delete_outcome` and `delete_everywhere_for_renderer` turn a `StatusReport` and a delete-everywhere outcome into what a renderer shows. The host supplies every string through `StatusCopy`.
- Additive only: no existing item changes.

## 0.4.3

- Sync families (ME-4, RK-9; feature `cipher`, additive): `families::Family` is the closed list of what syncs (memories, profile entries, the Inbox, facts, schedules, standing instructions, cursors; Google tokens, secrets and repository text have no family), each with its own zone name and record type. `FamilyItem` is the one generic item (id, `createdAt`, `updatedAt`, origin device, a schema number and an opaque body that travels byte for byte as a `Bytes` field, capped at 1 MiB), `FamilyMapper` its `RecordMapper`, `item_id` a stable 64-character record name for any row key, and `families::sync_config` the engine settings an encrypting provider needs. The hosts that own the stores implement `LocalStore<FamilyItem>`; this crate depends on none of them. Run each family behind `cipher::EncryptingBackend` with keys from `rightkit-sync-keys` (its new `sync` feature bridges them). Written, not compiled. No unit tests, per the 2026-11-03 rule.
- One key-provider trait: `cipher::VersionedKeyProvider` (`u32` key versions, the width `rightkit-sync-keys` uses) is what `RecordCipher`, `EncryptingBackend` and `Vault` now hold. The `u8` `KeyProvider` stays, with the shim `cipher::LegacyKeys(Arc<dyn KeyProvider>)`, and `StaticKeys` implements both. New constructors `RecordCipher::new_versioned`, `EncryptingBackend::new_versioned`, `Vault::new_versioned`; the old ones are unchanged and wrap their provider in `LegacyKeys`. A key version above 255 is sealed in a new format 2 (`[2][version u32 BE][key id length u8][key id][salt][ciphertext][tag]`, version and key id in the associated data, so two keys at one version are distinguishable; `VersionedKeyProvider::current_identified` and `key_for_identified` carry the id, with defaults that ignore it); versions up to 255 are still format 1 and byte-for-byte what was sealed before, and format 2 with a small version is refused. Readers on an older release quarantine a format-2 record, so do not rotate past version 255 until every device is updated. A wide version a provider lacks is reported as `OpenError::Keys(Unavailable)` (no `u8` to put in `UnknownKeyVersion`); the engine retries it as before.
- One canonical account-scope function: `scope::account_scope(app, zone, account_id, key_id: Option<&str>)` (features `drive`, `http`), length-prefixed, equal to `rightkit_sync_keys::account_scope` when a key id is given. It is opt-in for new ledgers as `http::canonical_account_scope`, `drive::canonical_account_scope` and `drive::canonical_account_scope_with_key`. `http::account_scope` and `drive::account_scope` keep returning the strings they always did (`rightkit-cloud|...` and `rightkit-drive|...`), so an existing ledger never resets; `legacy_account_scope` in both modules is the same value under an explicit name. Written, not compiled; no unit tests, per the 2026-11-03 rule.
## 0.4.2

- Export `RecoveryConsent` & `ReplayReceipt` at crate root under `transcripts`, sharing existing `recovery_marker` types & durable consent checks.

## 0.4.1

- Add durable transcript recovery markers, consent binding & replay completion under the `transcripts` feature.

## 0.4.0

- Added `transcript-host`: consent/account authority, guarded ledger, scoped deletion outbox, windowed history, event-driven scheduler & macOS CloudKit transport; host retains product values, history storage & UI copy.
- Disable & activation rollback verify final helper stop under transition serialization, independently attempt durable revocation & preserve combined failure status. Poisoned outbox mutex & exhausted epoch no longer bypass revoked-fence persistence; no fresh consent epoch is issued on exhaustion.
- Added shared locking across built-in ledger writers, migration absence checks & guarded generation/account checks. Generic `FileStorage` keeps unconditional-byte-store semantics after lock acquisition.
- Added bounded no-follow transcript state reads, scoped-outbox protection, bounded helper queues/response entries, batched deletion hand-over/withdrawal & capped uploads per pass. Existing transcript migration provenance & version-store preservation remain intact.
- Raised `rightkit-child-process` floor to `0.5.12`; retained `rightkit-fs` floor `0.4.15` & enabled `lock`. Optional host feature adds Tokio `sync`, `time` & `rt`.

## 0.3.1

- Added optional `transcripts` feature: transcript mapper, stable logical ids, local edit versions, durable deletion outbox, consent scope gate, legacy ledger migration, CloudKit environment pin & retry classifiers, extracted from HeardRight.
- `TranscriptSyncProfile` supplies record type, identity domains, default source, helper bundle names & state file names; `authorize_scope` accepts host account-change wording. Existing hosts retain their original values to preserve synced identity & on-disk formats.
- Raised `rightkit-fs` minimum to `0.4.15` for atomic replacement options.
- Legacy migration excludes unproven account data without blocking normal sync: ack seeds require matching nonempty scopes; tombstones, pending deletions & aliases require matching ack ownership or current account's scoped filenames. Existing version entries stay intact; proven seeds with unreadable/malformed versions return an error before destination writes, retaining retry after repair.

## 0.3.0

- Requires `rightkit-http` 0.4.0 (a breaking release), so this release is breaking too.

## 0.2.3 (unpublished)

- New feature `cloudkit-live` (no library code): `tests/helper_e2e.rs` builds only with it, as `vault-s3` gates the real-bucket test. A default test build no longer consists solely of tests that must be skipped, which the gate refuses (rightkit#1560).
- Fixed: the S3 vault passed a `&hmac::Tag` where `hmac_sha256` takes bytes (`mismatched types` in the lib test build); it passes the tag's bytes.
- Fixed: the `budget` bench cloned `HelperBackend`, which is not `Clone`; it takes a second handle from the helper (`helper.backend()`). Benches compile under clippy again; no library change.
- Removed the `rightkit-sync-fake-helper` binary and every fake-helper case of `tests/helper_e2e.rs` (Adrian, 2026-11-03: no fakes, end-to-end only); the two `real_swift_helper_*` cases against the real CloudKit container stay.
- Removed (breaking, Adrian, 2026-11-03: "no dummy data, no fucking made up shit. real data."): `MemoryBackend`, `MemoryStorage` and `MemoryConditionalStore` (in-process stand-ins), and the doc-hidden `CloudKitHelper::debug_call` and `CloudKitHelper::backend_debug_write` (they drove the memory backend). The `budget` bench now runs the engine over the real signed CloudKit helper and the app's real container (fresh zone `rk-budget-<pid>-<time>`; `RIGHTKIT_CLOUDKIT_HELPER`, `RIGHTKIT_CLOUDKIT_CONTAINER`, `RIGHTKIT_CLOUDKIT_SUBSCRIPTION`; credentials are the signed-in iCloud account's) and fails, never skips, when they are missing. `tests/helper_e2e.rs` and `tests/vault_race_real_bucket.rs` keep their ledgers in a real `FileStorage` file. `ci/consumers/rightkit-sync` is compile-only. The recorded 0.2.2 budget measurement in `runtime-budget.json` is from the removed in-process zone (scope `synthetic`) and must be re-measured against the real container before the next release.
- Tests (rightkit#1307): the two `real_swift_helper_*` cases in `tests/helper_e2e.rs` no longer start the Swift helper with `--backend memory` (removed in RightKitSwift 0.9.1; no dummy data). They run the signed `rightkit-cloudkit-helper` against the app's real CloudKit container (`RIGHTKIT_CLOUDKIT_CONTAINER`, `RIGHTKIT_CLOUDKIT_SUBSCRIPTION`, optional `RIGHTKIT_CLOUDKIT_HELPER`), each run in a fresh zone of the private database, and fail rather than skip when an input is missing; they are `#[ignore]`d because they need an entitled helper and an iCloud account. The stale-save test's "other device" is a second helper process on the same zone (the memory-only `backend_debug_write` is no longer used). The fake-helper cases are unchanged. Not run.
- **New: `vault` module and features `vault`, `vault-s3` (rightkit#966).** Conditional-object vault sync, separate from the record engine: `Vault`, `VaultState`, `VaultConfig`, `VaultSync`, `VaultOutcome`, `MergePolicy` (closure or `KeepBoth`), `Resolution`, `VaultConflict`, the `ConditionalStore` provider contract (`get`, `put_if_absent`, `put_if_match`, `PutResult`, `StoredObject`), `MemoryConditionalStore`, and `vault::s3::{S3ConditionalStore, S3Config, Credentials}` (R2 and S3, Signature V4). Immutable sealed state objects uploaded create-only, one sealed head swapped with `If-Match` (`If-None-Match: *` on first write), readback after an uncertain write, bounded retries, three-way merge with a consumer policy, rollback and fork detection, and a sealed local ledger. Reuses `cipher::RecordCipher` and the `wire` base64; adds no dependency. `tests/vault_race_real_bucket.rs` (two writers, one winner, no loss) is `#[ignore]` and needs a scratch bucket and credentials; not compiled, not run.
- Ruling (rightkit#967): the `http` feature is supported, not parked. `packages/sync-worker` is deployed for HeardRight and is the server side of `rightkit-sync-http/1`, so the README feature row, `Cargo.toml` comments, `API.md`, the `drive` module docs and the capability summaries (`rightkit-ownership.json` of this crate and of `@rightkit/sync-worker`) now say so; the 0.2.0 "parked" note is superseded. Docs only; no code change. Evidence: `packages/sync-worker/README.md` (deployed Worker, HeardRight first consumer) and `wrangler.toml`.
- `wire`: a `persistence` error kind (rightkit#751). `SyncError::Persistence` crosses the helper wire as `persistence` and comes back as `SyncError::Persistence` instead of degrading to transient; an unknown kind still reads as transient, so older peers are unaffected.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.2 (2026-10-17)

- Depend on rightkit-child-process 0.5.0 (and rightkit-sandbox 0.5.0 where used); no behaviour change.

## 0.2.1 (2026-10-17)

- **Bounded working set per pass** (bogusyogi/rightkit#344). The remaining O(records) cost after the ledger clone was gone was the pass itself: `LocalStore::all()` cloned every local item, and the pass held every local item, a second copy of every decoded remote item, a third in the download list and a fourth in the apply batch. Now: new optional `LocalStore::list_page(after, limit) -> SyncResult<Option<Vec<T>>>` (default `Ok(None)`, so existing stores keep working through `all()`); the pass scans the local store once, a page at a time, keeping only the items that must upload and the headers of items that also have a live remote entry; remote entries keep the header and the raw record instead of the decoded item; downloads are planned from ids and sort keys and decoded and applied in chunks of 1,000 (same global `(createdAt, id)` order, same deferral stash, same `Err` abort semantics); ledger alias and version updates iterate the delta in place instead of copying it. Sync semantics are unchanged: the ordering, conflict handling, idempotence and rollback tests are the same, plus `tests/paged_pass.rs` proves the paged pass equals the full pass (reports, ledger, local and remote state) at page sizes 1 to 1000, including boundaries that split an upload from a download and inferred deletions. New: `SyncEngineBuilder::local_page_size(n)` (default 1000). A store whose pages do not advance past the cursor fails the pass (`Failed`) instead of looping. `benches/budget.rs`: its local store is now a `BTreeMap` implementing `list_page` (workload unchanged). `runtime-budget.json` ceiling is not changed here; re-derive it after measuring.
- `LedgerStore::mutate` no longer clones the whole ledger per mutation for rollback; it keeps the last persisted bytes and restores from them on a failed save (same persisted-state semantics, tests in `src/ledger.rs`). Declares a bounded `residentMemoryBytes` ceiling in `runtime-budget.json` (bogusyogi/rightkit#344).

## 0.2.1

Nothing compiled or run locally; verification is the CI run.

- **New: `schedule` module** (rightkit#155): `sync_once(&mut engine, &SyncBudget, &SchedulePolicy) -> SyncReport`, one bounded unit of sync for a host scheduler (Android WorkManager first), plus the pure `next_delay`, `work_outcome` and `should_continue`. `WorkOutcome` (`Success`/`Retry`/`Failure`) maps to WorkManager results. Never sleeps or spawns; the default budget is one pass. Suggested delay: 900 s idle, the engine's figure after `Pending`/`Deferred`/failure, never below 15 s, `None` for `Disabled` and `ConsentRequired`. New exports: `sync_once`, `next_delay`, `work_outcome`, `should_continue`, `SyncBudget`, `SchedulePolicy`, `SyncReport`, `WorkOutcome`. Unit tests in `src/schedule.rs`.
- `BackoffPolicy` now derives `PartialEq`.
- Docs: Android requirements of the `drive` path (no `target_os` cfgs; `--no-default-features --features drive`; TLS root store needs the `rightkit-android` `platform-verifier` init or `TrustRoots::Bundled`, rightkit#149) in the `drive` module docs and README, with the Kotlin call contract.

## 0.2.0

Nothing compiled or run locally; verification is the CI run.

- **New: consent gate on an account or scope change** (rightkit#124). `SyncConfig::require_consent_on_scope_change` (default `false`, so existing behaviour is unchanged). When on and the signed-in scope differs from the one the ledger is bound to, the pass returns the new `PassOutcome::ConsentRequired(ConsentRequest { from, to })` before any backend call: nothing is prepared, downloaded, uploaded or tombstoned, and the ledger is not reset. The request is stored in the ledger (`Ledger.pending_consent`, with the bound `Ledger.scope`), reported once through the observer as `consent_required`, and readable with `SyncEngine::consent_request()`.
- **New: `SyncEngine::grant_consent(to, ConsentChoice)`**. `Merge` resets the ledger for the new scope and publishes local items into it; `StartFresh` resets it too but withholds every item present locally (`Ledger.withheld`) from upload, deleting nothing. Refused when nothing is pending, `to` is not the pending target, or the signed-in scope has moved on again.
- Signing back in to the bound account clears a pending request. First bind and pre-scope ledgers need no consent.
- **Breaking for exhaustive matches**: `PassOutcome` gains `ConsentRequired`, and `SyncConfig` gains a field (use `..SyncConfig::default()`). New exports: `ConsentChoice`, `ConsentRequest`. Tests: `tests/consent.rs` (fake provider with two zones behind one switchable account).
- **New: `cipher` module and `EncryptingBackend`** (feature `cipher`, rightkit#141). Wraps any `Backend` so a provider only stores ciphertext. Per record: random 16-byte salt, HKDF-SHA256 to a one-use ChaCha20-Poly1305 key and nonce (`ring`), envelope `[format 1][key version][salt][ciphertext][tag]` in one `enc` field. `name`, `type`, `change_tag`, `updatedAt` and `deletedAt` stay in clear; every other field is sealed. Associated data binds format, key version, zone, record type, record name, `updatedAt` and `deletedAt`, so ciphertexts cannot be moved between records, types or zones, re-versioned, or turned into or out of tombstones. Keys come from a `KeyProvider` (`StaticKeys` for tests); a key-version byte supports rotation. A missing key or key version fails the call with `Unavailable` and the cursor does not advance; corrupt ciphertext is quarantined (field-less shell, never a tombstone); a tombstone without `enc` is quarantined the same way (counted in `CipherStats::unauthenticated_tombstones`), so every deletion a client applies is authenticated; a server may compact tombstones but must keep their sealed `enc`. `server_record` of conflicts is opened too. `CipherStats` counts outcomes. Tests: `tests/cipher.rs`.
- **New: `http` module** (feature `http`, rightkit#143): blocking `HttpBackend`, `HttpAuth`/`TokenSource`, `account_scope(app, zone, account, key_id)`, `sync_config()` (consent required), `erase_account()`, `health()`. Protocol: `HTTP-PROTOCOL.md` (`rightkit-sync-http/1`, as implemented by `packages/sync-worker`). `HttpBackend` refuses any plaintext field and ignores the `deleted_record_names` member of a changes page (a bare name list cannot be authenticated; deletion is a tombstone record). `HttpBackendConfig::max_batch` defaults to 40, the free-plan `max_save_records` a server advertises in its health response (the protocol maximum is 100). Tests: `tests/http_backend.rs`, `tests/http_encrypted.rs` against an in-process fake server (`tests/common/fake_server.rs`).
- **New: `tests/two_engines.rs`** (rightkit#142): two engines over one local store (CloudKit plus HTTP bridge) converge across both zones with edits and deletes in both directions, with no upload ping-pong, and a record one engine quarantined is never published by the other.
- **New: `drive` module and `DriveBackend`** (feature `drive`, rightkit#161): the non-Apple own-cloud backend. Syncs through the user's Google Drive `appDataFolder` (scope `drive.appdata`, the user's own quota, no service of ours) over `rightkit-http`'s blocking client: zone = folder, record = one JSON file in the shared `wire` encoding, tombstones kept, cursor = the Drive changes page token (first fetch lists the folder page by page, then follows `changes.list` with `spaces=appDataFolder`). The access token comes from the caller (`DriveTokenSource`, `FnToken`; `DriveAuth` is the `AuthProvider`), so desktop (`rightkit-oauth` loopback) and Android (Kotlin `AuthorizationClient`) can both feed it; no `rightkit-oauth` dependency. Drive documents no atomic compare-and-swap, so `SavePolicy::IfServerUnchanged` is check-then-write with a documented race window (module docs, README, API.md). Errors map to the engine's classes (401 `Unavailable`, 403 rate limit / 429 / 5xx `RetryAfter`, 404 absent or `ZoneMissing`, other 4xx `Unavailable`). Removals in the change feed are ignored; a removed zone folder or a cursor of another folder gives `ZoneMissing`. Tests: `tests/drive_backend.rs`, `tests/drive_two_engines.rs` against an in-process fake (`tests/common/fake_drive.rs`). Not exercised against real Drive.
- **The `http` feature is parked** (the RightKit sync service, #143 to #147 and #160, is not being built; `drive` replaces it for non-Apple platforms). The code stays for the record and is not a supported backend.
- **New features**: `helper` and `process-usage` (both default on, so current users are unchanged) gate the helper module and the `rightkit-child-process` dependency (`SyncStatus::process`). The record wire encoding moved to `wire` (still reachable as `helper::wire`).
- Cargo.lock needs regenerating (new optional dependencies `ring`, `zeroize`, `rightkit-http`, and `rightkit-child-process` becoming optional). The `drive` feature adds no dependency beyond `rightkit-http` and `rightkit-fs/digest` (the same set as `http`).
- Not done: the Development-signed CloudKit helper variant for tests named in the issue is outside this crate's source.

## 0.1.1

- New `SyncEngine::metrics()` returning `SyncMetrics`: pass and failed-pass counts, last pass duration, downloaded, uploaded and tombstone totals, and ledger queue sizes (remote versions, tombstones, pending uploads, pending tombstones, deferred applies). `SyncMetrics` is re-exported. `run_pass` records each pass; sync behaviour is unchanged.
- New `benches/budget.rs` (`rightkit cargo bench -p rightkit-sync --bench budget`) measures the runtime budget: a 100,000-record `MemoryBackend` zone with steady-state two-way passes. Figures are in README "Runtime budget".

## 0.1.0

- First release. Brand-neutral cloud sync engine: change tokens, tombstones, last-writer-wins conflict resolution, resumable batches, offline queue, retry and backoff, account-scoped ledger, adapter traits, and the `CloudKitHelper` line-JSON helper backend with a `MemoryBackend` reference zone.
- `FileStorage::save` now writes through `rightkit_fs::atomic_write_private` (unique temp file, `fsync` of file and directory, owner-only), replacing a fixed `.tmp` name with no `fsync`. Adds the `rightkit-fs` dependency (`fs` feature only).
- The `rightkit-sync-fake-helper` binary and `tests/helper_e2e.rs` are repository-only and are excluded from the published package.
