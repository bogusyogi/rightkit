//! One sync pass at a time across the app and its AutoFill extension. Two passes from one saved state would sign two
//! checkpoints with one counter, which the account's other devices read as a fork.
//!
//! A pass waits for the network, so it holds a lease ([`rightkit_fs::Lease`]) and no file lock: iOS ends a process that is
//! suspended while it holds one. A process that slept through its lease finds out before it sends anything.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rightkit_fs::{Acquire, Lease, LeaseOptions};
use rightkit_vault_sync::{
    AppendOutcome, DeviceId, KeyWrap, OpPage, PushItem, PushOutcome, RosterEntry, SignedCheckpoint,
    SyncServer, TransportError,
};

use crate::error::Failure;

/// Longer than one try of a pass's longest request; a pass that needs more finds its turn lost, and sends nothing. A suspended process loses its turn after this; one that ended, at once.
pub(crate) const TURN: Duration = Duration::from_secs(90);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

type Answer<T> = Result<T, TransportError>;

pub(crate) struct Turn(RefCell<Lease>);

impl Turn {
    /// The turn on the vault at `vault_path`, or `busy` when another process keeps it for all of `wait`.
    pub(crate) fn take(vault_path: &Path, wait: Duration) -> Result<Turn, Failure> {
        let mut name = vault_path.as_os_str().to_owned();
        name.push(".syncing");
        let path = PathBuf::from(name);
        let options = LeaseOptions::new(TURN).label("vault sync");
        let until = Instant::now() + wait;
        loop {
            match Lease::try_acquire(&path, &options) {
                Ok(Acquire::Acquired(lease)) => return Ok(Turn(RefCell::new(lease))),
                Ok(Acquire::Held(_)) => {}
                Err(error) if error.kind() == Some(std::io::ErrorKind::WouldBlock) => {}
                Err(_) => return Err(Failure::internal("the sync turn could not be taken")),
            }
            if Instant::now() >= until {
                return Err(Failure::new("busy", "the vault is being synced already"));
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// Whether the turn is still this process's, for as long as one more request takes.
    pub(crate) fn mine(&self) -> bool {
        for _ in 0..100 {
            match self.0.borrow_mut().renew() {
                Ok(()) => return true,
                // Another process only looks at the lease just now.
                Err(error) if error.kind() == Some(std::io::ErrorKind::WouldBlock) => {}
                Err(_) => return false,
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }
}

/// `server`, which gets nothing more from a process that lost its turn.
pub(crate) struct InTurn<'a> {
    pub server: &'a dyn SyncServer,
    pub turn: &'a Turn,
}

impl InTurn<'_> {
    /// A read keeps the turn alive for the request it is about to make. A lost turn shows at the next write.
    fn reading(&self) -> &dyn SyncServer {
        let _known_later = self.turn.mine();
        self.server
    }

    fn writing(&self) -> Answer<&dyn SyncServer> {
        if self.turn.mine() {
            Ok(self.server)
        } else {
            Err(TransportError::Unavailable {
                retry_after_ms: Some(1_000),
            })
        }
    }
}

impl SyncServer for InTurn<'_> {
    fn forget_ahead(&self) {
        self.server.forget_ahead();
    }
    fn read_ahead(
        &self,
        roster_after: u64,
        cursor: u64,
        limit: usize,
        device: &DeviceId,
    ) -> Answer<()> {
        self.reading()
            .read_ahead(roster_after, cursor, limit, device)
    }
    fn roster_since(&self, after_seq: u64) -> Answer<Vec<RosterEntry>> {
        self.reading().roster_since(after_seq)
    }
    fn roster_append(&self, entry: &RosterEntry) -> Answer<AppendOutcome> {
        self.writing()?.roster_append(entry)
    }
    fn ops_since(&self, cursor: u64, limit: usize, device: &DeviceId) -> Answer<OpPage> {
        self.reading().ops_since(cursor, limit, device)
    }
    fn ops_push(&self, ops: &[PushItem]) -> Answer<Vec<PushOutcome>> {
        self.writing()?.ops_push(ops)
    }
    fn checkpoint_put(&self, checkpoint: &SignedCheckpoint) -> Answer<()> {
        self.writing()?.checkpoint_put(checkpoint)
    }
    fn checkpoints(&self) -> Answer<Vec<SignedCheckpoint>> {
        self.reading().checkpoints()
    }
    fn wraps_put(&self, wraps: &[KeyWrap]) -> Answer<()> {
        self.writing()?.wraps_put(wraps)
    }
    fn wraps_for(&self, recipient: &DeviceId) -> Answer<Vec<KeyWrap>> {
        self.reading().wraps_for(recipient)
    }
    fn auth_header_get(&self) -> Answer<Option<Vec<u8>>> {
        self.reading().auth_header_get()
    }
    fn auth_header_put(&self, body: &serde_json::Value) -> Answer<bool> {
        self.writing()?.auth_header_put(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_pass_waits_and_a_lost_turn_is_noticed() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = dir.path().join("phone.rkpv");
        let first = Turn::take(&vault, Duration::ZERO)?;
        let second = Turn::take(&vault, Duration::from_millis(120));
        assert_eq!(second.err().map(|f| f.code), Some("busy"));
        assert!(first.mine());

        // What another process leaves when it takes the turn of one that slept.
        std::fs::remove_file(dir.path().join("phone.rkpv.syncing"))?;
        let other = Turn::take(&vault, Duration::ZERO)?;
        assert!(!first.mine());
        assert!(other.mine());
        drop(other);
        assert!(Turn::take(&vault, Duration::ZERO).is_ok());
        Ok(())
    }
}
