//! Native evidence for the concealed clipboard (orthic#88, RP-C87): runs against the real OS
//! clipboard on the macOS and Windows CI hosts, unconditionally. Disposable test data only.
//! One test function: the clipboard is a single process-wide resource, so the steps run in order.
#![cfg(any(target_os = "macos", windows))]

use rightkit_clipboard::{
    clear_if_matches, concealed_content, formats, read, write, write_concealed, Board,
    ClipboardContent,
};

#[test]
fn concealed_write_markers_clear_if_unchanged_and_newer_content_survives() {
    let board = Board::General;
    let secret = "rightkit-clipboard-native-test-secret-0001";
    let newer = "rightkit-clipboard-native-test-newer-0002";

    // 1. Write a concealed secret and read it back, with the markers present on the real clipboard.
    write_concealed(&board, secret).expect("write_concealed");
    let back = read(&board).expect("read after write_concealed");
    assert_eq!(back.text.as_deref(), Some(secret), "text read back");
    let present = formats(&board).expect("formats after write_concealed");
    let expected: Vec<String> = concealed_content(secret).custom.keys().cloned().collect();
    assert!(
        !expected.is_empty(),
        "this host defines concealment markers"
    );
    for marker in &expected {
        assert!(
            present.iter().any(|f| f.eq_ignore_ascii_case(marker)),
            "marker {marker} missing from {present:?}"
        );
    }
    eprintln!("native test: markers present {expected:?} in formats {present:?}");

    // 2. Clear-if-unchanged on unchanged content clears it.
    assert!(
        clear_if_matches(&board, secret).expect("clear unchanged"),
        "unchanged content must be cleared"
    );
    let after = read(&board).expect("read after clear");
    assert!(
        after.text.as_deref().unwrap_or("").is_empty(),
        "text must be gone after a successful clear, got {:?}",
        after.text
    );
    eprintln!("native test: unchanged secret cleared");

    // 3. Newer content written after the secret survives a later clear-if-unchanged.
    write_concealed(&board, secret).expect("write_concealed again");
    write(
        &board,
        &ClipboardContent {
            text: Some(newer.to_owned()),
            ..ClipboardContent::default()
        },
    )
    .expect("write newer content");
    assert!(
        !clear_if_matches(&board, secret).expect("clear after newer write"),
        "a changed clipboard must not be cleared"
    );
    let kept = read(&board).expect("read newer content");
    assert_eq!(kept.text.as_deref(), Some(newer), "newer content survives");
    eprintln!("native test: newer content preserved");

    // Leave the disposable host clipboard empty.
    let _ = clear_if_matches(&board, newer);
}
