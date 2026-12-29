//! Rename-storm coalescing.
//!
//! Editors save by writing a temp file and renaming it over the original; build tools and VCS
//! checkouts create, rename, and delete thousands of paths in milliseconds. [`ChangeCoalescer`]
//! absorbs raw `notify` events and, on [`ChangeCoalescer::drain`], reports the *net* result by
//! consulting the filesystem: a path that exists is `changed`, a path that vanished is `removed`,
//! a path created and gone again inside one batch (an atomic-save temp file) is dropped, and a
//! rename chain `a -> b -> c` collapses to a single `a -> c`.

use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind};

/// A rename whose source existed before the batch and whose destination exists now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// One raw backend record absorbed into a batch, kept for a journaling consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChange {
    pub path: PathBuf,
    /// The backend's own event kind, when the caller supplied one (`push` always does).
    pub kind: Option<EventKind>,
    /// The backend's monotonic position for this record (the FSEvents event id), when the caller
    /// supplied one. Persist the highest to resume a journal.
    pub source_clock: Option<u64>,
}

/// Cumulative figures of one coalescer since it was created. Read with
/// [`ChangeCoalescer::totals`]; batches carry the same figures for one drain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoalesceTotals {
    /// Raw path records absorbed.
    pub raw_events: u64,
    /// Raw records that produced no record of their own: absorbed into an earlier record of the
    /// same path inside one batch (`raw_events` minus distinct paths per batch).
    pub coalesced: u64,
    /// Overflow / dropped-event / rescan signals absorbed.
    pub overflows: u64,
    /// Raw records the journal had no room for (see [`ChangeCoalescer::journal`]).
    pub raw_dropped: u64,
    /// Highest `source_clock` seen.
    pub source_clock: Option<u64>,
}

/// Net effect of one burst. Every list is sorted and duplicate-free.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeBatch {
    /// Paths that exist now and were created or modified (includes rename destinations).
    pub changed: Vec<PathBuf>,
    /// Paths that existed before the batch and are gone now.
    pub removed: Vec<PathBuf>,
    /// Collapsed rename pairs (only reported when the backend pairs the two halves).
    pub renamed: Vec<Rename>,
    /// Raw records in arrival order, for a journaling consumer. Empty unless
    /// [`ChangeCoalescer::journal`] enabled it; bounded by its capacity.
    pub raw: Vec<RawChange>,
    /// Raw path records absorbed in this batch.
    pub raw_events: u64,
    /// Raw records of this batch that merged into another record of the same path.
    pub coalesced: u64,
    /// Overflow / dropped-event / rescan signals in this batch. When non-zero the net lists are
    /// not complete: reconcile a snapshot before trusting them.
    pub overflows: u64,
    /// Raw records of this batch the journal had no room for.
    pub raw_dropped: u64,
    /// Highest backend `source_clock` among this batch's raw records.
    pub source_clock: Option<u64>,
}

