# Changelog

## 0.4.0

- **Breaking:** `rightkit-password-vault` is no longer a dependency, and the features `driver`, `mirror`, `worker-auth` and `record-store` are gone with the modules `driver`, `mirror` and `worker_auth`. They worked on Ward's vault and are Ward's; the source is at RightKit commit `12d046c20e`.
- **Breaking:** the code that stays reaches a vault only through small interfaces the host implements: `header_sync::HeaderVault`, `BrowserVault` and `recovery_wraps::RecoveryWrapForm`. What it checks, the order, the signed and stored bytes and the domain strings are unchanged, and held by vectors computed outside this crate.
- **Breaking:** `SyncClient::check_record` returns a `CheckedHeader` that only it can make, and `take_checked_header` takes nothing else.
- `header_sync`, `recovery_wraps` and `sign_in_browser` need no feature now.
- Public for the host that owns the driver: `http::DeviceSession` (`first_party`, `base`, `send`; it hands out no key and no token), `SyncClient::follow_roster`, `check_record` and `take_checked_header`.

## 0.3.10

- A pass asks for all it reads in one request (`SyncServer::read_ahead`), and a push brings back the log after it. A server without `POST /v2/sync/batch` is asked call by call as before.
- A change is sent 50 ms after it is made; it waited up to 5 seconds.
- The live line (`SyncServer::live_wait`, `GET /v2/sync/live`): a device that is open is told at once when another one changed something, and runs a pass.
- `SyncServer::forget_ahead`: a host whose saved state changed drops what was read ahead for the earlier one. A write drops it too.
- A device takes up the counter of its own checkpoint when the server has one that it could not save.
- `DeviceSigner`: what a device signs with, without the seed that opens wraps. A connection holds this and no longer `DeviceKeys`. `mirror::ReadFrom` tells from the saved state, with the signing seed alone, what to read ahead.

## 0.3.9

- `HttpSyncServer::trouble` says whether the latest request got no answer (`ServerTrouble::Unanswered`) or a server that could not serve it (`ServerTrouble::Unavailable`).

## 0.3.8

- `driver::unsent_in`: the rule behind `vault.sync.set_aside`'s `unsent`, for a host with no `SyncHost`.
- Fixed: the answer to a changed sync server could name the old one when the vault was locked meanwhile.

## 0.3.7

- `driver`: `vault.sync.set_aside {}` -> `{folder, unsent}` moves the vault of this device, with its sync and recovery state, into a new folder beside it and forgets the device's keys, sync token and sync server, so this device can sign in again. Nothing is deleted from disk; the folder holds an `.rkbackup` of the vault that `vault.backup.restore` reads. Allowed on a locked window; refused with `no_vault`, `travel_away`, `join_open`, `busy` (another process is moving it) and `password_change_pending`. An interrupted move is finished or undone at the next start.
- `driver`: `unsent` counts offline deletes and attached files the server is not known to have, which `<vault file>.files-stored` records.
- `driver`: `SyncHost::on_vault_gone`.
- `Backup::header_matches` accepts the backup of a locked vault, whose header has no integrity value.

## 0.3.6

- `driver`: `vault.sync.take_header {account, password, state}` takes the header of a master password reset elsewhere into the locked vault, under the same checks as a sync pass (`other_account`, `not_synced`, `header_old`, `header_untrusted`, `other_root`, `locked_meanwhile`), in one write.

## 0.3.5

- `driver`: sync and backup go on while either the window or the extension holds the keys.
- `driver`: **changed:** `vault.sync.configure`, `vault.sync.set_token`, `vault.backup.configure`, `vault.travel.leave` and `vault.travel.return` answer `locked` on a locked vault, also with nothing open.
- `driver`: recovery and joining answer `extension_open` while only the extension is open.
- `driver`: removing a device records the root key rotation it owes before the removal.

## 0.3.4

- `backup`: the encrypted backup file, built without the `driver` feature so a browser writes and reads the same one.

## 0.3.3

- `recovery::find_code` takes the one recovery code out of a typed or pasted text, such as a whole recovery sheet.

## 0.3.2

