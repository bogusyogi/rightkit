//! Signed log operations (W3-03). An operation is one encrypted item revision, or the tombstone of one, signed by the
//! device that made it. The server stores it whole and orders it; it holds no key and sees no plaintext.
//!
//! * `op_id` is the hash of the signed bytes and the signature. A retry sends the same operation, so the id is the
//!   idempotency key, and a receiver recomputes it instead of trusting the one it was sent.
//! * `revision` is derived from the content, the author and the author's counter, and checked by every receiver, so
//!   a revision id cannot be chosen to collide with another.
//! * `counter` rises by one or more with every operation of a device. A receiver refuses an operation of a device
//!   whose counter is not above the last one it accepted from that device in log order.
//! * `parents` are the revisions the author had as the item's heads. A put with no parent starts an item.

use serde::{Deserialize, Serialize};

use crate::codec::{hex_32, hex_encode, hex_vec, sha256, valid_name, Enc, Hash, ZERO_HASH};
use crate::error::{Error, Result};
use crate::identity::{verify, DeviceId, DeviceKeys};

/// Largest ciphertext one revision may carry, below the sync worker's 1 MiB record limit.
pub const MAX_CIPHERTEXT: usize = 512 * 1024;
/// Most parents one revision may name.
pub const MAX_PARENTS: usize = 16;

const SIGN_DOMAIN: &str = "rightkit-vault-sync/op/1";
const ID_DOMAIN: &str = "rightkit-vault-sync/op-id/1";
const REVISION_DOMAIN: &str = "rightkit-vault-sync/revision/1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    /// A live revision: a sealed item.
    Put,
    /// A tombstone: no ciphertext.
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOp {
    /// `compute_id()`; not signed, always recomputed by a receiver.
    pub op_id: String,
    pub account: String,
    pub device: DeviceId,
    pub counter: u64,
    pub collection: String,
    pub item: String,
    pub revision: String,
    /// Sorted, unique.
    pub parents: Vec<String>,
    pub kind: OpKind,
    /// The collection key epoch the ciphertext is sealed under.
    pub key_epoch: u64,
    /// The author's roster head when it wrote this. Informational: it lets a reader see how stale the author was.
    pub roster_seq: u64,
    #[serde(with = "hex_32")]
    pub ciphertext_hash: Hash,
    /// Sealed by the vault. Empty for a tombstone.
    #[serde(with = "hex_vec")]
    pub ciphertext: Vec<u8>,
    #[serde(with = "hex_vec")]
    pub signature: Vec<u8>,
}

/// What a device writes in one operation, before it is signed by [`SignedOp::create`].
#[derive(Debug, Clone)]
pub struct OpDraft<'a> {
    pub account: &'a str,
    /// The device's next operation counter.
    pub counter: u64,
    pub collection: &'a str,
    pub item: &'a str,
    /// The revisions this one supersedes; sorted and de-duplicated when signed.
    pub parents: Vec<String>,
    pub kind: OpKind,
    pub key_epoch: u64,
    /// The roster head the writer had applied.
    pub roster_seq: u64,
    /// Empty for [`OpKind::Delete`], non-empty for a put.
    pub ciphertext: Vec<u8>,
}

impl SignedOp {
    /// Build and sign an operation. `ciphertext` must be empty for [`OpKind::Delete`] and non-empty for a put.
    pub fn create(keys: &DeviceKeys, draft: OpDraft<'_>) -> Result<SignedOp> {
        let OpDraft {
            account,
            counter,
            collection,
            item,
            mut parents,
            kind,
            key_epoch,
            roster_seq,
            ciphertext,
        } = draft;
        parents.sort();
        parents.dedup();
        let ciphertext_hash = match kind {
            OpKind::Put => sha256(&ciphertext),
            OpKind::Delete => ZERO_HASH,
        };
        let mut op = SignedOp {
            op_id: String::new(),
            account: account.to_string(),
            device: keys.id().clone(),
            counter,
            collection: collection.to_string(),
            item: item.to_string(),
            revision: String::new(),
            parents,
            kind,
            key_epoch,
            roster_seq,
            ciphertext_hash,
            ciphertext,
            signature: Vec::new(),
        };
        op.revision = op.expected_revision();
        op.signature = keys.sign(&op.signing_bytes());
        op.op_id = op.compute_id();
        op.check_shape()?;
        Ok(op)
    }

