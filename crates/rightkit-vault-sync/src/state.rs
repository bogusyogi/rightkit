//! Merge: the item state derived from the operation log.
//!
//! State is **derived**, never patched: from the stored operations, the roster and a sequence limit, `derive`
//! recomputes every item's heads. That makes the result independent of the order operations were received in, lets
//! a refused operation be re-judged when the roster or its missing parent arrives, and lets a checkpoint be checked
//! at any earlier position.
//!
//! * A revision is a node with parents. The **heads** of an item are the revisions no other accepted revision names
//!   as a parent. One head is the normal case: an edit whose parent was the head is a fast-forward. Two or more
//!   heads are a **conflict**: both revisions are kept and surfaced; nothing is chosen between them.
//! * Only a revision that names every current head as a parent resolves a conflict, and the client only makes one
//!   when the user asks (`resolve`).
//! * A tombstone is a revision with no ciphertext. A put whose parents are all tombstones is a **resurrection** and
//!   is refused; a put that names a tombstone together with a live head is a user's resolution of a delete against
//!   an edit and is accepted. A delete concurrent with an edit leaves two heads and is a conflict.
//! * An operation is refused when its author was not allowed to write at its log position (unknown, before its
//!   enrollment, after its revocation), its signature does not verify, its counter does not rise above the author's
//!   last accepted one, or its parent is missing or in another item. `UnknownDevice` and `MissingParent` are
//!   retried on every derive; the others are final.

use std::collections::{BTreeMap, BTreeSet};

use crate::ops::{OpKind, SignedOp};
use crate::roster::{AuthorFault, Roster};

/// A stored operation and where it is in the log.
#[derive(Clone, Debug)]
pub(crate) struct StoredOp {
    pub op: SignedOp,
    /// `None` for an operation this device made that the log has not yet returned.
    pub server_seq: Option<u64>,
    /// The signature was checked against the author's roster key.
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub revision: String,
    pub parents: Vec<String>,
    pub kind: OpKind,
    pub op_id: String,
    pub device: crate::identity::DeviceId,
    pub key_epoch: u64,
    pub server_seq: Option<u64>,
    /// Sealed by the vault under the collection key of `key_epoch`. Empty for a tombstone.
    pub ciphertext: Vec<u8>,
}

/// One item's heads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemView {
    pub collection: String,
    pub item: String,
    /// Sorted by revision id.
    pub heads: Vec<Revision>,
}

impl ItemView {
    /// Two or more heads: concurrent edits, or a delete against an edit. Both sides are kept.
    pub fn is_conflict(&self) -> bool {
        self.heads.len() > 1
    }

