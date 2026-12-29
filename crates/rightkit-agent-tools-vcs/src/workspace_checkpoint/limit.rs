//! How many checkpoints a workspace keeps. Every turn of a session makes one and its ref keeps it
//! from `git gc`, so the oldest go once there are too many or they hold too much.

use super::store::{CheckpointRecord, CheckpointStore};
use git2::{ObjectType, Oid, Repository};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Checkpoints kept per workspace, besides those that are never removed.
const MAX_COUNT: usize = 200;
/// Bytes these checkpoints may keep in the repository, before git compresses them.
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How long the way back of a session or of a restore is safe from the limit.
const RECENT_SECONDS: u64 = 7 * 24 * 60 * 60;

pub(super) const BEFORE_RESTORE: &str = "before-restore:";

pub(super) fn ref_name(slug: &str, id: &str) -> String {
    format!("refs/{slug}/checkpoints/{id}")
}

/// Remove the oldest checkpoints beyond the limit. `made` is the one just created. A failure is
/// logged: the checkpoint itself was made. Git frees the space at its next `gc`.
pub(super) fn enforce(repo: &Repository, store: &CheckpointStore, slug: &str, made: &str) {
    let records = match store.list() {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(%error, "checkpoint limit not applied");
            return;
        }
    };
    let trees = Trees::new(repo, &records);
    let now = super::current_unix_time();
    for id in beyond_limit(&records, made, now, MAX_COUNT, MAX_BYTES, &trees) {
        // The record goes last: while it is there a later run finds the ref again.
        let removed = match repo.find_reference(&ref_name(slug, &id)) {
            Ok(mut reference) => reference.delete().map_err(|error| error.to_string()),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = removed.and_then(|()| store.remove(&id)) {
            tracing::warn!(%error, checkpoint = %id, "old checkpoint not removed");
            return;
        }
    }
}

/// What the limit asks about the content of checkpoints.
trait Contents {
    /// Whether `old` has a file path that none of the `newer` checkpoints has.
    fn has_file_of_its_own(&self, old: &CheckpointRecord, newer: &[&CheckpointRecord]) -> bool;
    /// The bytes only `counted` keep: neither `HEAD` nor one of `kept` holds them.
    fn bytes_only_in(&self, counted: &[&CheckpointRecord], kept: &[&CheckpointRecord]) -> u64;
}

/// What to remove from `records` (oldest first) so that at most `max_count` stay and they alone
/// keep at most `max_bytes`: first the automatic ones, then those made by hand, each oldest first.
/// Never removed, and not counted: the one just made, the newest one of each session and every way
/// back from a restore of the last seven days, one with a file no newer checkpoint has, and the
/// newest of a session that still has older ones, or its latest state would silently be an older
/// one. None is removed that need not be: a file that a checkpoint left behind still holds costs
/// no history.
fn beyond_limit(
    records: &[CheckpointRecord],
    made: &str,
    now: u64,
    max_count: usize,
    max_bytes: u64,
    contents: &impl Contents,
) -> Vec<String> {
    let mut sessions = HashSet::new();
    let mut kept = HashSet::new();
    for (position, record) in records.iter().enumerate().rev() {
        let label = record.label.as_deref().unwrap_or_default();
        let newest_of_session = session_of(record).is_some_and(|session| sessions.insert(session));
        let recent = now.saturating_sub(record.created_at_unix) < RECENT_SECONDS;
        if record.id == made || (recent && (newest_of_session || label.starts_with(BEFORE_RESTORE)))
        {
            kept.insert(position);
        }
    }
    let by_hand = |record: &CheckpointRecord| {
        let label = record.label.as_deref().unwrap_or_default();
        session_of(record).is_none() && !label.starts_with(BEFORE_RESTORE)
    };
    let mut candidates: Vec<usize> = (0..records.len()).collect();
    candidates.sort_by_key(|&position| by_hand(&records[position]));

    let mut removed = Vec::new();
    let mut gone = HashSet::new();
    for position in candidates {
        // The bytes are read from git, so only once the count is in order.
        if records.len() - gone.len() - kept.len() <= max_count
            && usage(records, &gone, &kept, contents).bytes <= max_bytes
        {
            break;
        }
        if kept.contains(&position) {
            continue;
        }
        let newer: Vec<&CheckpointRecord> = (position + 1..records.len())
            .filter(|other| !gone.contains(other))
            .map(|other| &records[other])
            .collect();
        if is_last_of_a_session_with_others(records, &gone, position)
            || contents.has_file_of_its_own(&records[position], &newer)
        {
            kept.insert(position);
        } else {
            gone.insert(position);
            removed.push(position);
        }
    }
    if removed.is_empty() {
        return Vec::new();
    }

    // Some went for nothing: what they held stays with another one, or a later one was enough.
    let mut holding = usage(records, &gone, &kept, contents);
    for &position in removed.iter().rev() {
        if would_be_latest_of_its_session(records, &gone, position) {
            continue;
        }
        gone.remove(&position);
        let with_it = usage(records, &gone, &kept, contents);
        if with_it.count <= max_count && with_it.bytes <= max_bytes.max(holding.bytes) {
            holding = with_it;
        } else {
            gone.insert(position);
        }
    }
    removed.retain(|position| gone.contains(position));
    removed
        .into_iter()
        .map(|position| records[position].id.clone())
        .collect()
}

