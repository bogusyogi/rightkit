//! Atomic file writes, delegated to RightKit: temp file in the same directory, fsync,
//! rename over the target, directory fsync (`rightkit_fs::atomic`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::ProjectError;
use rightkit_fs::OwnedTemp;

pub use rightkit_fs::atomic::sync_dir;

static FFMPEG_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The temp an external encoder writes before `out` is published. Removes this `owner`'s temps in
/// that folder whose process was killed, then reserves a new one; dropping it removes what is left.
pub(crate) fn owned_ffmpeg_output(out: &Path, owner: &str) -> Result<OwnedTemp, ProjectError> {
    let dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    rightkit_fs::sweep_owned_temps(dir, owner)
        .map_err(|e| ProjectError::io(format!("sweeping {}", dir.display()), e.into()))?;
    OwnedTemp::create(out, owner).map_err(|e| {
        ProjectError::io(
            format!("reserving a temp beside {}", out.display()),
            e.into(),
        )
    })
}

/// Names the output in a prepared command. Nothing is written there: the render writes to an
/// owned temp instead.
pub(crate) fn ffmpeg_temp_path(out: &Path) -> Result<PathBuf, ProjectError> {
    let leaf = out
        .file_name()
        .ok_or_else(|| ProjectError::BadInput("output needs a file name".into()))?;
    let mut name = std::ffi::OsString::from(".");
    name.push(leaf);
    name.push(format!(
        ".rktmp-{}-{}-0",
        std::process::id(),
        FFMPEG_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(out.with_file_name(name))
}

/// Writes `bytes` to `path` so readers see either the old or the new content, never a mix.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), ProjectError> {
    rightkit_fs::atomic_write(path, bytes).map_err(|e| {
        ProjectError::io(
            format!("writing {}", path.display()),
            std::io::Error::other(e),
        )
    })
}

/// Excludes every other writer of a project's batch state, in this process or another (the
/// command line beside the running app), so one read-modify-write cannot drop another's change.
#[cfg(any(test, feature = "engine-commands"))]
pub(crate) fn lock_batch_state(
    root: &Path,
    wait: std::time::Duration,
) -> Result<rightkit_fs::FileLock, ProjectError> {
    std::fs::create_dir_all(root)
        .map_err(|e| ProjectError::io(format!("creating {}", root.display()), e))?;
    let path = root.join(".state.lock");
    rightkit_fs::FileLock::try_lock_with(&path, rightkit_fs::LockKind::Flock, wait).map_err(|e| {
        ProjectError::io(
            format!("locking {}", path.display()),
            std::io::Error::other(e),
        )
    })
}

/// A batch state file can arrive in an imported project, and its output key and cover path are
/// written and deleted: the key has to be one file name, the cover that name in the batch's own
/// covers folder. The render is only read, but a network path there would hand the person's sign-in
/// to whoever serves it.
#[cfg(any(test, feature = "engine-commands"))]
pub(crate) fn batch_names_stay_inside(
    id: &str,
    key: &str,
    cover: Option<&str>,
    output: Option<&str>,
) -> bool {
    !output.is_some_and(|path| path.starts_with(['/', '\\']) && path[1..].starts_with(['/', '\\']))
        && !key.contains(['/', '\\', ':', '\0'])
        && cover.is_none_or(|cover| {
            ["jpg", "png", "webp"]
                .iter()
                .any(|ext| cover == format!("exports/batches/{id}/covers/{key}.{ext}"))
        })
}

/// Whether `path`, named by a project, is a network or device location. Looking at one on Windows
/// contacts that server and can send it the person's sign-in, so it is judged by its text before
/// anything stats or opens it.
#[cfg(any(test, feature = "bundle", feature = "engine-commands"))]
pub(crate) fn on_network(path: &str) -> bool {
    rightkit_fs::is_network_text(&rightkit_fs::fold_path_text(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_fs::atomic::TEMP_MARKER;
    use std::fs;

    #[test]
    fn replaces_content_and_leaves_no_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.json");
        atomic_write(&p, b"one").unwrap();
        atomic_write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.json".to_string()]);
    }

    #[test]
    fn failed_write_keeps_old_content() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.json");
        atomic_write(&p, b"old").unwrap();
        // A directory occupying the target path makes the final rename fail.
        let blocked = d.path().join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("x"), b"x").unwrap();
        assert!(atomic_write(&blocked, b"new").is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
        let leftovers = fs::read_dir(d.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(TEMP_MARKER)
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    /// A still render removes what a killed one left, and nothing else. The sweep runs before
    /// ffmpeg, so missing tools are enough to show it.
    #[cfg(unix)]
    #[test]
    fn a_still_render_removes_only_the_temp_a_killed_one_left() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("still.mp4");
        let reserved =
            rightkit_fs::OwnedTemp::create(&out, "rightkit-video-project:still").unwrap();
        let leftover = reserved.path().to_path_buf();
        std::mem::forget(reserved);
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let mut record = leftover.clone().into_os_string();
        record.push(".rkowner");
        let text = fs::read_to_string(&record).unwrap().replace(
            &format!("pid={}\n", std::process::id()),
            &format!("pid={dead}\n"),
        );
        // Removal needs all three; Windows records no boot session, and some containers no machine.
        let removable = ["\nhost=", "\nmachine=", "\nboot="]
            .iter()
            .all(|field| text.contains(field));
        fs::write(&record, text).unwrap();
        let unrecorded = d.path().join(format!(".still.mp4.rktmp-{dead}-0-0"));
        fs::write(&unrecorded, b"x").unwrap();

        let tools = crate::tools::MediaTools {
            ffmpeg: d.path().join("no-ffmpeg"),
            ffprobe: d.path().join("no-ffprobe"),
        };
        assert!(crate::still::still_to_clip(
            &tools,
            &d.path().join("image.png"),
            &out,
            rightkit_timeline::Fps { num: 30, den: 1 },
            1,
            Default::default(),
        )
        .is_err());

        assert_eq!(leftover.exists(), !removable);
        assert!(unrecorded.exists());
        // A kept temp keeps its record.
        let files = if removable { 1 } else { 3 };
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), files);
    }

    #[test]
    fn batch_state_has_one_writer_at_a_time() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("exports").join("batches");
        let first = lock_batch_state(&root, std::time::Duration::ZERO).unwrap();
        assert!(lock_batch_state(&root, std::time::Duration::ZERO).is_err());
        drop(first);
        assert!(lock_batch_state(&root, std::time::Duration::ZERO).is_ok());
    }

    #[test]
    fn a_batch_cannot_name_a_cover_or_key_outside_its_folder() {
        let own = "exports/batches/b1/covers/main__youtube.jpg";
        assert!(batch_names_stay_inside(
            "b1",
            "main__youtube",
            Some(own),
            Some("exports/renders/a.mp4")
        ));
        assert!(batch_names_stay_inside("b1", "main__youtube", None, None));
        for output in [r"\\host\share\a.mp4", "//host/share/a.mp4"] {
            assert!(!batch_names_stay_inside(
                "b1",
                "main__youtube",
                None,
                Some(output)
            ));
        }
        for cover in [
            "project.json",
            "exports/batches/b1/covers/../../../../project.json",
            "C:/Users/someone/notes.txt",
            "exports/batches/b2/covers/main__youtube.jpg",
        ] {
            assert!(
                !batch_names_stay_inside("b1", "main__youtube", Some(cover), None),
                "{cover}"
            );
        }
        let climbing = "../../x__youtube";
        let cover = format!("exports/batches/b1/covers/{climbing}.jpg");
        assert!(!batch_names_stay_inside("b1", climbing, Some(&cover), None));
    }
}
