# rightkit-vault-sync

Signed device roster and client sync for the RightPass vault (work orders W3-01 and W3-03). The server is treated as
hostile: it stores and orders signed ciphertext, and every key and every membership decision is checked on a device the
owner controls.

**Status: 0.1.1, no independent cryptographic review. Do not store
anything real with it.** The design follows `docs/pack-v2/02_Architecture.md` D.4, D.9, G.3 and G.4.

## Portable native sync candidate

The optional `native-authority` feature implements a native SQLite roster, ciphertext log and checkpoint authority for
the existing `rightkit-sync-v2/1` JSON routes. It uses `rightkit-db` and the existing Rust signed-envelope and chain
code. It does not bind a socket, authenticate users or install itself. A host must authenticate and admit each request,
derive its app/account scope from that authentication, and impose connection, rate and streaming request caps. The
authority database is separate from the vault and from deployed Worker databases. There are no vault keys in it; it
does contain device public keys and sync metadata as well as the sealed bodies.

An immediate transaction binds accepted roster changes, unique operation IDs, log order, checkpoint floors and
durable commits. An identical retry returns its original position. Conflicting revisions remain separate operations.
The current TypeScript Worker and Node + SQLite self-host stay the reference and are unchanged. The native slice does
not implement device sign-in, pairing, recovery, key-wrap records, account erase or compaction and is not a
drop-in backend. It applies the existing Rust revision-shape check. A refused operation does not advance the log or suppress a later
stored duplicate or independently valid position in the same batch. Before cutover, compare all other results against
the real reference server. No transport or cryptographic
format changes are made.

The v2 attachment component accepts only a verified device principal, rechecks active membership at the upload commit,
and verifies declared length and ciphertext digest on a bounded private stage before acquiring a writer lock. In native
schema v3, new attachments live in the authority's private sibling `<database>.sealed-blobs` directory. SQLite contains
file identity, size, digest, quota and an opaque storage name only. A durable exclusive publish precedes the metadata
commit. A crash can leave an unreferenced blob, not publish incomplete bytes. Logical delete commits before physical
unlink; the host's `sweep_orphaned_file_blobs` maintenance may reclaim only unreferenced published names under the same
writer admission. Stages are never swept by that API; handle abandoned stages when the host is stopped. Use a private
local filesystem, restrict the service account, never copy just SQLite for a backup, and quiesce the entire authority for
backup/restore of the database **and** blob directory. Legacy native v2 inline attachments stay readable and deletable
without a payload rewrite. There is no Worker database migration.

A download opens the immutable generation under active-device admission, then creates a bounded, verified ciphertext
snapshot without holding the SQLite lock during the external payload read or network response. Identical valid retries
retain the original upload receipt. Retry admission checks the stored metadata and leaf length; the actual read is what
checks the sealed bytes again. Damaged content is not silently overwritten. The host must supply request-size/duration limits and bounded upload/download
concurrency, staging/disk pressure control, authentication and origin policy. The account-only JSON adapter never routes
attachments; a separate device-scoped adapter already defines the v2 file wire paths. Native listener, production auth and
real cross-platform restart/backup qualification remain separate; this does not replace the reference Worker/Node host.

## What it builds on

* `rightkit-identity` (`pairing::{pairing_commit, pairing_code}`): the `rk-pair/1` commit-reveal short-code comparison,
  the same one `rightkit-sync-keys` uses for its key transfer. Both device keys, the account and the root device are
  bound into the code.
* The key-wrap construction (X25519, HKDF-SHA256 salted with the transcript hash, XChaCha20-Poly1305) and the crate set
  (`x25519-dalek 3`, `hkdf 0.13`, `chacha20poly1305 0.11`, `ed25519-dalek 3`) are those of `rightkit-sync-keys` and
  `rightkit-license`, so nothing new enters the lock.
* `rightkit-password-vault` supplies the ciphertext the operations carry; this crate never sees a key it did not
  generate for itself and never decrypts an item.

It does **not** replace `rightkit-sync`'s `vault` module (whole-vault sync over R2 conditional writes, #966), which is a
different design (one sealed state object, three-way merge). This is the operation-log design of the pack
(W3-02/W3-03). `rightkit-sync-keys`' data key and transfer are for the record engine's zones and are not used here.

## Roster (W3-01)

Append-only, hash-chained, Ed25519-signed. Each entry: `seq`, `prev_hash`, `action` (enroll or revoke), the device id and
both public keys (signing and X25519), the signer's id, the signer's position in the operation log (`log_seq`,
`log_link`), a pairing proof for an enrollment, the signer's signature, and for an enrollment the new device's own
signature (proof it holds the key). The device id is derived from both public keys.