- `vault.sync.sign_in_begin` and `vault.sync.sign_in_finish`: a host puts the new device on the server before anything is written here, so a lost connection leaves no vault behind. The finish names the device the begin answered. `vault.sync.sign_in` does both at once, as before.

## 0.3.1

- `Challenge::with_app` and `RecoveryChallenge::with_app` sign under another app's proof domain.

## 0.3.0 (breaking)

- `vault.sync.revoke` of a member needs the master password (`password_required`) unless the vault was opened with it, and always replaces the root key and the sign-in device.
- A password change survives a lost answer or a restart: `AgentHook::password_changing` takes `&mut Vault`, `password_settling` is new.
- A header this device merely holds is published again at its known version. Compacted revisions still count as ancestors.
- Contracts 1.2 as ruled: `recovery_wraps` and a nonce from `GET /v2/auth/header` behind a recovery ticket, then `POST /v2/auth/recover` `{nonce, signature}`; `recovery_rotate_body` is replaced by `RecoveryChallenge::rotate_body`. WIP: `HttpSyncServer` does not implement `auth_recovery_challenge`, so `vault.recovery.reset` is refused over HTTP.
- Breaking: the device-session signature and the recovery proof bind the suite id (`recovery_proof_bytes`). A rotation waiting for the password is reported as `root_rotation_owed`. `SyncServer::recovery_register` added.
- Fixed: a password change or a root rotation now reaches the other devices (`header_sync`: a device-signed, versioned header with the root key sealed per device, never rolled back), and a device with an old header no longer publishes it over the newer one.
- Contracts 1.1: `rotate_body` signs the new key, salt and cost; `header` is at the crate root (still `driver::header`); `account_device` defines `/v2/auth/header` and `/v2/auth/enroll` bodies and `sign_in_browser`; `SyncServer` gains `auth_challenge`, `auth_rotate`, `auth_header_put`.
- Driver: keeps the header, recovery wraps and sign-in device up to date; rotates the Worker proof key before a password change is written; adds `vault.sync.sign_in`, `vault.recovery.reset` and `vault.recovery.passkey`; a used recovery code is replaced.
- Fixed: replacing a recovery code rotated the root key, which broke the new code's device. Recovery and sign-in devices no longer hold back tombstone collection.
- Fixed: a checkpoint set aside as ahead of the log is saved in `Snapshot` (`pending_cps`), so a restart no longer forgets it.
- Added: `worker_auth` (feature `worker-auth`), the client half of the Worker proof (contract C2), and the sign-in device (`sign_in_device_keys`, `SyncClient::enroll_sign_in_device`, `enroll_with_sign_in`) so a browser with only the password can get the collection keys. The driver does not enroll it yet.
- `driver::header` is public. A checkpoint still ahead of the log or roster after a further full read is now a `Rollback`.
- Suite ids and hybrid wrapping (P2.1, P2.2): device encryption keys are X-Wing (X25519 with ML-KEM-768) `KemKey`s; `KeyWrap` and the enrollment bundle are HPKE (`hpke` =0.15.3, `x-wing` =0.1.1) under suite `0x0002`; `KeyWrap` and `RosterEntry` carry `suite`, and operation and checkpoint signatures bind it. Unknown suites are refused. Device ids, roster signing and wraps are not compatible with 0.2.
- Follows `rightkit-password-vault` file format 3: no Secret Key. `join_finish`, `vault.backup.drill` and `vault.backup.restore` take no `secret_key_kit`; `vault.recovery.kit` returns `{account, generation, root_device}`; `DriverConfig::secret_key` is now `device_key: Arc<dyn DeviceKeyStore>`; the vault header carries `suite` and `integrity`.
- Fixed: revoking a device now rotates the vault's root key, not only the collection keys.

## Unreleased

- Changed: a refused request (408, 425, 429, 5xx) is sent once more, after a pause that respects `Retry-After`; before, a GET was sent up to three times and a POST once.

## 0.2.1

- Additive: `feature = "sync-store"` and `DeviceTokens`, this device's sign-in as the `TokenSource` of `rightkit-sync`'s `HttpBackend`, with `claim` for the first device of a single-owner server and `sign_out`. A refused device is signed out; a server that gives no usable answer is an error to try again.

