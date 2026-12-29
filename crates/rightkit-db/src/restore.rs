//! A restore transaction: replace the live database with a prepared copy, keep the previous store
//! at a named path, and put it back if anything fails.
//!
//! [`replace_database`](crate::replace_database) drops the old file. A restore must not: the
//! previous store is the user's data until the new one is proven. Under the store-wide exclusive
//! lock [`restore_database`]:
//!
//! 1. recovers a restore a crash left half done (see [`recover_interrupted_restore`]);
//! 2. checks the replacement (opened read-only with the options' key, every `integrity_check` row
//!    `ok`) before touching anything, so a bad replacement leaves the live store alone;
//! 3. writes a journal `<db>.restore-journal` naming where the previous store will be kept, then
//!    moves the live file and its `-wal`, `-shm`, `-journal` sidecars to
//!    `<db><previous_infix><unix-ms>` (claimed exclusively, never overwriting, never deleted);
//! 4. places the replacement with [`replace_database_locked`];
//! 5. runs [`RestoreOptions::verify`] on the placed store;
//! 6. removes the journal and returns a [`RestoreReceipt`] naming the kept path.
//!
//! A failure in steps 3 to 5 sets the placed copy aside at `<db><failed_infix><unix-ms>` (also
//! kept) and moves the previous store back. If that rollback itself fails, the journal stays and
//! the error says where each file is; [`recover_interrupted_restore`] (also run first by every
//! restore) puts the previous store back on the next open.
//!
//! The journal is a small text file: `rightkit-db-restore.v1`,
//! `state=quarantining|placed|rolling_back`, `previous=<file name>` (or `previous=none` when there
//! was no store), and an optional `failed_copy=<file name>` when rolling back a placed replacement.
//! Recovery acts only on a journal this module wrote, never on a stray `.pre-restore-*` file.
//!
//! Callers must close every connection to the live database first (required on Windows), as for
//! `replace_database`. The replacement keeps the options' key.

use crate::backup::{replace_database_locked, validated_backup, StoreLock};
use crate::{DbError, DbOptions, Result};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];
const JOURNAL_MAGIC: &str = "rightkit-db-restore.v1";
const NAME_ATTEMPTS: u32 = 100;

/// A check run on the placed store; `Err(reason)` rolls the restore back. The `DbOptions` are the
/// ones given to the restore. Drop every connection the check opens before it returns.
pub type RestoreVerify<'a> = &'a dyn Fn(&DbOptions) -> std::result::Result<(), String>;

/// Names and the optional check for [`restore_database`].
#[derive(Clone, Copy)]
pub struct RestoreOptions<'a> {
    /// The previous store is kept as `<db><previous_infix><unix-ms>`. Default `.pre-restore-`.
    pub previous_infix: &'a str,
    /// A restored copy that failed its check is kept as `<db><failed_infix><unix-ms>`. Default
    /// `.restore-failed-`.
    pub failed_infix: &'a str,
    /// Check the placed store. `None` trusts the integrity check made before placing.
    pub verify: Option<RestoreVerify<'a>>,
}

impl Default for RestoreOptions<'_> {
    fn default() -> Self {
        Self {
            previous_infix: ".pre-restore-",
            failed_infix: ".restore-failed-",
            verify: None,
        }
    }
}

/// What a finished restore left behind, for a receipt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreReceipt {
    /// Where the previous store is kept (main file; sidecars sit beside it), `None` when there was
    /// no store before.
    pub previous: Option<PathBuf>,
}

/// What [`recover_interrupted_restore`] found and did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InterruptedRestore {
    /// The live store was missing; the previous store kept at `from` was moved back (sidecars
    /// included).
    PutBack { from: PathBuf },
    /// The replacement was already placed when the crash happened. It stays; the previous store
    /// is still kept at `previous`. Nothing was verified, so the caller may run its own checks.
    KeptPlaced { previous: PathBuf },
}

/// [`restore_database`] with the store-wide exclusive lock held for the call, waiting per `lock`.
pub fn restore_database(
    options: &DbOptions,
    replacement: &Path,
    restore: &RestoreOptions<'_>,
    lock: &rightkit_fs::LockOptions,
) -> Result<RestoreReceipt> {
    let _guard = StoreLock::exclusive(&options.path, lock)?;
    restore_database_locked(options, replacement, restore)
}

