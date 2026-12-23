//! The folder a post's images are saved in, `<output>/<name>`, replaced as a whole.
//!
//! [`SlideFolder`] is where a run writes: a sibling folder, so that a cancelled or failed run never
//! touches the images an earlier run saved. [`SlideFolder::publish`] puts the finished folder in
//! place and keeps the earlier one beside it until [`PublishedSlides::keep`]; without `keep` the
//! earlier folder comes back. `keep` first moves over what is not this crate's: files the user added.
//!
//! The swap is [`rightkit_fs::publish_dir_retaining`], so a crash between publish and `keep` leaves
//! both folders on disk, and the next run for the same post settles them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use rightkit_fs::{pending_retained, publish_dir_retaining, FsError, RetainedPublish};

use crate::extraction::remove_dir_all_retrying;

/// Working folders of the runs that are alive in this process: a leftover is any other.
static LIVE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
/// Held from a publish to its decision, so that two runs for one post never settle each other.
static DECIDE: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run's working folder for the images of one post. Dropping it removes the working folder only.
pub struct SlideFolder {
    dest: PathBuf,
    working: PathBuf,
}

impl SlideFolder {
    /// Starts a run for the folder `dest`. `dest` stays as it is; a swap that a crash left undecided
    /// is settled first.
    pub fn create(dest: &Path) -> Result<Self, FsError> {
        {
            let _deciding = lock(&DECIDE);
            settle(dest)?;
        }
        let name = dest
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let working = {
            let mut live = lock(&LIVE);
            let live = live.get_or_insert_with(HashSet::new);
            let mut working = dest.with_file_name(format!("{name}.staging"));
            let mut next = 2u32;
            while !live.insert(working.clone()) {
                working = dest.with_file_name(format!("{name}.staging-{next}"));
                next += 1;
            }
            working
        };
        let folder = Self {
            dest: dest.to_path_buf(),
            working,
        };
        // A leftover of an interrupted run is never trusted.
        remove_dir_all_retrying(&folder.working)
            .and_then(|()| std::fs::create_dir_all(&folder.working))
            .map_err(|source| FsError::Io {
                path: folder.working.clone(),
                source,
            })?;
        Ok(folder)
    }

    /// Where this run writes its images.
    pub fn path(&self) -> &Path {
        &self.working
    }

    /// Puts the images in place at the folder's own name. On an error the earlier folder is there
    /// as before.
    pub fn publish(self) -> Result<PublishedSlides, FsError> {
        let deciding = lock(&DECIDE);
        settle(&self.dest)?;
        let earlier = match rightkit_fs::transient::retry_transient_fs(|| {
            publish_dir_retaining(&self.working, &self.dest)
        }) {
            Ok(published) => published.previous().is_some().then_some(published),
            // The new folder is in place; only its survival of a power loss is not certain.
            Err(error) if error.target_replaced() => {
                tracing::warn!(
                    target: "rightkit_media_fetch::slide_folder",
                    path = %self.dest.display(),
                    error = %error,
                    "image folder published, but not synced"
                );
                pending_retained(&self.dest)?
            }
            Err(error) => return Err(error),
        };
        Ok(PublishedSlides {
            dest: self.dest.clone(),
            earlier,
            decided: false,
            _deciding: deciding,
        })
    }
}

impl Drop for SlideFolder {
    fn drop(&mut self) {
        if let Err(error) = remove_dir_all_retrying(&self.working) {
            tracing::warn!(
                target: "rightkit_media_fetch::slide_folder",
                path = %self.working.display(),
                error = %error,
                "working folder not removed; the next run for this post removes it"
            );
        }
        if let Some(live) = lock(&LIVE).as_mut() {
            live.remove(&self.working);
        }
    }
}

/// A post's images in place, with the earlier folder kept aside. Dropping this without
/// [`keep`](Self::keep) puts the earlier folder back, or removes the new one when there was none.
#[must_use = "dropping this puts the earlier images back"]
pub struct PublishedSlides {
    dest: PathBuf,
    earlier: Option<RetainedPublish>,
    decided: bool,
    _deciding: MutexGuard<'static, ()>,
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
        if let Some(earlier) = self.earlier.take() {
            if let Err(error) = finish(earlier) {
                // Nothing is lost: the earlier folder stays beside this one until the next run.
                tracing::warn!(
                    target: "rightkit_media_fetch::slide_folder",
                    path = %self.dest.display(),
                    error = %error,
                    "earlier image folder not cleared; the next run for this post retries it"
                );
            }
        }
    }
}

