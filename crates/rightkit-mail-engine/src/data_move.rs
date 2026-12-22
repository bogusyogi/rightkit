//! The one-time move of the database out of the data folder of 0.1.x. [`check`] decides, in every
//! process with the store host and before any database open, whether the data folder may be used;
//! the shell does the copy (`data_move_window`). The old folder is only read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_roots::mode::{roots_with, AppId, AppRoots, Mode, ProcessInput};
use rightkit_roots::{AppRoot, MigrationScope, MIGRATION_STATE};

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

/// Remove the part-file a killed copy left in the new folder, under the writer lock. The shell
/// calls this before it measures free space.
pub fn remove_stopped_copy(job: &Move) -> Result<(), String> {
    AppRoot::for_app(&job.new)
        .and_then(|root| root.remove_stopped_copy(&job.old_dir))
        .map_err(|e| format!("The unfinished copy could not be removed: {e}"))
}

/// What earlier attempts left in the data folder `root`, to end a failure message; empty when
/// there is nothing. Finished backups are named apart from unfinished copies.
pub fn leftovers(root: &Path) -> String {
    let file = host().files.database;
    let stale = format!("{file}.stale-");
    let backup = format!("{file}.pre-");
    let mut unfinished = (Vec::new(), 0);
    let mut backups = (Vec::new(), 0);
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let list = if name.contains(".rktmp-") || name.starts_with(&stale) {
            &mut unfinished
        } else if name.starts_with(&backup) && name.ends_with(".bak") {
            &mut backups
        } else {
            continue;
        };
        list.1 += entry.metadata().map_or(0, |m| m.len());
        list.0.push(name);
    }
    [("Unfinished copies", unfinished), ("Backups", backups)]
        .into_iter()
        .filter(|(_, (names, _))| !names.is_empty())
        .map(|(what, (names, total))| {
            format!(
                "\n\n{what} in {} use {:.1} GB: {}",
                root.display(),
                total as f64 / 1e9,
                names.join(", ")
            )
        })
        .collect()
}

/// The notice for [`Start::OldLeft`]: `old_dir` holds the mailbox that was not moved, `new_dir`
/// the one in use.
pub fn old_left_notice(old_dir: &Path, new_dir: &Path) -> String {
    let product = host().identity.product_name;
    let file = host().files.database;
    format!(
        "Your old mailbox was NOT moved, so {product} is not showing the mail in it.\n\n\
         Old mailbox (not moved):\n{}\n\nMailbox in use now:\n{}\n\n\
         Nothing was deleted. To use the old mailbox instead: quit {product}; in the folder of \
         the mailbox in use, move every file whose name begins with {file} into another folder \
         (do not delete them); then open {product} again and it will move the old mailbox. \
         Write this down: this message is shown only once.",
        old_dir.join(file).display(),
        new_dir.join(file).display()
    )
}

/// Whether the unfinished move from `old_dir` records `name` among the files it copies.
fn in_recorded_move(new: &AppRoots, old_dir: &Path, name: &str) -> Result<bool, String> {
    let status = AppRoot::for_app(new)
        .and_then(|root| root.migration_status(old_dir))
        .map_err(|e| format!("the record of the move cannot be read: {e}"))?;
    Ok(status.is_some_and(|status| match status.scope() {
        MigrationScope::All => true,
        MigrationScope::Roots(roots) => roots.iter().any(|root| root == Path::new(name)),
        _ => false,
    }))
}

/// Refuse a side file in a new folder with no database: SQLite would apply it to whatever database
/// is put there next. Only a WAL can be part of a move. Nothing is removed.
fn refuse_stray_side_files(new: &AppRoots, old_dir: &Path, file: &str) -> Result<(), String> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let name = format!("{file}{suffix}");
        let path = new.app_dir.join(&name);
        if !there(&path)? || (suffix == "-wal" && in_recorded_move(new, old_dir, &name)?) {
            continue;
        }
        return Err(format!(
            "{} is there without its database and is not part of a move of your mail, so nothing \
             was opened or copied. Move that file to another folder (do not delete it), then open \
             {} again.",
            path.display(),
            host().identity.product_name
        ));
    }
    Ok(())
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
    if !new_db {
        refuse_stray_side_files(&new, &old_dir, file)?;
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