impl ChangeBatch {
    /// True when no path changed, was removed or was renamed. Ignores the counters: check
    /// [`ChangeBatch::has_gap`] as well when overflow matters.
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.removed.is_empty() && self.renamed.is_empty()
    }

    /// True when the batch absorbed an overflow signal, so a snapshot reconcile is owed.
    pub fn has_gap(&self) -> bool {
        self.overflows > 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum First {
    Created,
    /// First seen only as the destination of a rename in this batch. Once the caller has said what
    /// existed (`seed_existing`), it is transient unless known beforehand, so `A -> B -> C` emits no
    /// removal for a transient `B`. Without that it is a removal: an extra one is harmless, a
    /// missed one is not.
    RenameTarget,
    Other,
}

struct Touch {
    first: First,
}

/// Index into `ChangeCoalescer::renames` for pending chains sharing the same current `to` path.
/// The common single-chain case avoids allocating a collection; collisions keep a sorted set so
/// chain extension always picks the earliest pending rename (identical to a linear scan).
enum RenameTarget {
    One(usize),
    Many(BTreeSet<usize>),
}

#[derive(Default)]
pub struct ChangeCoalescer {
    touched: BTreeMap<PathBuf, Touch>,
    renames: Vec<(PathBuf, PathBuf)>,
    rename_by_to: HashMap<PathBuf, RenameTarget>,
    /// Paths an earlier drain reported as existing (or seeded from an initial snapshot). FSEvents
    /// re-reports an item's accumulated `ItemCreated` flag with its `ItemRemoved`, so a file
    /// created in an earlier batch can look created-and-deleted inside one window; a path in this
    /// set is still a removal (#1348), as is a pre-existing path overwritten in a rename chain.
    reported: BTreeSet<PathBuf>,
    /// The caller said which paths existed before the first batch.
    seeded: bool,
    /// Most raw records a batch keeps for a journaling consumer; 0 keeps none.
    journal_cap: usize,
    raw: Vec<RawChange>,
    batch_raw_events: u64,
    batch_raw_dropped: u64,
    batch_overflows: u64,
    batch_clock: Option<u64>,
    totals: CoalesceTotals,
}

impl ChangeCoalescer {
    /// Keep up to `capacity` raw records per batch in [`ChangeBatch::raw`] (arrival order, with
    /// the backend kind and `source_clock` the caller supplied). Records beyond it are counted in
    /// `raw_dropped`, never queued: memory stays bounded. Off by default (capacity 0), so a
    /// consumer that does not journal pays only for the counters.
    pub fn journal(mut self, capacity: usize) -> Self {
        self.journal_cap = capacity;
        self
    }

    /// Cumulative raw, coalesced, overflow and dropped counts, plus the highest `source_clock`,
    /// since this coalescer was created. Includes the batch still pending.
    pub fn totals(&self) -> CoalesceTotals {
        let mut totals = self.totals;
        totals.raw_events += self.batch_raw_events;
        totals.overflows += self.batch_overflows;
        totals.raw_dropped += self.batch_raw_dropped;
        totals.coalesced += self
            .batch_raw_events
            .saturating_sub(self.touched.len() as u64);
        totals.source_clock = max_clock(totals.source_clock, self.batch_clock);
        totals
    }

    fn note_clock(&mut self, clock: Option<u64>) {
        self.batch_clock = max_clock(self.batch_clock, clock);
    }

    fn note(&mut self, path: &Path, kind: Option<EventKind>, clock: Option<u64>) {
        self.batch_raw_events += 1;
        self.note_clock(clock);
        if self.journal_cap > 0 {
            if self.raw.len() < self.journal_cap {
                self.raw.push(RawChange {
                    path: path.to_path_buf(),
                    kind,
                    source_clock: clock,
                });
            } else {
                self.batch_raw_dropped += 1;
            }
        }
    }

    fn touch(&mut self, path: &Path, first: First, kind: Option<EventKind>, clock: Option<u64>) {
        self.note(path, kind, clock);
        self.touched
            .entry(path.to_path_buf())
            .or_insert(Touch { first });
    }

    /// Absorb a typed event without constructing backend events. Gaps return an
    /// error: the caller must reconcile its snapshot before trusting this batch.
    /// No pending changes are cleared when an error is returned.
    pub fn push_watch_event(&mut self, event: &crate::WatchEvent) -> Result<(), crate::WatchError> {
        self.push_watch_record(event, None, None)
    }

    /// As [`ChangeCoalescer::push_watch_event`], also recording the backend `raw_kind` and
    /// `source_clock` of the record for the batch's journal (issue #544). An overflow is counted
    /// in `overflows` before the error is returned.
    pub fn push_watch_record(
        &mut self,
        event: &crate::WatchEvent,
        raw_kind: Option<EventKind>,
        source_clock: Option<u64>,
    ) -> Result<(), crate::WatchError> {
        use crate::WatchEvent;
        match event {
            WatchEvent::Create(path) => self.touch(path, First::Created, raw_kind, source_clock),
            WatchEvent::Modify(path) | WatchEvent::Delete(path) => {
                self.touch(path, First::Other, raw_kind, source_clock)
            }
            WatchEvent::Rename { from, to } => {
                self.touch(from, First::Other, raw_kind, source_clock);
                self.touch(to, First::RenameTarget, raw_kind, source_clock);
                self.push_rename(from.clone(), to.clone());
            }
            WatchEvent::Error(error) => {
                self.note_clock(source_clock);
                return Err(error.clone());
            }
            WatchEvent::Overflow => {
                self.batch_overflows += 1;
                self.note_clock(source_clock);
                return Err(crate::WatchError::Overflow);
            }
        }
        Ok(())
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Record paths known to exist before the next batch (for example from an initial directory
    /// snapshot), so an overwritten pre-existing rename destination is still reported as removed
    /// while a transient rename destination is not.
    pub fn seed_existing(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.reported.extend(paths);
        self.seeded = true;
    }

    pub fn is_empty(&self) -> bool {
        self.touched.is_empty() && self.renames.is_empty()
    }

    /// Absorb one raw event. Access and "other" events are ignored (a rescan flag is counted as
    /// an overflow).
    pub fn push(&mut self, event: &Event) {
        self.push_with_clock(event, None);
    }

    /// As [`ChangeCoalescer::push`], recording the backend's `source_clock` for the event
    /// (issue #544). The raw kind is `event.kind`.
    pub fn push_with_clock(&mut self, event: &Event, source_clock: Option<u64>) {
        if event.need_rescan() {
            self.batch_overflows += 1;
            self.note_clock(source_clock);
        }
        let created = matches!(event.kind, EventKind::Create(_));
        let relevant = matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
        );
        if !relevant {
            return;
        }
        if let EventKind::Modify(ModifyKind::Name(RenameMode::Both)) = event.kind {
            if let [from, to] = event.paths.as_slice() {
                self.touch(from, First::Other, Some(event.kind), source_clock);
                self.touch(to, First::RenameTarget, Some(event.kind), source_clock);
                self.push_rename(from.clone(), to.clone());
                return;
            }
        }
        let first = if created {
            First::Created
        } else if matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Name(RenameMode::To))
        ) {
            First::RenameTarget
        } else {
            First::Other
        };
        for path in &event.paths {
            self.touch(path, first, Some(event.kind), source_clock);
        }
    }

    fn index_rename_to(&mut self, to: PathBuf, idx: usize) {
        match self.rename_by_to.entry(to) {
            Entry::Vacant(slot) => {
                slot.insert(RenameTarget::One(idx));
            }
            Entry::Occupied(mut slot) => match slot.get_mut() {
                RenameTarget::One(existing) => {
                    let first = *existing;
                    let mut set = BTreeSet::new();
                    set.insert(first);
                    set.insert(idx);
                    *slot.get_mut() = RenameTarget::Many(set);
                }
                RenameTarget::Many(set) => {
                    set.insert(idx);
                }
            },
        }
    }

    fn pop_rename_to(&mut self, from: &Path) -> Option<usize> {
        let target = self.rename_by_to.get_mut(from)?;
        match target {
            RenameTarget::One(idx) => {
                let idx = *idx;
                self.rename_by_to.remove(from);
                Some(idx)
            }
            RenameTarget::Many(set) => {
                let idx = set.pop_first()?;
                if set.is_empty() {
                    self.rename_by_to.remove(from);
                }
                Some(idx)
            }
        }
    }

    fn push_rename(&mut self, from: PathBuf, to: PathBuf) {
        // Collapse chains in O(1): a->b then b->c becomes a->c.
        if let Some(idx) = self.pop_rename_to(&from) {
            self.renames[idx].1 = to.clone();
            self.index_rename_to(to, idx);
        } else {
            let idx = self.renames.len();
            self.renames.push((from, to.clone()));
            self.index_rename_to(to, idx);
        }
    }

    /// Resolve everything absorbed so far against the filesystem and reset.
    pub fn drain(&mut self) -> ChangeBatch {
        let touched = std::mem::take(&mut self.touched);
        let renames = std::mem::take(&mut self.renames);
        self.rename_by_to.clear();
        let mut batch = ChangeBatch {
            raw: std::mem::take(&mut self.raw),
            raw_events: std::mem::take(&mut self.batch_raw_events),
            coalesced: 0,
            overflows: std::mem::take(&mut self.batch_overflows),
            raw_dropped: std::mem::take(&mut self.batch_raw_dropped),
            source_clock: self.batch_clock.take(),
            ..ChangeBatch::default()
        };
        batch.coalesced = batch.raw_events.saturating_sub(touched.len() as u64);
        self.totals.raw_events += batch.raw_events;
        self.totals.coalesced += batch.coalesced;
        self.totals.overflows += batch.overflows;
        self.totals.raw_dropped += batch.raw_dropped;
        self.totals.source_clock = max_clock(self.totals.source_clock, batch.source_clock);
        let ephemeral = |path: &Path, touched: &BTreeMap<PathBuf, Touch>| {
            touched.get(path).is_some_and(|t| t.first == First::Created)
        };
        for (path, touch) in &touched {
            if exists(path) {
                batch.changed.push(path.clone());
                self.reported.insert(path.clone());
            } else if touch.first == First::Other
                || (touch.first == First::RenameTarget && !self.seeded)
                || self.reported.remove(path)
            {
                self.reported.remove(path);
                batch.removed.push(path.clone());
            }
        }
        for (from, to) in renames {
            if from == to || ephemeral(&from, &touched) || !exists(&to) || exists(&from) {
                continue;
            }
            self.reported.remove(&from);
            self.reported.insert(to.clone());
            batch.renamed.push(Rename { from, to });
        }
        batch
            .renamed
            .sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
        batch.renamed.dedup();
        batch
    }
}

