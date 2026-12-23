//! Conversation branching, labels, & checkpoints
//! (ENG-69; product atom 18: fork/handoff).
//!
//! # Model
//!
//! A [`Branch`] is a labelled snapshot of a conversation at one durable
//! journal sequence: it freezes the caller-supplied `checkpoint_json` blob
//! (the same opaque value [`crate::MobileRuntime::checkpoint_json`] already
//! produces and [`crate::RuntimeConfig::checkpoint_json`] already consumes —
//! see `lib.rs`) alongside the [`crate::journal::Journal`] sequence it was
//! taken at. Creating a branch never mutates the parent session's own
//! journal, checkpoint, or transcript: it only appends a new record to a
//! side file keyed by the parent session id, so branching is always
//! non-destructive to the line of work the user was already on (ENG-69:
//! "switch branches without losing current work").
//!
//! Two related but distinct operations sit on this model:
//!
//! - [`create_branch`] labels a point in the *same* conversation lineage so
//!   the user can return to it later (ENG-69's "label meaningful states").
//!   [`abandon_branch`] records a summary for a branch the user is stepping
//!   away from, per ENG-69's "summarize abandoned branches before
//!   returning" — nothing here deletes it; a branch is either `Active` or
//!   `Abandoned { summary }`, never removed, so history is never silently
//!   lost.
//! - [`fork_session`] mints a branch whose `id` is intended for use as a
//!   *new, independent* session id (product atom 18's "fork"): the caller
//!   starts a second [`crate::MobileRuntime`] with that id and this branch's
//!   `checkpoint_json`, giving the phone two live conversations that share a
//!   documented ancestor but never share storage.
//!
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// On-disk format version for the branch store file. Bumped only for a
/// backward-incompatible record change.
pub const BRANCH_STORE_FORMAT_VERSION: u32 = 1;

/// Whether a branch is still being worked on or was set aside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum BranchStatus {
    Active,
    /// ENG-69: "summarize abandoned branches before returning". `summary` is
    /// caller-supplied prose, never inferred here.
    Abandoned {
        summary: String,
    },
}

/// One labelled fork point in a conversation's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    /// Unique within the parent session's lineage. For a branch created via
    /// [`fork_session`], this value is what the caller should use as the
    /// new, independent session id.
    pub id: String,
    /// Session id of the conversation this branch was taken from. Never the
    /// branch's own id, even for a fork.
    pub parent_session_id: String,
    /// User-facing label. Never empty after [`create_branch`]/
    /// [`fork_session`] validation.
    pub label: String,
    pub created_at_ns: u128,
    /// The parent journal's [`Journal::last_sequence`] at the moment this
    /// branch was taken. Rollback and future replay both anchor on this.
    pub fork_sequence: u64,
    /// Frozen `checkpoint_json` blob (opaque to this module; see the module
    /// doc comment) a host can hand back to [`crate::RuntimeConfig`] to
    /// resume exactly this point.
    pub checkpoint_json: String,
    pub status: BranchStatus,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BranchStoreFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    next_sequence: u64,
    #[serde(default)]
    branches: Vec<Branch>,
}

fn default_version() -> u32 {
    BRANCH_STORE_FORMAT_VERSION
}

#[derive(Debug)]
pub enum BranchError {
    Io(std::io::Error),
    Serialize(serde_json::Error),
    /// The store file names a format version newer than this crate
    /// understands.
    UnsupportedVersion(u32),
    /// `label` was empty or all-whitespace.
    EmptyLabel,
    InvalidCheckpoint(String),
    /// No branch with the given id exists for the given parent session.
    NotFound(String),
}

impl std::fmt::Display for BranchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "branch store io error: {error}"),
            Self::Serialize(error) => write!(f, "branch store serialize error: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "branch store version {version} is unsupported")
            }
            Self::EmptyLabel => write!(f, "branch label must not be empty"),
            Self::InvalidCheckpoint(reason) => write!(f, "{reason}"),
            Self::NotFound(id) => write!(f, "no branch with id '{id}'"),
        }
    }
}

impl std::error::Error for BranchError {}

impl From<std::io::Error> for BranchError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for BranchError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serialize(error)
    }
}

fn branch_store_path(storage_dir: &Path, parent_session_id: &str) -> PathBuf {
    storage_dir.join(format!("{parent_session_id}.branches.json"))
}

