//! The one-time move of the database out of the data folder of 0.1.x. [`check`] decides, in every
//! process with the store host and before any database open, whether the data folder may be used;
//! the shell does the copy (`data_move_window`). The old folder is only read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_roots::mode::{roots_with, AppId, AppRoots, Mode, ProcessInput};
use rightkit_roots::MIGRATION_STATE;

use crate::host::host;

/// Written durably, with the time, once the copy has passed every check and before anything may
/// open the database. The copy's own record is written before the last look at the original.
pub const CONFIRMED: &str = ".data-move-confirmed";
/// Written once the first open (backup and schema upgrade) after the move has finished.
pub const PREPARED: &str = ".data-move-prepared";

/// The database still to be moved.
pub struct Move {
    pub old_dir: PathBuf,
    pub new: AppRoots,
}

pub enum Start {
    /// The data folder may be used.
    Use,
    /// Usable, and an older database in this folder was never moved.
    OldLeft(PathBuf),
    /// Moved and confirmed, not yet opened and upgraded.
    Prepare,
    Move(Move),
}

fn roots(app: &AppId) -> Result<AppRoots, String> {
    roots_with(app, &Mode::Release, &ProcessInput)
        .map_err(|e| format!("cannot find the data folder: {e}"))
}

/// Whether anything is at `path`. No answer is an error, never "no": that would open an empty store.
fn there(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("cannot look at {}: {e}", path.display())),
    }
}

/// The data folder of the previous version, when there was one and it can be named.
pub fn previous_folder() -> Option<PathBuf> {
    let previous = host().identity.previous_app?;
    roots(&previous).ok().map(|roots| roots.app_dir)
}

/// Whether the previous version's database is still in its folder.
pub fn previous_database_left() -> Result<bool, String> {
    match host().identity.previous_app {
        Some(previous) => there(&roots(&previous)?.app_dir.join(host().files.database)),
        None => Ok(false),
    }
}

/// Whether this store was carried over from 0.1.x, and when, from the confirmed record. Whatever
/// holds back mail that was queued before the move is to ask here.
pub fn carried_over_at() -> Result<Option<SystemTime>, String> {
    let path = roots(&host().identity.app)?.app_dir.join(CONFIRMED);
    let unreadable = |e: String| format!("the record of the move cannot be read: {e}");
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse()
            .map(|secs| Some(UNIX_EPOCH + Duration::from_secs(secs)))
            .map_err(|e: std::num::ParseIntError| unreadable(e.to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(e.to_string())),
    }
}

/// The start-up rule. `Err` means neither use nor move; the reason is for the person.
pub fn check() -> Result<Start, String> {
    let Some(previous) = host().identity.previous_app else {
        return Ok(Start::Use);
    };
    let file = host().files.database;
    let old_dir = roots(&previous)?.app_dir;
    let new = roots(&host().identity.app)?;
    let new_db = there(&new.app_dir.join(file))?;
    if carried_over_at()?.is_some() {
        if !new_db {
            return Err(format!(
                "Your mail was moved to {} but its database is no longer there.",
                new.app_dir.display()
            ));
        }
        return Ok(if there(&new.app_dir.join(PREPARED))? {
            Start::Use
        } else {
            Start::Prepare
        });
    }
    let old_db = there(&old_dir.join(file))?;
    // The copy records its state before its first byte: with that and no confirmation, the move is
    // unfinished, whatever is in the new folder.
    if there(&new.app_dir.join(MIGRATION_STATE))? {
        return if old_db {
            Ok(Start::Move(Move { old_dir, new }))
        } else {
            Err(format!(
                "The move of your mail was not finished and the original is no longer in {}.",
                old_dir.display()
            ))
        };
    }
    Ok(match (old_db, new_db) {
        (true, false) => Start::Move(Move { old_dir, new }),
        (true, true) => Start::OldLeft(old_dir),
        (false, _) => Start::Use,
    })
}

/// The gate on the data folder. Only a pass is remembered, so the process that moved the data sees it.
pub fn ensure_usable() -> Result<(), String> {
    static USABLE: OnceLock<()> = OnceLock::new();
    if USABLE.get().is_none() {
        match check()? {
            Start::Move(job) => {
                return Err(format!(
                    "your mail has not been moved from {} to {} yet",
                    job.old_dir.display(),
                    job.new.app_dir.display()
                ));
            }
            // The shell tells the person; a line on stderr is all the core can do.
            Start::OldLeft(old_dir) => {
                let prefix = host().identity.log_prefix;
                eprintln!(
                    "[{prefix}] an older database in {} was not moved",
                    old_dir.display()
                );
            }
            Start::Use | Start::Prepare => {}
        }
        // Another thread may have passed the same check meanwhile; either pass will do.
        USABLE.get_or_init(|| ());
    }
    Ok(())
}