## 0.2.0

- **Breaking** (`http` and `driver` features): unified `HttpSyncServer` and `driver` (`Connect`, `driver::https`, pairing relay, and recovery registration) onto a single `DeviceSession` path (`HttpSyncServer::first_party_device` / `HttpSyncServer::with_device_session`) with bounded 1x retry when a deviceless fallback account token receives `401 device_token_needed`; removed unused `HttpSyncServer::first_party`, `HttpSyncServer::with_client`, and `device_tokens`. `FileStore::put` only copies the sealed body when sending with a fallback token.

## 0.1.10

- Fixed: join and recovery restore flows prepare immutable storage artifacts before touching keychain or sync state, record a crash-reconcilable install intent marker, and roll back partial sync/keychain/vault state on interrupted install before retrying.
- Additive: cross-target (`native` and `wasm32`) deterministic Known-Answer Test (`kat`) module and test suite covering recovery key canonicalization, lookup IDs, Ed25519 recovery proofs, X25519 key wraps, collection metadata envelopes, and enrolment transcript binding.
- Requires `rightkit-password-vault` 0.3.7.

## 0.1.9

- Additive: opt-in native SQLite authority (`feature = "native-authority"`, `native_authority::NativeAuthority`) with staged encrypted attachment storage, active-device admission, exact length/digest checks, quotas, transactional deletion, and v1 authority-only schema upgrade.
- Additive: `feature = "record-store"` and `SyncHost::new_record_store` so joined/restored portable snapshots can open as a local record store.
- Requires `rightkit-password-vault` 0.3.6.

## 0.1.8

- Fixed, not compiled: an item moved to another collection and back, or moved and edited before either was sent, was refused by the other devices from then on. The revision now goes out naming the item's synced heads in its other collections too. (audit rightkit-039-1)
- Fixed, not compiled: a delete made where the item was, before the move reached that device, deleted the moved and edited item with no conflict. It now counts as a refused import and the item stays. A delete applies only to a revision its author had, so a restart (which forgets the refusal) no longer deletes the item once it is moved back; the state file is unchanged. Known limit: the device that deleted it refuses every later change of it, and while the item is back in that collection its changes are not sent.
- Requires `rightkit-password-vault` 0.3.4.

## 0.1.7

- Fixed: when the server refused the first device of an account (a sign-in for another account), its enrolment was dropped for good. Nothing ever synced, even after the right sign-in, and the status still said `ok`. The enrolment is queued again on every pass, and the status is `account_mismatch`, or `server_refused` for another reason, until it is taken.
- `refused_ops` in the status no longer counts this device's own unsent changes.

## 0.1.6

- Making a recovery code starts from the newest device list and keys, so it no longer makes a key epoch beside another device's own. A second try sends every key again, to a device that joined in between as well.
- Waiting for the other device in a pairing (`poll`) no longer counts as activity for the idle lock.

## 0.1.5

- Fixed: a recovery code made while another device changed the device list was shown although its device had been dropped from the list, and the older code had stopped working. The code is now enrolled again on the new list, and shown only when the list holds it.
- A recovery code that replaces one made on another device says so when it fails.
- Fixed: an item saved twice before a full check could show "a change is waiting" until sync started again.
- Fixed: a change the server refuses for good counted as synced. It stays unsynced, is tried again, and is named in `problem`.
- Keys wrapped for a device that is no longer on the list are not sent.
- Sync, pairing, recovery and backup calls the person starts count as activity for the idle lock. Status calls do not.

## 0.1.4

