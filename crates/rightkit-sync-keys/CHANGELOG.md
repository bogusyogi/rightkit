# Changelog

## 0.1.7 (unreleased)

- Needs `rightkit-vault-sync` 0.4.0.

## 0.1.6 (2026-12-30)

- Requires `rightkit-vault-sync` 0.3.0.

## 0.1.5 (2026-12-28)

- Changed: a change of the key keeps the account scope (`KeyManager::scope_key_id`), so a computer keeps its cursor, its deletions and its queue, and asks for no consent. A replaced or reset key still starts anew. Before its next round, `SyncRuntime` seals the store again: all of it on the computer that changed the key, and on one given the new key only what it had synced itself. After that `ZoneKeys` answers `None` for an older version, so a record sealed under one is set aside.
- What a change of the key leaves to seal again is kept for each key version. A second change while the store is being sealed again leaves its own, so no row stays behind under a key that is no longer taken.
- Changed: a computer that meets a revoke made elsewhere under its own key runs no round and sends nothing until it is approved again (`sync_key_out_of_date`, `keyOutOfDate`).
- Fixed: a computer approved after a change of the key could not read what was written before it.
- Changed: `Membership::remove` also takes off the entries the computer had put on the list, except this computer's.
- Changed: an approval to be put on the list holds for `runtime::APPROVED_FOR`, 15 minutes.
- Additive: `runtime::SyncHost::own_zones`, the zones a host seals itself with `ZoneKeys`, to be sealed again with the others; `membership::COMPUTERS`, which is one.

## 0.1.4

- Additive: feature `membership`, module `membership`: `Membership` keeps a computer's place on the list of a single-owner `rightkit-vault-sync-server`. The first computer claims the server with a setup code (`claim`), a later one is listed during the approval of its key (`join`, `enrol`), and `remove` takes one off the list, after which the server refuses it at once. `hosted` answers the store, or an error while there is none, never `None`. The sign-in is one entry of the OS credential store; `forget` erases it as part of a wipe.
- Changed: a computer that did not answer its revoke gets the wipe notice again over the link in every round, with sync off too, until it answers. Before, only its next read of the store told it, which it cannot do once the host took it off the server.

## 0.1.3

- Additive: `runtime::SyncHost::join` and `enrol`, for a server that admits computers by its own list. After the owner's approval gave a computer the key, that computer asks the approving one to put it on the list, over the same link. A list that could not be reached is asked again by the next `sync.key.accept`, without a code. The defaults do nothing. A revoke waits for a listing in progress; an approving computer whose version does not know `join` is the error `sync_peer_too_old`.
- Tests: two computers share new rows, changes, a conflict and deletions through the real `rightkit-vault-sync-server`, which holds no row in the clear.

## 0.1.2

- Additive: a desktop sync host can keep its sealed records on a `rightkit-sync-http/1` server instead of the Drive app folder: `runtime::SyncHost::hosted` and `runtime::HostedStore`. The default stays Drive. A host that changes store asks for consent and sends its records again.

