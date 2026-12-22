# Changelog

## 0.1.3

- Feature `driver`: `driver::SyncHost`, the sync host of an engine process. One thread while the vault is unlocked exports what the window's command set writes, runs passes, imports verified revisions and answers `vault.sync.*`, `vault.recovery.*` and `vault.backup.*`. It has both halves of pairing, by relay or by hand. The app gives it a credential store, the Secret Key store, paths, a format prefix and a server (`DriverConfig`).
- `vault.travel.leave` and `vault.travel.return` take collections and this device's sync state away together. Sync stays off until both are back, and nothing is deleted on the other devices.
- An item changed more than once between two passes goes out as one replacement of what the other devices hold. Trash, restore, versions, attachments' records, counters and recovery codes sync as edits.
- `SyncHost::changed` for writes that do not go through the window's command set (an import, a passkey).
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
