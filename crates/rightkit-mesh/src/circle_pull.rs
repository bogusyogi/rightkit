//! Pulling the circle's records from a peer: how often, from which cursor, and where the cursors
//! are kept.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::MeshError;
use crate::sync::PullResult;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Peer to collection to the cursor the next pull starts after.
pub type Cursors = BTreeMap<String, BTreeMap<String, u64>>;

/// The pulls of one host. Keep one for the life of the process: it remembers when each peer was
/// last asked.
pub struct Puller {
    asked: Mutex<BTreeMap<String, Instant>>,
    file: Mutex<()>,
    gap: Duration,
}

/// What [`Puller::pull`] did.
pub enum Pulled {
    /// The peer was asked less than the gap ago.
    Skipped,
    Failed(MeshError),
    Done {
        applied: u32,
        /// The cursors could not be kept.
        not_kept: Option<io::Error>,
    },
}

impl Puller {
    pub const fn new(gap: Duration) -> Self {
        Puller {
            asked: Mutex::new(BTreeMap::new()),
            file: Mutex::new(()),
            gap,
        }
    }

    /// Pull `collections` from `peer_id` with `reconcile`
    /// ([`crate::Mesh::reconcile`]), starting at the cursors in `path`. A file that does not read
    /// is reported to `unreadable` and starts over. A peer with more to give may be asked again at
    /// once.
    pub fn pull(
        &self,
        path: &Path,
        peer_id: &str,
        collections: &[&str],
        unreadable: impl FnOnce(&Path),
        reconcile: impl FnOnce(&[(String, u64)]) -> Result<Vec<(String, PullResult)>, MeshError>,
    ) -> Pulled {
        {
            let mut asked = lock(&self.asked);
            if asked.get(peer_id).is_some_and(|at| at.elapsed() < self.gap) {
                return Pulled::Skipped;
            }
            asked.insert(peer_id.to_string(), Instant::now());
        }
        let mut cursors: Cursors = {
            let _io = lock(&self.file);
            match std::fs::read(path) {
                Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|_| {
                    unreadable(path);
                    Cursors::default()
                }),
                Err(_) => Cursors::default(),
            }
        };
        let wanted: Vec<(String, u64)> = collections
            .iter()
            .map(|name| {
                let since = cursors
                    .get(peer_id)
                    .and_then(|held| held.get(*name))
                    .copied()
                    .unwrap_or(0);
                ((*name).to_string(), since)
            })
            .collect();
        let pages = match reconcile(&wanted) {
            Ok(pages) => pages,
            Err(error) => return Pulled::Failed(error),
        };
        let mut applied = 0u32;
        let mut more = false;
        for (name, page) in pages {
            applied = applied.saturating_add(page.applied);
            more |= page.more;
            cursors
                .entry(peer_id.to_string())
                .or_default()
                .insert(name, page.next_cursor);
        }
        let not_kept = {
            let _io = lock(&self.file);
            serde_json::to_vec(&cursors)
                .map_err(io::Error::other)
                .and_then(|raw| Ok(rightkit_fs::atomic_write(path, &raw)?))
                .err()
        };
        if more {
            lock(&self.asked).remove(peer_id);
        }
        Pulled::Done { applied, not_kept }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_resumes_at_the_kept_cursor_and_waits_the_gap() {
        let path = std::env::temp_dir().join(format!("rk-mesh-cursors-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let page = |next_cursor, more| PullResult {
            next_cursor,
            more,
            applied: 1,
            ..Default::default()
        };
        let puller = Puller::new(Duration::from_secs(60));
        let first = puller.pull(
            &path,
            "p",
            &["a"],
            |_| panic!(),
            |wanted| {
                assert_eq!(wanted, [("a".to_string(), 0)]);
                Ok(vec![("a".to_string(), page(5, true))])
            },
        );
        assert!(matches!(
            first,
            Pulled::Done {
                applied: 1,
                not_kept: None
            }
        ));
        let second = puller.pull(
            &path,
            "p",
            &["a"],
            |_| panic!(),
            |wanted| {
                assert_eq!(wanted, [("a".to_string(), 5)]);
                Ok(vec![("a".to_string(), page(6, false))])
            },
        );
        assert!(matches!(second, Pulled::Done { .. }));
        let third = puller.pull(&path, "p", &["a"], |_| panic!(), |_| panic!());
        assert!(matches!(third, Pulled::Skipped));
        std::fs::remove_file(&path).unwrap();
    }
}