- A save that a full check had already queued is no longer held back as a change that "does not follow the synced heads".
- Backups run one at a time. A backup never removes the one it has just written, even when files dated in the future are in the folder. `vault.backup.export` answers `attachments_left_out`. A replacement of the recovery code that fails says what became of the old one.
- Attached files sync (RP-C51): after a pass the driver sends and fetches the sealed bytes its items name, checks each against the SHA-256 in the item, and deletes the server's copy 30 days after nothing refers to it. New `FileStore`, `StoredFile`, `SyncServer::files` and `Carrier::files`; the status has `files: {waiting, problem}`. Needs sync-worker 0.3.0 (`/v2/files`).
- Fixed: a vault that was locked during a request and unlocked again before it ended had two runs, and the older one could write its state over the newer one's. A run now waits for the one before it.
- Fixed: when the device that made the recovery code was revoked, the code could no longer open the collection keys. `SyncClient::revoke` now wraps every key again for the devices that stay. A wrap's record name ends in its issuer, so the server keeps both.
- `SyncClient::adopt_recovery_wraps` and `Mirror::adopt_recovery` pass over a wrap that does not open and return the keys that are still missing.
- Fixed: restoring an older backup beside sync state left on the device told the other devices that every newer item was deleted. `vault.backup.restore` puts that state aside (`old_sync_state`), forgets the device key and the server, and leaves sync off. A vault file that has no trace of a synced item is reported in `problem`; no delete is sent for it.
- Fixed: a new recovery code that failed half way was forgotten, and the old, dead code was shown as active. It now stays `stale` until a rotate succeeds.
- A file round counts only what it carried against its budget, goes on after a failure and stops when the server does not answer.
- Requires `rightkit-password-vault` 0.3.1.

## 0.1.3

- Feature `driver`: `driver::SyncHost`, the sync host of an engine process. One thread while the vault is unlocked exports what the window's command set writes, runs passes, imports verified revisions and answers `vault.sync.*`, `vault.recovery.*` and `vault.backup.*`. It has both halves of pairing, by relay or by hand. The app gives it a credential store, the Secret Key store, paths, a format prefix and a server (`DriverConfig`).
- `vault.travel.leave` and `vault.travel.return` take collections and this device's sync state away together. Sync stays off until both are back, and nothing is deleted on the other devices.
- An item changed more than once between two passes goes out as one replacement of what the other devices hold. Trash, restore, versions, attachments' records, counters and recovery codes sync as edits.
- Automatic encrypted backups: `vault.backup.configure`, `status`, `run` and `drill`, with an interval, retention and a read-back before anything older is removed. `vault.backup.restore` also brings back the attached files kept beside the backup.
- `SyncHost::changed` for writes that do not go through the window's command set (an import, a passkey).
- `recovery_device`: the recovery code is a device of the account whose keys come from the code and the root key together (`recovery_device_keys`), so a person with no device left can enroll a new one and take over the collection keys (`enroll_with_recovery`, `SyncClient::{enroll_recovery, adopt_recovery_wraps}`, `Roster::is_recovery`). Setting or rotating the code replaces its device. The Emergency Kit carries the root device id. No specialist review.
- `session` and `device_tokens` (feature `http`): a device signs in to the server with its own key and renews a short token (RP-C08); the stored token is used only until the server knows the device.
- `wire` (always on): the worker's routes over any `Carrier`, so a browser and a device cut, check and refuse alike. `HttpSyncServer` is `WireServer` over `rightkit-http`; its interface is unchanged.
- `mirror` (feature `mirror`, part of `driver`): `Mirror` keeps an unlocked vault and a `SyncClient` in line with no thread, file or HTTP of its own. The driver runs on it.
- Proven by `tests/driver.rs` with two devices, a joining device and a server that rolls back. No independent review.

## 0.1.2

- Added canonical shared `recovery` module (`generate_code`, `canonicalize`, `RecoveryKeys`) so desktop engines and WASM share one `RPR1` recovery derivation and Ed25519 proof implementation (RightPass RP-C07).
- Added optional authenticated encrypted collection-name metadata (`CollectionMetaEnvelope`, `seal_collection_name`, `open_collection_name`, `KeyWrap::issue_with_name`, `KeyWrap::open_with_name`, `SyncClient::set_collection_name` / `collection_name`) bound into the `KeyWrap` signature (RightPass RP-C83).

## 0.1.1

