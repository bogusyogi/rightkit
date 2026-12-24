//! How many checkpoints a workspace keeps. Every turn of a session makes one and its ref keeps it
//! from `git gc`, so the oldest go once there are too many or they hold too much.

use super::store::{CheckpointRecord, CheckpointStore};
use git2::{ObjectType, Oid, Repository, Tree};
use std::collections::HashSet;

/// Checkpoints kept per workspace, besides those that are never removed.
const MAX_COUNT: usize = 200;
/// Bytes these checkpoints may add to the repository, before git compresses them.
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
    let trees = Trees { repo };
    let outcome = beyond_limit(
        records,
        made,
        super::current_unix_time(),
        MAX_COUNT,
        MAX_BYTES,
        &trees,
    );
    for record in &outcome.kept_for_a_file {
        if let Err(error) = store.append(record) {
            tracing::warn!(%error, checkpoint = %record.id, "checkpoint not marked as kept");
        }
    }
    for Removal { id, heir } in outcome.removals {
        // The record goes last: while it is there a later run finds the ref again.
        let removed = match repo.find_reference(&ref_name(slug, &id)) {
            Ok(mut reference) => reference.delete().map_err(|error| error.to_string()),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
        let done = removed
            .and_then(|()| heir.map_or(Ok(()), |heir| store.append(&heir)))
            .and_then(|()| store.remove(&id));
        if let Err(error) = done {
            tracing::warn!(%error, checkpoint = %id, "old checkpoint not removed");
            return;
        }
    }
}

/// What the limit asks about the content of checkpoints.
trait Contents {
    /// Whether `old` has a file path that none of the `newer` checkpoints has.
    fn has_file_of_its_own(&self, old: &CheckpointRecord, newer: &[CheckpointRecord]) -> bool;
    /// How many bytes of `old` the `next` checkpoint does not hold.
    fn bytes_only_in(&self, old: &CheckpointRecord, next: &CheckpointRecord) -> u64;
}

#[derive(Default)]
struct Outcome {
    removals: Vec<Removal>,
    /// Found to have a file no newer checkpoint has, and marked so: it is not asked again.
    kept_for_a_file: Vec<CheckpointRecord>,
}

struct Removal {
    id: String,
    /// The next checkpoint, when it holds files that were counted for the removed one: they count
    /// for it from now on.
    heir: Option<CheckpointRecord>,
}

/// What to remove from `records` (oldest first) so that at most `max_count` stay and they add at
/// most `max_bytes`: first the automatic ones, then those made by hand, each oldest first. Never
/// removed, and not counted: the one just made, the newest one of each session and every way back
/// from a restore of the last seven days, one with a file no newer checkpoint has, and the newest
/// of a session that still has older ones, or its latest state would silently be an older one.
fn beyond_limit(
    mut records: Vec<CheckpointRecord>,
    made: &str,
    now: u64,
    max_count: usize,
    max_bytes: u64,
    contents: &impl Contents,
) -> Outcome {
    let mut sessions = HashSet::new();
    let mut kept = HashSet::new();
    for record in records.iter().rev() {
        let label = record.label.as_deref().unwrap_or_default();
        let newest_of_session =
            session_of(label).is_some_and(|session| sessions.insert(session.to_owned()));
        let recent = now.saturating_sub(record.created_at_unix) < RECENT_SECONDS;
        if record.id == made
            || record.kept_for_a_file
            || (recent && (newest_of_session || label.starts_with(BEFORE_RESTORE)))
        {
            kept.insert(record.id.clone());
        }
    }
    let by_hand = |record: &CheckpointRecord| {
        let label = record.label.as_deref().unwrap_or_default();
        session_of(label).is_none() && !label.starts_with(BEFORE_RESTORE)
    };
    let mut candidates: Vec<(bool, String)> = records
        .iter()
        .map(|record| (by_hand(record), record.id.clone()))
        .collect();
    candidates.sort_by_key(|(by_hand, _)| *by_hand);
    let mut outcome = Outcome::default();
    for (_, id) in candidates {
        let counted = || records.iter().filter(|record| !kept.contains(&record.id));
        if counted().count() <= max_count
            && counted().map(|record| record.added_bytes).sum::<u64>() <= max_bytes
        {
            break;
        }
        let Some(position) = records.iter().position(|record| record.id == id) else {
            continue;
        };
        if kept.contains(&id) {
            continue;
        }
        if is_last_of_a_session_with_others(&records, position) {
            kept.insert(id);
            continue;
        }
        if contents.has_file_of_its_own(&records[position], &records[position + 1..]) {
            records[position].kept_for_a_file = true;
            outcome.kept_for_a_file.push(records[position].clone());
            kept.insert(id);
            continue;
        }
        let old = records.remove(position);
        let heir = records.get_mut(position).and_then(|next| {
            let passed_on = old
                .added_bytes
                .saturating_sub(contents.bytes_only_in(&old, next));
            next.added_bytes += passed_on;
            (passed_on > 0).then(|| next.clone())
        });
        outcome.removals.push(Removal { id, heir });
    }
    outcome
}

