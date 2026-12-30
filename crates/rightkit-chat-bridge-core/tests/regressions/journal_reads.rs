//! The message journal is read whole only when another writer changed it, not once per message.

use rightkit_chat_bridge_core::chat::store::Store;

#[test]
fn an_unchanged_journal_is_not_read_again_for_the_next_message() {
    let dir = std::env::temp_dir().join(format!("rk-journal-reads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch");
    let store = Store::at_chat_folder(&dir);
    let path = store.journal_path();
    let new = |id: &str| format!("{:?}", store.journal_seen("device", id, "hash"));
    assert_eq!(new("aaaa"), "New");
    // Change what is on disk without changing what the store can see of the file without reading
    // it: the same length and the same modification time.
    let meta = std::fs::metadata(&path).expect("journal");
    let text = std::fs::read_to_string(&path).expect("journal");
    std::fs::write(&path, text.replace("aaaa", "bbbb")).expect("rewrite");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .expect("open")
        .set_modified(meta.modified().expect("time"))
        .expect("keep the time");

    assert_eq!(new("bbbb"), "New", "the journal was read again");
    let _ = std::fs::remove_dir_all(&dir);
}
