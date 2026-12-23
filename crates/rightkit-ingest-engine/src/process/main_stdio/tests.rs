use super::*;
use rightkit_sidecar::wire::Frame;

#[test]
fn oversized_reply_becomes_coded_error() {
    // The refusal names the engine in its log line, so the host must be installed first.
    crate::test_host::install_test_host();
    let result = serde_json::json!({ "text": "a".repeat(2048) });
    match bounded_reply_with(Frame::ok(7, result), 1024) {
        Frame::Response { id, ok, error, .. } => {
            assert_eq!(id, 7);
            assert!(!ok);
            assert_eq!(error.expect("coded error").code, "reply_too_large");
        }
        _ => panic!("oversized reply was not replaced by a coded error"),
    }
}

#[test]
fn a_reply_within_the_limit_passes_unchanged() {
    let frame = bounded_reply_with(Frame::ok(8, serde_json::json!({ "n": 1 })), 1024);
    assert!(matches!(
        frame,
        Frame::Response {
            id: 8,
            ok: true,
            ..
        }
    ));
}

#[test]
fn replies_of_several_mib_are_not_refused() {
    // A GetTranscriptFull reply of several MiB is legitimate (16 MiB limit).
    let result = serde_json::json!({ "text": "a".repeat(4 * 1024 * 1024) });
    assert!(matches!(
        bounded_reply(Frame::ok(9, result)),
        Frame::Response { ok: true, .. }
    ));
}