/// The restore transaction for a caller that already holds the exclusive [`StoreLock`].
pub fn restore_database_locked(
    options: &DbOptions,
    replacement: &Path,
    restore: &RestoreOptions<'_>,
) -> Result<RestoreReceipt> {
    let live = options.path.as_path();
    recover_interrupted_restore_locked(options)?;
    if same_file(live, replacement) {
        return Err(failed(
            "the replacement is the live database".into(),
            None,
            None,
            true,
        ));
    }
    // Nothing has moved yet: a bad replacement fails here and the live store is untouched.
    drop(validated_backup(options, replacement)?);

    let journal = journal_path(live);
    let previous = if present(live) {
        Some(free_name(live, restore.previous_infix)?)
    } else {
        None
    };
    write_journal(
        &journal,
        JournalState::Quarantining,
        previous.as_deref(),
        None,
    )
    .map_err(|e| failed(format!("write the restore journal: {e}"), None, None, true))?;

    if let Some(prev) = &previous {
        if let Err(failure) = move_store(live, prev) {
            return Err(undo_quarantine(
                live,
                prev,
                failure,
                "could not move the current store aside",
            ));
        }
    }
    if let Err(e) = replace_database_locked(options, replacement) {
        return Err(rollback(
            live,
            previous.as_deref(),
            restore,
            format!("could not put the restored store in place: {e}"),
        ));
    }
    if let Err(e) = write_journal(&journal, JournalState::Placed, previous.as_deref(), None) {
        return Err(rollback(
            live,
            previous.as_deref(),
            restore,
            format!("update the restore journal: {e}"),
        ));
    }
    if let Some(verify) = restore.verify {
        if let Err(reason) = verify(options) {
            return Err(rollback(
                live,
                previous.as_deref(),
                restore,
                format!("the restored store failed its checks: {reason}"),
            ));
        }
    }
    let _ = std::fs::remove_file(&journal);
    rightkit_fs::atomic::sync_dir(parent_of(live));
    Ok(RestoreReceipt { previous })
}

/// [`recover_interrupted_restore_locked`] under the exclusive store lock. Call it before opening
/// the database at startup: a crash inside a restore can leave the live path empty with the
/// previous store sitting at its kept name.
pub fn recover_interrupted_restore(
    options: &DbOptions,
    lock: &rightkit_fs::LockOptions,
) -> Result<Option<InterruptedRestore>> {
    let _guard = StoreLock::exclusive(&options.path, lock)?;
    recover_interrupted_restore_locked(options)
}

/// Finish a restore a crash left half done, driven by the restore journal. No journal returns
/// `Ok(None)`.
///
/// - live store missing, previous kept: the previous store (main file and any sidecars still at
///   the kept name) is moved back, whatever moved before the crash; the journal is removed.
/// - previous main file gone from the kept name but its sidecars still there (a stop between the
///   renames of a put-back, whether or not the live main file exists): the sidecars are moved
///   back independently, and the journal is removed only after every kept file is back.
/// - live store present and the previous kept too: the replacement was placed; both stay
///   ([`InterruptedRestore::KeptPlaced`]); the journal is removed.
/// - live store present, previous never moved: nothing happened; the journal is removed.
///
/// A state that fits none of these (the journal names a previous store that is gone while the
/// live store is missing, or an unreadable journal) is `DbError::RestoreFailed` and nothing is
/// touched.
pub fn recover_interrupted_restore_locked(
    options: &DbOptions,
) -> Result<Option<InterruptedRestore>> {
    let live = options.path.as_path();
    let journal = journal_path(live);
    let text = match std::fs::read_to_string(&journal) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(failed(
                format!("read {}: {e}", journal.display()),
                None,
                None,
                false,
            ))
        }
    };
    let parsed = parse_journal(live, &text).map_err(|m| {
        failed(
            format!("{}: {m}; nothing was changed", journal.display()),
            None,
            None,
            false,
        )
    })?;
    if parsed.state == JournalState::RollingBack {
        return recover_rolling_back(live, &journal, parsed.previous, parsed.failed_copy);
    }
    let done = |outcome: Option<InterruptedRestore>| -> Result<Option<InterruptedRestore>> {
        let _ = std::fs::remove_file(&journal);
        rightkit_fs::atomic::sync_dir(parent_of(live));
        Ok(outcome)
    };
    let Some(prev) = parsed.previous else {
        return done(None);
    };
    let kept_main = present(&prev);
    let kept_sidecars = has_any_sidecar(&prev);
    match (present(live), kept_main, kept_sidecars) {
        // The main file may already be back (or never left) while sidecars still sit at the kept
        // name: a stop between the renames of `put_back`. Finish the sidecars; the journal goes
        // only after every kept file is back.
        (false, true, _) | (_, false, true) => match put_back(&prev, live) {
            Ok(()) if present(live) && !present(&prev) && !has_any_sidecar(&prev) => {
                done(Some(InterruptedRestore::PutBack { from: prev }))
            }
            Ok(()) => Err(failed(
                "the previous store could not be confirmed live after put-back".into(),
                (present(&prev) || has_any_sidecar(&prev)).then_some(prev),
                None,
                false,
            )),
            Err(e) => Err(failed(
                format!("the previous store could not be put back: {e}"),
                Some(prev),
                None,
                false,
            )),
        },
        (true, true, _) => done(Some(InterruptedRestore::KeptPlaced { previous: prev })),
        (true, false, false) => done(None),
        (false, false, false) => Err(failed(
            format!(
                "the journal names {} but neither it nor the live store exists",
                prev.display()
            ),
            None,
            None,
            false,
        )),
    }
}

