//! Path checks for a project. Each caller-named path passes the text check before the disk is asked.
//!
//! On Windows, `is_file()` on `\\server\share\..` contacts that server, so the text is judged first.
//! A path that is rooted but has no drive (`\x.html`) is not absolute, yet joining it onto a folder
//! replaces the folder; [`resolve_inside`] refuses it along with drive and share prefixes.

use super::ProjectError;
use std::path::{Component, Path, PathBuf};

/// True for a path Windows reads as a network or device path: two leading slashes in any mix
/// (`\\server\share`, `//server/share`, `\/server`, `\\?\UNC\..`, `\\.\..`), or `\??\`. The one exception
/// is a drive path in its long form (`\\?\C:\..`), which canonicalisation returns on Windows.
pub fn is_network_or_device(raw: &str) -> bool {
    let slash = |c: char| c == '/' || c == '\\';
    if raw.chars().take_while(|c| slash(*c)).count() < 2 {
        return raw.starts_with(slash) && raw.get(1..3) == Some("??");
    }
    !matches!(
        raw.strip_prefix(r"\\?\").map(str::as_bytes),
        Some([drive, b':', b'\\', ..]) if drive.is_ascii_alphabetic()
    )
}

/// Refuses a network or device path named by the caller, by its text, before any disk access.
pub fn refuse_network(key: &'static str, raw: &str) -> Result<(), ProjectError> {
    if is_network_or_device(raw.trim()) {
        Err(ProjectError::NetworkPath { key })
    } else {
        Ok(())
    }
}

/// A relative path under `root`, or `None` when it would leave `root`.
///
/// The text after any `?` or `#` is dropped first. `None` for an absolute path, a rooted path
/// (`\x`, `/x`), a drive or share prefix, a `..` component, or a network or device path.
pub fn resolve_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().split(['?', '#']).next().unwrap_or("");
    if is_network_or_device(rel) {
        return None;
    }
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return None;
    }
    Some(root.join(p))
}

/// True when `p` exists and its real path, with symlinks followed, lies under `root_real`, the real
/// path of the project folder. A lexically inside name can be a link out of the folder.
pub fn real_inside(root_real: &Path, p: &Path) -> bool {
    p.canonicalize()
        .is_ok_and(|real| real.starts_with(root_real))
}

/// A URL that names a remote resource: `http:`, `https:` or protocol-relative `//`.
pub fn is_remote(src: &str) -> bool {
    let s = src.trim().to_ascii_lowercase();
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("//")
}

/// A remote GSAP build: a remote URL that contains `gsap` and `gsap.min.js`. A plan does not
/// warn about one, because the host's loopback server serves its bundled copy in its place.
pub fn is_bundled_gsap(src: &str) -> bool {
    let s = src.to_ascii_lowercase();
    is_remote(&s) && s.contains("gsap") && s.contains("gsap.min.js")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_slash_form_of_a_network_path_is_refused() {
        for raw in [
            r"\\server\share\x.html",
            "//server/share/x.html",
            r"\/server\share",
            r"\\?\UNC\server\share",
            r"\\.\COM1",
            r"\??\C:\x",
        ] {
            assert!(is_network_or_device(raw), "{raw}");
            assert!(refuse_network("project_dir", raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn an_ordinary_or_long_form_drive_path_is_not_a_network_path() {
        for raw in [
            "/work/project",
            r"C:\work\project",
            r"\\?\C:\work\project",
            "rel/x",
        ] {
            assert!(!is_network_or_device(raw), "{raw}");
        }
    }

    #[test]
    fn an_absolute_parent_or_network_name_is_not_inside_the_root() {
        let root = Path::new("/projects/one");
        for rel in ["/x.html", "../x.html", "a/../../x.html", "//s/x.html"] {
            assert_eq!(resolve_inside(root, rel), None, "{rel}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_a_rooted_or_drive_or_share_name_is_not_inside_the_root() {
        let root = Path::new(r"C:\projects\one");
        for rel in [r"\\x.html", r"\x.html", "C:x.html", r"\\s\share\x.html"] {
            assert_eq!(resolve_inside(root, rel), None, "{rel}");
        }
    }

    #[test]
    fn a_plain_relative_name_resolves_under_the_root_and_drops_the_query() {
        let root = Path::new("/projects/one");
        assert_eq!(
            resolve_inside(root, " sub/index.html?v=2#top "),
            Some(root.join("sub/index.html"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_folder_is_not_inside_it() {
        let outside = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.html");
        std::fs::write(&secret, "x").unwrap();
        let link = root.path().join("link.html");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let root_real = root.path().canonicalize().unwrap();
        assert!(!real_inside(&root_real, &link));
        let own = root.path().join("own.html");
        std::fs::write(&own, "x").unwrap();
        assert!(real_inside(&root_real, &own));
    }

    #[test]
    fn remote_and_bundled_gsap_urls_are_recognised() {
        assert!(is_remote("https://cdn.example/x.js"));
        assert!(is_remote("//cdn.example/x.js"));
        assert!(!is_remote("lib/x.js"));
        assert!(is_bundled_gsap("https://cdn.example/gsap/3.12/gsap.min.js"));
        assert!(!is_bundled_gsap("https://cdn.example/other.min.js"));
    }
}