struct Usage {
    count: usize,
    bytes: u64,
}

fn usage(
    records: &[CheckpointRecord],
    gone: &HashSet<usize>,
    kept: &HashSet<usize>,
    contents: &impl Contents,
) -> Usage {
    let (mut counted, mut free) = (Vec::new(), Vec::new());
    for (position, record) in records.iter().enumerate() {
        if kept.contains(&position) {
            free.push(record);
        } else if !gone.contains(&position) {
            counted.push(record);
        }
    }
    Usage {
        count: counted.len(),
        bytes: contents.bytes_only_in(&counted, &free),
    }
}

/// Whether one of `positions` that is not gone belongs to the session of `position`.
fn session_has_one_in(
    records: &[CheckpointRecord],
    gone: &HashSet<usize>,
    position: usize,
    mut positions: std::ops::Range<usize>,
) -> bool {
    let own = session_of(&records[position]);
    own.is_some()
        && positions.any(|other| !gone.contains(&other) && session_of(&records[other]) == own)
}

fn is_last_of_a_session_with_others(
    records: &[CheckpointRecord],
    gone: &HashSet<usize>,
    position: usize,
) -> bool {
    session_has_one_in(records, gone, position, 0..position)
        && !session_has_one_in(records, gone, position, position + 1..records.len())
}

/// Whether it had newer ones in its session and all of them are gone.
fn would_be_latest_of_its_session(
    records: &[CheckpointRecord],
    gone: &HashSet<usize>,
    position: usize,
) -> bool {
    let newer = position + 1..records.len();
    session_has_one_in(records, &HashSet::new(), position, newer.clone())
        && !session_has_one_in(records, gone, position, newer)
}

/// The session of a per-turn label (`turn:<session>:<number>`).
fn session_of(record: &CheckpointRecord) -> Option<&str> {
    let label = record.label.as_deref()?;
    let (session, turn) = label.strip_prefix("turn:")?.rsplit_once(':')?;
    turn.parse::<u64>().ok().map(|_| session)
}

type Dir = HashMap<Vec<u8>, (ObjectType, Oid)>;

/// The trees of the checkpoints, each directory and file size read from git once.
struct Trees<'repo> {
    repo: &'repo Repository,
    head: Option<Oid>,
    roots: HashMap<String, Oid>,
    dirs: RefCell<HashMap<Oid, Option<Rc<Dir>>>>,
    sizes: RefCell<HashMap<Oid, u64>>,
}

