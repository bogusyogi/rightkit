//! Paths read by their text alone, for checks that have to run before the disk is looked at:
//! looking at a network path contacts its server, which on Windows can send it the user's login.

use std::path::PathBuf;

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

/// What follows the folder `root` in `path`, by text only; `None` when `path` is elsewhere or
/// holds a `..` that could climb back out.
pub(crate) fn text_below(root: &str, path: &str) -> Option<String> {
    let (_, root) = read_text(root);
    let (_, path) = read_text(path);
    let fold = cfg!(any(windows, target_os = "macos"));
    let same = |(a, b): (&String, &String)| a == b || fold && a.to_lowercase() == b.to_lowercase();
    if path.len() <= root.len()
        || path.iter().any(|c| climbs(c))
        || !root.iter().zip(&path).all(same)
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