fn read_store(storage_dir: &Path, parent_session_id: &str) -> Result<BranchStoreFile, BranchError> {
    let path = branch_store_path(storage_dir, parent_session_id);
    if !path.exists() {
        return Ok(BranchStoreFile {
            version: BRANCH_STORE_FORMAT_VERSION,
            next_sequence: 0,
            branches: Vec::new(),
        });
    }
    let raw = fs::read_to_string(&path)?;
    if raw.trim().is_empty() {
        return Ok(BranchStoreFile {
            version: BRANCH_STORE_FORMAT_VERSION,
            next_sequence: 0,
            branches: Vec::new(),
        });
    }
    let store: BranchStoreFile = serde_json::from_str(&raw)?;
    if store.version > BRANCH_STORE_FORMAT_VERSION {
        return Err(BranchError::UnsupportedVersion(store.version));
    }
    Ok(store)
}

fn write_store(
    storage_dir: &Path,
    parent_session_id: &str,
    store: &BranchStoreFile,
) -> Result<(), BranchError> {
    fs::create_dir_all(storage_dir)?;
    let path = branch_store_path(storage_dir, parent_session_id);
    let body = serde_json::to_string_pretty(store)?;
    rightkit_fs::atomic_write(&path, body.as_bytes())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    Ok(())
}

fn now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn mint_branch(
    storage_dir: &Path,
    parent_session_id: &str,
    label: &str,
    fork_sequence: u64,
    checkpoint_json: String,
) -> Result<Branch, BranchError> {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return Err(BranchError::EmptyLabel);
    }
    let mut store = read_store(storage_dir, parent_session_id)?;
    let sequence = store.next_sequence;
    store.next_sequence += 1;
    let branch = Branch {
        id: format!("{parent_session_id}::branch::{sequence}"),
        parent_session_id: parent_session_id.to_string(),
        label: trimmed.to_string(),
        created_at_ns: now_ns(),
        fork_sequence,
        checkpoint_json,
        status: BranchStatus::Active,
    };
    store.branches.push(branch.clone());
    write_store(storage_dir, parent_session_id, &store)?;
    Ok(branch)
}

/// Label the conversation's current state as a branch point without
/// mutating the parent session's own journal or checkpoint (ENG-69). Safe
/// to call any number of times from the same fork point; every call mints a
/// distinct branch id.
pub fn create_branch(
    storage_dir: &Path,
    parent_session_id: &str,
    label: &str,
    fork_sequence: u64,
    checkpoint_json: String,
) -> Result<Branch, BranchError> {
    mint_branch(
        storage_dir,
        parent_session_id,
        label,
        fork_sequence,
        checkpoint_json,
    )
}

/// Mint a branch intended for use as a brand-new, independently running
/// session id (product atom 18's "fork"). Identical bookkeeping to
/// [`create_branch`]; kept as a distinct entry point because callers use it
/// at a different moment (spinning up a second live conversation) and the
/// distinction is worth keeping legible at call sites and in tests.
pub fn fork_session(
    storage_dir: &Path,
    parent_session_id: &str,
    fork_sequence: u64,
    checkpoint_json: String,
    label: &str,
) -> Result<Branch, BranchError> {
    mint_branch(
        storage_dir,
        parent_session_id,
        label,
        fork_sequence,
        checkpoint_json,
    )
}

/// Fork a production mobile checkpoint, resetting its event cursor & binding
/// it to the new session before persisting anything. Parent remains unchanged.
pub fn fork_mobile_session(
    storage_dir: &Path,
    parent_session_id: &str,
    label: &str,
    checkpoint_json: &str,
    keep_user_turns: Option<usize>,
) -> Result<Branch, BranchError> {
    if label.trim().is_empty() {
        return Err(BranchError::EmptyLabel);
    }
    if parent_session_id.contains('/')
        || parent_session_id.contains('\\')
        || parent_session_id == ".."
    {
        return Err(BranchError::InvalidCheckpoint(
            "Invalid parent conversation identifier.".into(),
        ));
    }
    let mut store = read_store(storage_dir, parent_session_id)?;
    let id = format!("{parent_session_id}::branch::{}", store.next_sequence);
    let snapshot =
        crate::fork_checkpoint_json(checkpoint_json, parent_session_id, &id, keep_user_turns)
            .map_err(BranchError::InvalidCheckpoint)?;
    let branch = Branch {
        id,
        parent_session_id: parent_session_id.to_owned(),
        label: label.trim().to_owned(),
        created_at_ns: now_ns(),
        fork_sequence: 0,
        checkpoint_json: snapshot,
        status: BranchStatus::Active,
    };
    store.next_sequence += 1;
    store.branches.push(branch.clone());
    write_store(storage_dir, parent_session_id, &store)?;
    Ok(branch)
}

/// All branches ever taken from `parent_session_id`'s lineage, oldest
/// first. Never mutates the store.
pub fn list_branches(
    storage_dir: &Path,
    parent_session_id: &str,
) -> Result<Vec<Branch>, BranchError> {
    Ok(read_store(storage_dir, parent_session_id)?.branches)
}

