//! Which links may sit on a path through a project folder. A project can come from someone else, so
//! a link planted in it must not steer a read or a replace to a place outside it.
//!
//! Built in test builds as well as with `render-qa`, so its tests run without cargo features. Each
//! answer is a check at one moment, not a lock against a process changing the folder meanwhile.

use std::io;
use std::path::{Path, PathBuf};

/// A symbolic link or, on Windows, a junction. An absent name is not a link.
fn is_link(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The first link below `root` on the way to `target`, `target` itself included, wherever it
/// leads. `root` and what is above it are not judged. `target` must be written as below `root`.
pub(crate) fn link_below(root: &Path, target: &Path) -> io::Result<Option<PathBuf>> {
    let rest = target
        .strip_prefix(root)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let mut at = root.to_path_buf();
    for part in rest.components() {
        at.push(part);
        if is_link(&at)? {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

/// The first link on `path` that sits inside `project` and leads out of it, or nowhere. `path` may
/// lie anywhere: links outside the project are the caller's own and are not judged. A host checks
/// a captions file with this before it reads one into a request or a response.
pub fn link_leading_out(project: &Path, path: &Path) -> io::Result<Option<PathBuf>> {
    let project = std::path::absolute(project)?;
    let mut at = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        at.push(part);
        if !matches!(part, std::path::Component::Normal(_)) || !is_link(&at)? {
            continue;
        }
        let planted = at
            .parent()
            .is_some_and(|parent| rightkit_fs::is_within(&project, parent));
        if planted && !rightkit_fs::is_within(&project, &at) {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A symlink on Unix; on Windows a junction, which needs no privilege.
    fn dir_link(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap()
            .status
            .success());
    }

    /// `project/renders` and an `outside` folder holding a file.
    fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let project = t.path().join("project");
        let outside = t.path().join("outside");
        fs::create_dir_all(project.join("renders")).unwrap();
        fs::create_dir_all(outside.join("youtube")).unwrap();
        fs::write(outside.join("x.srt"), b"private").unwrap();
        (t, project, outside)
    }

    #[test]
    fn a_linked_exports_folder_is_refused_before_anything_in_it_is_replaced() {
        let (_t, project, outside) = tree();
        let exports = project.join("exports");
        let youtube = exports.join("youtube");
        assert_eq!(link_below(&project, &youtube).unwrap(), None);
        dir_link(&outside, &exports);
        assert_eq!(
            link_below(&project, &youtube).unwrap(),
            Some(exports.clone())
        );
        let zip = exports.join("youtube.zip");
        assert_eq!(link_below(&project, &zip).unwrap(), Some(exports));
    }

    #[test]
    fn a_linked_platform_folder_is_refused_even_when_it_stays_inside() {
        let (_t, project, _outside) = tree();
        let youtube = project.join("exports").join("youtube");
        fs::create_dir(project.join("exports")).unwrap();
        dir_link(&project.join("renders"), &youtube);
        assert_eq!(link_below(&project, &youtube).unwrap(), Some(youtube));
    }

    #[test]
    fn a_project_opened_through_a_link_is_not_refused() {
        let (t, project, _outside) = tree();
        let alias = t.path().join("alias");
        dir_link(&project, &alias);
        let youtube = alias.join("exports").join("youtube");
        assert_eq!(link_below(&alias, &youtube).unwrap(), None);
        let srt = alias.join("renders").join("x.srt");
        assert_eq!(link_leading_out(&alias, &srt).unwrap(), None);
        assert_eq!(link_leading_out(&project, &srt).unwrap(), None);
    }

    #[test]
    fn captions_behind_a_folder_link_out_of_the_project_are_refused() {
        let (_t, project, outside) = tree();
        let link = project.join("subs");
        dir_link(&outside, &link);
        assert_eq!(
            link_leading_out(&project, &link.join("x.srt")).unwrap(),
            Some(link)
        );
    }

    #[test]
    fn captions_named_outside_the_project_or_linked_within_it_are_allowed() {
        let (_t, project, outside) = tree();
        assert_eq!(
            link_leading_out(&project, &outside.join("x.srt")).unwrap(),
            None
        );
        let alias = project.join("subs");
        dir_link(&project.join("renders"), &alias);
        assert_eq!(
            link_leading_out(&project, &alias.join("x.srt")).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_that_is_a_link_out_or_nowhere_is_refused() {
        let (t, project, outside) = tree();
        let srt = project.join("renders").join("x.srt");
        std::os::unix::fs::symlink(outside.join("x.srt"), &srt).unwrap();
        assert_eq!(link_leading_out(&project, &srt).unwrap(), Some(srt.clone()));
        let dangling = project.join("renders").join("y.srt");
        std::os::unix::fs::symlink(t.path().join("gone"), &dangling).unwrap();
        assert_eq!(
            link_leading_out(&project, &dangling).unwrap(),
            Some(dangling)
        );
    }
}