- New public module `enroll` (RightPass W3-07): the sealed enrollment bundle the web vault and the RightPass desktop engine share. `EnrollTranscript` (named fields, `hash()`), `seal_bundle(recipient_enc_pub, &transcript, &BundleContents)` for the approver, `open_bundle(&DeviceKeys, &transcript, bytes)` for the joining device, and `BundleContents { root, generation, header_json }` (root zeroed on drop, `Debug` redacted). The layout is the one `rightkit-vault-wasm` already used, byte for byte: transcript = SHA-256(`Enc("rightpass-web/enroll-transcript/1", ...)`), sealed = ephemeral X25519 key | XChaCha20-Poly1305 nonce | ciphertext under HKDF-SHA256(salt = transcript, info = `rightpass-web/enroll-bundle/1 key`) with the transcript as associated data. A bundle opens only for its recipient and its transcript; a low-order key is refused.

## 0.1.0

- First release (RightPass W3-01 and W3-03). `Roster`: an append-only, hash-chained, Ed25519-signed log of device enrollments and revocations that refuses unknown and revoked signers, replays, reordering, forks, broken chains, key reuse, an enrollment without a pairing transcript or the new device's own signature, and a first entry that is not the pinned root. Entries carry the signer's operation-log position, so a revoked device's later writes are refused by every client.
- `NewDeviceSession` and `ApproverSession`: the `rk-pair/1` short-code comparison of `rightkit-identity` with both device keys, the account and the root device bound in; three tries; the trust anchor is released only after the code is confirmed.
- `SyncClient` and the `SyncServer` trait: signed ciphertext-only operations (revisions and tombstones), state derived from the log (fast-forward, conflict heads kept and surfaced, explicit resolution, resurrection refused), signed checkpoints with pins, rollback, fork and reorder detection, tombstone collection after every active device's acknowledgement and a retention window, an offline queue with idempotent operation ids and backoff, and a `Snapshot` so the pins survive a restart.
- `KeyWrap` and `KeyBook`: collection keys wrapped to each active device's X25519 key and signed by the issuer, and the key rotation a revocation demands.
- `SyncServer`: `ops_push` takes `&[PushItem]` (`seq`, `prev_link`, `op`) and `ops_since` takes the caller's device id. `PushOutcome::Accepted` and `Duplicate` carry the chain link and `Rejected` carries a `RefusalCode`. `OpPage` adds `floor` and `account_floor`. `TransportError::Refused { code, message }` adds the worker's distinct refusals (`SeqTaken`, `LogBehindCheckpoint`, `CursorAhead`, `DeviceRevoked`, `OpTooLarge`, `Roster(code)`, `Checkpoint(code)`, ...) through `refusal_from_worker`.
- `SyncClient` pushes each operation at the position and after the chain link it computed from its verified log, checks the answer (`Fork` on a different position or link), and on `SeqTaken` pulls and pushes again (at most `MAX_PUSH_ROUNDS`, no waiting). A server floor below the checkpoint the device last published, or a head below a reported floor, is a `Rollback`. `LogBehindCheckpoint` and `CursorAhead` are `Rollback`; `checkpoint_chain_mismatch` and `checkpoint_roster_mismatch` are `Fork`. A `DeviceRevoked` refusal is checked against the signed roster (`SelfRevoked`, or the new `ServerContradictsRoster` with nothing dropped and nothing wiped). A coded roster refusal drops the entry and is reported in `SyncReport::roster_refused`.
- `HttpSyncServer` (feature `http`, default): the trait over `rightkit-http`, first-party host injected by the app, for the worker's `/v2/sync` routes and the v1 record store for key wraps.
- `bridge::RevisionMap` and `SyncClient::{put_revision, bind_remote, revision_map, register_collection_at, rotate_collection_at}`: the one table between vault (wave 2) revision ids and sync revisions, with the epoch of the envelope checked against the key book and the operation. `Snapshot::revisions` (absent in 0.1 snapshots, read as empty).
- The byte layout of every signed and hashed string is documented in `codec.rs` and the README, and the consumer recipe rebuilds each by hand and compares it with the crate's.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-sync`), offline, against an in-memory server that forks, rolls back, replays, reorders and lets a revoked device write. No unit tests, per the 2026-11-03 rule.
