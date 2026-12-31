//! The sync client (W3-03): one device's view of the account.
//!
//! # What a sync pass does, in order
//!
//! 1. **Roster.** Fetch entries after the confirmed head and apply each (`Roster::apply`): any refusal aborts the
//!    pass and discards it. Publish this device's pending entries; a taken sequence number means another device
//!    changed the roster first, the pending entry is dropped and `roster_contention` is reported.
//! 2. **Key wraps** addressed to this device: signature, issuer active now, AEAD, key id.
//! 3. **Log.** Fetch pages after the cursor. A page is refused (and the pass discarded) when the server's head is
//!    below the highest position this device has seen or pinned (`Rollback`), when the server reports a checkpoint
//!    floor for this device below the one it last published (`Rollback`), when the page's link at the cursor is
//!    not this device's (`Fork`), when sequences are not contiguous (`NonContiguous`), or when the recomputed chain
//!    does not end at the server's head link (`Fork`). Operations are stored under the id this client computes, a
//!    repeat is dropped, and an operation of this device's own queue is matched by id and gets its sequence.
//! 4. **Anchors.** Every roster entry names the chain link where its signer stood; each must equal this device's
//!    link at that sequence, and so must the pinned checkpoint.
//! 5. **Push** the offline queue in counter order, each operation at the position and after the chain link this
//!    device computed from its verified log (`PushItem`). The server's answer is checked against that computation
//!    (`Fork` on a different position or link). A refused position (`SeqTaken`: another device appended first) is
//!    not an error: the pass pulls again and pushes again, at most [`MAX_PUSH_ROUNDS`] times, without waiting. A
//!    retry resends the same signed operations, so a write that landed but was not acknowledged comes back
//!    `Duplicate`. A refusal because the device is revoked is checked against the signed roster before anything is
//!    dropped or wiped.
//! 6. **Checkpoints.** Verify each device's latest checkpoint (signature, pins, chain link, roster hash, heads
//!    digest recomputed at its position) and pin it. One that is ahead of what was read is set aside once; still ahead
//!    after the next pass's read, it is a `Rollback`. Publish this device's own once caught up.
//! 7. **Collect** tombstones every active device has acknowledged and that are older than the retention window.
//!
//! The pass works on a copy of the verified state. A security refusal discards the copy; a transport failure keeps
//! what was verified, and schedules the retry (`Config` backoff, exponential with a deterministic jitter, the
//! server's `retry_after` wins). The client never sleeps and reads no clock: the host passes `now_ms`.
//!
//! # What this does not do
//!
//! A server that shows a forked history to a device that has seen nothing earlier (a fresh device with no
//! checkpoint) cannot be detected by that device alone. Detection is bounded by checkpoints and anchors a device
//! already holds, and by comparing them across devices. Complete fork prevention is not claimed.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::bridge::{RevisionLink, RevisionMap};
use crate::checkpoint::{heads_digest, CheckpointAt, SignedCheckpoint};
use crate::codec::{
    ct_eq, hex_32, hex_decode, hex_encode, sha256, valid_name, Enc, Hash, ZERO_HASH,
};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::keydist::{KeyBook, KeyBookMeta, KeyWrap, RotationDemand};
use crate::ops::{OpDraft, OpKind, SignedOp, MAX_CIPHERTEXT};
use crate::pairing::{ApproverSession, PairingOffer, PairingRequest};
use crate::roster::{Action, Applied, Roster, RosterEntry};
use crate::state::{derive, Derived, ItemView, Refusal, Revision, StoredOp};
use crate::transport::{
    AppendOutcome, PushItem, PushOutcome, RefusalCode, SyncServer, TransportError,
};

/// Most times one sync pass pulls and pushes again after the server refused a position. A refusal means another
/// device appended first, so one more pull settles it; the bound only stops a server that refuses forever.
pub const MAX_PUSH_ROUNDS: usize = 4;

/// The chain link after operation `seq`: `H(prev || seq || envelope_hash)`.
///
/// Bytes hashed (`codec::Enc`: every integer is big endian, every length a `u64`, so no two field lists share an
/// encoding), identical to `chainLink` in the worker's `src/v2/codec.ts`:
///
/// | # | field | encoding |
/// | --- | --- | --- |
/// | 1 | domain | `u64` length 27, then `rightkit-vault-sync/chain/1` |
/// | 2 | `prev` (link at `seq - 1`, 32 zero bytes for `seq` 1) | `u64` length 32, then 32 bytes |
/// | 3 | `seq` | 8 bytes |
/// | 4 | `envelope_hash` (`SignedOp::envelope_hash`, equal to the op id) | `u64` length 32, then 32 bytes |
///
/// The result is the SHA-256 of that string. The server and every client compute it the same way, so a position is
/// bound to all history before it.
pub fn chain_link(prev: &Hash, seq: u64, envelope_hash: &Hash) -> Hash {
    let mut e = Enc::new("rightkit-vault-sync/chain/1");
    e.bytes(prev);
    e.u64(seq);
    e.bytes(envelope_hash);
    sha256(&e.finish())
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Operations per page and per push batch.
    pub page_size: usize,
    /// Most unsent operations the queue holds.
    pub max_outbox: usize,
    /// A tombstone is collected only when the log has grown this many operations past it.
    pub tombstone_retention: u64,
    pub backoff_base_ms: u64,
    pub backoff_cap_ms: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            page_size: 100,
            max_outbox: 10_000,
            tombstone_retention: 1_000,
            backoff_base_ms: 1_000,
            backoff_cap_ms: 300_000,
        }
    }
}

/// What a sync pass did. Counts and ids only, never ciphertext.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// The pass did not run: it is inside a backoff window that ends at this time.
    pub deferred_until_ms: Option<u64>,
    pub roster_entries: usize,
    /// A pending roster entry lost a race for its sequence number and was dropped: make the change again.
    pub roster_contention: bool,
    pub pulled_ops: usize,
    pub duplicates: usize,
    pub confirmed_own: usize,
    pub pushed_ops: usize,
    /// Operations the server refused for good; they were dropped from the queue.
    pub rejected: Vec<(String, String)>,
    /// How many times a push was refused because another device appended first (`SeqTaken`) and this pass pulled
    /// and pushed again.
    pub push_conflicts: usize,
    /// Pending roster entries the server refused with a code (422): (roster seq, code). The entry and the ones
    /// after it were dropped; make the change again.
    pub roster_refused: Vec<(u64, String)>,
    pub wraps_accepted: usize,
    pub wraps_refused: usize,
    pub checkpoints_accepted: usize,
    pub checkpoints_deferred: usize,
    pub checkpoints_ignored: usize,
    pub purged_items: usize,
    pub head_seq: u64,
    /// Items with more than one head, as (collection, item).
    pub conflicts: Vec<(String, String)>,
    pub rotation_demands: Vec<RotationDemand>,
    /// Operations in the log that were refused, with the reason.
    pub refused_ops: Vec<(String, Refusal)>,
}

/// What a local write made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteReceipt {
    pub op_id: String,
    pub revision: String,
    pub item: String,
}

/// An operation and its place in the log, as kept in a [`Snapshot`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotOp {
    pub op: SignedOp,
    pub server_seq: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PinRecord {
    pub device: DeviceId,
    pub seq: u64,
    #[serde(with = "hex_32")]
    pub link: Hash,
    pub counter: u64,
}