`Roster::apply` refuses: another account; a first entry that is not the pinned root device (there is no constructor
without a root); a replayed sequence, a different entry at an applied sequence (fork), a skipped sequence; a broken
hash chain; an unknown signer; a revoked signer (the signer's key is the one the roster recorded); a device id that does
not match its keys; a device already present (a revoked device returns only as a new device with new keys); a reused
key; an enrollment without a pairing transcript or without the new device's signature; a revocation of the last active
device or with other keys; a log position that moves backwards. On any error the roster is unchanged.

**Pairing.** `NewDeviceSession` / `ApproverSession`: request (with a commitment), offer (carries the root device id),
reveal, six-digit code on both screens, three tries, then the approver drafts the entry, the new device checks it
against its own request and offer and countersigns, the approver signs and appends. A relay that swaps keys cannot make
the commitment open, and the new device learns its trust anchor only after the code was confirmed.

**Log position.** A device may write log operations only after the position of its enrollment and up to the position of
its revocation. The revoker signs where its verified log stood and the chain link there; every client checks that link
against its own chain. A revoked device's later writes are refused by every client even when the server accepts them,
and the server cannot move them before the revocation without a fork that clients who saw it detect.

## Client sync (W3-03)

`SyncClient` plus the `SyncServer` trait. Operations are signed encrypted revisions (`op_id`, item, `revision`, parents,
`key_epoch`, ciphertext, device, counter, signature) or tombstones.

* **Merge.** State is derived from the log, never patched, so it does not depend on arrival order. Heads are the
  revisions no accepted revision names as a parent. An edit whose parent is the head fast-forwards. Anything else leaves
  two heads: both revisions kept and surfaced (`SyncClient::conflicts`, `SyncReport::conflicts`). Only `resolve`, which
  names every head as a parent, makes one head again, and only when the caller asks. A delete against an edit is a
  conflict, not a silent delete.
* **Tombstones.** A put whose parents are all tombstones is refused (`Resurrection`). A tombstone is collected only when
  every active device has acknowledged it with a signed checkpoint and the retention window has passed; the operation
  ids are kept so replays are dropped, and a put naming collected revisions has a missing parent.
* **Checkpoints.** Signed: log position and chain link, roster position and hash, a digest of the heads (items that are
  entirely tombstones are left out, so collection does not change it). Pinned per device and overall.
* **Rollback and fork.** A page is refused when the server's head is below the highest position seen or pinned
  (`Rollback`), when its link at the cursor is not the client's (`Fork`), when sequences are not contiguous, or when the
  chain does not end at the server's head link. An older checkpoint than one already seen is a rollback; a different one
  at the same counter is a fork. Roster entries' log links are checked against the chain. A refused pass is discarded
  whole. `Snapshot` carries the pins and chain across restarts: a restart that loses it resets every protection here.
* **Offline queue.** Writes are signed once, queued, applied locally at once, resent with the same `op_id` (so a write
  that landed but was not acknowledged is matched by id, not duplicated), with exponential backoff and deterministic
  jitter. The client reads no clock and never sleeps: the host passes `now_ms`.
* **Unknown devices.** An operation from a device that is not in the roster is refused and re-judged when the roster
  grows; one from a device outside its window is refused for good; counters must rise per device in log order.

## Key distribution

`KeyWrap`: a collection key sealed to a device's roster X25519 key **and signed by the issuing device**. The signature
is what stops a server from wrapping a key of its own choosing to a public key it knows. A wrap is accepted only from a
device that is active in the recipient's roster now, so a revoked device cannot forge one by claiming an old roster
position. On revoke, every collection the device holds owes a rotation (`RotationDemand`): writes are refused
(`RotationRequired`) until a new epoch exists, made locally with `rotate_collection` (wrapped to the remaining active
devices only) or received in a wrap issued after the revocation. See the changes the vault crate needs below.

## Transport: the sync worker (`rightkit-sync-v2/1`)

`DeviceTokens` (feature `sync-store`, off by default) signs this device in for the plain record store of `rightkit-sync`:
it is the `TokenSource` of that crate's `HttpBackend`. The first device of a single-owner server calls `claim` once; a
later one is enrolled with `SyncClient::begin_pairing`, `draft_enrollment` and `finish_enrollment`.

`SyncServer` is the trait the client talks to. `HttpSyncServer` (feature `http`, on by default, over `rightkit-http`)
carries it to `rightkit-vault-sync-server` / `rightkit-vault-sync-worker`: the roster, the operation log and the checkpoints on the worker's `/v2/sync`
routes, key wraps on its v1 record store (zone `wraps`, record `wrap.<recipient>.<collection>.<epoch>.<issuer>`, type `Wrap`,
create-only). The app injects the worker host and the token source; the crate names no host:

```rust
let server = HttpSyncServer::first_party_device(
    "sync.example.net",
    "acct_123",
    device_keys,
    Box::new(|| token_store.current()),
)?;
let report = client.sync(&server, now_ms)?;
```

`first_party_device` allows only that host, only over HTTPS, with no redirect and no proxy, and integrates device-key
sign-in with a bounded 1x retry when a deviceless fallback token receives `401 device_token_needed`; an app that needs
a custom client calls `with_device_session`. A push is cut to the worker's `max_push_ops` and 2 MiB (`with_push_limits`;
defaults are the free plan's 40 and 2 MiB). One call is one request (plus at most one retry on `401 device_token_needed`);
the sync pass owns retry backoff.

**Push and the chain.** `ops_push` takes `PushItem { seq, prev_link, op }`: the client computes, from the log it
verified, the position each operation wants and the chain link it believes precedes it. The worker appends only at
head + 1 after the head link. `PushOutcome::Accepted` and `Duplicate` carry the link; the client recomputes it and
refuses a different position or link (`Fork`). `ops_since` takes this device's id and returns `floor` (the position of
the checkpoint the server holds for this device) and `account_floor`.

