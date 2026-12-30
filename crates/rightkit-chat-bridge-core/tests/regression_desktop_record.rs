//! A Claude Desktop record that changed soon after it was read.
#![cfg(unix)]

use rightkit_chat_bridge_core::chat::roster::{
    desktop_cache, desktop_record, DESKTOP_REPARSE_AFTER,
};

/// A change seen too soon after a full parse is deferred, and must still be read later even
/// if the file is never written again.
#[test]
fn a_deferred_record_change_is_read_once_the_wait_is_over() {
    let dir = std::env::temp_dir().join(format!("rk-desktop-record-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let path = dir.join("local_1.json");
    let write = |title: &str| {
        std::fs::write(
            &path,
            format!(r#"{{"sessionId":"h","cliSessionId":"c","title":"{title}"}}"#),
        )
        .expect("record");
        std::fs::metadata(&path).expect("metadata")
    };
    let title = |meta: &std::fs::Metadata| desktop_record(&path, meta).expect("chat").title;

    assert_eq!(title(&write("before")), "before");
    let renamed = write("after the rename");
    assert_eq!(title(&renamed), "before", "deferred for now");
    desktop_cache().get_mut(&path).expect("cached").3 -= DESKTOP_REPARSE_AFTER;
    assert_eq!(title(&renamed), "after the rename", "the change was lost");
    std::fs::remove_dir_all(&dir).expect("clean up");
}