/// Everything a device must remember across restarts for its rollback and fork checks to keep working: the
/// verified roster, the operations and chain links, the pins, the acknowledgements and the unsent queue. It holds
/// ciphertext and public keys only, never a key. The host stores it (sealed or not) and a restart that loses it
/// is a reset of every protection in this crate.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub root: DeviceId,
    pub roster: Vec<RosterEntry>,
    pub pending_roster: Vec<RosterEntry>,
    pub ops: Vec<SnapshotOp>,
    pub purged: Vec<String>,
    /// Hex chain links, link `i` after operation `i + 1`.
    pub links: Vec<String>,
    pub pin_seq: u64,
    #[serde(with = "hex_32")]
    pub pin_link: Hash,
    pub pins: Vec<PinRecord>,
    pub acks: Vec<(DeviceId, u64)>,
    pub next_counter: u64,
    pub cp_counter: u64,
    pub last_cp_seq: u64,
    pub keybook: KeyBookMeta,
    /// Vault revision id <-> sync revision links (see `bridge`). Absent in a snapshot of version 0.1.
    #[serde(default)]
    pub revisions: Vec<RevisionLink>,
    /// Checkpoints set aside as ahead of what was read. Kept across restarts: a host that syncs once per run would
    /// otherwise set the same one aside every time and accept a shortened log for ever.
    #[serde(default)]
    pub pending_cps: Vec<SignedCheckpoint>,
}

/// What one push of the queue did.
struct PushRound {
    /// Something was accepted or was already in the log: pull again to confirm it.
    sent: bool,
    /// A position was refused, or a duplicate showed the log is not where this device thought: pull, then push again.
    again: bool,
}

#[derive(Clone)]
struct State {
    confirmed: Roster,
    roster: Roster,
    pending_roster: Vec<RosterEntry>,
    ops: BTreeMap<String, StoredOp>,
    purged: BTreeSet<String>,
    links: Vec<Hash>,
    pin_seq: u64,
    pin_link: Hash,
    /// Per device: (seq, link, counter) of the highest checkpoint verified.
    pins: BTreeMap<DeviceId, (u64, Hash, u64)>,
    pending_cps: Vec<SignedCheckpoint>,
    acks: BTreeMap<DeviceId, u64>,
    next_counter: u64,
    cp_counter: u64,
    last_cp_seq: u64,
    failures: u32,
    not_before_ms: u64,
    keybook: KeyBook,
    pending_wraps: Vec<KeyWrap>,
    derived: Derived,
    self_revoked: bool,
    revisions: RevisionMap,
}

pub struct SyncClient {
    keys: DeviceKeys,
    account: String,
    cfg: Config,
    st: State,
}

impl SyncClient {
    fn blank(account: &str, keys: DeviceKeys, cfg: Config, root: DeviceId) -> Result<SyncClient> {
        if !valid_name(account) {
            return Err(Error::Invalid {
                what: "account id",
                reason: "not a valid name",
            });
        }
        let roster = Roster::new(account, root);
        Ok(SyncClient {
            keys,
            account: account.to_string(),
            cfg,
            st: State {
                confirmed: roster.clone(),
                roster,
                pending_roster: Vec::new(),
                ops: BTreeMap::new(),
                purged: BTreeSet::new(),
                links: Vec::new(),
                pin_seq: 0,
                pin_link: ZERO_HASH,
                pins: BTreeMap::new(),
                pending_cps: Vec::new(),
                acks: BTreeMap::new(),
                next_counter: 1,
                cp_counter: 0,
                last_cp_seq: 0,
                failures: 0,
                not_before_ms: 0,
                keybook: KeyBook::default(),
                pending_wraps: Vec::new(),
                derived: Derived::default(),
                self_revoked: false,
                revisions: RevisionMap::new(),
            },
        })
    }

    /// Start an account on this device. The first roster entry is queued for publication.
    pub fn create(account: &str, keys: DeviceKeys, cfg: Config) -> Result<SyncClient> {
        let root = keys.id().clone();
        let mut client = SyncClient::blank(account, keys, cfg, root)?;
        let entry = RosterEntry::bootstrap(account, &client.keys);
        client.st.roster.apply(&entry)?;
        client.st.pending_roster.push(entry);
        client.rederive();
        Ok(client)
    }

    /// A device that has been, or is about to be, paired into an existing account. `root` is the account's root
    /// device: from the pairing (`NewDeviceSession::root`) or the Emergency Kit.
    pub fn join(
        account: &str,
        keys: DeviceKeys,
        root: DeviceId,
        cfg: Config,
    ) -> Result<SyncClient> {
        SyncClient::blank(account, keys, cfg, root)
    }

    /// Follows the server's later device list entries, each verified against the one before it, to judge one record
    /// signed by a device enrolled since this state was saved. For a client that is then dropped.
    #[cfg(feature = "driver")]
    pub(crate) fn follow_roster(&mut self, entries: &[RosterEntry]) -> Result<()> {
        let held = self.st.confirmed.head_seq();
        for entry in entries.iter().filter(|entry| entry.seq > held) {
            self.st.confirmed.apply(entry)?;
        }
        self.st.roster = self.st.confirmed.clone();
        Ok(())
    }

    // ---- reading ------------------------------------------------------------------------------------------

