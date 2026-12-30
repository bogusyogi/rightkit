//! Signed checkpoints: a device's statement of where the log stood and what it held there.
//!
//! A checkpoint binds the log position and its chain link, the roster position and its hash, and a digest of the
//! item heads at that position. Devices pin the highest checkpoint they have witnessed and refuse a server that
//! later shows less (rollback) or something different at the same position (fork). A checkpoint also acknowledges
//! the log up to its position, which is what lets tombstones be collected.

use serde::{Deserialize, Serialize};

use crate::codec::{hex_32, hex_vec, Enc, Hash};
use crate::error::Result;
use crate::identity::{verify, DeviceId, DeviceKeys};
use crate::state::ItemView;

const SIGN_DOMAIN: &str = "rightkit-vault-sync/checkpoint/1";
const HEADS_DOMAIN: &str = "rightkit-vault-sync/heads/1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedCheckpoint {
    pub account: String,
    pub device: DeviceId,
    /// Rises with every checkpoint of this device.
    pub counter: u64,
    pub server_seq: u64,
    #[serde(with = "hex_32")]
    pub chain_link: Hash,
    pub roster_seq: u64,
    #[serde(with = "hex_32")]
    pub roster_hash: Hash,
    #[serde(with = "hex_32")]
    pub heads_digest: Hash,
    #[serde(with = "hex_vec")]
    pub signature: Vec<u8>,
}

/// The position a checkpoint pins: the log, the roster and the derived item heads.
pub(crate) struct CheckpointAt {
    pub(crate) counter: u64,
    pub(crate) server_seq: u64,
    pub(crate) chain_link: Hash,
    pub(crate) roster_seq: u64,
    pub(crate) roster_hash: Hash,
    pub(crate) heads_digest: Hash,
}

impl SignedCheckpoint {
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut e = Enc::new(SIGN_DOMAIN);
        e.u64(u64::from(crate::hybrid::SUITE_HYBRID));
        e.str(&self.account);
        e.str(self.device.as_str());
        e.u64(self.counter);
        e.u64(self.server_seq);
        e.bytes(&self.chain_link);
        e.u64(self.roster_seq);
        e.bytes(&self.roster_hash);
        e.bytes(&self.heads_digest);
        e.finish()
    }

    pub(crate) fn create(keys: &DeviceKeys, account: &str, at: CheckpointAt) -> SignedCheckpoint {
        let CheckpointAt {
            counter,
            server_seq,
            chain_link,
            roster_seq,
            roster_hash,
            heads_digest,
        } = at;
        let mut cp = SignedCheckpoint {
            account: account.to_string(),
            device: keys.id().clone(),
            counter,
            server_seq,
            chain_link,
            roster_seq,
            roster_hash,
            heads_digest,
            signature: Vec::new(),
        };
        cp.signature = keys.sign(&cp.signing_bytes());
        cp
    }

    pub(crate) fn verify_signature(&self, sign_key: &[u8; 32]) -> Result<()> {
        verify(sign_key, &self.signing_bytes(), &self.signature)
    }
}

/// Digest of the item heads. Items whose heads are all tombstones are left out: a collected tombstone and a kept
/// one must give the same digest, and the chain link already covers the history.
pub(crate) fn heads_digest<'a>(items: impl Iterator<Item = &'a ItemView>) -> Hash {
    let mut e = Enc::new(HEADS_DOMAIN);
    for view in items {
        if view.is_deleted() {
            continue;
        }
        e.str(&view.collection);
        e.str(&view.item);
        e.u64(view.heads.len() as u64);
        for head in &view.heads {
            e.str(&head.revision);
            e.u8(match head.kind {
                crate::ops::OpKind::Put => 1,
                crate::ops::OpKind::Delete => 2,
            });
        }
    }
    crate::codec::sha256(&e.finish())
}
