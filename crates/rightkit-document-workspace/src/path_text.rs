//! Paths read by their text alone, for checks that have to run before the disk is looked at:
//! looking at a network path contacts its server, which on Windows can send it the user's login.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// `path` by its text alone: whether it names a network or device location (two leading slashes
/// in any mix), and its components with the Windows long-form prefix folded away.
pub(crate) fn read_text(path: &str) -> (bool, Vec<String>) {
    let mut text = path.replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if rest
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("UNC\\"))
        {
            text = format!(r"\\{}", &rest[4..]);
        // Only the exact long form: Windows would resolve a `..` in `//?/C:/../UNC/server`.
        } else if path.starts_with(r"\\?\") && rest.as_bytes().get(1) == Some(&b':') {
            text = rest.to_string();
        }
    }
    let network = text.starts_with(r"\\") || text.starts_with(r"\??\");
    let parts = text.trim_end_matches('\\').split('\\').map(str::to_string);
    (network, parts.collect())
}

/// Whether one [`read_text`] component could climb out of the folder before it.
pub(crate) fn climbs(component: &str) -> bool {
    component.trim_end_matches(' ') == ".."
}

/// Whether two [`read_text`] components name the same entry, folding case where the system does.
fn same_component((a, b): (&String, &String)) -> bool {
    let fold = cfg!(any(windows, target_os = "macos"));
    a == b || fold && a.to_lowercase() == b.to_lowercase()
}

/// Whether two paths spell the same folder, by text only.
pub(crate) fn same_folder(a: &str, b: &str) -> bool {
    let (_, a) = read_text(a);
    let (_, b) = read_text(b);
    a.len() == b.len() && a.iter().zip(&b).all(same_component)
}

/// What follows the folder `root` in `path`, by text only; `None` when `path` is elsewhere or
/// holds a `..` that could climb back out.
pub(crate) fn text_below(root: &str, path: &str) -> Option<String> {
    let (_, root) = read_text(root);
    let (_, path) = read_text(path);
    if path.len() <= root.len()
        || path.iter().any(|c| climbs(c))
        || !root.iter().zip(&path).all(same_component)
    {
        return None;
    }
    Some(path[root.len()..].join("/"))
}

/// The form a grant records for a network path's display text (Windows canonical paths are long
/// form), so the grant can be looked up without resolving the path.
pub(crate) fn recorded_form(display: &str) -> PathBuf {
    if cfg!(windows) {
        if let Some(rest) = display.strip_prefix(r"\\") {
            if !rest.starts_with(['?', '.']) {
                return PathBuf::from(format!(r"\\?\UNC\{rest}"));
            }
        }
    }
    PathBuf::from(display)
}

/// More links on one path than any system follows.
const MAX_LINKS: usize = 64;

/// Whether every link on the way to `path`, `path` itself included, stays on this computer or leads
/// to a network place that `allowed` accepts. Each link (on Windows a junction too) is read and
/// followed here by its text, so no server is contacted; ask before anything resolves `path`.
/// `allowed` gets the network path the link leads to, with what follows the link in `path`.
pub(crate) fn links_allowed(path: &Path, allowed: &dyn Fn(&str) -> bool) -> bool {
    // Windows takes a `..` out of the text before it looks at the disk; `absolute` does the same.
    let Ok(path) = std::path::absolute(path) else {
        return true; // An empty path: nothing can be looked at.
    };
    let parts = |path: &Path| -> Vec<(bool, OsString)> {
        let named = |c: Component<'_>| (matches!(c, Component::Normal(_)), c.as_os_str().into());
        path.components().rev().map(named).collect()
    };
    let mut left = parts(&path);
    let mut done = PathBuf::new();
    let mut links = 0;
    while let Some((named, part)) = left.pop() {
        if part == ".." {
            done.pop();
            continue;
        }
        // A stream (`name:stream`) is no document, and could read as a drive letter here.
        if cfg!(windows) && named && part.to_string_lossy().contains(':') {
            return false;
        }
        done.push(&part);
        if !named {
            continue;
        }
        let Ok(target) = std::fs::read_link(&done) else {
            continue;
        };
        links += 1;
        let mut whole = target.clone();
        whole.extend(left.iter().rev().map(|(_, part)| part));
        let whole = whole.to_string_lossy();
        if links > MAX_LINKS || (read_text(&whole).0 && !is_volume(&whole) && !allowed(&whole)) {
            return false;
        }
        done.pop();
        left.extend(parts(&target));
    }
    true
}

/// A disk of this computer that a junction names by its id.
fn is_volume(path: &str) -> bool {
    path.get(..11)
        .is_some_and(|start| start.eq_ignore_ascii_case(r"\\?\Volume{"))
}

#[cfg(all(test, unix))]
mod link_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A link to a share is told apart by its text on every system.
    const SHARE: &str = "//evil/share";

    #[test]
    fn a_link_to_a_share_is_seen_wherever_it_lies_on_the_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.md"), "x").unwrap();
        symlink(SHARE, root.join("sub/share")).unwrap();
        symlink("sub/share", root.join("second")).unwrap();
        symlink("sub", root.join("local")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        let none = |_: &str| false;
        for closed in [
            "sub/share",
            "sub/share/x/b.md",
            "second/b.md",
            "local/share",
            "sub/../local/../second",
            "loop",
        ] {
            assert!(!links_allowed(&root.join(closed), &none), "{closed}");
        }
        for open in ["sub/a.md", "local/a.md", "local", "missing/b.md"] {
            assert!(links_allowed(&root.join(open), &none), "{open}");
        }
        let asked = |target: &str| target == "//evil/share/x/b.md";
        assert!(links_allowed(&root.join("second/x/b.md"), &asked));
    }

    #[test]
    fn a_junction_to_a_local_disk_is_not_the_network() {
        assert!(is_volume(r"\\?\Volume{0a1b}\docs"));
        assert!(!is_volume(r"\\?\UNC\server\share"));
        assert!(!is_volume(r"\\server\share"));
    }
}