    pub fn id(&self) -> &DeviceId {
        self.keys.id()
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    /// The roster this device acts on: the server-confirmed entries plus its own unpublished ones.
    pub fn roster(&self) -> &Roster {
        &self.st.roster
    }

    pub fn confirmed_roster(&self) -> &Roster {
        &self.st.confirmed
    }

    /// How far into the log this device has verified.
    pub fn applied_seq(&self) -> u64 {
        self.st.links.len() as u64
    }

    /// The highest log position this device has pinned from a verified checkpoint.
    pub fn pinned_seq(&self) -> u64 {
        self.st.pin_seq
    }

    pub fn is_member(&self) -> bool {
        self.st.roster.is_active(self.keys.id()) && !self.st.self_revoked
    }

    pub fn item(&self, collection: &str, item: &str) -> Option<&ItemView> {
        self.st
            .derived
            .items
            .get(&(collection.to_string(), item.to_string()))
    }

    pub fn items(&self) -> Vec<&ItemView> {
        self.st.derived.items.values().collect()
    }

    /// Items with two or more heads, surfaced for the user.
    pub fn conflicts(&self) -> Vec<&ItemView> {
        self.st
            .derived
            .items
            .values()
            .filter(|v| v.is_conflict())
            .collect()
    }

    /// Operations of the log (or the queue) that were refused, with the reason.
    pub fn refused(&self) -> Vec<(String, Refusal)> {
        self.st
            .derived
            .refused
            .iter()
            .map(|(id, r)| (id.clone(), *r))
            .collect()
    }

    /// Items left without content, as (collection, item): the log served a revision emptied, and every operation that
    /// superseded it is refused here. The pass goes on; this is how it is told.
    pub fn items_without_content(&self) -> BTreeSet<(String, String)> {
        let empty = |head: &Revision| head.kind == OpKind::Put && head.ciphertext.is_empty();
        self.st
            .derived
            .items
            .values()
            .filter(|view| view.heads.iter().any(empty))
            .map(|view| (view.collection.clone(), view.item.clone()))
            .collect()
    }

    /// How many of [`SyncClient::refused`] the log returned. The rest were written here and never sent.
    pub fn refused_from_log(&self) -> usize {
        let refused = self.st.derived.refused.keys();
        refused
            .filter(|id| {
                let known = self.st.ops.get(*id);
                known.is_some_and(|op| op.server_seq.is_some())
            })
            .count()
    }

    /// Ids of the operations written here and not yet returned by the log.
    pub fn pending_ops(&self) -> Vec<String> {
        self.st
            .ops
            .iter()
            .filter(|(_, s)| s.server_seq.is_none())
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn pending_roster_entries(&self) -> &[RosterEntry] {
        &self.st.pending_roster
    }

    pub fn key_book(&self) -> &KeyBook {
        &self.st.keybook
    }

    /// Vault revision ids and the sync revisions that carry them (see `bridge`).
    pub fn revision_map(&self) -> &RevisionMap {
        &self.st.revisions
    }

    /// Rotations owed because a device was revoked.
    pub fn rotation_demands(&self) -> Vec<RotationDemand> {
        self.st.keybook.demands()
    }

    // ---- local writes -------------------------------------------------------------------------------------

    /// Write an item revision. `ciphertext` is what the vault sealed under the collection key of the current epoch.
    /// A new item id starts the item; an existing one is edited from its single head. An item with conflicting
    /// heads or a tombstone refuses (`ItemConflict`, `ItemTombstoned`): use [`SyncClient::resolve`].
    pub fn put(
        &mut self,
        collection: &str,
        item: &str,
        ciphertext: Vec<u8>,
    ) -> Result<WriteReceipt> {
        if ciphertext.is_empty() {
            return Err(Error::Invalid {
                what: "ciphertext",
                reason: "must not be empty",
            });
        }
        self.write(collection, item, OpKind::Put, ciphertext, false)
    }

    /// Write an item revision the vault just made: `envelope` is `RevisionEnvelope::to_bytes` of the revision with
    /// vault id `vault_revision` and epoch `envelope_epoch`. The host calls it right after the vault wrote the
    /// revision, because only a head still has content to export (README, "Host hook"). The envelope's epoch must be
    /// the epoch this client holds as the collection's current key (`Error::Refused` otherwise: the vault and the key
    /// book disagree about the epoch). The vault revision is bound to the new sync revision (`bridge`).
    pub fn put_revision(
        &mut self,
        collection: &str,
        item: &str,
        vault_revision: &str,
        envelope_epoch: u64,
        envelope: Vec<u8>,
    ) -> Result<WriteReceipt> {
        if !valid_name(vault_revision) {
            return Err(Error::Invalid {
                what: "vault revision",
                reason: "not a valid name",
            });
        }
        if self.st.revisions.sync_revision(vault_revision).is_some() {
            return Err(Error::Refused("that vault revision is already bound"));
        }
        if self.st.keybook.writable_epoch(collection)? != envelope_epoch {
            return Err(Error::Refused(
                "the envelope epoch is not the collection's current key epoch",
            ));
        }
        let receipt = self.put(collection, item, envelope)?;
        self.st
            .revisions
            .bind(vault_revision, &receipt.revision, &receipt.op_id)?;
        Ok(receipt)
    }

    /// Tie a vault revision to the sync operation that carried it, after the host imported that operation's envelope
    /// (`Vault::import_revision`). Only an operation this client holds and has not refused, only a put, and only when
    /// the operation's `key_epoch` equals the envelope's epoch. The vault id is signed with the operation (it is in
    /// the ciphertext the signature covers), so it is as authentic as the operation.
    pub fn bind_remote(
        &mut self,
        sync_revision: &str,
        vault_revision: &str,
        envelope_epoch: u64,
    ) -> Result<()> {
        let stored = self
            .st
            .ops
            .values()
            .find(|s| s.op.revision == sync_revision)
            .ok_or(Error::Refused("no operation has that sync revision"))?;
        if stored.op.kind != OpKind::Put {
            return Err(Error::Refused("a tombstone carries no vault revision"));
        }
        if stored.op.key_epoch != envelope_epoch {
            return Err(Error::Refused(
                "the envelope epoch differs from the operation's key epoch",
            ));
        }
        if self.st.derived.refused.contains_key(&stored.op.op_id) {
            return Err(Error::Refused("that operation was refused"));
        }
        let op_id = stored.op.op_id.clone();
        self.st
            .revisions
            .bind(vault_revision, sync_revision, &op_id)
    }

    /// Delete an item: a tombstone over its single head. A tombstone has no ciphertext here and so no vault id
    /// (`bridge`); the host calls `Vault::delete_at` for the same item.
    pub fn delete(&mut self, collection: &str, item: &str) -> Result<WriteReceipt> {
        self.write(collection, item, OpKind::Delete, Vec::new(), false)
    }

    /// Resolve a conflict: one revision (or tombstone, with `None`) that names every head as a parent. This is the
    /// only way two heads become one, and it is made only when the user decides.
    pub fn resolve(
        &mut self,
        collection: &str,
        item: &str,
        ciphertext: Option<Vec<u8>>,
    ) -> Result<WriteReceipt> {
        match ciphertext {
            Some(bytes) if !bytes.is_empty() => {
                self.write(collection, item, OpKind::Put, bytes, true)
            }
            Some(_) => Err(Error::Invalid {
                what: "ciphertext",
                reason: "must not be empty",
            }),
            None => self.write(collection, item, OpKind::Delete, Vec::new(), true),
        }
    }

    fn write(
        &mut self,
        collection: &str,
        item: &str,
        kind: OpKind,
        ciphertext: Vec<u8>,
        resolving: bool,
    ) -> Result<WriteReceipt> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        if ciphertext.len() > MAX_CIPHERTEXT {
            return Err(Error::TooLarge);
        }
        if self.pending_ops().len() >= self.cfg.max_outbox {
            return Err(Error::OutboxFull);
        }
        // A tombstone carries no ciphertext, so a pending rotation does not block a delete.
        let epoch = if kind == OpKind::Delete {
            self.st
                .keybook
                .current_epoch(collection)
                .ok_or(Error::UnknownCollection)?
        } else {
            self.st.keybook.writable_epoch(collection)?
        };
        let key = (collection.to_string(), item.to_string());
        let parents: Vec<String> = match self.st.derived.items.get(&key) {
            None => {
                if kind == OpKind::Delete || resolving {
                    return Err(Error::UnknownItem);
                }
                Vec::new()
            }
            Some(view) => {
                if view.is_deleted() && !(resolving && kind == OpKind::Delete) {
                    return Err(Error::ItemTombstoned);
                }
                if view.is_conflict() && !resolving {
                    return Err(Error::ItemConflict);
                }
                if resolving && !view.is_conflict() {
                    return Err(Error::Refused("the item has no conflict to resolve"));
                }
                view.heads.iter().map(|h| h.revision.clone()).collect()
            }
        };
        let counter = self.st.next_counter;
        let op = SignedOp::create(
            &self.keys,
            OpDraft {
                account: &self.account,
                counter,
                collection,
                item,
                parents,
                kind,
                key_epoch: epoch,
                roster_seq: self.st.roster.head_seq(),
                ciphertext,
            },
        )?;
        let receipt = WriteReceipt {
            op_id: op.op_id.clone(),
            revision: op.revision.clone(),
            item: item.to_string(),
        };
        self.st.ops.insert(
            receipt.op_id.clone(),
            StoredOp {
                op,
                server_seq: None,
                verified: true,
            },
        );
        self.rederive();
        if let Some(reason) = self.st.derived.refused.get(&receipt.op_id).copied() {
            self.st.ops.remove(&receipt.op_id);
            self.rederive();
            return Err(Error::Refused(reason.as_str()));
        }
        self.st.next_counter = counter.saturating_add(1);
        Ok(receipt)
    }

    // ---- roster changes -----------------------------------------------------------------------------------

    /// Approve a new device. The first step on the approving device: answer its request with an offer.
    pub fn begin_pairing(
        &self,
        request: &PairingRequest,
    ) -> Result<(ApproverSession, PairingOffer)> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        if request.account != self.account {
            return Err(Error::Pairing("the request is for another account"));
        }
        ApproverSession::begin(self.keys.id(), self.st.roster.root(), request)
    }

