//! A file for a draft is checked on the opened handle: a second hard link is refused.
use super::TempDir;
use crate::draft_files::{load, LoadError};

#[test]
fn a_second_hard_link_is_refused() {
    let tmp = TempDir::new("draftopen");
    let root = tmp.0.join("agent-exports");
    let dir = root.join("agent-1");
    std::fs::create_dir_all(&dir).unwrap();
    let outside = tmp.0.join("outside.txt");
    std::fs::write(&outside, b"outside").unwrap();
    std::fs::hard_link(&outside, dir.join("attachment-1.txt")).unwrap();
    let r = load(&root, "agent-1", &["attachment-1.txt".to_string()]);
    assert_eq!(r.map(|_| ()), Err(LoadError::Unsafe));
}