/// Resume a rollback that was persisted as `state=rolling_back` before moving a rejected or
/// partially placed replacement aside. Never returns [`InterruptedRestore::KeptPlaced`], and keeps
/// the journal whenever any step remains unresolved.
fn recover_rolling_back(
    live: &Path,
    journal: &Path,
    previous: Option<PathBuf>,
    failed_copy: Option<PathBuf>,
) -> Result<Option<InterruptedRestore>> {
    let finish = |outcome: Option<InterruptedRestore>| -> Result<Option<InterruptedRestore>> {
        let _ = std::fs::remove_file(journal);
        rightkit_fs::atomic::sync_dir(parent_of(live));
        Ok(outcome)
    };
    let Some(prev) = previous else {
        if present(live) || has_any_sidecar(live) {
            let Some(dest) = failed_copy.as_deref() else {
                return Err(failed(
                    "rollback journal has no failed_copy destination for the rejected live store"
                        .into(),
                    None,
                    None,
                    false,
                ));
            };
            if let Err(e) = move_aside_remaining(live, dest) {
                return Err(failed(
                    format!("the rejected restored store could not be moved aside: {e}"),
                    None,
                    None,
                    false,
                ));
            }
        }
        if present(live) || has_any_sidecar(live) {
            return Err(failed(
                "the rejected restored store could not be cleared from the live path".into(),
                None,
                failed_copy.filter(|p| present(p)),
                false,
            ));
        }
        return finish(None);
    };

    let kept_main = present(&prev);
    let kept_sidecars = has_any_sidecar(&prev);
    if kept_main {
        // `prev` main has not moved back yet, so anything at `live` is the rejected replacement.
        if present(live) || has_any_sidecar(live) {
            let Some(dest) = failed_copy.as_deref() else {
                return Err(failed(
                    "rollback journal has no failed_copy destination for the rejected live store"
                        .into(),
                    Some(prev),
                    None,
                    false,
                ));
            };
            if let Err(e) = move_aside_remaining(live, dest) {
                return Err(failed(
                    format!("the rejected restored store could not be moved aside: {e}"),
                    Some(prev),
                    None,
                    false,
                ));
            }
        }
        if let Err(e) = put_back(&prev, live) {
            return Err(failed(
                format!("the previous store could not be put back: {e}"),
                Some(prev),
                failed_copy.filter(|p| present(p)),
                false,
            ));
        }
    } else if kept_sidecars {
        // `prev` main is already back at `live`; finish moving its remaining sidecars.
        if let Err(e) = put_back(&prev, live) {
            return Err(failed(
                format!("the previous store could not be put back: {e}"),
                Some(prev),
                failed_copy.filter(|p| present(p)),
                false,
            ));
        }
    } else if !present(live) {
        return Err(failed(
            format!(
                "the journal names {} but neither it nor the live store exists",
                prev.display()
            ),
            None,
            failed_copy.filter(|p| present(p)),
            false,
        ));
    }

    if !present(live) || present(&prev) || has_any_sidecar(&prev) {
        return Err(failed(
            "the previous store could not be confirmed live after rollback recovery".into(),
            (present(&prev) || has_any_sidecar(&prev)).then_some(prev),
            failed_copy.filter(|p| present(p)),
            false,
        ));
    }
    finish(Some(InterruptedRestore::PutBack { from: prev }))
}

