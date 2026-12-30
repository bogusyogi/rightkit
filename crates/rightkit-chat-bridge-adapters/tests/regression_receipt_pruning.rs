//! Receipt files do not pile up for ever: old ones go, and so do the oldest beyond the cap.

use std::fs;
use std::time::{Duration, SystemTime};

use rightkit_chat_bridge_adapters::chat::receipts::prune;
use rightkit_chat_bridge_adapters::chat::store::Store;

#[test]
fn receipt_files_are_pruned_by_age_and_count() {
    let dir = std::env::temp_dir().join(format!("rk-receipt-prune-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let store = Store::at_chat_folder(&dir);
    let receipts = store.receipts_dir();
    fs::create_dir_all(&receipts).expect("receipts");
    let put = |name: &str, age: u64| {
        let path = receipts.join(format!("{name}.jsonl"));
        fs::write(&path, "").expect("file");
        fs::File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .expect("age it");
        path
    };
    let week_old = put("old", 8 * 24 * 3600);
    // Older by a second each: chat 0 is the newest.
    let recent: Vec<_> = (0..520).map(|n| put(&format!("chat-{n}"), n)).collect();
    prune(&store);
    assert!(!week_old.exists(), "a file over a week old was kept");
    let kept = recent.iter().filter(|path| path.exists()).count();
    assert_eq!(kept, 500, "receipt files are not capped");
    assert!(
        recent[0].exists() && !recent[519].exists(),
        "the newest stay"
    );
    let _ = fs::remove_dir_all(dir);
}