## 0.1.1
- Additive, moved from an app, not compiled: `runtime::LateCopy`, a wipe's copy of a store that is not open yet. Changed before its first release: `runtime::Switches` gains `profile` and replaces `SyncHost::may_sync`.
- Additive, moved from a host, not compiled: `runtime::SyncHost::memory_synced`, which the now-defaulted `family_synced` calls for the memory family.
- Additive, moved from an app, not compiled: feature `report`, module `report` (`status`, `drive_check`), the two sync answers read back for a command line.
- Additive, moved from a host, not compiled: `methods::forward_local`, the allowlist check of a host that forwards its page's sync calls.
- Additive, moved from an app (bogusyogi/prana#774): `methods::LOCAL`, the calls a host's own UI may make. Not compiled.
- Fixed: with sync turned off, a wipe that could not be read at start (locked credential store) is read again in every pass and carried out; it waited until sync was turned on. A failed read is reported only with sync on. Written, not compiled.
- Fixed: `sync.status` says `keyOutOfDate` once a record sealed with a newer key is met (another computer changed the key), so a host can offer to ask for it again; `keyEnrolled` stayed true and nothing said why sync stopped. Written, not compiled.
- Fixed: `sync.key.create` no longer makes a second key for an account that has one. Where this computer holds no key it asks Drive first, answers `sync_key_elsewhere` if a sync zone holds a record, and makes nothing while Drive cannot be asked (signed out or unreachable). Written, not compiled.
- `sync.key.create` takes `replace: true` (default `false`), for a host to send once the owner confirmed that the old key is lost: it skips that check, but still reads every record in the sync zones, and makes nothing while Drive cannot be read. A key this computer holds is never replaced and nothing on Drive is removed. Key versions run in lines 128 wide: the replacement starts the first line above every version those records say they are sealed under, at least 129, then 257 and so on (`KeyManager::create_replacement`, `HostKeys::create_replacement`, both taking that highest version), so records left under a lost key, or under a replacement lost in turn, are set aside instead of stopping the sync or being taken for a newer key, also after rotations and on computers approved for the new key. Those records stay on Drive as they are, and a local item whose record name one of them holds is not uploaded. Written, not compiled.
- Fixed: after a mistyped code, `sync.key.accept` can be tried again. The approving computer gives the wrapped key once; it is now kept until a code matches. Written, not compiled.
- Fixed: a computer with sync turned off obeys `sync.wipe` from a paired computer. It answered `sync_off` and kept the key and the synced copy. Written, not compiled.
- Fixed: a wipe stops the pass in progress and waits for it before it erases anything, and no round runs while a wipe is unfinished; each round tries to finish it. A round over half-erased stores could carry the missing rows to the other computers as deletions. `RevokeWipe::handle_notice_with` takes the host's step for this. New `lastError` word `wipe_unfinished`. Written, not compiled.
- Fixed: a computer revoked after another one, before it was approved for the new key, is reached: `revoke_device` issues a notice under every key version held, `publish` is called with the version and `notify` answers with `Delivery`. `notified` is true only when the computer answered that it wiped. `published` is false and `older_keys_missing` true when the revoking computer lacks an older key version. Revoking a computer again repeats the notices. The revocation record is one per device and key version (`publish_revocation`, `learned_of_revocation`, which returns `Revocation`).
- Fixed: the deadman does not count time in which sync was off, does not wipe in the first failed round after a long sleep (`FAILED_ROUNDS`, six hours of running), and counts a round in which the revocation record could be read as reached, also while a family waits for consent or a new key.
- Fixed: a computer approved again under the same id no longer obeys the record of the revoke it already wiped for.
- `SyncHost::may_sync` (default `true`): a family whose data the owner has switched off is left out of the round.
- Additive, from Prana: feature `runtime`, module `runtime`: `SyncRuntime` over a `SyncHost`, the desktop sync host (pass thread, sealed engines, journal carrier slot, deadman and revocation wipes, the owner's and a peer's `sync.*` calls), with `DirCopy` and `RowsCopy`. Written, not compiled.
- Additive: `HostKeys`, one application's key in the OS credential store (namespace, app and account are the host's) with its handover sessions. Written, not compiled.

## Unreleased