/// Undo a failed initial quarantine (`live -> prev`), reversing only the steps that actually
/// modified the filesystem. Never moves an untouched `live` store to a failed-copy name, and
/// confirms `live` is present before removing the journal or reporting `rolled_back: true`.
fn undo_quarantine(live: &Path, prev: &Path, failure: MoveFailure, context: &str) -> DbError {
    let message = format!("{context}: {}", failure.source);
    for step in failure.moved.into_iter().rev() {
        let undo_result: std::io::Result<()> = if step.duplicate_link {
            if present(&step.src) {
                match std::fs::remove_file(&step.dst) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(e),
                }
            } else if present(&step.dst) {
                rightkit_fs::rename_exclusive(&step.dst, &step.src).map_err(std::io::Error::from)
            } else {
                Ok(())
            }
        } else if present(&step.dst) {
            rightkit_fs::rename_exclusive(&step.dst, &step.src).map_err(std::io::Error::from)
        } else {
            Ok(())
        };
        if let Err(e) = undo_result {
            return failed(
                format!(
                    "{message}; rollback incomplete: the previous store could not be put back ({e})"
                ),
                (present(prev) || has_any_sidecar(prev)).then(|| prev.to_path_buf()),
                None,
                false,
            );
        }
    }
    if !present(live) || present(prev) || has_any_sidecar(prev) {
        return failed(
            format!(
                "{message}; rollback incomplete: the original store could not be confirmed live"
            ),
            (present(prev) || has_any_sidecar(prev)).then(|| prev.to_path_buf()),
            None,
            false,
        );
    }
    let _ = std::fs::remove_file(journal_path(live));
    rightkit_fs::atomic::sync_dir(parent_of(live));
    failed(message, None, None, true)
}

/// Undo after a failure past quarantine: persist the rollback phase and failed-copy destination in
/// the journal, set a placed copy aside, move the previous store back, confirm the original is
/// live, then drop the journal. Returns the error to report.
fn rollback(
    live: &Path,
    previous: Option<&Path>,
    restore: &RestoreOptions<'_>,
    message: String,
) -> DbError {
    let journal = journal_path(live);
    let mut failed_copy = None;
    if present(live) || has_any_sidecar(live) {
        let dest = match free_name(live, restore.failed_infix) {
            Ok(dest) => dest,
            Err(e) => {
                let _ = write_journal(&journal, JournalState::RollingBack, previous, None);
                return failed(
                    format!(
                        "{message}; rollback incomplete: the restored copy could not be moved aside ({e})"
                    ),
                    previous
                        .filter(|p| present(p) || has_any_sidecar(p))
                        .map(Path::to_path_buf),
                    None,
                    false,
                );
            }
        };
        let journal_err =
            write_journal(&journal, JournalState::RollingBack, previous, Some(&dest)).err();
        if let Err(e) = move_aside_remaining(live, &dest) {
            let journal_note = match journal_err {
                Some(je) => format!("; rollback journal could not be updated ({je})"),
                None => String::new(),
            };
            return failed(
                format!(
                    "{message}; rollback incomplete: the restored copy could not be moved aside ({e}){journal_note}"
                ),
                previous
                    .filter(|p| present(p) || has_any_sidecar(p))
                    .map(Path::to_path_buf),
                None,
                false,
            );
        }
        failed_copy = Some(dest);
    } else {
        let _ = write_journal(&journal, JournalState::RollingBack, previous, None);
    }
    if let Some(prev) = previous {
        if let Err(e) = put_back(prev, live) {
            return failed(
                format!(
                    "{message}; rollback incomplete: the previous store could not be put back ({e})"
                ),
                Some(prev.to_path_buf()),
                failed_copy,
                false,
            );
        }
        if !present(live) || present(prev) || has_any_sidecar(prev) {
            return failed(
                format!(
                    "{message}; rollback incomplete: the previous store could not be confirmed live"
                ),
                (present(prev) || has_any_sidecar(prev)).then(|| prev.to_path_buf()),
                failed_copy,
                false,
            );
        }
    } else if present(live) || has_any_sidecar(live) {
        return failed(
            format!(
                "{message}; rollback incomplete: the rejected store could not be cleared from the live path"
            ),
            None,
            failed_copy,
            false,
        );
    }
    let _ = std::fs::remove_file(&journal);
    rightkit_fs::atomic::sync_dir(parent_of(live));
    failed(message, None, failed_copy, true)
}

