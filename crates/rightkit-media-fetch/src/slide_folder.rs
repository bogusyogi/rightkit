//! The folder a post's images are saved in, `<output>/<name>`, replaced as a whole.
//!
//! [`SlideFolder`] is where a run writes: a sibling folder, so that a cancelled or failed run never
//! touches the images an earlier run saved. [`SlideFolder::publish`] puts the finished folder in
//! place and keeps the earlier one beside it until [`PublishedSlides::keep`]; without `keep` the
//! earlier folder comes back.
//!
//! A saved folder records the name and SHA-256 of each image. Only a file that still matches its
//! record, or that the new folder holds under the same name with the same bytes, is replaced.
//! Everything else counts as the user's and moves to the folder that stays, under a numbered name
//! where its own is taken. So the first new save of a folder without a record keeps its old images.
//!
//! One run at a time works on a post, also across processes (the app and its command line). The swap
//! is [`rightkit_fs::publish_dir_retaining`], so a crash leaves both folders on disk, and the next
//! run for the post settles them: by undoing when the undo had begun, else by keeping the new ones.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_fs::transient::{retry_transient, retry_transient_fs};
use rightkit_fs::{
    pending_retained, publish_dir_retaining, AppDirs, AppId, FileLock, FsError, LockOptions,
};

use crate::extraction::remove_dir_all_retrying;

/// In a saved folder: `<sha256> <name>` of each image a run saved there, one a line.
const RECORD: &str = ".rightkit-images";
/// In a published folder whose run failed: it goes, and the earlier folder returns.
const UNDO: &str = ".rightkit-undo";
/// How long a run waits for another process that saves the same post.
const LOCK_WAIT: Duration = Duration::from_secs(120);

/// A run's working folder for the images of one post. Dropping it removes the working folder only.
pub struct SlideFolder {
    dest: PathBuf,
    working: PathBuf,
    lock: Option<FileLock>,
}

impl SlideFolder {
    /// Starts a run for the folder `dest`. `dest` stays as it is; a swap that a crash left undecided
    /// is settled first.
    pub fn create(dest: &Path) -> Result<Self, FsError> {
        let lock = lock_post(dest)?;
        settle(dest)?;
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = Self {
            dest: dest.to_path_buf(),
            working: dest.with_file_name(format!("{name}.staging")),
            lock: Some(lock),
        };
        // A leftover of an interrupted run is never trusted.
        remove_dir_all_retrying(&folder.working)
            .and_then(|()| std::fs::create_dir_all(&folder.working))
            .map_err(|source| io_error(&folder.working, source))?;
        Ok(folder)
    }

    /// Where this run writes its images.
    pub fn path(&self) -> &Path {
        &self.working
    }

    /// Puts the images in place at the folder's own name. On an error the earlier folder is there
    /// as before.
    pub fn publish(mut self) -> Result<PublishedSlides, FsError> {
        let mut saved = Vec::new();
        for entry in entries(&self.working)? {
            let line = record_line(&entry.path());
            saved.push(line.map_err(|source| io_error(&entry.path(), source))?);
        }
        let record = self.working.join(RECORD);
        std::fs::write(&record, saved.join("\n")).map_err(|source| io_error(&record, source))?;

        match retry_transient_fs(|| publish_dir_retaining(&self.working, &self.dest)) {
            Ok(_undecided) => {}
            // The new folder is in place; only its survival of a power loss is not certain.
            Err(error) if error.target_replaced() => tracing::warn!(
                target: "rightkit_media_fetch::slide_folder",
                path = %self.dest.display(),
                error = %error,
                "image folder published, but not synced"
            ),
            Err(error) => {
                // The swap put the earlier folder back; if that failed too, this tries again.
                if let Err(unsettled) = settle(&self.dest) {
                    warn_unsettled(&self.dest, &unsettled);
                }
                return Err(error);
            }
        }
        Ok(PublishedSlides {
            dest: self.dest.clone(),
            decided: false,
            _lock: self.lock.take(),
        })
    }
}

