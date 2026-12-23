use std::path::PathBuf;

pub struct Tree {
    pub _dir: tempfile::TempDir,
    pub root: PathBuf,
}

pub fn tree() -> Tree {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    Tree { _dir: dir, root }
}