**Refusals** (`TransportError::Refused { code: RefusalCode, message }`, from the worker's 409 and 422 bodies and from
rejected push outcomes; `refusal_from_worker` is the one table):

| Code | From the worker | What the client does |
| --- | --- | --- |
| `SeqTaken` | roster 409 `seq_taken`; push outcome `chain_mismatch` | roster: drop the lost entry, report `roster_contention`. Push: pull, re-chain, push again (at most `MAX_PUSH_ROUNDS`, no waiting), counted in `SyncReport::push_conflicts` |
| `LogBehindCheckpoint`, `CursorAhead` | log 409 | `Error::Rollback` (the pass is discarded) |
| `DeviceRevoked` | log 409, push outcome, checkpoint 422 | never believed on its word: re-read the signed roster. Revoked there: `Error::SelfRevoked`. Not revoked there: `Error::ServerContradictsRoster`, nothing dropped, nothing wiped |
| `OpTooLarge`, `InvalidOp`, `BadSignature` | push outcome (permanent) | the operation is dropped and listed in `SyncReport::rejected` |
| `DeviceUnknown`, `QuotaExceeded` | push outcome (retry later) | stays queued |
| `Roster(code)` | any other roster 409/422 (`seq_gap`, `roster_full`, `too_many_devices`, `key_reuse`, ...) | the entry and those after it are dropped and listed in `SyncReport::roster_refused` |
| `Checkpoint(code)` | checkpoint 409/422 | `checkpoint_chain_mismatch` and `checkpoint_roster_mismatch` are `Error::Fork`, `checkpoint_ahead_of_log` is `Error::Rollback`, the rest stay typed for the host |
| `Auth(401 or 403)` | HTTP status | typed, retried with the sync backoff |

429 and 5xx are `Unavailable` with the server's `Retry-After`. The worker's text is cut to 200 printable characters.
A refusal is what the server said; the client uses it to choose the safe reaction and never to relax a check.

**Rollback evidence the client adds.** The server's `floor` for this device below the position this device last
published, or its head below any floor it reports, is a rollback even when the log itself looks fine.

### Encodings, byte for byte with the worker

Every signed or hashed string is `codec::Enc`: the domain label, then fields; integers big endian; every length a
`u64`. The table is in `src/codec.rs` and the worker builds the same strings in `src/v2/codec.ts`, `roster.ts`,
`checkpoints.ts` and `log.ts`:

| String | Domain (bytes) | Fields in order |
| --- | --- | --- |
| operation | `rightkit-vault-sync/op/1` (24) | `str account`, `str device`, `u64 counter`, `str collection`, `str item`, `str revision`, `u64 n`, `n x str parent` (sorted), `u8 kind` (1 put, 2 delete), `u64 key_epoch`, `u64 roster_seq`, `bytes ciphertext_hash` (32) |
| op id = envelope hash | `.../op-id/1` (27) | `bytes operation`, `bytes signature` (64) |
| chain link | `.../chain/1` (27) | `bytes prev` (32), `u64 seq`, `bytes envelope_hash` (32) |
| roster entry (signed by signer and by the new device) | `.../roster/1` (28) | `str account`, `u64 seq`, `bytes prev_hash` (32), `u8 action` (1, 2), `str device`, `bytes sign_key` (32), `bytes enc_key` (32), `str signer`, `u64 log_seq`, `bytes log_link` (32), `u8 0` or `u8 1, bytes nonce_new (16), bytes nonce_approver (16)` |
| roster hash | `.../roster-hash/1` (33) | `bytes entry`, `bytes signature` (64), `bytes subject_signature` (64 or empty) |
| checkpoint | `.../checkpoint/1` (32) | `str account`, `str device`, `u64 counter`, `u64 server_seq`, `bytes chain_link` (32), `u64 roster_seq`, `bytes roster_hash` (32), `bytes heads_digest` (32) |
| device id (16 bytes as hex) | `.../device-id/1` (31) | `bytes sign_key` (32), `bytes enc_key` (32) |

The consumer recipe rebuilds each of these by hand from this table and compares them with the crate's.

### The enrollment bundle (`enroll`)

The approving device seals the Account Root Key, the recovery generation and the public vault header to the new device
with `enroll::seal_bundle`; the new device opens it with `enroll::open_bundle`. Both hash the same
`EnrollTranscript`; the web vault and the desktop engine use this one implementation.

| Item | Layout |
| --- | --- |
| transcript | SHA-256 of `Enc("rightpass-web/enroll-transcript/1")` then `str slot`, `str account`, `str approver`, `str new_device`, `str root_device`, `bytes nonce_new` (16), `bytes nonce_approver` (16), `u64 roster_seq`, `bytes roster_head` (32) |
| sealed bundle | ephemeral X25519 public key (32), nonce (24), XChaCha20-Poly1305 ciphertext and tag |
| key | HKDF-SHA256, salt = transcript, ikm = X25519 shared secret, info = `rightpass-web/enroll-bundle/1 key`; associated data = transcript |
| plaintext | root key (32), recovery generation (`u64` big endian), header JSON (opaque to this crate) |

**Worker checks that mirror the client.** The worker stores the roster append-only, so an entry it accepts and the
clients then refuse would stop every device from syncing. It therefore makes the refusals of `Roster::apply` it can
make from public data: contiguous sequence, hash chain, device id from the keys, signer active, no repeated device, a
key reused by another device (`key_reuse`), at most 32 active devices (`too_many_devices`), a log position that does
not move backwards (`log_position_regressed`), no countersignature on the root and no pairing proof on a revocation
(`bad_root`, `revocation_fields`), and the Ed25519 signatures when the runtime has them. It cannot check the
`heads_digest` of a checkpoint or the revision derivation of an operation; the clients do.

## Host hook: the vault (wave 2) and the sync log

This crate never sees a key it did not generate and never opens an item. The host sits between
`rightkit-password-vault` and `SyncClient`. Two id spaces meet there, and `SyncClient::revision_map()` (`bridge`) is the
only table between them: the vault names a revision `rev_` + 32 hex before its ciphertext exists, the log names it by
a hash of the signed operation, and an operation by `op_id`.

**Export each revision right after the vault wrote it.** Only a head keeps sealed content, so a revision that gains a
child can no longer be exported. The hook, called by the host after every `Vault::save`, `Vault::resolve` or
`Vault::import_revision` that changed an item:

```rust
let saved = vault.save(draft, now)?;                      // or resolve(...)
let head = vault.heads(&saved.id)?.remove(0);             // the single head just written
let envelope = vault.export_revision(&saved.id, &head.revision)?;
client.put_revision(&saved.collection, &saved.id, &head.revision, envelope.epoch(), envelope.to_bytes()?)?;
```

`put_revision` queues a signed put whose ciphertext is the envelope, refuses an envelope whose epoch is not the key
book's current epoch for the collection, and binds the vault revision to the new sync revision and op id. A host with
an offline queue calls it for every write, in order, before the next write to the same item.

**Receiving.** For each operation the client returns (`client.item(..)` heads, `ciphertext` is the envelope), the host
calls `Vault::import_revision(&RevisionEnvelope::from_bytes(&ciphertext)?, now)` and then
`client.bind_remote(&head.revision, envelope.revision(), envelope.epoch())`, which checks that the operation's
`key_epoch` equals the envelope's. A tombstone has no ciphertext here: the host calls `Vault::delete_at(item, now)` for
it; tombstones are tied by item and sync parents, not by a shared id, and are never bound. The envelope's `parents` are
vault ids and the operation's are sync revisions; `RevisionMap::vault_parents` and `sync_parents` translate.