impl Drop for SlideFolder {
    fn drop(&mut self) {
        // Published: the folder is no longer this run's, and the lock went with it.
        if self.lock.is_none() {
            return;
        }
        if let Err(error) = remove_dir_all_retrying(&self.working) {
            tracing::warn!(
                target: "rightkit_media_fetch::slide_folder",
                path = %self.working.display(),
                error = %error,
                "working folder not removed; the next run for this post removes it"
            );
        }
    }
}

/// A post's images in place, with the earlier folder kept aside. Dropping this without
/// [`keep`](Self::keep) puts the earlier folder back, or removes the new images when there was none.
#[must_use = "dropping this puts the earlier images back"]
pub struct PublishedSlides {
    dest: PathBuf,
    decided: bool,
    _lock: Option<FileLock>,
}

impl PublishedSlides {
    /// The folder that now holds the images.
    pub fn dir(&self) -> &Path {
        &self.dest
    }

    /// Where files written under [`SlideFolder::path`] are now.
    pub fn placed(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        files
            .iter()
            .map(|file| self.dest.join(file.file_name().unwrap_or_default()))
            .collect()
    }

    /// The job is saved: the new images stay and the earlier ones go, except what the user added.
    pub fn keep(mut self) {
        self.decided = true;
        if let Err(error) = settle(&self.dest) {
            warn_unsettled(&self.dest, &error);
        }
    }
}

impl Drop for PublishedSlides {
    fn drop(&mut self) {
        if !self.decided {
            if let Err(error) = undo(&self.dest) {
                warn_unsettled(&self.dest, &error);
            }
        }
    }
}

/// Nothing is lost: both folders are on disk until the next run for the post settles them.
fn warn_unsettled(dest: &Path, error: &FsError) {
    tracing::warn!(
        target: "rightkit_media_fetch::slide_folder",
        path = %dest.display(),
        error = %error,
        "image folder not settled; the next run for this post retries it"
    );
}

