//! End-to-end test for `remove_tree` on the real file system: on Windows, a folder that holds a
//! sub-folder and a file is removed whole, with nothing retained.
#![cfg(all(feature = "fs", windows))]

use rightkit_fs::{remove_tree, RemoveOptions};

#[test]
fn a_folder_with_a_sub_folder_and_a_file_is_removed_whole() {
    let root = std::env::temp_dir().join(format!("rk-remove-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub").join("inner.txt"), b"inner").unwrap();
    std::fs::write(root.join("top.txt"), b"top").unwrap();
    let report = remove_tree(&root, &RemoveOptions::new()).unwrap();
    assert_eq!(report.retained, 0);
    assert!(!root.exists());
}
