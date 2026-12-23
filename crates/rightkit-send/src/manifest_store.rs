//! Manifest chunks held until their announce arrives, for [`crate::transport::Receiver`] and for
//! a host that applies its own receive rules. `K` is whatever names the proven peer.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use crate::transport::{
    FILES_MAX, MANIFEST_PART_ENTRIES, ManifestEntry, NAME_MAX, split_name, strict_relative,
};

/// A manifest waits this long for its announce.
const MANIFEST_LIFE: Duration = Duration::from_secs(10 * 60);
/// How many batches one peer may have waiting; the oldest is dropped for a newer one.
const MANIFESTS_PER_PEER: usize = 4;

/// What [`ManifestStore::keep`] did with a chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Held, or already held.
    Stored,
    /// The chunk broke a bound and was not held.
    Malformed,
    /// The batch passed [`FILES_MAX`] entries and was dropped whole.
    TooManyFiles,
}

/// Why an announce's file list is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListRefusal {
    /// A chunk is missing or the totals differ.
    Missing,
    /// A name is unsafe or repeated, or a file is over the host's size; the list is dropped.
    Invalid,
    /// The announce sent no list and this peer must send one.
    Required,
}

struct Pending<K> {
    from: K,
    batch: String,
    parts: BTreeMap<u32, Vec<ManifestEntry>>,
    entries: usize,
    born: Instant,
}

/// What an announce says of its batch: its id, the chunks of its file list, and the files and bytes
/// it names.
#[derive(Clone, Copy, Debug)]
pub struct ListClaim<'a> {
    pub id: &'a str,
    pub parts: u32,
    pub count: usize,
    pub bytes: u64,
}

pub struct ManifestStore<K> {
    pending: Vec<Pending<K>>,
}

impl<K> Default for ManifestStore<K> {
    fn default() -> Self {
        ManifestStore {
            pending: Vec::new(),
        }
    }
}

impl<K: Clone + PartialEq> ManifestStore<K> {
    pub const fn new() -> Self {
        ManifestStore {
            pending: Vec::new(),
        }
    }

    /// Keep one chunk of a manifest. Bounded: entries per chunk, per batch and batches per peer.
    pub fn keep(&mut self, from: &K, id: &str, part: u32, files: Vec<ManifestEntry>) -> Kept {
        if split_name(&format!("{id}/x")).is_none()
            || files.is_empty()
            || files.len() > MANIFEST_PART_ENTRIES
            || part as usize >= FILES_MAX
            || files.iter().any(|f| f.name.len() > NAME_MAX)
        {
            return Kept::Malformed;
        }
        self.expire();
        let at = match self
            .pending
            .iter()
            .position(|m| &m.from == from && m.batch == id)
        {
            Some(at) => at,
            None => {
                while self.pending.iter().filter(|m| &m.from == from).count() >= MANIFESTS_PER_PEER
                {
                    match self.pending.iter().position(|m| &m.from == from) {
                        Some(oldest) => {
                            self.pending.remove(oldest);
                        }
                        None => break,
                    }
                }
                self.pending.push(Pending {
                    from: from.clone(),
                    batch: id.to_string(),
                    parts: BTreeMap::new(),
                    entries: 0,
                    born: Instant::now(),
                });
                self.pending.len() - 1
            }
        };
        if self.pending[at].parts.contains_key(&part) {
            return Kept::Stored;
        }
        if self.pending[at].entries + files.len() > FILES_MAX {
            self.pending.remove(at);
            return Kept::TooManyFiles;
        }
        let held = &mut self.pending[at];
        held.entries += files.len();
        held.parts.insert(part, files);
        Kept::Stored
    }

    /// The complete manifest of an announce, or `None` when a chunk is missing or the totals
    /// differ from what the announce says. It stays held until [`ManifestStore::forget`].
    pub fn complete(
        &self,
        from: &K,
        id: &str,
        parts: u32,
        count: usize,
        bytes: u64,
    ) -> Option<Vec<ManifestEntry>> {
        let held = self
            .pending
            .iter()
            .find(|m| &m.from == from && m.batch == id)?;
        if held.parts.len() != parts as usize || (0..parts).any(|n| !held.parts.contains_key(&n)) {
            return None;
        }
        let all: Vec<ManifestEntry> = held.parts.values().flatten().cloned().collect();
        let total = all
            .iter()
            .try_fold(0u64, |sum, f| sum.checked_add(f.size))?;
        (all.len() == count && total == bytes).then_some(all)
    }