    /// Every head is a tombstone.
    pub fn is_deleted(&self) -> bool {
        !self.heads.is_empty() && self.heads.iter().all(|h| h.kind == OpKind::Delete)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    BadShape,
    WrongAccount,
    BadSignature,
    UnknownDevice,
    BeforeEnrollment,
    AfterRevocation,
    CounterRegression,
    MissingParent,
    ParentMismatch,
    Resurrection,
    DuplicateRevision,
}

impl Refusal {
    /// Whether more roster entries or operations can change the verdict.
    pub fn is_retryable(self) -> bool {
        matches!(self, Refusal::UnknownDevice | Refusal::MissingParent)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::BadShape => "malformed operation",
            Refusal::WrongAccount => "another account",
            Refusal::BadSignature => "signature does not verify",
            Refusal::UnknownDevice => "author is not in the roster",
            Refusal::BeforeEnrollment => "author was not enrolled at that position",
            Refusal::AfterRevocation => "author was revoked before that position",
            Refusal::CounterRegression => "author's counter did not rise",
            Refusal::MissingParent => "parent revision is unknown",
            Refusal::ParentMismatch => "parent belongs to another item",
            Refusal::Resurrection => "put on a deleted item",
            Refusal::DuplicateRevision => "revision id already exists",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Derived {
    pub items: BTreeMap<(String, String), ItemView>,
    pub refused: BTreeMap<String, Refusal>,
}

struct Node {
    item: (String, String),
    kind: OpKind,
}

/// Derive the item state. With `through`, only operations the log placed at or below it count and local
/// unsequenced operations do not; without it, every sequenced operation and every local one counts.
pub(crate) fn derive(
    account: &str,
    ops: &mut BTreeMap<String, StoredOp>,
    roster: &Roster,
    through: Option<u64>,
) -> Derived {
    let mut order: Vec<(u64, u64, String)> = ops
        .iter()
        .filter(|(_, s)| match (s.server_seq, through) {
            (Some(seq), Some(limit)) => seq <= limit,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => true,
        })
        .map(|(id, s)| (s.server_seq.unwrap_or(u64::MAX), s.op.counter, id.clone()))
        .collect();
    order.sort();

    let mut refused: BTreeMap<String, Refusal> = BTreeMap::new();
    let mut last_counter: BTreeMap<crate::identity::DeviceId, u64> = BTreeMap::new();
    let mut candidates: Vec<String> = Vec::new();

    // Phase A: everything that does not depend on other operations.
    for (_, _, id) in order {
        let Some(stored) = ops.get_mut(&id) else {
            continue;
        };
        if stored.op.account != account {
            refused.insert(id, Refusal::WrongAccount);
            continue;
        }
        let shape_ok = if stored.server_seq.is_some() {
            stored.op.check_shape_compacted().is_ok()
        } else {
            stored.op.check_shape().is_ok()
        };
        if !shape_ok {
            refused.insert(id, Refusal::BadShape);
            continue;
        }
        let Some(record) = roster.device(&stored.op.device) else {
            refused.insert(id, Refusal::UnknownDevice);
            continue;
        };
        let fault = match stored.server_seq {
            Some(seq) => roster.author_fault(&stored.op.device, seq),
            None if record.revoked.is_some() => Some(AuthorFault::AfterRevocation),
            None => None,
        };
        if let Some(fault) = fault {
            refused.insert(
                id,
                match fault {
                    AuthorFault::Unknown => Refusal::UnknownDevice,
                    AuthorFault::BeforeEnrollment => Refusal::BeforeEnrollment,
                    AuthorFault::AfterRevocation => Refusal::AfterRevocation,
                },
            );
            continue;
        }
        if !stored.verified {
            if stored.op.verify_signature(&record.sign_key).is_err() {
                refused.insert(id, Refusal::BadSignature);
                continue;
            }
            stored.verified = true;
        }
        let last = last_counter.get(&stored.op.device).copied().unwrap_or(0);
        if stored.op.counter <= last {
            refused.insert(id, Refusal::CounterRegression);
            continue;
        }
        last_counter.insert(stored.op.device.clone(), stored.op.counter);
        candidates.push(id);
    }

    // Phase B: the revision graph. An operation waits until its parents are in.
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut applied: Vec<String> = Vec::new();
    let mut remaining = candidates;
    loop {
        let mut waiting: Vec<String> = Vec::new();
        let mut progressed = false;
        for id in remaining {
            let Some(stored) = ops.get(&id) else {
                continue;
            };
            let op = &stored.op;
            let key = (op.collection.clone(), op.item.clone());
            let mut missing = false;
            let mut mismatch = false;
            let mut all_tombstones = !op.parents.is_empty();
            for parent in &op.parents {
                match nodes.get(parent) {
                    None => missing = true,
                    Some(node) => {
                        if node.item != key {
                            mismatch = true;
                        }
                        if node.kind != OpKind::Delete {
                            all_tombstones = false;
                        }
                    }
                }
            }
            if mismatch {
                refused.insert(id, Refusal::ParentMismatch);
                progressed = true;
                continue;
            }
            if missing {
                waiting.push(id);
                continue;
            }
            if nodes.contains_key(&op.revision) {
                refused.insert(id, Refusal::DuplicateRevision);
                progressed = true;
                continue;
            }
            if op.kind == OpKind::Put && all_tombstones {
                refused.insert(id, Refusal::Resurrection);
                progressed = true;
                continue;
            }
            nodes.insert(
                op.revision.clone(),
                Node {
                    item: key,
                    kind: op.kind,
                },
            );
            applied.push(id);
            progressed = true;
        }
        remaining = waiting;
        if !progressed || remaining.is_empty() {
            break;
        }
    }
    for id in remaining {
        refused.insert(id, Refusal::MissingParent);
    }

    // Phase C: heads.
    let mut referenced: BTreeSet<&str> = BTreeSet::new();
    for id in &applied {
        if let Some(stored) = ops.get(id) {
            for parent in &stored.op.parents {
                referenced.insert(parent.as_str());
            }
        }
    }
    let mut items: BTreeMap<(String, String), ItemView> = BTreeMap::new();
    for id in &applied {
        let Some(stored) = ops.get(id) else {
            continue;
        };
        let op = &stored.op;
        if referenced.contains(op.revision.as_str()) {
            continue;
        }
        // A head may have no content: the server empties by its own verdict, and what superseded this one may be refused
        // here. It stays a head, so that the digest a checkpoint signs is the same on every device; `pull_ops` refuses one
        // that nothing superseded, and `SyncClient::items_without_content` tells of the rest.
        let view = items
            .entry((op.collection.clone(), op.item.clone()))
            .or_insert_with(|| ItemView {
                collection: op.collection.clone(),
                item: op.item.clone(),
                heads: Vec::new(),
            });
        view.heads.push(Revision {
            revision: op.revision.clone(),
            parents: op.parents.clone(),
            kind: op.kind,
            op_id: stored.op.op_id.clone(),
            device: op.device.clone(),
            key_epoch: op.key_epoch,
            server_seq: stored.server_seq,
            ciphertext: op.ciphertext.clone(),
        });
    }
    for view in items.values_mut() {
        view.heads.sort_by(|a, b| a.revision.cmp(&b.revision));
    }
    Derived { items, refused }
}
