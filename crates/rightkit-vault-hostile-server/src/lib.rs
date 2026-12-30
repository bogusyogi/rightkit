//! The adversary of the malicious-server suite (Ward plan step P2.4): a sync server that the test drives.
//!
//! [`HostileServer`] implements the client's [`SyncServer`] trait. Left alone it behaves like an honest server. A test
//! then does what a server operator, or someone who broke into the Worker's account, can do with the stored data:
//! it rewinds it, removes from it, repeats it, and writes things of its own into it. It holds no device or vault key,
//! so anything it writes it has to forge. The chain links are public arithmetic, so it recomputes them at will.
//!
//! The client is file format 3 (contracts C1, C2, C5). Each attack is a test under `tests/`. A test that is `#[ignore]`d is an attack the client does **not** refuse
//! today; its reason names the finding and the step that closes it. Run them with `--ignored`.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_vault_sync::client::chain_link;
use rightkit_vault_sync::transport::{
    AppendOutcome, OpPage, PushItem, PushOutcome, RefusalCode, ServerOp, SyncServer, TransportError,
};
use rightkit_vault_sync::{
    DeviceId, Hash, KeyWrap, RosterEntry, SignedCheckpoint, SignedOp, ZERO_HASH,
};

type Answer<T> = Result<T, TransportError>;

/// Everything the server stores. Cloning it is taking a backup; putting a clone back is a rollback.
#[derive(Clone, Default)]
pub struct Stored {
    pub roster: Vec<RosterEntry>,
    pub ops: Vec<ServerOp>,
    pub checkpoints: BTreeMap<DeviceId, SignedCheckpoint>,
    pub wraps: Vec<KeyWrap>,
    /// Answer every log read by saying the calling device is revoked.
    pub claim_revoked: bool,
}

impl Stored {
    pub fn head(&self) -> u64 {
        self.ops.len() as u64
    }

    /// The chain link at `seq`, computed from the operations as they are now.
    pub fn link_at(&self, seq: u64) -> Hash {
        let upto = usize::try_from(seq).unwrap_or(usize::MAX);
        self.ops.iter().take(upto).fold(ZERO_HASH, |link, served| {
            chain_link(&link, served.server_seq, &served.op.envelope_hash())
        })
    }

    /// Number the log 1, 2, 3 again, so a removed or added operation leaves no visible gap.
    pub fn renumber(&mut self) {
        for (at, served) in self.ops.iter_mut().enumerate() {
            served.server_seq = at as u64 + 1;
        }
    }

    /// Put an operation at the end of the log, as if a device had pushed it.
    pub fn inject(&mut self, op: SignedOp) {
        self.ops.push(ServerOp { server_seq: 0, op });
        self.renumber();
    }

    /// Remove the operation at `seq` and close the gap.
    pub fn hide(&mut self, seq: u64) {
        self.ops.retain(|served| served.server_seq != seq);
        self.renumber();
    }

    /// Forget every operation after `head`.
    pub fn truncate(&mut self, head: u64) {
        self.ops.retain(|served| served.server_seq <= head);
    }
}

#[derive(Default)]
pub struct HostileServer(Mutex<Stored>);

impl HostileServer {
    pub fn stored(&self) -> MutexGuard<'_, Stored> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn backup(&self) -> Stored {
        self.stored().clone()
    }

    pub fn restore(&self, backup: Stored) {
        *self.stored() = backup;
    }
}

impl SyncServer for HostileServer {
    fn roster_since(&self, after_seq: u64) -> Answer<Vec<RosterEntry>> {
        let roster = &self.stored().roster;
        Ok(roster
            .iter()
            .filter(|e| e.seq > after_seq)
            .cloned()
            .collect())
    }

    fn roster_append(&self, entry: &RosterEntry) -> Answer<AppendOutcome> {
        let mut stored = self.stored();
        Ok(match stored.roster.iter().find(|e| e.seq == entry.seq) {
            Some(known) if known.hash() == entry.hash() => AppendOutcome::AlreadyPresent,
            Some(_) => AppendOutcome::SeqTaken,
            None => {
                stored.roster.push(entry.clone());
                AppendOutcome::Appended
            }
        })
    }

    fn ops_since(&self, cursor: u64, limit: usize, device: &DeviceId) -> Answer<OpPage> {
        let stored = self.stored();
        if stored.claim_revoked {
            return Err(TransportError::Refused {
                code: RefusalCode::DeviceRevoked,
                message: "revoked".into(),
            });
        }
        let from = usize::try_from(cursor.min(stored.head())).unwrap_or(0);
        let ops: Vec<ServerOp> = stored.ops.iter().skip(from).take(limit).cloned().collect();
        let floor = |seq: Option<u64>| seq.unwrap_or(0).min(stored.head());
        Ok(OpPage {
            more: ((from + ops.len()) as u64) < stored.head(),
            ops,
            head_seq: stored.head(),
            head_link: stored.link_at(stored.head()),
            prev_link: stored.link_at(cursor),
            // A hostile server reports whatever floors suit it: never more than the head it is showing.
            floor: floor(stored.checkpoints.get(device).map(|c| c.server_seq)),
            account_floor: floor(stored.checkpoints.values().map(|c| c.server_seq).max()),
        })
    }

    fn ops_push(&self, items: &[PushItem]) -> Answer<Vec<PushOutcome>> {
        let mut stored = self.stored();
        let mut out = Vec::new();
        for item in items {
            let id = item.op.compute_id();
            if let Some(served) = stored.ops.iter().find(|s| s.op.compute_id() == id) {
                let server_seq = served.server_seq;
                out.push(PushOutcome::Duplicate {
                    server_seq,
                    link: stored.link_at(server_seq),
                });
                continue;
            }
            let head = stored.head();
            if item.seq != head + 1 || item.prev_link != stored.link_at(head) {
                out.push(PushOutcome::Rejected {
                    permanent: false,
                    code: RefusalCode::SeqTaken,
                    reason: "taken".into(),
                });
                continue;
            }
            stored.inject(item.op.clone());
            out.push(PushOutcome::Accepted {
                server_seq: item.seq,
                link: stored.link_at(item.seq),
            });
        }
        Ok(out)
    }

    fn checkpoint_put(&self, checkpoint: &SignedCheckpoint) -> Answer<()> {
        self.stored()
            .checkpoints
            .insert(checkpoint.device.clone(), checkpoint.clone());
        Ok(())
    }

    fn checkpoints(&self) -> Answer<Vec<SignedCheckpoint>> {
        Ok(self.stored().checkpoints.values().cloned().collect())
    }

    fn wraps_put(&self, wraps: &[KeyWrap]) -> Answer<()> {
        self.stored().wraps.extend_from_slice(wraps);
        Ok(())
    }

    fn wraps_for(&self, recipient: &DeviceId) -> Answer<Vec<KeyWrap>> {
        let stored = self.stored();
        Ok(stored
            .wraps
            .iter()
            .filter(|w| w.recipient == *recipient)
            .cloned()
            .collect())
    }
}
