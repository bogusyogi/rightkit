//! A receiver's session rules for a host that applies its own verdicts: the batches it accepted
//! and what each may still take, the receipts that make a repeat harmless, and the peers that
//! send no file list. [`crate::transport::Receiver`] is the whole receiver for a host that needs
//! nothing of its own.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::resend::prune_older;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One accepted announce. `meta` is what the host keeps with it.
pub struct InboundSession<M> {
    /// The proven peer that announced it.
    pub peer: String,
    pub transfer_id: String,
    pub remaining: usize,
    pub bytes_left: u64,
    pub save_dir: PathBuf,
    pub saved: Vec<String>,
    pub born: Instant,
    pub started: bool,
    /// Names not yet taken and their declared sizes; `None` for an announce without a list.
    pub manifest: Option<HashMap<String, u64>>,
    pub meta: M,
}

/// Accepted announces by batch id.
pub type Sessions<M> = HashMap<String, InboundSession<M>>;

/// Drop the sessions that waited `start_wait` for a first file, or `stall_wait` since the last.
/// Returns batch, transfer and whether it had started for each.
pub fn expire<M>(
    sessions: &mut Sessions<M>,
    start_wait: Duration,
    stall_wait: Duration,
) -> Vec<(String, String, bool)> {
    let gone: Vec<String> = sessions
        .iter()
        .filter(|(_, s)| s.born.elapsed() >= if s.started { stall_wait } else { start_wait })
        .map(|(k, _)| k.clone())
        .collect();
    gone.into_iter()
        .filter_map(|k| sessions.remove(&k).map(|s| (k, s.transfer_id, s.started)))
        .collect()
}

/// Take one file of `batch`: only from the peer that announced it, within the count and bytes
/// left, and, with a file list, only a listed name once at no more than its declared size.
pub fn claim<'a, M>(
    sessions: &'a mut Sessions<M>,
    batch: &str,
    peer: &str,
    relative: &str,
    size: u64,
) -> Option<&'a mut InboundSession<M>> {
    let session = sessions
        .get_mut(batch)
        .filter(|x| x.peer == peer && x.remaining > 0 && size <= x.bytes_left)?;
    if let Some(manifest) = session.manifest.as_mut() {
        match manifest.get(relative) {
            Some(&declared) if size <= declared => {
                manifest.remove(relative);
            }
            _ => return None,
        }
    }
    session.remaining -= 1;
    session.bytes_left -= size;
    session.started = true;
    session.born = Instant::now();
    Some(session)
}

/// A file already saved for one send attempt.
#[derive(Serialize, Deserialize)]
pub struct Receipt {
    pub batch: String,
    pub attempt: String,
    pub device_id: String,
    pub relative: String,
    pub size: u64,
    pub path: String,
    pub at_ms: u64,
}

/// The receipts, one file per batch and attempt.
pub struct Receipts {
    dir: PathBuf,
    keep: Duration,
}

impl Receipts {
    pub fn new(dir: PathBuf, keep: Duration) -> Self {
        Receipts { dir, keep }
    }

    fn path(&self, batch: &str, attempt: &str) -> Option<PathBuf> {
        let fine = |s: &str| {
            !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric())
        };
        if !fine(batch) || !fine(attempt) {
            return None;
        }
        Some(self.dir.join(format!("{batch}-{attempt}.json")))
    }

    pub fn read(&self, batch: &str, attempt: &str) -> Option<Receipt> {
        let receipt: Receipt =
            serde_json::from_slice(&std::fs::read(self.path(batch, attempt)?).ok()?).ok()?;
        (receipt.batch == batch && receipt.attempt == attempt).then_some(receipt)
    }

    /// Keep `receipt`, synced to disk, and drop old ones.
    pub fn write(&self, receipt: &Receipt) -> Result<(), String> {
        let path = self
            .path(&receipt.batch, &receipt.attempt)
            .ok_or_else(|| "bad batch or attempt id".to_string())?;
        let dir: &Path = path.parent().ok_or("no receipt folder")?;
        let bytes = serde_json::to_vec(receipt).map_err(|e| e.to_string())?;
        rightkit_fs::atomic_write_with(
            &path,
            rightkit_fs::AtomicOptions {
                create_parents: true,
                durable: false,
                ..Default::default()
            },
            |file| {
                file.write_all(&bytes)?;
                file.sync_all()
            },
        )
        .map_err(|e| e.to_string())?;
        prune_older(dir, self.keep);
        Ok(())
    }
}

/// Peers whose announces came without a file list.
pub struct LegacySenders(Mutex<Option<HashSet<String>>>);

impl LegacySenders {
    pub const fn new() -> Self {
        LegacySenders(Mutex::new(None))
    }

    /// `true` the first time `peer` is noted.
    pub fn note(&self, peer: &str) -> bool {
        lock(&self.0)
            .get_or_insert_with(HashSet::new)
            .insert(peer.to_string())
    }

    pub fn clear(&self, peer: &str) {
        if let Some(set) = lock(&self.0).as_mut() {
            set.remove(peer);
        }
    }

    pub fn contains(&self, peer: &str) -> bool {
        lock(&self.0).as_ref().is_some_and(|set| set.contains(peer))
    }

    pub fn len(&self) -> usize {
        lock(&self.0).as_ref().map_or(0, HashSet::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for LegacySenders {
    fn default() -> Self {
        LegacySenders::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions() -> Sessions<()> {
        let session = InboundSession {
            peer: "p".into(),
            transfer_id: "t".into(),
            remaining: 2,
            bytes_left: 10,
            save_dir: PathBuf::new(),
            saved: Vec::new(),
            born: Instant::now(),
            started: false,
            manifest: Some([("a".to_string(), 4u64), ("b".to_string(), 6u64)].into()),
            meta: (),
        };
        [("batch".to_string(), session)].into()
    }

    #[test]
    fn a_file_is_taken_once_from_its_peer_within_its_size() {
        let mut map = sessions();
        assert!(claim(&mut map, "batch", "other", "a", 4).is_none());
        assert!(claim(&mut map, "batch", "p", "c", 1).is_none());
        assert!(claim(&mut map, "batch", "p", "a", 5).is_none());
        assert!(claim(&mut map, "batch", "p", "a", 4).is_some());
        assert!(claim(&mut map, "batch", "p", "a", 4).is_none());
        assert_eq!(map["batch"].remaining, 1);
    }

    #[test]
    fn a_receipt_is_read_back_only_by_its_own_ids() {
        let dir = std::env::temp_dir().join(format!("rk-send-receipts-{}", std::process::id()));
        let receipts = Receipts::new(dir.clone(), Duration::from_secs(60));
        let receipt = Receipt {
            batch: "b1".into(),
            attempt: "a1".into(),
            device_id: "d".into(),
            relative: "f".into(),
            size: 1,
            path: "p".into(),
            at_ms: 1,
        };
        receipts.write(&receipt).unwrap();
        assert!(receipts.read("b1", "a1").is_some());
        assert!(receipts.read("b1", "../a1").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unstarted_session_has_the_start_wait() {
        let mut map = sessions();
        assert!(expire(&mut map, Duration::from_secs(60), Duration::ZERO).is_empty());
        assert_eq!(
            expire(&mut map, Duration::ZERO, Duration::from_secs(60)),
            vec![("batch".to_string(), "t".to_string(), false)]
        );
    }
}