    /// Every field except `op_id`, the ciphertext (its hash is covered) and the signature.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut e = Enc::new(SIGN_DOMAIN);
        // The suite is bound, not carried: a signature made under another suite does not verify.
        e.u64(u64::from(crate::hybrid::SUITE_HYBRID));
        e.str(&self.account);
        e.str(self.device.as_str());
        e.u64(self.counter);
        e.str(&self.collection);
        e.str(&self.item);
        e.str(&self.revision);
        e.u64(self.parents.len() as u64);
        for parent in &self.parents {
            e.str(parent);
        }
        e.u8(match self.kind {
            OpKind::Put => 1,
            OpKind::Delete => 2,
        });
        e.u64(self.key_epoch);
        e.u64(self.roster_seq);
        e.bytes(&self.ciphertext_hash);
        e.finish()
    }

    /// The envelope hash: what the server's hash chain covers.
    pub fn envelope_hash(&self) -> Hash {
        let mut e = Enc::new(ID_DOMAIN);
        e.bytes(&self.signing_bytes());
        e.bytes(&self.signature);
        sha256(&e.finish())
    }

    pub fn compute_id(&self) -> String {
        hex_encode(&self.envelope_hash())
    }

    pub(crate) fn expected_revision(&self) -> String {
        let mut e = Enc::new(REVISION_DOMAIN);
        e.str(&self.account);
        e.str(self.device.as_str());
        e.u64(self.counter);
        e.str(&self.collection);
        e.str(&self.item);
        e.u64(self.parents.len() as u64);
        for parent in &self.parents {
            e.str(parent);
        }
        e.u8(match self.kind {
            OpKind::Put => 1,
            OpKind::Delete => 2,
        });
        e.bytes(&self.ciphertext_hash);
        let digest = sha256(&e.finish());
        hex_encode(digest.get(..16).unwrap_or(&digest))
    }

    /// Everything that can be checked without a roster.
    pub fn check_shape(&self) -> Result<()> {
        self.check_shape_inner(false)
    }

    /// Shape check for a pulled log row that server compaction may have emptied once superseded.
    pub(crate) fn check_shape_compacted(&self) -> Result<()> {
        self.check_shape_inner(true)
    }

    fn check_shape_inner(&self, allow_compacted_put: bool) -> Result<()> {
        let bad = |reason: &'static str| Error::Invalid {
            what: "operation",
            reason,
        };
        if !valid_name(&self.account) || !valid_name(&self.collection) || !valid_name(&self.item) {
            return Err(bad("account, collection and item must be valid names"));
        }
        if self.counter == 0 {
            return Err(bad("counter starts at 1"));
        }
        if self.parents.len() > MAX_PARENTS {
            return Err(bad("too many parents"));
        }
        let mut previous: Option<&String> = None;
        for parent in &self.parents {
            if !valid_name(parent) || previous.is_some_and(|p| p >= parent) {
                return Err(bad("parents must be valid, sorted and unique"));
            }
            previous = Some(parent);
        }
        if self.signature.len() != 64 {
            return Err(bad("signature length"));
        }
        match self.kind {
            OpKind::Put => {
                if self.key_epoch == 0 {
                    return Err(bad("a put needs a key epoch"));
                }
                if self.ciphertext.is_empty() {
                    if !allow_compacted_put || self.ciphertext_hash == ZERO_HASH {
                        return Err(bad("ciphertext size"));
                    }
                } else {
                    if self.ciphertext.len() > MAX_CIPHERTEXT {
                        return Err(bad("ciphertext size"));
                    }
                    if sha256(&self.ciphertext) != self.ciphertext_hash {
                        return Err(bad("ciphertext does not match its hash"));
                    }
                }
            }
            OpKind::Delete => {
                if !self.ciphertext.is_empty() || self.ciphertext_hash != ZERO_HASH {
                    return Err(bad("a tombstone carries no ciphertext"));
                }
                if self.parents.is_empty() {
                    return Err(bad("a tombstone needs a parent"));
                }
            }
        }
        if self.revision != self.expected_revision() {
            return Err(bad("revision id does not match the content"));
        }
        Ok(())
    }

    pub(crate) fn verify_signature(&self, sign_key: &[u8; 32]) -> Result<()> {
        verify(sign_key, &self.signing_bytes(), &self.signature)
    }
}