    /// The checked file list of an announce that says it sent `parts` chunks. `bare_allowed`:
    /// this peer may announce without one, which gives `None`.
    pub fn announced(
        &mut self,
        from: &K,
        announce: ListClaim<'_>,
        bare_allowed: bool,
        max_file_bytes: u64,
    ) -> Result<Option<Vec<ManifestEntry>>, ListRefusal> {
        let ListClaim {
            id,
            parts,
            count,
            bytes,
        } = announce;
        if parts == 0 {
            return if bare_allowed {
                Ok(None)
            } else {
                Err(ListRefusal::Required)
            };
        }
        let all = self
            .complete(from, id, parts, count, bytes)
            .ok_or(ListRefusal::Missing)?;
        let mut unique = HashSet::new();
        let fine = all.iter().all(|f| {
            strict_relative(&f.name).is_ok()
                && f.size <= max_file_bytes
                && unique.insert(f.name.as_str())
        });
        if !fine {
            self.forget(from, id);
            return Err(ListRefusal::Invalid);
        }
        Ok(Some(all))
    }

    pub fn forget(&mut self, from: &K, id: &str) {
        self.pending.retain(|m| !(&m.from == from && m.batch == id));
    }

    pub fn forget_peer(&mut self, from: &K) {
        self.pending.retain(|m| &m.from != from);
    }

    /// Drop manifests that waited too long for their announce.
    pub fn expire(&mut self) {
        self.pending.retain(|m| m.born.elapsed() < MANIFEST_LIFE);
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(count: usize, size: u64) -> Vec<ManifestEntry> {
        (0..count)
            .map(|n| ManifestEntry {
                name: format!("f{n}"),
                size,
            })
            .collect()
    }

    const BATCH: &str = "b0123456789abcdef";

    #[test]
    fn chunks_outside_the_bounds_are_not_held() {
        let mut store = ManifestStore::new();
        assert_eq!(store.keep(&1, BATCH, 0, Vec::new()), Kept::Malformed);
        assert_eq!(store.keep(&1, "nope", 0, files(1, 1)), Kept::Malformed);
        assert_eq!(
            store.keep(&1, BATCH, 0, files(MANIFEST_PART_ENTRIES + 1, 1)),
            Kept::Malformed
        );
        assert_eq!(
            store.keep(&1, BATCH, FILES_MAX as u32, files(1, 1)),
            Kept::Malformed
        );
        assert!(store.is_empty());
    }

    #[test]
    fn one_peer_holds_a_bounded_number_of_batches() {
        let mut store = ManifestStore::new();
        for n in 0..=MANIFESTS_PER_PEER {
            let batch = format!("b{n:016x}");
            assert_eq!(store.keep(&1, &batch, 0, files(1, 1)), Kept::Stored);
        }
        assert_eq!(store.keep(&2, BATCH, 0, files(1, 1)), Kept::Stored);
        assert_eq!(store.len(), MANIFESTS_PER_PEER + 1);
        assert!(store.complete(&1, "b0000000000000000", 1, 1, 1).is_none());
        store.forget_peer(&1);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn a_manifest_is_complete_only_with_every_part_and_matching_totals() {
        let mut store = ManifestStore::new();
        assert_eq!(store.keep(&1, BATCH, 1, files(1, 3)), Kept::Stored);
        assert!(store.complete(&1, BATCH, 2, 2, 6).is_none());
        assert_eq!(store.keep(&1, BATCH, 0, files(1, 3)), Kept::Stored);
        assert!(store.complete(&1, BATCH, 2, 3, 6).is_none());
        assert!(store.complete(&1, BATCH, 2, 2, 7).is_none());
        assert!(store.complete(&2, BATCH, 2, 2, 6).is_none());
        assert_eq!(
            store.complete(&1, BATCH, 2, 2, 6).map(|all| all.len()),
            Some(2)
        );
        store.forget(&1, BATCH);
        assert!(store.is_empty());
    }

    #[test]
    fn an_announce_without_a_list_is_allowed_only_per_peer() {
        let mut store = ManifestStore::new();
        let claim = |parts, count, bytes| ListClaim {
            id: BATCH,
            parts,
            count,
            bytes,
        };
        assert_eq!(
            store.announced(&1, claim(0, 1, 1), false, u64::MAX),
            Err(ListRefusal::Required)
        );
        assert_eq!(
            store.announced(&1, claim(0, 1, 1), true, u64::MAX),
            Ok(None)
        );
        assert_eq!(
            store.announced(&1, claim(1, 1, 3), true, u64::MAX),
            Err(ListRefusal::Missing)
        );
        assert_eq!(store.keep(&1, BATCH, 0, files(1, 3)), Kept::Stored);
        assert_eq!(
            store.announced(&1, claim(1, 1, 3), false, 2),
            Err(ListRefusal::Invalid)
        );
        assert!(store.is_empty());
    }
}