fn io_error(path: &Path, source: std::io::Error) -> FsError {
    FsError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// One run at a time for a post. A lock file is never deleted and the output folder is the user's, so
/// it lies in the account's cache folder, which does not depend on the environment of a process.
fn lock_post(dest: &Path) -> Result<FileLock, FsError> {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
    let parent = rightkit_fs::canonicalize_plain(parent).map_err(|e| io_error(parent, e))?;
    let post = parent.join(dest.file_name().unwrap_or_default());
    let key = rightkit_fs::digest::sha256_bytes(post.to_string_lossy().to_lowercase().as_bytes());
    let locks = AppDirs::resolve(AppId::new("RightKitImages", None))
        .map_or_else(|_| std::env::temp_dir(), |dirs| dirs.cache);
    std::fs::create_dir_all(&locks).map_err(|source| io_error(&locks, source))?;
    FileLock::acquire(
        &locks.join(format!("{key}.lock")),
        &LockOptions::wait(LOCK_WAIT),
    )
}

/// Decides a swap that is still open. The new images were complete when they were put in place, so
/// they stay, unless an undo had begun or the crash hit between the two renames.
fn settle(dest: &Path) -> Result<(), FsError> {
    let present = std::fs::symlink_metadata(dest).is_ok();
    if present && std::fs::symlink_metadata(dest.join(UNDO)).is_ok() {
        return undo(dest);
    }
    let Some(open) = pending_retained(dest)? else {
        return Ok(());
    };
    if !present {
        return undo(dest);
    }
    if let Some(earlier) = open.previous() {
        move_users_files(earlier, dest)?;
    }
    open.commit()
}

/// Takes the new images away and puts the earlier folder back. What the user added meanwhile moves
/// with it, or stays when there is no earlier folder.
fn undo(dest: &Path) -> Result<(), FsError> {
    if std::fs::symlink_metadata(dest).is_ok() {
        // First, so that a run which finds this half done does not take the new images for saved. A
        // full disk can refuse it; the renames below need no space.
        let _ = std::fs::write(dest.join(UNDO), b"");
        if let Some(open) = pending_retained(dest)? {
            if let Some(earlier) = open.previous() {
                move_users_files(dest, earlier)?;
            }
        } else {
            return remove_images(dest);
        }
    }
    retry_transient_fs(|| match pending_retained(dest)? {
        Some(open) => open.rollback(),
        None => Ok(()),
    })
}

/// Removes this crate's files from a folder, the undo marker last, and the folder when it is empty.
fn remove_images(dir: &Path) -> Result<(), FsError> {
    let record = Record::read(dir)?;
    for entry in entries(dir)? {
        if entry.file_name() != UNDO && record.covers(&entry) {
            let path = entry.path();
            retry_transient(|| std::fs::remove_file(&path)).map_err(|e| io_error(&path, e))?;
        }
    }
    let _ = std::fs::remove_file(dir.join(UNDO));
    // Refused when the user added something, which is the point.
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

fn entries(dir: &Path) -> Result<Vec<std::fs::DirEntry>, FsError> {
    std::fs::read_dir(dir)
        .and_then(Iterator::collect)
        .map_err(|source| io_error(dir, source))
}

/// Which files of a folder a run saved there.
struct Record(HashSet<String>);

impl Record {
    fn read(dir: &Path) -> Result<Self, FsError> {
        let path = dir.join(RECORD);
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(Self(text.lines().map(str::to_owned).collect())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self(HashSet::new())),
            Err(error) => Err(io_error(&path, error)),
        }
    }

    /// False for every folder and for everything the user added or changed.
    fn covers(&self, entry: &std::fs::DirEntry) -> bool {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            return false;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // This module's own files and what a file manager makes by itself.
        matches!(
            &*name,
            RECORD | UNDO | ".DS_Store" | "Thumbs.db" | "desktop.ini"
        ) || name.starts_with("._")
            || record_line(&entry.path()).is_ok_and(|line| self.0.contains(&line))
    }
}

fn record_line(file: &Path) -> std::io::Result<String> {
    let digest = rightkit_fs::digest::sha256_file(file)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Ok(format!("{digest} {name}"))
}

/// Whether `dir` holds this file already: the same name with the same bytes.
fn is_in(entry: &std::fs::DirEntry, dir: &Path) -> bool {
    let same = dir.join(entry.file_name());
    let is_file = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    is_file(&entry.path())
        && is_file(&same)
        && matches!((record_line(&entry.path()), record_line(&same)), (Ok(a), Ok(b)) if a == b)
}

/// Moves everything that no run saved from one folder to another, except a file that is there already.
/// On an error the rest stays.
fn move_users_files(from: &Path, to: &Path) -> Result<(), FsError> {
    let record = Record::read(from)?;
    for entry in entries(from)? {
        if !record.covers(&entry) && !is_in(&entry, to) {
            move_in(&entry.path(), to)?;
        }
    }
    Ok(())
}

/// Moves `from` to `to` unless something is there. A volume without an exclusive rename (exFAT, some
/// shares) cannot move a folder that way, so there a check and a plain rename follow.
fn move_new(from: &Path, to: &Path) -> Result<(), FsError> {
    match rightkit_fs::rename_exclusive(from, to) {
        Err(FsError::AlreadyExists(path)) => Err(FsError::AlreadyExists(path)),
        Err(first) if from.is_dir() && std::fs::symlink_metadata(to).is_err() => {
            std::fs::rename(from, to).map_err(|_| first)
        }
        other => other,
    }
}

/// Moves `from` into `dir` under its own name, or under a numbered one when that is taken.
fn move_in(from: &Path, dir: &Path) -> Result<(), FsError> {
    let name = from.file_name().unwrap_or_default();
    let mut result = move_new(from, &dir.join(name));
    for numbered in rightkit_fs::numbered_candidates(&name.to_string_lossy(), 100)
        .iter()
        .skip(1)
    {
        if !matches!(result, Err(FsError::AlreadyExists(_))) {
            break;
        }
        result = move_new(from, &dir.join(numbered));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// An output folder with a post saved earlier (two slides) and a note the user added.
    fn saved_post() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("ABC123");
        std::fs::create_dir_all(dest.join("mine")).unwrap();
        write(&dest, "slide_01.png", "earlier");
        write(&dest, "slide_02.png", "earlier");
        write(&dest, "notes.txt", "note");
        write(&dest.join("mine"), "deep.txt", "deep");
        (root, dest)
    }

    fn assert_as_before(root: &Path, dest: &Path) {
        assert_eq!(names(root), ["ABC123"], "a folder was left behind");
        assert_eq!(
            names(dest),
            ["mine", "notes.txt", "slide_01.png", "slide_02.png"]
        );
        assert_eq!(read(dest, "slide_01.png"), "earlier");
    }

    #[test]
    fn a_run_that_fails_before_or_after_publishing_leaves_the_earlier_folder_as_it_was() {
        let (root, dest) = saved_post();
        let run = SlideFolder::create(&dest).unwrap();
        write(run.path(), "slide_01.png", "partial");
        assert_eq!(read(&dest, "slide_01.png"), "earlier");
        drop(run);
        assert_as_before(root.path(), &dest);

        let run = SlideFolder::create(&dest).unwrap();
        write(run.path(), "slide_01.png", "fresh");
        let published = run.publish().unwrap();
        assert_eq!(read(&dest, "slide_01.png"), "fresh");
        drop(published);
        assert_as_before(root.path(), &dest);
    }

    #[test]
    fn a_first_run_that_fails_after_publishing_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let run = SlideFolder::create(&root.path().join("ABC123")).unwrap();
        write(run.path(), "slide_01.png", "fresh");
        drop(run.publish().unwrap());
        assert!(names(root.path()).is_empty());
    }

    #[test]
    fn a_kept_run_replaces_the_images_and_keeps_what_the_user_added() {
        let (root, dest) = saved_post();
        let run = SlideFolder::create(&dest).unwrap();
        let file = write(run.path(), "slide_01.jpg", "fresh");
        let published = run.publish().unwrap();
        assert_eq!(published.placed(&[file]), [dest.join("slide_01.jpg")]);
        // The user can add a file of the same name while the swap is open.
        write(&dest, "notes.txt", "newer note");
        published.keep();

        assert_eq!(names(root.path()), ["ABC123"]);
        assert_eq!(
            names(&dest),
            [
                RECORD,
                "mine",
                "notes (1).txt",
                "notes.txt",
                "slide_01.jpg",
                "slide_01.png",
                "slide_02.png"
            ]
        );
        assert_eq!(read(&dest, "notes (1).txt"), "note");
        assert_eq!(read(&dest, "notes.txt"), "newer note");
        assert_eq!(read(&dest.join("mine"), "deep.txt"), "deep");
    }

    #[test]
    fn a_crash_between_publish_and_keep_loses_nothing_of_the_users() {
        // Killed after both renames: the new images are in place, the earlier folder beside them.
        let (root, dest) = saved_post();
        let fresh = root.path().join("fresh");
        std::fs::create_dir(&fresh).unwrap();
        write(&fresh, "slide_01.png", "fresh");
        let _killed = publish_dir_retaining(&fresh, &dest).unwrap();
        drop(SlideFolder::create(&dest).unwrap());
        assert_eq!(names(root.path()), ["ABC123"]);
        assert_eq!(
            names(&dest),
            [
                "mine",
                "notes.txt",
                "slide_01 (1).png",
                "slide_01.png",
                "slide_02.png"
            ]
        );
        assert_eq!(read(&dest, "slide_01.png"), "fresh");
        assert_eq!(read(&dest, "slide_01 (1).png"), "earlier");

        // Killed between the two renames: only the earlier folder exists.
        let (root, dest) = saved_post();
        let fresh = root.path().join("fresh");
        std::fs::create_dir(&fresh).unwrap();
        let _killed = publish_dir_retaining(&fresh, &dest).unwrap();
        std::fs::remove_dir_all(&dest).unwrap();
        drop(SlideFolder::create(&dest).unwrap());
        assert_as_before(root.path(), &dest);
    }

    #[test]
    fn a_leftover_working_folder_is_not_trusted() {
        let root = tempfile::tempdir().unwrap();
        let leftover = root.path().join("ABC123.staging");
        std::fs::create_dir(&leftover).unwrap();
        write(&leftover, "ghost.png", "stale");
        let run = SlideFolder::create(&root.path().join("ABC123")).unwrap();
        assert!(names(run.path()).is_empty());
    }

    #[test]
    fn an_undo_that_did_not_finish_is_finished_and_never_taken_for_saved() {
        let (root, dest) = saved_post();
        let run = SlideFolder::create(&dest).unwrap();
        write(run.path(), "slide_01.png", "cancelled");
        let mut published = run.publish().unwrap();
        // As when the renames of the undo were refused: only the marker was written.
        published.decided = true;
        write(&dest, UNDO, "");
        write(&dest, "added.txt", "while it ran");
        drop(published);

        drop(SlideFolder::create(&dest).unwrap());
        assert_eq!(names(root.path()), ["ABC123"]);
        assert_eq!(read(&dest, "slide_01.png"), "earlier");
        assert_eq!(read(&dest, "added.txt"), "while it ran");
    }

    #[test]
    fn a_first_run_that_fails_keeps_what_the_user_added_meanwhile() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("ABC123");
        let run = SlideFolder::create(&dest).unwrap();
        write(run.path(), "slide_01.png", "fresh");
        let published = run.publish().unwrap();
        write(&dest, "added.txt", "mine");
        drop(published);
        assert_eq!(names(&dest), ["added.txt"]);
    }

    #[test]
    fn only_the_images_a_run_saved_and_nobody_changed_are_replaced() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("ABC123");
        for round in ["first", "second"] {
            let run = SlideFolder::create(&dest).unwrap();
            write(run.path(), "image_01.jpg", round);
            write(run.path(), "image_02.jpg", round);
            run.publish().unwrap().keep();
            if round == "first" {
                write(&dest, "image_02.jpg", "edited");
                write(&dest, "image_05.jpg", "mine");
                std::fs::create_dir(dest.join("slide_03")).unwrap();
            }
        }
        assert_eq!(
            names(&dest),
            [
                RECORD,
                "image_01.jpg",
                "image_02 (1).jpg",
                "image_02.jpg",
                "image_05.jpg",
                "slide_03"
            ]
        );
        assert_eq!(read(&dest, "image_01.jpg"), "second");
        assert_eq!(read(&dest, "image_02.jpg"), "second");
        assert_eq!(read(&dest, "image_02 (1).jpg"), "edited");
    }

    #[test]
    fn without_a_record_an_image_with_other_bytes_keeps_its_place_or_gets_a_number() {
        let (_root, dest) = saved_post();
        write(&dest, "slide_03.png", "mine");
        let run = SlideFolder::create(&dest).unwrap();
        write(run.path(), "slide_01.png", "earlier");
        write(run.path(), "slide_02.png", "fresh");
        run.publish().unwrap().keep();
        assert_eq!(
            names(&dest),
            [
                RECORD,
                "mine",
                "notes.txt",
                "slide_01.png",
                "slide_02 (1).png",
                "slide_02.png",
                "slide_03.png"
            ]
        );
        assert_eq!(read(&dest, "slide_02 (1).png"), "earlier");
        assert_eq!(read(&dest, "slide_03.png"), "mine");
    }
}