/// Mark a branch abandoned with a caller-supplied summary (ENG-69:
/// "summarize abandoned branches before returning"). The branch record is
/// kept, not deleted — only its `status` changes — so listing history never
/// loses it.
pub fn abandon_branch(
    storage_dir: &Path,
    parent_session_id: &str,
    branch_id: &str,
    summary: impl Into<String>,
) -> Result<Branch, BranchError> {
    let mut store = read_store(storage_dir, parent_session_id)?;
    let branch = store
        .branches
        .iter_mut()
        .find(|branch| branch.id == branch_id)
        .ok_or_else(|| BranchError::NotFound(branch_id.to_string()))?;
    branch.status = BranchStatus::Abandoned {
        summary: summary.into(),
    };
    let updated = branch.clone();
    write_store(storage_dir, parent_session_id, &store)?;
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Journal, JournalEventKind};

    fn journal_with_effects(dir: &Path, session: &str, effect_ids: &[&str]) -> Journal {
        let mut journal = Journal::open(dir, session).unwrap();
        for (index, effect_id) in effect_ids.iter().enumerate() {
            journal
                .append(
                    format!("nonce-{index}"),
                    JournalEventKind::EffectApplied {
                        effect_id: effect_id.to_string(),
                    },
                )
                .unwrap();
        }
        journal
    }

    #[test]
    fn create_branch_does_not_mutate_parent_journal_or_return_a_stale_store() {
        let dir = tempfile::tempdir().unwrap();
        let journal = journal_with_effects(dir.path(), "s1", &["e1", "e2"]);
        let before = journal.last_sequence();

        let branch = create_branch(dir.path(), "s1", "  try refactor  ", 2, "{}".into()).unwrap();
        assert_eq!(branch.parent_session_id, "s1");
        assert_eq!(branch.label, "try refactor", "label must be trimmed");
        assert_eq!(branch.fork_sequence, 2);
        assert_eq!(branch.status, BranchStatus::Active);

        // Re-opening the journal must show the same last sequence: branching
        // never appends to or otherwise mutates the parent journal.
        let reopened = Journal::open(dir.path(), "s1").unwrap();
        assert_eq!(reopened.last_sequence(), before);
    }

    #[test]
    fn create_branch_rejects_empty_label() {
        let dir = tempfile::tempdir().unwrap();
        let error = create_branch(dir.path(), "s1", "   ", 0, "{}".into()).unwrap_err();
        assert!(matches!(error, BranchError::EmptyLabel));
    }

    #[test]
    fn branches_get_distinct_ids_and_list_in_creation_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = create_branch(dir.path(), "s1", "first", 0, "{}".into()).unwrap();
        let second = create_branch(dir.path(), "s1", "second", 1, "{}".into()).unwrap();
        assert_ne!(first.id, second.id);

        let branches = list_branches(dir.path(), "s1").unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].id, first.id);
        assert_eq!(branches[1].id, second.id);
    }

    #[test]
    fn branch_store_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let branch = create_branch(dir.path(), "s1", "persisted", 3, "{\"a\":1}".into()).unwrap();
        let branches = list_branches(dir.path(), "s1").unwrap();
        assert_eq!(branches.len(), 1);
        assert_eq!(branches[0].id, branch.id);
        assert_eq!(branches[0].checkpoint_json, "{\"a\":1}");
    }

    #[test]
    fn fork_session_mints_a_usable_new_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let branch = fork_session(dir.path(), "s1", 5, "{}".into(), "spike").unwrap();
        assert!(branch.id.starts_with("s1::branch::"));
        assert_ne!(
            branch.id, "s1",
            "fork id must differ from the parent session id"
        );
    }

    #[test]
    fn abandon_branch_keeps_the_record_and_sets_a_summary() {
        let dir = tempfile::tempdir().unwrap();
        let branch = create_branch(dir.path(), "s1", "dead end", 0, "{}".into()).unwrap();
        let updated = abandon_branch(dir.path(), "s1", &branch.id, "tried X, reverted").unwrap();
        assert_eq!(
            updated.status,
            BranchStatus::Abandoned {
                summary: "tried X, reverted".into()
            }
        );

        let branches = list_branches(dir.path(), "s1").unwrap();
        assert_eq!(branches.len(), 1, "abandoning must not delete the record");
        assert_eq!(branches[0].status, updated.status);
    }

    #[test]
    fn abandon_branch_rejects_unknown_id() {
        let dir = tempfile::tempdir().unwrap();
        create_branch(dir.path(), "s1", "a", 0, "{}".into()).unwrap();
        let error = abandon_branch(dir.path(), "s1", "no-such-branch", "n/a").unwrap_err();
        assert!(matches!(error, BranchError::NotFound(id) if id == "no-such-branch"));
    }
}