**Epochs.** A new collection: `vault.collection_epoch(id)`, then `client.register_collection_at(id, epoch,
vault.export_collection_key(id, epoch)?.expose())` (earlier epochs the vault holds go first through
`load_collection_key`). A rotation (owed after a revocation, `rotation_demands()`): `let epoch =
vault.rotate_collection(id)?`, then `client.rotate_collection_at(id, epoch, vault.export_collection_key(id,
epoch)?.expose())`, which refuses an epoch that is not the one right after the current one. On the receiving device:
`client.key_book().epochs(id)` and `.key(id, epoch)` feed `vault.import_collection_key` (or `adopt_collection` for a
collection the vault does not have yet). Tombstone collection: the client drops a tombstone only after every active device acknowledged it
(`SyncReport::purged_items`); call `vault.purge_tombstones(now)` only then, never on the vault's time window alone.

**Gaps in the vault API that this design cannot close** (reported to the vault owner, not worked around): after
`Vault::delete_at` no call returns the tombstone's revision id (`heads` answers `Unknown` for a deleted item), so a
tombstone's vault id cannot be bound, and a later `Vault::resolve` that merges a tombstone head names a vault id the
other devices do not have (their import is `Detached`). Parents, timestamps and the tombstone flag are not in the
vault's AAD; their authenticity here rests on the signature over the envelope's hash.

## The driver (feature `driver`)

`driver::SyncHost::new(DriverConfig { .. })` is what an engine process runs. Give its `hook` to
`VaultCommands::with_agent` (it wraps the hook you already have) and serve `host.commands(..)` to the window only:
`driver::SYNC_METHODS` include pairing, the recovery code and backups, which no other caller may reach. Call
`changed()` after a write that did not go through those commands. `connect: driver::https()` is the sync worker.

The files keep the formats `<prefix>-sync/1`, `<prefix>-recovery-state/1`, `<prefix>-backup/1` and `<prefix>-away/1`,
beside the vault file and owner-only. A sync state that is damaged or missing its account stops sync: starting again
from nothing would drop every rollback and fork protection.

`vault.backup.configure {folder, every_hours?, keep?}` makes backups by themselves: while the vault is unlocked and one
is due, a backup and the sealed attachments are written to the folder, read back and opened with the vault's key, and
only then is a backup beyond `keep` removed. `vault.backup.status` tells the age of the last good one and the last
error. `vault.backup.drill` is a restore in memory with the password and the Secret Key; it writes nothing to the vault.

## Public API

`Roster`, `RosterEntry`, `Action`, `PairingProof`, `DeviceRecord`, `AuthorFault`; `NewDeviceSession`, `ApproverSession`,
`PairingRequest`, `PairingOffer`, `PairingReveal`; `DeviceKeys`, `DeviceId`; `SignedOp`, `OpKind`; `ItemView`,
`Revision`, `Refusal`; `SignedCheckpoint`; `KeyWrap`, `KeyBook`, `KeyBookMeta`, `RotationDemand`, `key_id`;
`SyncServer`, `TransportError`, `RefusalCode`, `Route`, `refusal_from_worker`, `OpPage`, `ServerOp`, `PushItem`,
`PushOutcome`, `AppendOutcome`, `chain_link`, `HttpSyncServer`, `TokenSource` (feature `http`); `RevisionMap`,
`RevisionLink`; `SyncClient`, `Config`, `SyncReport`, `WriteReceipt`, `Snapshot`, `MAX_PUSH_ROUNDS`; `Error`.

## What is not claimed

* A server can still show a forked history to a device that has seen nothing earlier (a fresh device with no pinned
  checkpoint). Detection is bounded by checkpoints and anchors a device already holds and by cross-checking devices.
* The revocation window uses the revoker's verified log position: operations the revoked device wrote after it, but
  before the revoker had synced them, are refused. That is conservative and visible (`refused()`); the data is not lost
  on the writing device.
* Concurrent rotation of one collection by two devices is not arbitrated; the revoker is the natural rotator
  (`RotationDemand::revoked_by`). A second key at an epoch already held is refused (`WrapInvalid`).
* Revocation cannot erase what a device already copied. Rotate the credentials it could reach.
* Metadata (sizes, timing, item and collection ids, device ids) is visible to the server.

## Not in this crate

The Account Root Key transfer to a new device, recovery generations (W3-04). A permanent push rejection
from the server drops the unsent operation from the queue (the revision stays in the vault); a hostile server can
therefore keep a write from syncing, the same way it can withhold it.