fn max_clock(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{WatchError, WatchEvent};

    #[test]
    fn typed_adapter_feeds_all_kinds_and_collapses_rename_chain() {
        let mut coalescer = ChangeCoalescer::new();
        for event in [
            WatchEvent::Create("new".into()),
            WatchEvent::Modify("new".into()),
            WatchEvent::Modify("changed".into()),
            WatchEvent::Delete("gone".into()),
            WatchEvent::Rename {
                from: "a".into(),
                to: "b".into(),
            },
            WatchEvent::Rename {
                from: "b".into(),
                to: "c".into(),
            },
        ] {
            coalescer.push_watch_event(&event).unwrap();
        }
        assert_eq!(coalescer.touched.len(), 6);
        assert!(coalescer.touched[Path::new("new")].first == First::Created);
        for path in ["changed", "gone", "a"] {
            assert!(coalescer.touched[Path::new(path)].first == First::Other);
        }
        for path in ["b", "c"] {
            assert!(coalescer.touched[Path::new(path)].first == First::RenameTarget);
        }
        assert_eq!(
            coalescer.renames,
            vec![(PathBuf::from("a"), PathBuf::from("c"))]
        );
    }

    #[test]
    fn typed_adapter_returns_gaps_without_losing_pending_changes() {
        let mut coalescer = ChangeCoalescer::new();
        coalescer
            .push_watch_event(&WatchEvent::Create("pending".into()))
            .unwrap();
        let error = WatchError::Backend {
            message: "unavailable".into(),
            paths: vec!["root".into()],
        };
        assert_eq!(
            coalescer.push_watch_event(&WatchEvent::Error(error.clone())),
            Err(error)
        );
        assert_eq!(
            coalescer.push_watch_event(&WatchEvent::Overflow),
            Err(WatchError::Overflow)
        );
        assert_eq!(coalescer.touched.len(), 1);
        assert!(coalescer.touched.contains_key(Path::new("pending")));
    }

    #[test]
    fn typed_adapter_drain_reports_net_state_without_backend_events() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let from = root.join("from");
        let to = root.join("to");
        let new = root.join("new");
        let temporary = root.join("temporary");
        std::fs::write(&to, "renamed payload").unwrap();
        std::fs::write(&new, "new payload").unwrap();
        let mut coalescer = ChangeCoalescer::new();
        for event in [
            WatchEvent::Rename {
                from: from.clone(),
                to: to.clone(),
            },
            WatchEvent::Create(new.clone()),
            WatchEvent::Create(temporary.clone()),
            WatchEvent::Delete(temporary),
        ] {
            coalescer.push_watch_event(&event).unwrap();
        }
        let batch = coalescer.drain();
        assert_eq!(batch.changed, vec![new, to.clone()]);
        assert_eq!(batch.removed, vec![from.clone()]);
        assert_eq!(batch.renamed, vec![Rename { from, to }]);
        assert!(coalescer.is_empty());
    }

    #[test]
    fn a_file_reported_earlier_is_removed_even_when_its_create_flag_is_replayed() {
        // FSEvents replays ItemCreated with ItemRemoved: notify emits Create then Remove for a
        // file that already existed in an earlier batch (#1348).
        let dir = std::env::temp_dir().join(format!("rk-coalesce-1348-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("b.txt");
        std::fs::write(&file, "two").unwrap();
        let mut coalescer = ChangeCoalescer::new();
        coalescer
            .push_watch_event(&WatchEvent::Create(file.clone()))
            .unwrap();
        assert_eq!(coalescer.drain().changed, vec![file.clone()]);
        std::fs::remove_file(&file).unwrap();
        coalescer
            .push_watch_event(&WatchEvent::Create(file.clone()))
            .unwrap();
        coalescer
            .push_watch_event(&WatchEvent::Delete(file.clone()))
            .unwrap();
        let batch = coalescer.drain();
        assert_eq!(batch.removed, vec![file.clone()]);
        assert!(batch.changed.is_empty());
        // A file created and deleted inside one window, never reported, stays invisible.
        let ghost = dir.join("ghost.txt");
        coalescer
            .push_watch_event(&WatchEvent::Create(ghost.clone()))
            .unwrap();
        coalescer
            .push_watch_event(&WatchEvent::Delete(ghost))
            .unwrap();
        assert!(coalescer.drain().is_empty());
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn rename_chain_omits_transient_middle_removal_and_keeps_overwritten_middle_removal() {
        // Case 1: transient `b` never existed beforehand (`a -> b -> c`).
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        let c = root.join("c.txt");
        std::fs::write(&a, "payload").unwrap();

        let mut coalescer = ChangeCoalescer::new();
        coalescer.seed_existing([a.clone()]);
        std::fs::rename(&a, &b).unwrap();
        std::fs::rename(&b, &c).unwrap();
        coalescer
            .push_watch_event(&WatchEvent::Rename {
                from: a.clone(),
                to: b.clone(),
            })
            .unwrap();
        coalescer
            .push_watch_event(&WatchEvent::Rename {
                from: b.clone(),
                to: c.clone(),
            })
            .unwrap();
        let batch = coalescer.drain();
        assert_eq!(batch.changed, vec![c.clone()]);
        assert_eq!(
            batch.removed,
            vec![a.clone()],
            "transient middle path b must not be emitted as removed"
        );
        assert_eq!(
            batch.renamed,
            vec![Rename {
                from: a.clone(),
                to: c.clone()
            }]
        );

        // Same transient chain through raw `notify::Event` (`RenameMode::Both`).
        let dir_raw = tempfile::tempdir().unwrap();
        let root_raw = dir_raw.path().canonicalize().unwrap();
        let ra = root_raw.join("a.txt");
        let rb = root_raw.join("b.txt");
        let rc = root_raw.join("c.txt");
        std::fs::write(&ra, "payload").unwrap();
        std::fs::rename(&ra, &rb).unwrap();
        std::fs::rename(&rb, &rc).unwrap();
        let mut raw_coalescer = ChangeCoalescer::new();
        raw_coalescer.push(
            &Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(ra.clone())
                .add_path(rb.clone()),
        );
        raw_coalescer.push(
            &Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(rb.clone())
                .add_path(rc.clone()),
        );
        let raw_batch = raw_coalescer.drain();
        assert_eq!(raw_batch.changed, vec![rc.clone()]);
        assert_eq!(
            raw_batch.removed,
            vec![ra.clone(), rb],
            "nobody said whether b existed, so its removal is reported"
        );
        assert_eq!(raw_batch.renamed, vec![Rename { from: ra, to: rc }]);

        // Case 2: `b` pre-existed and was overwritten by `a -> b`, then moved `b -> c`.
        let dir2 = tempfile::tempdir().unwrap();
        let root2 = dir2.path().canonicalize().unwrap();
        let a2 = root2.join("a.txt");
        let b2 = root2.join("b.txt");
        let c2 = root2.join("c.txt");
        std::fs::write(&a2, "from-a").unwrap();
        std::fs::write(&b2, "preexisting-b").unwrap();

        let mut coalescer2 = ChangeCoalescer::new();
        coalescer2.seed_existing([a2.clone(), b2.clone()]);
        std::fs::rename(&a2, &b2).unwrap();
        std::fs::rename(&b2, &c2).unwrap();
        coalescer2
            .push_watch_event(&WatchEvent::Rename {
                from: a2.clone(),
                to: b2.clone(),
            })
            .unwrap();
        coalescer2
            .push_watch_event(&WatchEvent::Rename {
                from: b2.clone(),
                to: c2.clone(),
            })
            .unwrap();
        let batch2 = coalescer2.drain();
        assert_eq!(batch2.changed, vec![c2.clone()]);
        assert_eq!(
            batch2.removed,
            vec![a2.clone(), b2],
            "pre-existing overwritten path b must still be emitted as removed"
        );
        assert_eq!(batch2.renamed, vec![Rename { from: a2, to: c2 }]);
    }

    #[test]
    fn indexed_rename_coalescing_handles_bulk_pairs_long_chains_and_collisions() {
        // 1. Bulk independent pairs preserve exact deterministic order.
        let mut bulk = ChangeCoalescer::new();
        let count = 5_000usize;
        for i in 0..count {
            bulk.push_watch_event(&WatchEvent::Rename {
                from: PathBuf::from(format!("src_{i:05}")),
                to: PathBuf::from(format!("dst_{i:05}")),
            })
            .unwrap();
        }
        assert_eq!(bulk.renames.len(), count);
        assert_eq!(bulk.rename_by_to.len(), count);
        assert_eq!(
            bulk.renames[0],
            (PathBuf::from("src_00000"), PathBuf::from("dst_00000"))
        );
        assert_eq!(
            bulk.renames[count - 1],
            (PathBuf::from("src_04999"), PathBuf::from("dst_04999"))
        );

        // 2. Long chain collapses to a single entry and keeps index size 1.
        let mut chain = ChangeCoalescer::new();
        for i in 0..count {
            chain
                .push_watch_event(&WatchEvent::Rename {
                    from: PathBuf::from(format!("node_{i:05}")),
                    to: PathBuf::from(format!("node_{:05}", i + 1)),
                })
                .unwrap();
        }
        assert_eq!(
            chain.renames,
            vec![(PathBuf::from("node_00000"), PathBuf::from("node_05000"))]
        );
        assert_eq!(chain.rename_by_to.len(), 1);
        let _ = chain.drain();
        assert!(chain.rename_by_to.is_empty());

        // 3. Collision & swap sequences match the linear-scan reference model exactly.
        let sequences: &[&[(&str, &str)]] = &[
            &[("a", "x"), ("b", "x"), ("x", "y")],
            &[("a", "x"), ("b", "y"), ("x", "y"), ("y", "z")],
            &[("a", "t"), ("b", "a"), ("t", "b")],
            &[("a", "b"), ("b", "a")],
            &[("a", "x"), ("b", "x"), ("c", "x"), ("x", "y"), ("x", "z")],
        ];
        for seq in sequences {
            let mut indexed = ChangeCoalescer::new();
            let mut reference: Vec<(PathBuf, PathBuf)> = Vec::new();
            for (from, to) in *seq {
                let f = PathBuf::from(from);
                let t = PathBuf::from(to);
                indexed
                    .push_watch_event(&WatchEvent::Rename {
                        from: f.clone(),
                        to: t.clone(),
                    })
                    .unwrap();
                if let Some(entry) = reference.iter_mut().find(|(_, existing)| *existing == f) {
                    entry.1 = t;
                } else {
                    reference.push((f, t));
                }
            }
            assert_eq!(
                indexed.renames, reference,
                "indexed rename table diverged on sequence {seq:?}"
            );
        }
    }
}
