//! What an agent hook payload says about the repository and the files it touched.

use std::path::{Path, PathBuf};

pub fn repo_root(start: &Path) -> PathBuf {
    let mut current = Some(start);
    while let Some(dir) = current {
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        current = dir.parent();
    }
    start.to_path_buf()
}

pub fn work_id_for(root: &Path, session: &str) -> String {
    let head = std::fs::read_to_string(root.join(".git").join("HEAD")).unwrap_or_default();
    match head.trim().strip_prefix("ref: refs/heads/") {
        Some(branch) if !branch.is_empty() => format!("branch:{branch}"),
        _ => format!("session:{session}"),
    }
}

const PATCH_FILE_MARKERS: [&str; 4] = [
    "*** Update File: ",
    "*** Add File: ",
    "*** Delete File: ",
    "*** Move to: ",
];

pub fn patch_files(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|line| {
            PATCH_FILE_MARKERS
                .iter()
                .find_map(|marker| line.strip_prefix(marker))
        })
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_headers_name_the_files() {
        let patch = "*** Begin Patch\n*** Update File: a.rs \n*** Move to: b.rs\n+x\n*** End Patch";
        assert_eq!(patch_files(patch), ["a.rs", "b.rs"]);
    }

    #[test]
    fn work_is_the_session_outside_a_branch() {
        let missing = Path::new("no-such-repository");
        assert_eq!(work_id_for(missing, "s1"), "session:s1");
        assert_eq!(repo_root(missing), missing);
    }
}
