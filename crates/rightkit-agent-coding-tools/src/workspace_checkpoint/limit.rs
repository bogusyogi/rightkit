//! How many checkpoints a workspace keeps. Every turn of a session makes one and its ref keeps it
//! from `git gc`, so the oldest go once there are too many or they hold too much.

use super::store::{CheckpointRecord, CheckpointStore};
use git2::{ObjectType, Oid, Repository, Tree};
use std::collections::HashSet;

/// Checkpoints kept per workspace.
const MAX_COUNT: usize = 200;
/// Bytes the kept checkpoints may add to the repository, before git compresses them.
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How long the way back of a session or of a restore is safe from the limit.
const RECENT_SECONDS: u64 = 7 * 24 * 60 * 60;

pub(super) const BEFORE_RESTORE: &str = "before-restore:";

pub(super) fn ref_name(slug: &str, id: &str) -> String {
    format!("refs/{slug}/checkpoints/{id}")
}

/// Remove the oldest checkpoints beyond the limit. `made` is the one just created. A failure is
/// logged: the checkpoint itself was made.
pub(super) fn enforce(repo: &Repository, store: &CheckpointStore, slug: &str, made: &str) {
    let records = match store.list() {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(%error, "checkpoint limit not applied");
            return;
        }
    };
    let now = super::current_unix_time();
    for id in beyond_limit(&records, made, now, MAX_COUNT, MAX_BYTES, |old, newer| {
        holds_a_file_of_its_own(repo, old, newer)
    }) {
        // The record goes last: while it is there a later run finds the ref again.
        let removed = match repo.find_reference(&ref_name(slug, &id)) {
            Ok(mut reference) => reference.delete(),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        match removed {
            Ok(()) => {
                if let Err(error) = store.remove(&id) {
                    tracing::warn!(%error, checkpoint = %id, "old checkpoint not removed");
                }
            }
            Err(error) => {
                tracing::warn!(%error, checkpoint = %id, "old checkpoint not removed");
            }
        }
    }
}

/// The ids to remove from `records` (oldest first) so that at most `max_count` stay and they add at
/// most `max_bytes`. Never removed: the one just made, the newest one of each session and every way
/// back from a restore of the last seven days, and one with a file no newer checkpoint has.
fn beyond_limit(
    records: &[CheckpointRecord],
    made: &str,
    now: u64,
    max_count: usize,
    max_bytes: u64,
    holds_a_file_of_its_own: impl Fn(&CheckpointRecord, &[CheckpointRecord]) -> bool,
) -> Vec<String> {
    let mut count = records.len();
    let mut bytes: u64 = records.iter().map(|record| record.added_bytes).sum();
    let mut sessions = HashSet::new();
    let mut needed = HashSet::new();
    for record in records.iter().rev() {
        let label = record.label.as_deref().unwrap_or_default();
        let newest_of_session = session_of(label).is_some_and(|session| sessions.insert(session));
        let recent = now.saturating_sub(record.created_at_unix) < RECENT_SECONDS;
        if record.id == made || (recent && (newest_of_session || label.starts_with(BEFORE_RESTORE)))
        {
            needed.insert(record.id.as_str());
        }
    }
    let mut removed = Vec::new();
    for (position, record) in records.iter().enumerate() {
        if count <= max_count && bytes <= max_bytes {
            break;
        }
        if needed.contains(record.id.as_str())
            || holds_a_file_of_its_own(record, &records[position + 1..])
        {
            continue;
        }
        count -= 1;
        bytes -= record.added_bytes;
        removed.push(record.id.clone());
    }
    removed
}

/// The session of a per-turn label (`turn:<session>:<number>`).
fn session_of(label: &str) -> Option<&str> {
    let (session, turn) = label.strip_prefix("turn:")?.rsplit_once(':')?;
    turn.parse::<u64>().ok().map(|_| session)
}

/// Whether `old` has a file path that none of the `newer` checkpoints has. A checkpoint that cannot
/// be read is kept; a newer one that cannot be read does not count.
fn holds_a_file_of_its_own(
    repo: &Repository,
    old: &CheckpointRecord,
    newer: &[CheckpointRecord],
) -> bool {
    let tree_of = |record: &CheckpointRecord| {
        Oid::from_str(&record.commit_oid)
            .and_then(|oid| repo.find_commit(oid))
            .and_then(|commit| commit.tree())
    };
    let Ok(old) = tree_of(old) else {
        return true;
    };
    let newer = distinct(newer.iter().filter_map(|record| tree_of(record).ok()));
    has_path_of_its_own(repo, &old, &newer).unwrap_or(true)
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
        }
    }

    fn removed(records: &[CheckpointRecord], count: usize, bytes: u64) -> Vec<String> {
        beyond_limit(records, "new", 100 * DAY, count, bytes, |_, _| false)
    }

    #[test]
    fn the_oldest_go_first_and_only_as_many_as_needed() {
        let records = [
            record("a", "turn:s:1", 1),
            record("b", "manual", 2),
            record("c", "turn:s:2", 3),
            record("new", "turn:s:3", 100),
        ];
        assert_eq!(removed(&records, 3, 1000), ["a"]);
        assert_eq!(removed(&records, 9, 20), ["a", "b"]);
        assert!(removed(&records, 4, 40).is_empty());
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
        assert_eq!(removed(&records, 1, 1000), ["ended", "running"]);
    }

    #[test]
    fn a_checkpoint_with_a_file_of_its_own_stays() {
        let records = [
            record("only", "manual", 1),
            record("b", "manual", 2),
            record("new", "manual", 100),
        ];
        let removed = beyond_limit(&records, "new", 100 * DAY, 1, 1000, |old, _| {
            old.id == "only"
        });
        assert_eq!(removed, ["b"]);
    }
}