impl<'repo> Trees<'repo> {
    fn new(repo: &'repo Repository, records: &[CheckpointRecord]) -> Self {
        let root = |record: &CheckpointRecord| -> Result<Oid, git2::Error> {
            let commit = repo.find_commit(Oid::from_str(&record.commit_oid)?)?;
            Ok(commit.tree_id())
        };
        let head = repo.head().and_then(|head| head.peel_to_tree());
        Self {
            repo,
            head: head.ok().map(|tree| tree.id()),
            roots: records
                .iter()
                .filter_map(|record| Some((record.id.clone(), root(record).ok()?)))
                .collect(),
            dirs: RefCell::default(),
            sizes: RefCell::default(),
        }
    }

    fn dir(&self, tree: Oid) -> Option<Rc<Dir>> {
        if let Some(known) = self.dirs.borrow().get(&tree) {
            return known.clone();
        }
        let read = self.repo.find_tree(tree).ok().map(|tree| {
            let entries = tree.iter().filter_map(|entry| {
                Some((entry.name_bytes().to_vec(), (entry.kind()?, entry.id())))
            });
            Rc::new(entries.collect::<Dir>())
        });
        self.dirs.borrow_mut().insert(tree, read.clone());
        read
    }

    fn size(&self, blob: Oid) -> u64 {
        *self.sizes.borrow_mut().entry(blob).or_insert_with(|| {
            let header = self.repo.odb().and_then(|odb| odb.read_header(blob));
            header.map_or(0, |(size, _)| size as u64)
        })
    }

    /// The bytes of the files in `tree` that are not in `seen` and not at the same path in `head`.
    fn unseen_bytes(&self, tree: Oid, head: Option<Oid>, seen: &mut HashSet<Oid>) -> u64 {
        if head == Some(tree) || !seen.insert(tree) {
            return 0;
        }
        let Some(dir) = self.dir(tree) else {
            return 0;
        };
        let head = head.and_then(|head| self.dir(head));
        let mut bytes = 0;
        for (name, &(kind, id)) in dir.iter() {
            let there = head.as_ref().and_then(|head| head.get(name).copied());
            if there == Some((kind, id)) {
                continue;
            }
            bytes += match kind {
                ObjectType::Tree => {
                    let below = there.filter(|(kind, _)| *kind == ObjectType::Tree);
                    self.unseen_bytes(id, below.map(|(_, id)| id), seen)
                }
                ObjectType::Blob if seen.insert(id) => self.size(id),
                _ => 0,
            };
        }
        bytes
    }

    /// Whether `old` has a file path none of `newer` has; `None` when it cannot be read.
    fn has_path_of_its_own(&self, old: Oid, newer: &[Oid]) -> Option<bool> {
        if newer.contains(&old) {
            return Some(false);
        }
        let newer: Vec<Rc<Dir>> = newer.iter().filter_map(|&tree| self.dir(tree)).collect();
        for (name, &(kind, id)) in self.dir(old)?.iter() {
            let mut others = newer
                .iter()
                .filter_map(|dir| dir.get(name))
                .filter(|(other, _)| *other == kind)
                .map(|&(_, id)| id);
            let own = match kind {
                ObjectType::Tree => {
                    let others: HashSet<Oid> = others.collect();
                    self.has_path_of_its_own(id, &others.into_iter().collect::<Vec<_>>())?
                }
                ObjectType::Blob => others.next().is_none(),
                _ => false,
            };
            if own {
                return Some(true);
            }
        }
        Some(false)
    }
}

