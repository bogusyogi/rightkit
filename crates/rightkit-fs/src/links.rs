//! Links read, not followed: whether a path would lead onto the network.
//!
//! On Windows, looking at `\\server\share` contacts that server and can send it the user's login.
//! `canonicalize` and `metadata` follow a link there before a caller can judge where it leads.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// `path` by its text alone, for checks that run before the disk is asked: backslashes only, and the
/// Windows long-form prefix of a drive or a share folded away.
pub fn fold_path_text(path: &str) -> String {
    let text = path.replace('/', "\\");
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if rest
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("UNC\\"))
        {
            return format!(r"\\{}", &rest[4..]);
        }
        // Only the exact long form: Windows would resolve a `..` in `//?/C:/../UNC/server`.
        // A letter before the colon: `\\?\::{GUID}` names a shell place, not a drive.
        if path.starts_with(r"\\?\")
            && matches!(rest.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
        {
            return rest.to_string();
        }
    }
    text
}

/// Whether a path, as [`fold_path_text`] gives it, names a network or device location.
pub fn is_network_text(folded: &str) -> bool {
    folded.starts_with(r"\\") || folded.starts_with(r"\??\")
}

/// More links on one path than any system follows.
const MAX_LINKS: usize = 64;

/// Whether every link on the way to `path`, `path` itself included, stays on this computer or leads
/// to a network place that `allowed` accepts. Ask it before anything resolves `path`.
///
/// Each link (on Windows a junction too) is read and followed by its text, so no server is
/// contacted. `allowed` gets the network path the link leads to, with what follows the link in
/// `path`. `path` itself is not judged: a caller refuses a network `path` first.
///
/// `false` also for a chain of more than 64 links and, on Windows, for what this reading cannot
/// follow surely: a stream (`name:stream`), a name that ends in a dot or space, and a relative link
/// with `..` behind a name or behind another link.
pub fn links_allowed(path: &Path, allowed: &dyn Fn(&str) -> bool) -> bool {
    // Windows takes a `..` out of the text before it looks at the disk; `absolute` does the same.
    let Ok(path) = std::path::absolute(path) else {
        return true; // An empty path: nothing can be looked at.
    };
    let mut left = parts(&path);
    let mut done = PathBuf::new();
    let mut links = 0;
    while let Some((named, part)) = left.pop() {
        if part == ".." {
            done.pop();
            continue;
        }
        if cfg!(windows) && named && unclear_name(&part.to_string_lossy()) {
            return false;
        }
        done.push(&part);
        if !named {
            continue;
        }
        let Ok(target) = std::fs::read_link(&done) else {
            continue;
        };
        if cfg!(windows) && unclear_link(&target, links > 0) {
            return false;
        }
        links += 1;
        let mut whole = target.clone();
        whole.extend(left.iter().rev().map(|(_, part)| part));
        let whole = whole.to_string_lossy();
        if links > MAX_LINKS || (is_network(&whole) && !allowed(&whole)) {
            return false;
        }
        done.pop();
        left.extend(parts(&target));
    }
    true
}

/// The components of `path`, last first, each with whether it is a plain name.
fn parts(path: &Path) -> Vec<(bool, OsString)> {
    path.components()
        .rev()
        .map(|c| (matches!(c, Component::Normal(_)), c.as_os_str().into()))
        .collect()
}

/// A name Windows may read as another one, or as a drive letter.
fn unclear_name(name: &str) -> bool {
    name.contains(':') || name.ends_with(['.', ' '])
}

/// A link target that Windows resolves in a way its text does not show: a kernel path
/// (`\Device\Mup\server`), or `..` taken from a folder that was itself reached through a link.
fn unclear_link(target: &Path, behind_link: bool) -> bool {
    let mut names = target.components().filter_map(|c| match c {
        Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
        _ => None,
    });
    let kernel = target.has_root()
        && !target.is_absolute()
        && names.next().is_some_and(|first| {
            ["device", "??", "global??", "dosdevices", "sessions"].contains(&first.as_str())
        });
    let mut after_name = false;
    let climbs = target.components().any(|c| {
        after_name |= matches!(c, Component::Normal(_));
        c == Component::ParentDir && (after_name || behind_link)
    });
    kernel || climbs
}

/// Whether a link's target lies on the network. A junction may name a disk of this computer by its
/// id, which [`is_network_text`] takes for a device.
fn is_network(target: &str) -> bool {
    let volume = target
        .get(..11)
        .is_some_and(|start| start.eq_ignore_ascii_case(r"\\?\Volume{"));
    is_network_text(&fold_path_text(target)) && !volume
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_junction_to_a_local_disk_is_not_the_network() {
        for local in [
            r"\\?\C:\docs",
            r"\\?\Volume{0a1b}\docs",
            r"C:\docs",
            "docs",
            "/docs",
        ] {
            assert!(!is_network(local), "{local}");
        }
        for network in [
            r"\\server\share",
            "//server/share",
            r"\\?\UNC\server\share",
            r"\??\UNC\server\share",
            "//?/C:/../UNC/server/share",
        ] {
            assert!(is_network(network), "{network}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_share_is_seen_wherever_it_lies_on_the_path() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.md"), "x").unwrap();
        // A link to a share is told apart by its text on every system.
        symlink("//evil/share", root.join("sub/share")).unwrap();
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
}
