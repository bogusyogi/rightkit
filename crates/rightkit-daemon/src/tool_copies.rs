//! Which copy of a tool to run when one ships beside the program and others sit in a shared folder,
//! one per version: the newest that can open what the user already has.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChosenCopy {
    Copy(PathBuf),
    Absent,
    /// There are copies and none of them passed.
    Refused,
}

/// The dotted number at the end of `text`, such as `tool v1.2.3-rc1`, without its suffix.
pub fn parse_version(text: &str) -> Option<Vec<u64>> {
    let token = text.split_whitespace().last()?;
    let core = token.trim_start_matches('v').split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|parts| !parts.is_empty())
}

/// The copies under `root`: `<root>/<version>/<binary>`.
pub fn shared_copies(root: &Path, binary: &str) -> Vec<(Vec<u64>, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let version = parse_version(&entry.file_name().to_string_lossy())?;
            let path = entry.path().join(binary);
            path.is_file().then_some((version, path))
        })
        .collect()
}

/// With no shared copy, `beside` is used as it is. Otherwise every copy is tried with `passes`,
/// newest version first and `beside` first among equals; `refused` hears of each that fails.
pub fn choose_copy(
    shared: Vec<(Vec<u64>, PathBuf)>,
    beside: Option<PathBuf>,
    version_of: impl FnOnce(&Path) -> Option<Vec<u64>>,
    mut passes: impl FnMut(&Path) -> bool,
    mut refused: impl FnMut(&Path),
) -> ChosenCopy {
    if shared.is_empty() {
        return beside.map_or(ChosenCopy::Absent, ChosenCopy::Copy);
    }
    let own = beside.map(|path| (version_of(&path).unwrap_or_default(), true, path));
    let mut copies: Vec<(Vec<u64>, bool, PathBuf)> = own
        .into_iter()
        .chain(
            shared
                .into_iter()
                .map(|(version, path)| (version, false, path)),
        )
        .collect();
    copies.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, _, path) in copies {
        if passes(&path) {
            return ChosenCopy::Copy(path);
        }
        refused(&path);
    }
    ChosenCopy::Refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_passing_copy_wins_and_beside_wins_a_tie() {
        let shared = vec![
            (vec![1, 2], PathBuf::from("a")),
            (vec![2, 0], PathBuf::from("b")),
        ];
        let mut refused = Vec::new();
        let chosen = choose_copy(
            shared,
            Some(PathBuf::from("own")),
            |_| Some(vec![1, 2]),
            |path| path != Path::new("b"),
            |path| refused.push(path.to_path_buf()),
        );
        assert_eq!(chosen, ChosenCopy::Copy(PathBuf::from("own")));
        assert_eq!(refused, [PathBuf::from("b")]);
    }

    #[test]
    fn a_version_needs_numbers() {
        assert_eq!(parse_version("tool v1.2.3-rc1"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version("latest"), None);
    }
}

/// `binary` shipped with this program: beside the executable, in its `Helpers` folder, or, for an
/// executable inside a helper bundle, in the outer `Helpers` folder.
pub fn beside_program(binary: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidates = vec![dir.join(binary), dir.join("Helpers").join(binary)];
    #[cfg(not(windows))]
    let mut candidates = candidates;
    #[cfg(not(windows))]
    {
        if let Some(helpers) = exe
            .ancestors()
            .nth(4)
            .filter(|folder| folder.file_name().is_some_and(|name| name == "Helpers"))
        {
            candidates.push(helpers.join(binary));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}