fn is_last_of_a_session_with_others(records: &[CheckpointRecord], position: usize) -> bool {
    let session = |record: &CheckpointRecord| {
        session_of(record.label.as_deref().unwrap_or_default()).map(str::to_owned)
    };
    let own = session(&records[position]);
    own.is_some()
        && records[..position]
            .iter()
            .any(|record| session(record) == own)
        && !records[position + 1..]
            .iter()
            .any(|record| session(record) == own)
}

/// The session of a per-turn label (`turn:<session>:<number>`).
fn session_of(label: &str) -> Option<&str> {
    let (session, turn) = label.strip_prefix("turn:")?.rsplit_once(':')?;
    turn.parse::<u64>().ok().map(|_| session)
}

struct Trees<'repo> {
    repo: &'repo Repository,
}

impl<'repo> Trees<'repo> {
    fn of(&self, record: &CheckpointRecord) -> Result<Tree<'repo>, git2::Error> {
        self.repo
            .find_commit(Oid::from_str(&record.commit_oid)?)?
            .tree()
    }
}

impl Contents for Trees<'_> {
    /// A checkpoint that cannot be read is kept; a newer one that cannot be read does not count.
    fn has_file_of_its_own(&self, old: &CheckpointRecord, newer: &[CheckpointRecord]) -> bool {
        let Ok(old) = self.of(old) else {
            return true;
        };
        let newer = distinct(newer.iter().filter_map(|record| self.of(record).ok()));
        has_path_of_its_own(self.repo, &old, &newer).unwrap_or(true)
    }

    fn bytes_only_in(&self, old: &CheckpointRecord, next: &CheckpointRecord) -> u64 {
        self.of(old)
            .and_then(|tree| added_bytes(self.repo, &tree, &[self.of(next)?]))
            .unwrap_or(0)
    }
}

fn distinct<'repo>(trees: impl Iterator<Item = Tree<'repo>>) -> Vec<Tree<'repo>> {
    let mut seen = HashSet::new();
    trees.filter(|tree| seen.insert(tree.id())).collect()
}

/// The directories called `name` in `trees`.
fn subtrees<'repo>(
    repo: &'repo Repository,
    trees: &[Tree<'repo>],
    name: &[u8],
) -> Vec<Tree<'repo>> {
    distinct(trees.iter().filter_map(|tree| {
        let entry = tree.get_name_bytes(name)?;
        (entry.kind() == Some(ObjectType::Tree))
            .then(|| repo.find_tree(entry.id()).ok())
            .flatten()
    }))
}