fn failed(
    message: String,
    previous: Option<PathBuf>,
    failed_copy: Option<PathBuf>,
    rolled_back: bool,
) -> DbError {
    DbError::RestoreFailed {
        message,
        previous,
        failed_copy,
        rolled_back,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum JournalState {
    Quarantining,
    Placed,
    RollingBack,
}

struct ParsedJournal {
    state: JournalState,
    previous: Option<PathBuf>,
    failed_copy: Option<PathBuf>,
}

pub(crate) fn journal_path(live: &Path) -> PathBuf {
    with_suffix(live, ".restore-journal")
}

fn write_journal(
    path: &Path,
    state: JournalState,
    previous: Option<&Path>,
    failed_copy: Option<&Path>,
) -> Result<()> {
    let state_str = match state {
        JournalState::Quarantining => "quarantining",
        JournalState::Placed => "placed",
        JournalState::RollingBack => "rolling_back",
    };
    let name = previous
        .and_then(Path::file_name)
        .map_or_else(|| "none".to_string(), |n| n.to_string_lossy().into_owned());
    let mut body = format!("{JOURNAL_MAGIC}\nstate={state_str}\nprevious={name}\n");
    if let Some(failed_name) = failed_copy.and_then(Path::file_name) {
        body.push_str("failed_copy=");
        body.push_str(&failed_name.to_string_lossy());
        body.push('\n');
    }
    rightkit_fs::atomic::atomic_write_private(path, body.as_bytes())?;
    Ok(())
}

fn validate_sibling_name(
    live: &Path,
    name: &str,
    field: &str,
) -> std::result::Result<PathBuf, String> {
    let live_name = live
        .file_name()
        .ok_or("live path has no file name")?
        .to_string_lossy();
    if name.is_empty()
        || name.contains(['/', '\\', '\0'])
        || !name.starts_with(&*live_name)
        || name == live_name
    {
        return Err(format!(
            "{field} {name:?} is not a name beside the live store"
        ));
    }
    Ok(live.with_file_name(name))
}

/// Parse the restore journal. Any `previous=` or `failed_copy=` name must be a plain file name
/// that starts with the live file's name, so a journal cannot point recovery elsewhere.
fn parse_journal(live: &Path, text: &str) -> std::result::Result<ParsedJournal, String> {
    let mut lines = text.lines();
    if lines.next() != Some(JOURNAL_MAGIC) {
        return Err("not a restore journal".into());
    }
    let (mut state, mut previous, mut failed_copy) = (None, None, None);
    for line in lines {
        if let Some(v) = line.strip_prefix("state=") {
            state = Some(v);
        } else if let Some(v) = line.strip_prefix("previous=") {
            previous = Some(v);
        } else if let Some(v) = line.strip_prefix("failed_copy=") {
            failed_copy = Some(v);
        }
    }
    let state = match state {
        Some("quarantining") => JournalState::Quarantining,
        Some("placed") => JournalState::Placed,
        Some("rolling_back") => JournalState::RollingBack,
        _ => return Err("unknown state".into()),
    };
    let prev_name = previous.ok_or("no previous= line")?;
    let previous = if prev_name == "none" {
        None
    } else {
        Some(validate_sibling_name(live, prev_name, "previous=")?)
    };
    let failed_copy = match failed_copy {
        None | Some("none") => None,
        Some(name) => {
            let path = validate_sibling_name(live, name, "failed_copy=")?;
            if previous.as_deref() == Some(path.as_path()) {
                return Err("failed_copy= matches previous=".into());
            }
            Some(path)
        }
    };
    Ok(ParsedJournal {
        state,
        previous,
        failed_copy,
    })
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn has_any_sidecar(path: &Path) -> bool {
    SIDECARS.iter().any(|s| present(&with_suffix(path, s)))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// `<live><infix><unix-ms>`, then `-1`, `-2`, ...: a name where neither the main file nor a
/// sidecar exists.
fn free_name(live: &Path, infix: &str) -> Result<PathBuf> {
    let name = live
        .file_name()
        .ok_or(DbError::InvalidDatabasePath)?
        .to_string_lossy()
        .into_owned();
    if infix.is_empty() || infix.contains(['/', '\\', '\0']) {
        return Err(DbError::InvalidQuarantineSuffix(infix.to_string()));
    }
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    for attempt in 0..NAME_ATTEMPTS {
        let candidate = if attempt == 0 {
            format!("{name}{infix}{ms}")
        } else {
            format!("{name}{infix}{ms}-{attempt}")
        };
        let dest = live.with_file_name(candidate);
        if !present(&dest) && !SIDECARS.iter().any(|s| present(&with_suffix(&dest, s))) {
            return Ok(dest);
        }
    }
    Err(DbError::Fs(rightkit_fs::FsError::io(
        live,
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free name for the kept store",
        ),
    )))
}

struct MoveStep {
    src: PathBuf,
    dst: PathBuf,
    /// True when `rename_exclusive` returned [`rightkit_fs::FsError::ReplacedButPostStepFailed`]:
    /// `dst` holds a hard link to the content while `src` still exists as a second link.
    duplicate_link: bool,
}

struct MoveFailure {
    source: std::io::Error,
    /// Steps that actually mutated the filesystem before the failure, in order.
    moved: Vec<MoveStep>,
}

/// Move the main file, then each sidecar that exists, to `to` and its sidecar names. Every move is
/// create-new: nothing at the destination is overwritten. Returns the exact steps that took effect
/// on failure so callers only undo what actually moved.
fn move_store(from: &Path, to: &Path) -> std::result::Result<(), MoveFailure> {
    let mut moved = Vec::new();
    match rightkit_fs::rename_exclusive(from, to) {
        Ok(()) => moved.push(MoveStep {
            src: from.to_path_buf(),
            dst: to.to_path_buf(),
            duplicate_link: false,
        }),
        Err(rightkit_fs::FsError::ReplacedButPostStepFailed { source, .. }) => {
            moved.push(MoveStep {
                src: from.to_path_buf(),
                dst: to.to_path_buf(),
                duplicate_link: true,
            });
            return Err(MoveFailure { source, moved });
        }
        Err(e) => {
            return Err(MoveFailure {
                source: std::io::Error::from(e),
                moved,
            });
        }
    }
    for suffix in SIDECARS {
        let (src, dst) = (with_suffix(from, suffix), with_suffix(to, suffix));
        match rightkit_fs::rename_exclusive(&src, &dst) {
            Ok(()) => moved.push(MoveStep {
                src,
                dst,
                duplicate_link: false,
            }),
            Err(rightkit_fs::FsError::ReplacedButPostStepFailed { source, .. }) => {
                moved.push(MoveStep {
                    src,
                    dst,
                    duplicate_link: true,
                });
                return Err(MoveFailure { source, moved });
            }
            Err(e) => {
                let io_err = std::io::Error::from(e);
                if io_err.kind() != std::io::ErrorKind::NotFound {
                    return Err(MoveFailure {
                        source: io_err,
                        moved,
                    });
                }
            }
        }
    }
    Ok(())
}

/// Move any main file and sidecars still at `from` to `to` without overwriting.
fn move_aside_remaining(from: &Path, to: &Path) -> std::io::Result<()> {
    if present(from) {
        rightkit_fs::rename_exclusive(from, to).map_err(std::io::Error::from)?;
    }
    for suffix in SIDECARS {
        let (src, dst) = (with_suffix(from, suffix), with_suffix(to, suffix));
        if present(&src) {
            rightkit_fs::rename_exclusive(&src, &dst).map_err(std::io::Error::from)?;
        }
    }
    Ok(())
}

/// Move a kept store back to `live`, which must be free. Tolerates a half-done earlier move: the
/// main file moves if it is still at `kept`, and each sidecar still at `kept` moves with it.
fn put_back(kept: &Path, live: &Path) -> std::io::Result<()> {
    if present(kept) {
        rightkit_fs::rename_exclusive(kept, live).map_err(std::io::Error::from)?;
    }
    for suffix in SIDECARS {
        let (src, dst) = (with_suffix(kept, suffix), with_suffix(live, suffix));
        if present(&src) {
            rightkit_fs::rename_exclusive(&src, &dst).map_err(std::io::Error::from)?;
        }
    }
    Ok(())
}
