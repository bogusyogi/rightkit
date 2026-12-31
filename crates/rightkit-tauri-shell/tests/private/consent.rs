use super::*;

#[test]
fn a_leftover_temp_name_does_not_block_saving_a_grant() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("grants.json");
    std::fs::create_dir(dir.path().join("grants.json.tmp")).unwrap();
    FileGrantStore::open(&path)
        .unwrap()
        .grant("mailto")
        .unwrap();
    assert!(FileGrantStore::open(&path)
        .unwrap()
        .is_granted("mailto")
        .unwrap());
}