fn has_path_of_its_own(repo: &Repository, old: &Tree, newer: &[Tree]) -> Result<bool, git2::Error> {
    if newer.iter().any(|tree| tree.id() == old.id()) {
        return Ok(false);
    }
    for entry in old.iter() {
        let name = entry.name_bytes();
        let missing = match entry.kind() {
            Some(ObjectType::Tree) => {
                let inside = repo.find_tree(entry.id())?;
                has_path_of_its_own(repo, &inside, &subtrees(repo, newer, name))?
            }
            Some(ObjectType::Blob) => !newer.iter().any(|tree| {
                tree.get_name_bytes(name)
                    .is_some_and(|other| other.kind() == Some(ObjectType::Blob))
            }),
            _ => false,
        };
        if missing {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The size of the files in `tree` that `bases` do not hold at the same path.
pub(super) fn added_bytes(
    repo: &Repository,
    tree: &Tree,
    bases: &[Tree],
) -> Result<u64, git2::Error> {
    let mut bytes = 0;
    for entry in tree.iter() {
        let name = entry.name_bytes();
        let held = bases.iter().any(|base| {
            base.get_name_bytes(name)
                .is_some_and(|other| other.id() == entry.id())
        });
        if held {
            continue;
        }
        bytes += match entry.kind() {
            Some(ObjectType::Tree) => {
                let inside = repo.find_tree(entry.id())?;
                added_bytes(repo, &inside, &subtrees(repo, bases, name))?
            }
            Some(ObjectType::Blob) => repo.odb()?.read_header(entry.id())?.0 as u64,
            _ => 0,
        };
    }
    Ok(bytes)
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
            added_bytes: 10,
            sequence: 0,
            kept_for_a_file: false,
        }
    }

    /// Nothing has a file of its own but `only`, and the next checkpoint holds `shared` bytes.
    struct Made {
        only: &'static str,
        shared: u64,
    }

    impl Contents for Made {
        fn has_file_of_its_own(&self, old: &CheckpointRecord, _: &[CheckpointRecord]) -> bool {
            old.id == self.only
        }

        fn bytes_only_in(&self, old: &CheckpointRecord, _: &CheckpointRecord) -> u64 {
            old.added_bytes - self.shared
        }
    }

    fn removals(
        records: &[CheckpointRecord],
        count: usize,
        bytes: u64,
        made: Made,
    ) -> Vec<Removal> {
        beyond_limit(records.to_vec(), "new", 100 * DAY, count, bytes, &made).removals
    }

    fn removed(records: &[CheckpointRecord], count: usize, bytes: u64) -> Vec<String> {
        let made = Made {
            only: "",
            shared: 0,
        };
        removals(records, count, bytes, made)
            .into_iter()
            .map(|removal| removal.id)
            .collect()
    }

    #[test]
    fn the_oldest_go_first_and_only_as_many_as_needed() {
        let records = [
            record("a", "turn:s:1", 1),
            record("b", "turn:s:2", 2),
            record("c", "turn:s:3", 3),
            record("new", "turn:s:4", 100),
        ];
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
        let mut records = [
            record("only", "turn:s:1", 1),
            record("b", "turn:s:2", 2),
            record("new", "turn:s:3", 100),
        ];
        records[0].added_bytes = 1_000_000;
        let made = Made {
            only: "only",
            shared: 0,
        };
        assert!(removals(&records, 9, 100, made).is_empty());
    }

    #[test]
    fn a_session_never_falls_back_to_an_older_turn() {
        let records = [
            record("only", "turn:old:1", 1),
            record("last", "turn:old:2", 2),
            record("new", "turn:s:1", 100),
        ];
        let made = Made {
            only: "only",
            shared: 0,
        };
        assert!(removals(&records, 0, 0, made).is_empty());
    }

    #[test]
    fn files_the_next_checkpoint_still_holds_count_for_it() {
        let records = [
            record("a", "turn:s:1", 1),
            record("b", "turn:s:2", 2),
            record("c", "turn:s:3", 3),
            record("new", "turn:s:4", 100),
        ];
        let made = Made {
            only: "",
            shared: 6,
        };
        let removals = removals(&records, 2, 1000, made);
        assert_eq!(removals.len(), 1);
        let heir = removals[0].heir.as_ref().expect("heir");
        assert_eq!((heir.id.as_str(), heir.added_bytes), ("b", 16));
    }
}