    /// Draft the enrollment once the codes matched. The new device countersigns it (`NewDeviceSession::countersign`),
    /// then [`SyncClient::finish_enrollment`] signs and appends it.
    pub fn draft_enrollment(&self, session: &ApproverSession) -> Result<RosterEntry> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        let proof = session.proof()?;
        let request = session.request();
        if request.account != self.account {
            return Err(Error::Pairing("the request is for another account"));
        }
        let applied = self.applied_seq();
        Ok(RosterEntry {
            suite: crate::hybrid::SUITE_HYBRID,
            account: self.account.clone(),
            seq: self.st.roster.head_seq() + 1,
            prev_hash: self.st.roster.head_hash(),
            action: Action::Enroll,
            device: DeviceId::derive(&request.sign_key, &request.enc_key),
            sign_key: request.sign_key,
            enc_key: request.enc_key.clone(),
            signer: self.keys.id().clone(),
            log_seq: applied,
            log_link: self.link_at(applied),
            pairing: Some(proof),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        })
    }

    /// Sign the draft with the new device's countersignature and append it to the roster. It is published at the next
    /// sync. Afterwards call [`SyncClient::grant_keys`] for the new device.
    pub fn finish_enrollment(
        &mut self,
        mut draft: RosterEntry,
        subject_signature: Vec<u8>,
    ) -> Result<RosterEntry> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        if draft.signer != *self.keys.id() {
            return Err(Error::Pairing("the draft names another approver"));
        }
        draft.subject_signature = subject_signature;
        draft.sign(&self.keys);
        let applied = self.st.roster.apply(&draft)?;
        self.handle_applied(&applied);
        self.st.pending_roster.push(draft.clone());
        self.rederive();
        Ok(draft)
    }

    /// Revoke a device. The entry records where this device's view of the log stood, which is the position after
    /// which the revoked device's operations are refused. Every collection then owes a key rotation.
    ///
    /// Nobody opens a wrap from a revoked issuer, so a key only the revoked device had handed out would be lost to a
    /// device that has not fetched it yet, a recovery code's above all. This device hands out every key it holds again.
    /// The wraps are dated before the revocation, so whoever takes one still sees that the rotation is owed.
    pub fn revoke(&mut self, device: &DeviceId) -> Result<RosterEntry> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        let record = self
            .st
            .roster
            .device(device)
            .ok_or(Error::UnknownDevice)?
            .clone();
        let applied = self.applied_seq();
        let mut entry = RosterEntry {
            suite: crate::hybrid::SUITE_HYBRID,
            account: self.account.clone(),
            seq: self.st.roster.head_seq() + 1,
            prev_hash: self.st.roster.head_hash(),
            action: Action::Revoke,
            device: record.id,
            sign_key: record.sign_key,
            enc_key: record.enc_key.clone(),
            signer: self.keys.id().clone(),
            log_seq: applied,
            log_link: self.link_at(applied),
            pairing: None,
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        entry.sign(&self.keys);
        let waiting = self.st.pending_wraps.len();
        // A recovery code's device and the sign-in device issue no wraps.
        if !self.st.roster.is_recovery(device) && !self.st.roster.is_sign_in(device) {
            for id in self.st.roster.active_ids() {
                if id != *device && id != *self.keys.id() {
                    self.grant_keys(&id)?;
                }
            }
        }
        let result = match self.st.roster.apply(&entry) {
            Ok(result) => result,
            Err(error) => {
                self.st.pending_wraps.truncate(waiting);
                return Err(error);
            }
        };
        self.handle_applied(&result);
        self.st.pending_roster.push(entry.clone());
        self.rederive();
        Ok(entry)
    }

    // ---- keys ---------------------------------------------------------------------------------------------

    /// Register a collection this device created (epoch 1) and wrap its key to every other active device. The wraps
    /// are queued for upload.
    pub fn register_collection(
        &mut self,
        collection: &str,
        key: &[u8; 32],
    ) -> Result<Vec<KeyWrap>> {
        self.register_collection_at(collection, 1, key)
    }

    /// [`SyncClient::register_collection`] for a vault collection that is already at key epoch `epoch` (it rotated
    /// before sync was switched on): `Vault::collection_epoch` and `Vault::export_collection_key`. Earlier epochs
    /// the vault still holds go in first through [`SyncClient::load_collection_key`], so a device paired later gets
    /// them from [`SyncClient::grant_keys`].
    pub fn register_collection_at(
        &mut self,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
    ) -> Result<Vec<KeyWrap>> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        if self
            .st
            .keybook
            .current_epoch(collection)
            .is_some_and(|c| c >= epoch)
        {
            return Err(Error::Refused("the collection is already registered"));
        }
        self.st.keybook.register(collection, epoch, key, false)?;
        self.issue_to_others(collection, epoch, key)
    }

    /// Move a collection to its next key epoch with a new key the vault made, wrap it to every active device
    /// (revoked ones are not in that set) and clear the rotation that was owed.
    pub fn rotate_collection(
        &mut self,
        collection: &str,
        new_key: &[u8; 32],
    ) -> Result<Vec<KeyWrap>> {
        let current = self
            .st
            .keybook
            .current_epoch(collection)
            .ok_or(Error::UnknownCollection)?;
        self.rotate_collection_at(collection, current.saturating_add(1), new_key)
    }

    /// [`SyncClient::rotate_collection`] with the epoch the vault reports (`Vault::rotate_collection` returns it).
    /// It must be the epoch right after this client's current one: a skipped epoch would leave revisions no other
    /// device can open. If the vault rotated more than once, load the earlier epochs first
    /// ([`SyncClient::load_collection_key`]).
    pub fn rotate_collection_at(
        &mut self,
        collection: &str,
        epoch: u64,
        new_key: &[u8; 32],
    ) -> Result<Vec<KeyWrap>> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        let current = self
            .st
            .keybook
            .current_epoch(collection)
            .ok_or(Error::UnknownCollection)?;
        if epoch != current.saturating_add(1) {
            return Err(Error::Refused(
                "the new epoch must be the one right after the current epoch",
            ));
        }
        if let Some(old) = self.st.keybook.key(collection, current) {
            if ct_eq(old, new_key) {
                return Err(Error::Refused("the new key equals the old key"));
            }
        }
        self.st.keybook.register(collection, epoch, new_key, true)?;
        self.issue_to_others(collection, epoch, new_key)
    }

    /// Wrap every key this device holds, at every epoch, to a newly enrolled device. Queued for upload.
    pub fn grant_keys(&mut self, recipient: &DeviceId) -> Result<usize> {
        if !self.is_member() {
            return Err(Error::NotEnrolled);
        }
        let mut made = Vec::new();
        for collection in self.st.keybook.collections() {
            for epoch in self.st.keybook.epochs(&collection) {
                let Some(key) = self.st.keybook.key(&collection, epoch).copied() else {
                    continue;
                };
                let wrap = match self.st.keybook.collection_name(&collection) {
                    Some(name) => KeyWrap::issue_with_name(
                        &self.keys,
                        &self.st.roster,
                        &collection,
                        epoch,
                        &key,
                        recipient,
                        name,
                    )?,
                    None => KeyWrap::issue(
                        &self.keys,
                        &self.st.roster,
                        &collection,
                        epoch,
                        &key,
                        recipient,
                    )?,
                };
                made.push(wrap);
            }
        }
        let count = made.len();
        self.st.pending_wraps.extend(made);
        Ok(count)
    }

    /// Give the client back a collection key the host kept across a restart.
    pub fn load_collection_key(
        &mut self,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
    ) -> Result<()> {
        self.st.keybook.load(collection, epoch, key)
    }

    /// Record the plaintext name of a collection so outgoing key wraps carry sealed metadata (RP-C83).
    pub fn set_collection_name(&mut self, collection: &str, name: &str) {
        self.st.keybook.set_collection_name(collection, name);
    }

    /// Return the authenticated collection name received in a key wrap or recorded locally (RP-C83).
    pub fn collection_name(&self, collection: &str) -> Option<&str> {
        self.st.keybook.collection_name(collection)
    }

    fn issue_to_others(
        &mut self,
        collection: &str,
        epoch: u64,
        key: &[u8; 32],
    ) -> Result<Vec<KeyWrap>> {
        let mut made = Vec::new();
        let name = self
            .st
            .keybook
            .collection_name(collection)
            .map(str::to_owned);
        for id in self.st.roster.active_ids() {
            if id == *self.keys.id() {
                continue;
            }
            let wrap = match name.as_deref() {
                Some(name) => KeyWrap::issue_with_name(
                    &self.keys,
                    &self.st.roster,
                    collection,
                    epoch,
                    key,
                    &id,
                    name,
                )?,
                None => KeyWrap::issue(&self.keys, &self.st.roster, collection, epoch, key, &id)?,
            };
            made.push(wrap);
        }
        self.st.pending_wraps.extend(made.iter().cloned());
        Ok(made)
    }

    // ---- persistence --------------------------------------------------------------------------------------

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            root: self.st.roster.root().clone(),
            roster: self.st.confirmed.entries().to_vec(),
            pending_roster: self.st.pending_roster.clone(),
            ops: self
                .st
                .ops
                .values()
                .map(|s| SnapshotOp {
                    op: s.op.clone(),
                    server_seq: s.server_seq,
                })
                .collect(),
            purged: self.st.purged.iter().cloned().collect(),
            links: self.st.links.iter().map(|l| hex_encode(l)).collect(),
            pin_seq: self.st.pin_seq,
            pin_link: self.st.pin_link,
            pins: self
                .st
                .pins
                .iter()
                .map(|(device, (seq, link, counter))| PinRecord {
                    device: device.clone(),
                    seq: *seq,
                    link: *link,
                    counter: *counter,
                })
                .collect(),
            acks: self.st.acks.iter().map(|(d, s)| (d.clone(), *s)).collect(),
            next_counter: self.st.next_counter,
            cp_counter: self.st.cp_counter,
            last_cp_seq: self.st.last_cp_seq,
            keybook: self.st.keybook.meta(),
            revisions: self.st.revisions.links(),
            pending_cps: self.st.pending_cps.clone(),
        }
    }

    /// Rebuild a client from a snapshot. The roster is re-verified from its first entry against the pinned root;
    /// operation signatures are re-checked on the first derive. Collection keys come back through
    /// [`SyncClient::load_collection_key`].
    pub fn restore(
        account: &str,
        keys: DeviceKeys,
        cfg: Config,
        snap: &Snapshot,
    ) -> Result<SyncClient> {
        let mut client = SyncClient::blank(account, keys, cfg, snap.root.clone())?;
        for entry in &snap.roster {
            client.st.confirmed.apply(entry)?;
        }
        let mut links = Vec::with_capacity(snap.links.len());
        for text in &snap.links {
            let bytes = hex_decode(text).ok_or(Error::BadSnapshot("chain link"))?;
            let link: Hash = bytes
                .try_into()
                .map_err(|_| Error::BadSnapshot("chain link length"))?;
            links.push(link);
        }
        if snap.pin_seq > links.len() as u64 {
            return Err(Error::BadSnapshot("the pin is beyond the chain"));
        }
        if snap.pin_seq > 0 {
            let at = usize::try_from(snap.pin_seq - 1).map_err(|_| Error::BadSnapshot("pin"))?;
            if links.get(at) != Some(&snap.pin_link) {
                return Err(Error::BadSnapshot("the pin does not match the chain"));
            }
        }
        for item in &snap.ops {
            let id = item.op.compute_id();
            let mut op = item.op.clone();
            op.op_id = id.clone();
            if let Some(seq) = item.server_seq {
                if seq == 0 || seq > links.len() as u64 {
                    return Err(Error::BadSnapshot("an operation is beyond the chain"));
                }
            }
            client.st.ops.insert(
                id,
                StoredOp {
                    op,
                    server_seq: item.server_seq,
                    verified: false,
                },
            );
        }
        client.st.purged = snap.purged.iter().cloned().collect();
        client.st.links = links;
        client.st.pin_seq = snap.pin_seq;
        client.st.pin_link = snap.pin_link;
        client.st.pins = snap
            .pins
            .iter()
            .map(|p| (p.device.clone(), (p.seq, p.link, p.counter)))
            .collect();
        client.st.acks = snap.acks.iter().cloned().collect();
        client.st.cp_counter = snap.cp_counter;
        client.st.last_cp_seq = snap.last_cp_seq;
        client.st.keybook = KeyBook::from_meta(&snap.keybook);
        client.st.pending_cps = snap.pending_cps.clone();
        client.st.revisions = RevisionMap::from_links(&snap.revisions)?;
        let own_max = client
            .st
            .ops
            .values()
            .filter(|s| s.op.device == *client.keys.id())
            .map(|s| s.op.counter)
            .max()
            .unwrap_or(0);
        client.st.next_counter = snap.next_counter.max(own_max.saturating_add(1)).max(1);

        client.st.roster = client.st.confirmed.clone();
        for entry in &snap.pending_roster {
            client.st.roster.apply(entry)?;
            client.st.pending_roster.push(entry.clone());
        }
        let entries: Vec<RosterEntry> = client.st.roster.entries().to_vec();
        for entry in &entries {
            if entry.action == Action::Revoke {
                client
                    .st
                    .keybook
                    .note_revocation(&entry.device, &entry.signer, entry.seq);
                if entry.device == *client.keys.id() {
                    client.st.self_revoked = true;
                }
            }
        }
        client.check_anchors()?;
        client.rederive();
        Ok(client)
    }

    // ---- sync ---------------------------------------------------------------------------------------------

    /// One sync pass. `now_ms` is the host's clock, used only for the backoff window.
    pub fn sync(&mut self, server: &dyn SyncServer, now_ms: u64) -> Result<SyncReport> {
        if self.st.self_revoked {
            return Err(Error::SelfRevoked);
        }
        let mut report = SyncReport::default();
        if now_ms < self.st.not_before_ms {
            report.deferred_until_ms = Some(self.st.not_before_ms);
            return Ok(report);
        }
        let backup = self.st.clone();
        match self.run(server, &mut report) {
            Ok(()) => {
                self.st.failures = 0;
                self.st.not_before_ms = 0;
                Ok(report)
            }
            Err(error) => {
                if !error.keeps_progress() {
                    self.st = backup;
                }
                if error != Error::SelfRevoked {
                    let hint = match &error {
                        Error::Transport(TransportError::Unavailable { retry_after_ms }) => {
                            *retry_after_ms
                        }
                        _ => None,
                    };
                    self.schedule_retry(hint, now_ms);
                }
                Err(error)
            }
        }
    }

    fn schedule_retry(&mut self, hint_ms: Option<u64>, now_ms: u64) {
        self.st.failures = self.st.failures.saturating_add(1);
        let exponent = self.st.failures.saturating_sub(1).min(30);
        let backoff = self
            .cfg
            .backoff_base_ms
            .saturating_mul(1u64 << exponent)
            .min(self.cfg.backoff_cap_ms);
        let delay = hint_ms.unwrap_or(backoff);
        let mut e = Enc::new("rightkit-vault-sync/jitter/1");
        e.str(self.keys.id().as_str());
        e.u64(u64::from(self.st.failures));
        let digest = sha256(&e.finish());
        let seed = digest
            .get(..8)
            .and_then(|s| <[u8; 8]>::try_from(s).ok())
            .map_or(0, u64::from_be_bytes);
        let jitter = seed % (delay / 4).saturating_add(1);
        self.st.not_before_ms = now_ms.saturating_add(delay).saturating_add(jitter);
    }

    /// Asks for what the next pass reads. A pass does it itself; a host that has to wait for the person first can do it
    /// meanwhile, on the server the pass then uses.
    pub fn read_ahead(&self, server: &dyn SyncServer) -> Result<()> {
        Ok(server.read_ahead(
            self.st.confirmed.head_seq(),
            self.applied_seq(),
            self.cfg.page_size,
            self.keys.id(),
        )?)
    }

    fn run(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<()> {
        self.read_ahead(server)?;
        self.pull_roster(server, report)?;
        if self.st.self_revoked {
            return Err(Error::SelfRevoked);
        }
        self.found_again()?;
        self.publish_roster(server, report)?;
        self.pull_wraps(server, report)?;
        let mut head = self.pull_ops(server, report)?;
        self.check_anchors()?;
        for _ in 0..MAX_PUSH_ROUNDS {
            let round = self.push_ops(server, report)?;
            if !round.sent && !round.again {
                break;
            }
            // Pull what was accepted (it comes back with its sequence) or what the other device appended first.
            head = self.pull_ops(server, report)?;
            self.check_anchors()?;
            if !round.again {
                break;
            }
        }
        if !self.st.pending_wraps.is_empty() {
            server.wraps_put(&self.st.pending_wraps)?;
            self.st.pending_wraps.clear();
        }
        self.exchange_checkpoints(server, report)?;
        self.publish_checkpoint(server, head, report)?;
        self.collect(report);

        report.head_seq = head;
        report.conflicts = self
            .conflicts()
            .iter()
            .map(|v| (v.collection.clone(), v.item.clone()))
            .collect();
        report.rotation_demands = self.rotation_demands();
        report.refused_ops = self.refused();
        Ok(())
    }

    /// The device that started the account queues its own enrolment again when a server refused it (a sign-in for
    /// another account, say) and the account still has no device list. Without this one refusal would keep the account
    /// from ever syncing.
    fn found_again(&mut self) -> Result<()> {
        if self.st.confirmed.head_seq() != 0
            || !self.st.pending_roster.is_empty()
            || self.st.roster.root() != self.keys.id()
        {
            return Ok(());
        }
        let entry = RosterEntry::bootstrap(&self.account, &self.keys);
        self.st.roster.apply(&entry)?;
        self.st.pending_roster.push(entry);
        self.rederive();
        Ok(())
    }

    fn pull_roster(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<()> {
        let entries = server.roster_since(self.st.confirmed.head_seq())?;
        for entry in &entries {
            let applied = self.st.confirmed.apply(entry)?;
            report.roster_entries += 1;
            self.handle_applied(&applied);
            if let Some(at) = self
                .st
                .pending_roster
                .iter()
                .position(|p| p.seq == entry.seq)
            {
                let ours = self.st.pending_roster.remove(at);
                if ours.hash() != entry.hash() {
                    report.roster_contention = true;
                }
            }
        }
        let mut working = self.st.confirmed.clone();
        let mut kept = Vec::new();
        for pending in std::mem::take(&mut self.st.pending_roster) {
            match working.apply(&pending) {
                Ok(_) => kept.push(pending),
                Err(_) => report.roster_contention = true,
            }
        }
        self.st.pending_roster = kept;
        self.st.roster = working;
        // Keys made for a device whose enrolment was just dropped, or that is revoked by now, go nowhere.
        let roster = &self.st.roster;
        self.st
            .pending_wraps
            .retain(|wrap| roster.is_active(&wrap.recipient));
        Ok(())
    }

    fn publish_roster(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<()> {
        let mut changed = false;
        for pending in self.st.pending_roster.clone() {
            match server.roster_append(&pending) {
                Ok(AppendOutcome::Appended) | Ok(AppendOutcome::AlreadyPresent) => changed = true,
                Ok(AppendOutcome::SeqTaken) => {
                    changed = true;
                    break;
                }
                // A coded refusal (422) is final for this entry, and the entries after it chain to it. Drop them
                // and say so; the server cannot make the client retry one forever. Nothing it says changes the
                // roster this client verified.
                Err(TransportError::Refused {
                    code: RefusalCode::Roster(code),
                    ..
                }) => {
                    report.roster_refused.push((pending.seq, code));
                    self.st.pending_roster.retain(|p| p.seq < pending.seq);
                    changed = true;
                    break;
                }
                Err(other) => return Err(other.into()),
            }
        }
        if changed {
            self.pull_roster(server, report)?;
        }
        Ok(())
    }

    fn pull_wraps(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<()> {
        let wraps = server.wraps_for(self.keys.id())?;
        for wrap in &wraps {
            match self.st.keybook.accept(&self.keys, &self.st.roster, wrap) {
                Ok(true) => report.wraps_accepted += 1,
                Ok(false) => {}
                Err(_) => report.wraps_refused += 1,
            }
        }
        Ok(())
    }

    /// The server said it refuses this device because it is revoked. That is a claim, not a fact: a hostile server
    /// could say it to make a device drop its queue or wipe. Only the signed roster decides. Re-read it: if it
    /// revokes this device the pass ends as `SelfRevoked`; if it does not, the server contradicts the roster and the
    /// pass is discarded with nothing dropped and nothing wiped.
    fn contradiction(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Error {
        if let Err(error) = self.pull_roster(server, report) {
            return error;
        }
        if self.st.self_revoked {
            Error::SelfRevoked
        } else {
            Error::ServerContradictsRoster
        }
    }

    /// The error for a coded refusal of the log pull. A server that says its log is behind a checkpoint, or that the
    /// cursor is beyond its head, is showing less than this device verified: a rollback, and the safe reaction is to
    /// refuse. Nothing the server says here makes the client accept anything it would not otherwise accept.
    fn log_refusal(
        &mut self,
        code: RefusalCode,
        message: String,
        server: &dyn SyncServer,
        report: &mut SyncReport,
    ) -> Error {
        match code {
            RefusalCode::LogBehindCheckpoint | RefusalCode::CursorAhead => Error::Rollback,
            RefusalCode::DeviceRevoked => self.contradiction(server, report),
            other => Error::Transport(TransportError::Refused {
                code: other,
                message,
            }),
        }
    }

    pub(crate) fn device_keys(&self) -> &DeviceKeys {
        &self.keys
    }

    /// Adopt a wrap addressed to `recipient`, whose keys the caller holds.
    pub(crate) fn accept_wrap_for(
        &mut self,
        recipient: &DeviceKeys,
        wrap: &KeyWrap,
    ) -> Result<bool> {
        self.st.keybook.accept(recipient, &self.st.roster, wrap)
    }

    /// This device's view after pulling `roster`.
    #[cfg(test)]
    pub(crate) fn replay_for_test(&mut self, roster: &Roster) -> Result<()> {
        for entry in roster.entries() {
            let applied = self.st.confirmed.apply(entry)?;
            self.handle_applied(&applied);
        }
        self.st.roster = self.st.confirmed.clone();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_wraps_for_test(&self) -> &[KeyWrap] {
        &self.st.pending_wraps
    }

    pub(crate) fn link_at(&self, seq: u64) -> Hash {
        if seq == 0 {
            return ZERO_HASH;
        }
        usize::try_from(seq - 1)
            .ok()
            .and_then(|i| self.st.links.get(i))
            .copied()
            .unwrap_or(ZERO_HASH)
    }

    fn pull_ops(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<u64> {
        let me = self.keys.id().clone();
        let start = self.applied_seq();
        let head_seen = loop {
            let cursor = self.applied_seq();
            let page = match server.ops_since(cursor, self.cfg.page_size, &me) {
                Ok(page) => page,
                Err(TransportError::Refused { code, message }) => {
                    return Err(self.log_refusal(code, message, server, report));
                }
                Err(other) => return Err(other.into()),
            };
            // A server that shows less than this device has verified or pinned is rolling back. So is one whose
            // own floors are above its head, and one that has lost the checkpoint this device last published
            // (the server's answer is checked against what the device did, not trusted on its own).
            if page.head_seq
                < cursor
                    .max(self.st.pin_seq)
                    .max(page.floor)
                    .max(page.account_floor)
                || page.floor < self.st.last_cp_seq
            {
                return Err(Error::Rollback);
            }
            if !ct_eq(&page.prev_link, &self.link_at(cursor)) {
                return Err(Error::Fork);
            }
            let mut link = page.prev_link;
            let mut seq = cursor;
            for served in &page.ops {
                seq = seq.checked_add(1).ok_or(Error::NonContiguous)?;
                if served.server_seq != seq {
                    return Err(Error::NonContiguous);
                }
                let envelope = served.op.envelope_hash();
                link = chain_link(&link, seq, &envelope);
                self.st.links.push(link);
                self.ingest(hex_encode(&envelope), &served.op, seq, report);
            }
            if seq > page.head_seq {
                return Err(Error::NonContiguous);
            }
            if seq == page.head_seq && !ct_eq(&link, &page.head_link) {
                return Err(Error::Fork);
            }
            if !page.more || page.ops.is_empty() {
                break page.head_seq;
            }
        };
        self.rederive();
        self.check_bodies(start)?;
        Ok(head_seen)
    }

    /// A put past `start` may arrive without its content only when a signed operation of the log supersedes it.
    /// Otherwise the pass is refused, which discards the cursor with it, so the row is asked for again.
    fn check_bodies(&self, start: u64) -> Result<()> {
        let superseded: BTreeSet<&str> = self
            .st
            .ops
            .iter()
            .filter(|(id, s)| {
                // The server empties by its own verdict, which can differ from this client's (a removed device's late
                // write). So a refused operation counts too, as long as a listed device really signed it.
                s.server_seq.is_some()
                    && (!self.st.derived.refused.contains_key(*id)
                        || s.verified
                        || self
                            .roster()
                            .device(&s.op.device)
                            .is_some_and(|d| s.op.verify_signature(&d.sign_key).is_ok()))
            })
            .flat_map(|(_, s)| s.op.parents.iter().map(String::as_str))
            .collect();
        let missing = self.st.ops.values().any(|s| {
            s.server_seq.is_some_and(|seq| seq > start)
                && s.op.kind == OpKind::Put
                && s.op.ciphertext.is_empty()
                && !superseded.contains(s.op.revision.as_str())
        });
        if missing {
            return Err(Error::Invalid {
                what: "log",
                reason: "a current revision arrived without its content",
            });
        }
        Ok(())
    }

    fn ingest(&mut self, id: String, op: &SignedOp, seq: u64, report: &mut SyncReport) {
        if self.st.purged.contains(&id) {
            report.duplicates += 1;
            return;
        }
        match self.st.ops.get_mut(&id) {
            Some(existing) => {
                if existing.server_seq.is_none() {
                    existing.server_seq = Some(seq);
                    report.confirmed_own += 1;
                } else {
                    report.duplicates += 1;
                }
            }
            None => {
                let mut stored = op.clone();
                stored.op_id = id.clone();
                self.st.ops.insert(
                    id,
                    StoredOp {
                        op: stored,
                        server_seq: Some(seq),
                        verified: false,
                    },
                );
                report.pulled_ops += 1;
            }
        }
    }

    /// The pinned checkpoint and every roster entry's log position must sit on this device's chain.
    fn check_anchors(&self) -> Result<()> {
        let applied = self.applied_seq();
        if self.st.pin_seq > 0
            && self.st.pin_seq <= applied
            && !ct_eq(&self.link_at(self.st.pin_seq), &self.st.pin_link)
        {
            return Err(Error::Fork);
        }
        for entry in self.st.confirmed.entries() {
            if entry.log_seq > 0
                && entry.log_seq <= applied
                && !ct_eq(&self.link_at(entry.log_seq), &entry.log_link)
            {
                return Err(Error::Fork);
            }
        }
        Ok(())
    }

    /// Push the queue from the head this device has verified: operation `i` goes to position `head + 1 + i` after the
    /// chain link this device computed there. The answer is checked against that computation. See [`PushRound`].
    fn push_ops(&mut self, server: &dyn SyncServer, report: &mut SyncReport) -> Result<PushRound> {
        let me = self.keys.id().clone();
        let mut round = PushRound {
            sent: false,
            again: false,
        };
        let mut queue: Vec<SignedOp> = self
            .st
            .ops
            .values()
            .filter(|s| s.server_seq.is_none() && s.op.device == me)
            .map(|s| s.op.clone())
            .collect();
        queue.sort_by_key(|op| op.counter);
        if queue.is_empty() || !self.is_member() {
            return Ok(round);
        }
        let mut next_seq = self.applied_seq();
        let mut prev = self.link_at(next_seq);
        let size = self.cfg.page_size.max(1);
        let mut dropped = false;
        while !queue.is_empty() {
            let take = queue.len().min(size);
            let mut items: Vec<PushItem> = Vec::with_capacity(take);
            let mut ids: Vec<String> = Vec::with_capacity(take);
            let mut expected: Vec<(u64, Hash)> = Vec::with_capacity(take);
            for op in queue.drain(..take) {
                let seq = next_seq.checked_add(1).ok_or(Error::NonContiguous)?;
                let link = chain_link(&prev, seq, &op.envelope_hash());
                ids.push(op.op_id.clone());
                expected.push((seq, link));
                items.push(PushItem {
                    seq,
                    prev_link: prev,
                    op,
                });
                next_seq = seq;
                prev = link;
            }
            let outcomes = match server.ops_push(&items) {
                Ok(outcomes) => outcomes,
                Err(TransportError::Refused {
                    code: RefusalCode::DeviceRevoked,
                    ..
                }) => return Err(self.contradiction(server, report)),
                Err(other) => return Err(other.into()),
            };
            if outcomes.len() != items.len() {
                return Err(Error::Transport(TransportError::Rejected(
                    "the server answered a different number of outcomes".to_string(),
                )));
            }
            let mut clean = true;
            for ((id, (seq, link)), outcome) in ids.iter().zip(&expected).zip(outcomes) {
                match outcome {
                    PushOutcome::Accepted {
                        server_seq,
                        link: got,
                    } => {
                        // An honest server appends exactly where asked. A different place or link is a server
                        // that is not keeping the chain this device holds.
                        if server_seq != *seq || !ct_eq(&got, link) {
                            return Err(Error::Fork);
                        }
                        round.sent = true;
                        report.pushed_ops += 1;
                    }
                    PushOutcome::Duplicate { .. } => {
                        // Already in the log, perhaps elsewhere than this device assumed: the positions it
                        // computed for the operations after it may be wrong. Pull, then push the rest.
                        round.sent = true;
                        round.again = true;
                        clean = false;
                        report.pushed_ops += 1;
                    }
                    PushOutcome::Rejected {
                        code: RefusalCode::DeviceRevoked,
                        ..
                    } => return Err(self.contradiction(server, report)),
                    PushOutcome::Rejected {
                        code: RefusalCode::SeqTaken,
                        ..
                    } => {
                        round.again = true;
                        clean = false;
                        report.push_conflicts += 1;
                    }
                    PushOutcome::Rejected {
                        permanent: true,
                        reason,
                        ..
                    } => {
                        self.drop_rejected(id);
                        report.rejected.push((id.clone(), reason));
                        dropped = true;
                        clean = false;
                    }
                    PushOutcome::Rejected {
                        permanent: false, ..
                    } => clean = false,
                }
            }
            if !clean {
                // The server refuses the rest of a push after one refusal, and the positions of the batches
                // after this one rested on it. A later pass (or round) resumes from a fresh pull.
                break;
            }
        }
        if dropped {
            // A dropped operation takes with it the later local operations that name it as a parent.
            loop {
                self.rederive();
                let orphans: Vec<String> = self
                    .st
                    .derived
                    .refused
                    .iter()
                    .filter(|(id, r)| {
                        **r == Refusal::MissingParent
                            && self.st.ops.get(*id).is_some_and(|s| s.server_seq.is_none())
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                if orphans.is_empty() {
                    break;
                }
                for id in orphans {
                    self.drop_rejected(&id);
                    report
                        .rejected
                        .push((id, "its parent was rejected".to_string()));
                }
            }
            // The queue's positions changed with the drops: let the pass pull and push the rest.
            round.again = true;
        }
        Ok(round)
    }

    /// Forgets an operation the server refused for good, its link to the vault's revision included: the revision is not
    /// synced, and must not count as if it were.
    fn drop_rejected(&mut self, id: &str) {
        if let Some(stored) = self.st.ops.remove(id) {
            self.st.revisions.forget_sync(&stored.op.revision);
        }
    }

    fn exchange_checkpoints(
        &mut self,
        server: &dyn SyncServer,
        report: &mut SyncReport,
    ) -> Result<()> {
        // One an earlier pass had to set aside has now had a further full read of the log and the roster. It may
        // have been one that raced this device's last read; still ahead, the server is holding back what it covers.
        let carried = std::mem::take(&mut self.st.pending_cps);
        for checkpoint in &carried {
            self.process_checkpoint(checkpoint, true, report)?;
        }
        for checkpoint in &server.checkpoints()? {
            self.process_checkpoint(checkpoint, false, report)?;
        }
        Ok(())
    }

    fn process_checkpoint(
        &mut self,
        cp: &SignedCheckpoint,
        carried: bool,
        report: &mut SyncReport,
    ) -> Result<()> {
        if cp.account != self.account {
            report.checkpoints_ignored += 1;
            return Ok(());
        }
        let sign_key = match self.st.confirmed.device(&cp.device) {
            Some(record) if record.revoked.is_none() => record.sign_key,
            _ => {
                report.checkpoints_ignored += 1;
                return Ok(());
            }
        };
        if cp.verify_signature(&sign_key).is_err() {
            report.checkpoints_ignored += 1;
            return Ok(());
        }
        // Its own, which a pass sent and could not save: the counter is spent, and is not used for another position.
        if cp.device == *self.keys.id() {
            self.st.cp_counter = self.st.cp_counter.max(cp.counter);
        }
        if let Some(&(seq, link, counter)) = self.st.pins.get(&cp.device) {
            if cp.counter < counter || cp.server_seq < seq {
                return Err(Error::Rollback);
            }
            if cp.counter == counter {
                return if cp.server_seq == seq && ct_eq(&cp.chain_link, &link) {
                    Ok(())
                } else {
                    Err(Error::Fork)
                };
            }
        }
        if cp.roster_seq > self.st.confirmed.head_seq() || cp.server_seq > self.applied_seq() {
            if carried {
                return Err(Error::Rollback);
            }
            self.st
                .pending_cps
                .retain(|c| c.device != cp.device || c.counter > cp.counter);
            if !self.st.pending_cps.iter().any(|c| c.device == cp.device) {
                self.st.pending_cps.push(cp.clone());
            }
            report.checkpoints_deferred += 1;
            return Ok(());
        }
        let roster_ok = if cp.roster_seq == 0 {
            cp.roster_hash == ZERO_HASH
        } else {
            self.st
                .confirmed
                .entry(cp.roster_seq)
                .is_some_and(|e| e.hash() == cp.roster_hash)
        };
        if !roster_ok || !ct_eq(&cp.chain_link, &self.link_at(cp.server_seq)) {
            return Err(Error::Fork);
        }
        let prefix = self.st.confirmed.at(cp.roster_seq)?;
        let state = derive(
            &self.account,
            &mut self.st.ops,
            &prefix,
            Some(cp.server_seq),
        );
        if heads_digest(state.items.values()) != cp.heads_digest {
            return Err(Error::CheckpointMismatch);
        }
        self.st.pins.insert(
            cp.device.clone(),
            (cp.server_seq, cp.chain_link, cp.counter),
        );
        let ack = self.st.acks.entry(cp.device.clone()).or_insert(0);
        *ack = (*ack).max(cp.server_seq);
        if cp.device == *self.keys.id() {
            self.st.last_cp_seq = self.st.last_cp_seq.max(cp.server_seq);
        }
        if cp.server_seq > self.st.pin_seq {
            self.st.pin_seq = cp.server_seq;
            self.st.pin_link = cp.chain_link;
        }
        report.checkpoints_accepted += 1;
        Ok(())
    }

    fn publish_checkpoint(
        &mut self,
        server: &dyn SyncServer,
        head_seen: u64,
        report: &mut SyncReport,
    ) -> Result<()> {
        let applied = self.applied_seq();
        let me = self.keys.id().clone();
        if applied == 0
            || applied != head_seen
            || applied <= self.st.last_cp_seq
            || !self.st.confirmed.is_active(&me)
        {
            return Ok(());
        }
        let state = derive(
            &self.account,
            &mut self.st.ops,
            &self.st.confirmed,
            Some(applied),
        );
        let counter = self.st.cp_counter.saturating_add(1);
        let link = self.link_at(applied);
        let checkpoint = SignedCheckpoint::create(
            &self.keys,
            &self.account,
            CheckpointAt {
                counter,
                server_seq: applied,
                chain_link: link,
                roster_seq: self.st.confirmed.head_seq(),
                roster_hash: self.st.confirmed.head_hash(),
                heads_digest: heads_digest(state.items.values()),
            },
        );
        // The counter is spent before the call: if the server stored the checkpoint and the answer was lost, the
        // next one must not reuse it with a different position, which other devices would read as a fork.
        self.st.cp_counter = counter;
        match server.checkpoint_put(&checkpoint) {
            Ok(()) => {}
            Err(TransportError::Refused { code, message }) => {
                return Err(match code {
                    // The server says its chain or roster at the position this device signed is not the one this
                    // device verified, or that its log is shorter than that position: a fork and a rollback.
                    RefusalCode::Checkpoint(ref c)
                        if c == "checkpoint_chain_mismatch"
                            || c == "checkpoint_roster_mismatch" =>
                    {
                        Error::Fork
                    }
                    RefusalCode::Checkpoint(ref c) if c == "checkpoint_ahead_of_log" => {
                        Error::Rollback
                    }
                    RefusalCode::DeviceRevoked => self.contradiction(server, report),
                    other => Error::Transport(TransportError::Refused {
                        code: other,
                        message,
                    }),
                });
            }
            Err(other) => return Err(other.into()),
        }
        self.st.last_cp_seq = applied;
        self.st.pins.insert(me.clone(), (applied, link, counter));
        let ack = self.st.acks.entry(me).or_insert(0);
        *ack = (*ack).max(applied);
        if applied > self.st.pin_seq {
            self.st.pin_seq = applied;
            self.st.pin_link = link;
        }
        report.checkpoints_accepted += 1;
        Ok(())
    }

    /// Collect tombstones that every active device has acknowledged and that the retention window has passed.
    /// Their operations are dropped, their ids kept so a replay of them is dropped too. A later put that names the
    /// collected revisions as parents has a missing parent and is refused, so nothing is resurrected.
    fn collect(&mut self, report: &mut SyncReport) {
        let floor = self
            .st
            .confirmed
            .active()
            // A recovery code's device and the sign-in device never sync, so they acknowledge nothing.
            .filter(|d| {
                !self.st.confirmed.is_recovery(&d.id) && !self.st.confirmed.is_sign_in(&d.id)
            })
            .map(|d| self.st.acks.get(&d.id).copied().unwrap_or(0))
            .min()
            .unwrap_or(0);
        let head = self.applied_seq();
        let victims: Vec<(String, String)> = self
            .st
            .derived
            .items
            .iter()
            .filter(|(_, view)| {
                view.heads.len() == 1
                    && view.is_deleted()
                    && view
                        .heads
                        .first()
                        .and_then(|h| h.server_seq)
                        .is_some_and(|q| {
                            q <= floor && head.saturating_sub(q) >= self.cfg.tombstone_retention
                        })
            })
            .map(|(key, _)| key.clone())
            .collect();
        if victims.is_empty() {
            return;
        }
        let mut purged_ids = Vec::new();
        let mut purged_revisions = Vec::new();
        self.st.ops.retain(|id, stored| {
            let key = (stored.op.collection.clone(), stored.op.item.clone());
            if victims.contains(&key) {
                purged_ids.push(id.clone());
                purged_revisions.push(stored.op.revision.clone());
                false
            } else {
                true
            }
        });
        self.st.purged.extend(purged_ids);
        for revision in &purged_revisions {
            self.st.revisions.forget_sync(revision);
        }
        report.purged_items += victims.len();
        self.rederive();
    }

    fn handle_applied(&mut self, applied: &Applied) {
        if let Applied::Revoked { device, by, seq } = applied {
            self.st.keybook.note_revocation(device, by, *seq);
            if device == self.keys.id() {
                self.st.self_revoked = true;
            }
        }
    }

    fn rederive(&mut self) {
        let st = &mut self.st;
        st.derived = derive(&self.account, &mut st.ops, &st.roster, None);
    }
}
