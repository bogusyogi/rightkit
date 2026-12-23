//! The one decision on the text of a path that came from outside, taken before the disk is asked.
//!
//! On Windows, looking at `\\server\share` contacts that server and can send it the user's login.
//! A network path is therefore accepted only when it is, or lies below, a root the user enrolled
//! in the installation registry. Device paths are never accepted. Only text is compared: no path,
//! enrolled or asked for, is looked at here.

/// Why a path was refused.
pub(crate) const REFUSED: &str =
    "network and device paths are not accepted unless the repository is enrolled";

enum Kind {
    Local,
    /// Server, share and the components below them.
    Network(Vec<String>),
    Refused,
}

/// A drive path and a relative path are local. A mapped drive letter is a drive path here, although
/// `canonicalize` later names its share.
fn kind(raw: &str) -> Kind {
    let text = raw.replace('/', "\\");
    if text.starts_with(r"\??\") {
        return Kind::Refused;
    }
    if !text.starts_with(r"\\") {
        return Kind::Local;
    }
    // The long form of a drive path, as `canonicalize` returns it on Windows.
    if matches!(
        raw.strip_prefix(r"\\?\").map(str::as_bytes),
        Some([drive, b':', b'\\', ..]) if drive.is_ascii_alphabetic()
    ) {
        return Kind::Local;
    }
    let long_network = text
        .get(..8)
        .is_some_and(|head| head.eq_ignore_ascii_case(r"\\?\UNC\"));
    let rest = &text[if long_network { 8 } else { 2 }..];
    // `\\.\..` and every other `\\?\..` form name devices; an empty server is three slashes.
    if matches!(rest.split('\\').next(), Some("" | "." | "?")) {
        return Kind::Refused;
    }
    let mut parts = Vec::new();
    for part in rest.split('\\').filter(|part| !matches!(*part, "" | ".")) {
        // Windows drops trailing dots and spaces, so `.. ` climbs as `..` does.
        if part.trim_end_matches(['.', ' ']).is_empty() {
            return Kind::Refused;
        }
        parts.push(if cfg!(windows) {
            part.to_lowercase()
        } else {
            part.to_owned()
        });
    }
    if parts.len() < 2 {
        return Kind::Refused;
    }
    Kind::Network(parts)
}

/// `enrolled_roots` is asked only for a network path.
fn decide(raw: &str, enrolled_roots: impl FnOnce() -> Vec<String>) -> bool {
    match kind(raw) {
        Kind::Local => true,
        Kind::Refused => false,
        Kind::Network(asked) => enrolled_roots().iter().any(
            |root| matches!(kind(root), Kind::Network(root) if asked.starts_with(root.as_slice())),
        ),
    }
}

/// Whether a path from outside may be looked at. A registry that cannot be read enrolls nothing.
pub(crate) fn accepted(raw: &str) -> bool {
    decide(raw, || {
        crate::authorization::load_installation_registry()
            .map(|registry| {
                registry
                    .bindings()
                    .iter()
                    .map(|binding| binding.root.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enrolled() -> Vec<String> {
        vec![
            r"C:\code\repo".to_owned(),
            r"\\name.invalid\share\repo".to_owned(),
        ]
    }

    #[test]
    fn an_enrolled_share_is_accepted_in_every_slash_form() {
        for raw in [
            r"\\name.invalid\share\repo",
            r"\\name.invalid\share\repo\",
            r"\\name.invalid\share\repo\src\a.rs",
            "//name.invalid/share/repo",
            r"\/name.invalid\share\repo",
            r"/\name.invalid\share\repo",
            r"\\?\UNC\name.invalid\share\repo",
            r"\\?\unc\name.invalid\share\repo",
            "//?/UNC/name.invalid/share/repo",
        ] {
            assert!(decide(raw, enrolled), "{raw}");
        }
        let long = || vec![r"\\?\UNC\name.invalid\share\repo".to_owned()];
        assert!(decide(r"\\name.invalid\share\repo", long));
        if cfg!(windows) {
            assert!(decide(r"\\NAME.INVALID\Share\Repo", enrolled));
        }
    }

    #[test]
    fn a_network_path_that_is_not_below_an_enrolled_root_is_refused() {
        for raw in [
            r"\\name.invalid\share",
            r"\\name.invalid\share2\repo",
            r"\\name.invalid\share-other\repo",
            r"\\name.invalid\share\repo2",
            r"\\name.invalid\share\repo-other",
            r"\\other.invalid\share\repo",
            r"\\name.invalid\share\repo\..\other",
            r"\\name.invalid\share\repo\..",
            r"\\name.invalid\share\repo\.. \other",
            "//name.invalid/share/repo/../other",
            r"\\\name.invalid\share\repo",
        ] {
            assert!(!decide(raw, enrolled), "{raw}");
        }
    }

    #[test]
    fn a_device_path_is_refused_whatever_is_enrolled() {
        let everything = || {
            vec![
                r"\\.\C:\repo".to_owned(),
                r"\??\UNC\name.invalid\share".to_owned(),
            ]
        };
        for raw in [
            r"\\.\C:\repo",
            "//./C:/repo",
            r"\??\C:\repo",
            r"\??\UNC\name.invalid\share",
            r"\\?\GLOBALROOT\Device\Mup\name.invalid\share",
            "//?/C:/repo",
        ] {
            assert!(!decide(raw, everything), "{raw}");
        }
    }

    #[test]
    fn a_local_path_is_accepted_without_reading_the_registry() {
        for raw in [
            r"C:\code\other",
            "C:/code/other",
            r"\\?\C:\code\other",
            r"Z:\mapped\repo",
            "/home/me/repo",
            "src",
            r"..\other",
        ] {
            assert!(
                decide(raw, || unreachable!("registry read for {raw}")),
                "{raw}"
            );
        }
    }
}