impl Contents for Trees<'_> {
    /// A checkpoint that cannot be read is kept; a newer one that cannot be read does not count.
    fn has_file_of_its_own(&self, old: &CheckpointRecord, newer: &[&CheckpointRecord]) -> bool {
        let newer: HashSet<Oid> = newer
            .iter()
            .filter_map(|record| self.roots.get(&record.id).copied())
            .collect();
        let newer: Vec<Oid> = newer.into_iter().collect();
        self.roots
            .get(&old.id)
            .and_then(|&old| self.has_path_of_its_own(old, &newer))
            .unwrap_or(true)
    }

    fn bytes_only_in(&self, counted: &[&CheckpointRecord], kept: &[&CheckpointRecord]) -> u64 {
        let mut seen = HashSet::new();
        let mut unseen = |records: &[&CheckpointRecord]| -> u64 {
            let roots = records
                .iter()
                .filter_map(|record| self.roots.get(&record.id));
            roots
                .map(|&root| self.unseen_bytes(root, self.head, &mut seen))
                .sum()
        };
        unseen(kept);
        unseen(counted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn record(id: &str, label: &str, day: u64) -> CheckpointRecord {
        CheckpointRecord {
            id: id.into(),
            commit_oid: id.into(),
            parent_oid: None,
            label: Some(label.into()),
            created_at_unix: day * DAY,
            sequence: 0,
        }
    }

    /// Path, version, size.
    type FileEntry = (&'static str, u32, u64);

    /// The files of each checkpoint: path, version, size. One not named holds `a.txt` in a version
    /// of its own, 10 bytes.
    struct Files(&'static [(&'static str, &'static [FileEntry])]);

    impl Files {
        fn of(&self, record: &CheckpointRecord) -> Vec<(String, String, u64)> {
            let named = self.0.iter().find(|(id, _)| *id == record.id);
            named.map_or_else(
                || vec![("a.txt".into(), record.id.clone(), 10)],
                |(_, files)| {
                    let file = |(path, version, size): &(&str, u32, u64)| {
                        (path.to_string(), format!("{path}@{version}"), *size)
                    };
                    files.iter().map(file).collect()
                },
            )
        }
    }

    impl Contents for Files {
        fn has_file_of_its_own(&self, old: &CheckpointRecord, newer: &[&CheckpointRecord]) -> bool {
            let newer: HashSet<String> = newer
                .iter()
                .flat_map(|record| self.of(record))
                .map(|(path, ..)| path)
                .collect();
            self.of(old).iter().any(|(path, ..)| !newer.contains(path))
        }

        fn bytes_only_in(&self, counted: &[&CheckpointRecord], kept: &[&CheckpointRecord]) -> u64 {
            let mut seen: HashSet<String> = kept
                .iter()
                .flat_map(|record| self.of(record))
                .map(|(_, blob, _)| blob)
                .collect();
            let files = counted.iter().flat_map(|record| self.of(record));
            files
                .filter(|(_, blob, _)| seen.insert(blob.clone()))
                .map(|(.., size)| size)
                .sum()
        }
    }

    fn removed_with(
        records: &[CheckpointRecord],
        count: usize,
        bytes: u64,
        files: Files,
    ) -> Vec<String> {
        beyond_limit(records, "new", 100 * DAY, count, bytes, &files)
    }

    fn removed(records: &[CheckpointRecord], count: usize, bytes: u64) -> Vec<String> {
        removed_with(records, count, bytes, Files(&[]))
    }

    fn four_turns() -> [CheckpointRecord; 4] {
        [
            record("a", "turn:s:1", 1),
            record("b", "turn:s:2", 2),
            record("c", "turn:s:3", 3),
            record("new", "turn:s:4", 100),
        ]
    }

    #[test]
    fn the_oldest_go_first_and_only_as_many_as_needed() {
        let records = four_turns();
        assert_eq!(removed(&records, 2, 1000), ["a"]);
        assert_eq!(removed(&records, 9, 10), ["a", "b"]);
        assert!(removed(&records, 3, 30).is_empty());
    }

    #[test]
    fn one_made_by_hand_goes_after_the_automatic_ones() {
        let records = [
            record("mine", "before the rewrite", 1),
            record("b", "turn:s:2", 2),
            record("c", "turn:s:3", 3),
            record("new", "turn:s:4", 100),
        ];
        assert_eq!(removed(&records, 1, 1000), ["b", "c"]);
        assert_eq!(removed(&records, 0, 1000), ["b", "c", "mine"]);
    }

    #[test]
    fn what_a_session_or_a_restore_may_still_need_stays() {
        let records = [
            record("ended", "turn:ended:4", 50),
            record("running", "turn:run:1", 95),
            record("back", "before-restore:x", 96),
            record("run-2", "turn:run:2", 97),
            record("new", "turn:s:1", 100),
        ];
        assert_eq!(removed(&records, 0, 0), ["ended", "running"]);
    }

    #[test]
    fn a_checkpoint_with_a_file_of_its_own_stays_and_costs_the_others_nothing() {
        let files = || Files(&[("a", &[("only.txt", 1, 1_000_000)])]);
        assert!(removed_with(&four_turns(), 9, 100, files()).is_empty());
        assert_eq!(removed_with(&four_turns(), 0, 0, files()), ["b", "c"]);
    }

    #[test]
    fn a_session_never_falls_back_to_an_older_turn() {
        let records = [
            record("only", "turn:old:1", 1),
            record("last", "turn:old:2", 2),
            record("new", "turn:s:1", 100),
        ];
        let files = Files(&[("only", &[("only.txt", 1, 10)])]);
        assert!(removed_with(&records, 0, 0, files).is_empty());
    }

    #[test]
    fn a_large_file_that_stays_costs_no_history() {
        const BIG: &[(&str, u32, u64)] = &[("big", 1, 3000)];
        let files = Files(&[("a", BIG), ("b", BIG), ("c", BIG), ("new", BIG)]);
        assert!(removed_with(&four_turns(), 9, 100, files).is_empty());
    }

    #[test]
    fn files_that_pile_up_cost_no_history() {
        let files = Files(&[
            ("a", &[("1", 1, 90)]),
            ("b", &[("1", 1, 90), ("2", 1, 90)]),
            ("c", &[("1", 1, 90), ("2", 1, 90), ("3", 1, 90)]),
            (
                "new",
                &[("1", 1, 90), ("2", 1, 90), ("3", 1, 90), ("4", 1, 90)],
            ),
        ]);
        assert!(removed_with(&four_turns(), 9, 100, files).is_empty());
    }

    #[test]
    fn an_old_version_goes_with_every_checkpoint_that_holds_it() {
        let files = Files(&[
            ("a", &[("big", 1, 3000)]),
            ("b", &[("big", 1, 3000)]),
            ("c", &[("big", 2, 10)]),
            ("new", &[("big", 3, 10)]),
        ]);
        assert_eq!(removed_with(&four_turns(), 9, 100, files), ["a", "b"]);
    }

    #[test]
    fn one_whose_removal_frees_nothing_comes_back() {
        let files = Files(&[
            ("a", &[("small", 1, 10)]),
            ("b", &[("big", 1, 3000), ("small", 1, 10)]),
            ("c", &[("big", 2, 10), ("small", 1, 10)]),
            ("new", &[("big", 3, 10), ("small", 1, 10)]),
        ]);
        assert_eq!(removed_with(&four_turns(), 9, 100, files), ["b"]);
    }

    #[test]
    fn bytes_and_paths_are_read_from_git() {
        let temp = tempfile::TempDir::new().unwrap();
        let ws = temp.path();
        let repo = super::super::turn_checkpoint_tests::init_repo_with_head(ws);
        let turn = |number| {
            super::super::snapshot_turn(ws, "s", number)
                .unwrap()
                .expect("snapshot")
        };
        turn(1);
        std::fs::create_dir(ws.join("dir")).unwrap();
        std::fs::write(ws.join("dir/b.txt"), "12345").unwrap();
        turn(2);
        turn(3);
        std::fs::write(ws.join("dir/b.txt"), "1234567").unwrap();
        turn(4);
        let records = CheckpointStore::new(ws).list().unwrap();
        let [first, second, third, fourth] = &records[..] else {
            panic!("four checkpoints: {records:?}");
        };
        let trees = Trees::new(&repo, &records);
        assert_eq!(trees.bytes_only_in(&[first], &[]), 0, "HEAD holds its file");
        assert_eq!(trees.bytes_only_in(&[second, third], &[]), 5);
        assert_eq!(trees.bytes_only_in(&[second], &[third]), 0);
        assert_eq!(trees.bytes_only_in(&[second], &[fourth]), 5);
        assert!(trees.has_file_of_its_own(second, &[first]));
        assert!(!trees.has_file_of_its_own(second, &[fourth]));
    }
}