impl Drop for PublishedSlides {
    fn drop(&mut self) {
        if self.decided {
            return;
        }
        let undone = match self.earlier.take() {
            Some(earlier) => {
                let kept = earlier.previous().map(Path::to_path_buf);
                earlier
                    .rollback()
                    .map_err(|error| (error.to_string(), kept))
            }
            None => remove_dir_all_retrying(&self.dest).map_err(|error| (error.to_string(), None)),
        };
        if let Err((error, kept)) = undone {
            tracing::error!(
                target: "rightkit_media_fetch::slide_folder",
                path = %self.dest.display(),
                earlier = %kept.unwrap_or_default().display(),
                error = %error,
                "a run that failed could not undo its image folder"
            );
        }
    }
}

/// Decides a swap that a crash left open. With a folder in place the new images are complete, so
/// they stay; without one the crash hit between the two renames, so the earlier folder returns.
fn settle(dest: &Path) -> Result<(), FsError> {
    let Some(open) = pending_retained(dest)? else {
        return Ok(());
    };
    if std::fs::symlink_metadata(dest).is_ok() {
        finish(open)
    } else {
        open.rollback()
    }
}

/// Moves what the user added from the earlier folder to the new one, then removes the earlier one.
/// On any error the earlier folder keeps what was not moved.
fn finish(published: RetainedPublish) -> Result<(), FsError> {
    if let Some(earlier) = published.previous() {
        let unread = |source| FsError::Io {
            path: earlier.to_path_buf(),
            source,
        };
        for entry in std::fs::read_dir(earlier).map_err(unread)? {
            let entry = entry.map_err(unread)?;
            if !is_replaceable(&entry.file_name()) {
                move_in(&entry.path(), published.dest())?;
            }
        }
    }
    published.commit()
}

/// A name this crate gives an image (`slide_01.png`, `image_01.jpg`), or one the file manager makes
/// by itself. Everything else in the folder is the user's.
fn is_replaceable(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    if matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini") {
        return true;
    }
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "png"));
    let Some(number) = stem
        .strip_prefix("slide_")
        .or_else(|| stem.strip_prefix("image_"))
    else {
        return false;
    };
    number.len() >= 2
        && number.bytes().all(|b| b.is_ascii_digit())
        && matches!(extension, "png" | "jpg" | "jpeg" | "webp" | "gif")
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
            ["mine", "notes (1).txt", "notes.txt", "slide_01.jpg"]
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
        assert_eq!(names(&dest), ["mine", "notes.txt", "slide_01.png"]);
        assert_eq!(read(&dest, "slide_01.png"), "fresh");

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
    fn a_leftover_working_folder_is_not_trusted_and_a_live_one_is_not_touched() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("ABC123");
        let leftover = root.path().join("ABC123.staging");
        std::fs::create_dir(&leftover).unwrap();
        write(&leftover, "ghost.png", "stale");

        let first = SlideFolder::create(&dest).unwrap();
        assert!(names(first.path()).is_empty());
        write(first.path(), "slide_01.png", "first");
        let second = SlideFolder::create(&dest).unwrap();
        assert_ne!(first.path(), second.path());
        assert_eq!(read(first.path(), "slide_01.png"), "first");
    }

    #[test]
    fn only_names_this_crate_gives_are_replaceable() {
        for name in [
            "slide_01.png",
            "image_12.webp",
            "slide_100.jpg",
            "slide_03",
            ".DS_Store",
        ] {
            assert!(is_replaceable(name.as_ref()), "{name}");
        }
        for name in [
            "slide_01.txt",
            "slide_01 copy.png",
            "slide_.png",
            "slides",
            "photo.png",
        ] {
            assert!(!is_replaceable(name.as_ref()), "{name}");
        }
    }
}