- Additive, from Prana: `SyncRuntime::deleting(family, delete)` (feature `runtime`) runs the owner's deletion and queues the rows it removed with `SyncEngine::note_deleted_many`, so the deletion of a family's last row reaches the other computers. Only a removed row that a pass has listed on this computer and that the ledger knows the zone holds is queued, so a row added and removed between two passes cannot erase another computer's row of the same id. Nothing is queued when the deletion fails, or when more than one row was listed and none of them is left. A queued deletion whose row exists again is withdrawn before a pass and again before it is written (`rightkit-sync` 0.4.7). Not compiled.
- Dependency `rightkit-fs` 0.5.0 (`fs`) added, for the deadman record and private atomic writes (`deadman.rs`). Not compiled.
- **Un-parked (owner-visible change).** The crate was kept unpublished since 2026-10-16 (`publish = false`, own-cloud sync, no service of ours); ME-4 (sync of memories, profile entries and the agent's stores) needs it, so `publish = false` and the parked note are removed and 0.1.0 can be published for the first time. It gains a registry consumer recipe (`ci/consumers/rightkit-sync-keys`, PK256) that proves the in-memory half of the API (data keys, key ids, zone keys, account scopes, `StaticKeys`). The `KeyManager`, `ZoneKeys`, transfer and wipe code is unchanged by this entry and is not exercised by the recipe, as it needs the OS credential store. The unreleased entries below ship in the same 0.1.0.
- `SyncKeys` (feature `sync`, off by default): any `KeyProvider` (`ZoneKeys`, `StaticKeys`) as `rightkit_sync::cipher::VersionedKeyProvider`, the bridge the `provider.rs` notes describe, so `EncryptingBackend::new_versioned` takes the keys of this crate directly (ME-4). It seals under the key version and key id (`current_identified`) and opens a record that names a key id only with the key that has that id at that version (`key_for_identified`); a missing key or enrolment is `SyncError::Unavailable`, any other failure `Transient`. New optional dependency `rightkit-sync` 0.4.2 with only `cipher`. Written, not compiled. No unit tests, per the 2026-11-03 rule.
- Wipe on revoke (Y3): `issue_revoke_notice` (called before `rotate`, opaque bytes for any channel) and `RevokeWipe` (`resume` at every start, `handle_notice` per notice, `is_pending`) with the host-implemented `LocalCopy`. A good notice for this device writes a durable pending mark, erases every registered copy, destroys all key versions, and clears the mark; a crash is finished by `resume`. New `Error::WipeFailed`. Limits are in the `revoke` module notes: a device that is off or never reconnects keeps its copy; a deadman wipe is not built. Written, not compiled. No unit tests, per the 2026-11-03 rule.
- `KeyProvider::key_by_version(u32)` (provided, so existing implementors still compile; the default returns an error, not `None`), implemented by `ZoneKeys` and `StaticKeys`: `rightkit-sync`'s cipher seals a key version and needs the lookup by it. The adapter example in `provider.rs` now targets `rightkit_sync::cipher::VersionedKeyProvider`. `account_scope` documents its twin in `rightkit-sync` (`scope::account_scope`). Written, not compiled. No unit tests, per the 2026-11-03 rule.
## 0.1.0 (2026-10-17)

- The local `pairing_sas.rs` copy of `rk-pair/1` is deleted (#965); `transfer` uses `rightkit_identity::pairing` (`pairing_commit`, `pairing_code`, `label_bytes`, the three constants). New dependency `rightkit-identity` 0.1.1. Behaviour unchanged (same bytes). Not compiled here.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0

- Added (#144): `KeyManager` over a `rightkit_credentials::Store`: generate the account data key on the first device (`create_if_absent`), read the current key, `rotate` to a new version, `retire` old versions, `install` a transferred key. `DataKey` carries a version and a content-derived `KeyId`; per-zone keys come from HKDF-SHA256 (`DataKey::zone_key`). `KeyProvider` is the trait an encrypting sync backend takes; `ZoneKeys` implements it over a `KeyManager`. `account_scope` computes the engine's scope string from the key id.
- Added (#145): device-approval key transfer, protocol `rightkit-sync-keys-transfer/1`: the daemon's `rk-pair/1` short-code commit-reveal (local copy in `pairing_sas.rs`, to be replaced by a shared extraction) with an X25519 exchange, both public keys bound into the code and the transcript-bound HKDF, a 6-digit code both users type into the other device, and an XChaCha20-Poly1305 wrap of the data key. Typed one-shot state objects (`Requester`, `Approver`) make "wrap before the code is confirmed" unrepresentable. The relay sees only opaque messages.
- Unverified at release: written without a build or test run (standing order); first CI run is the first compile.
