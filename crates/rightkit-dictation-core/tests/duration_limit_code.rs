use rightkit_dictation_core::engine::{
    check_duration_limit, is_duration_limit_message, ERROR_DURATION_LIMIT, FREE_TRANSCRIBE_MAX_SECS,
};

#[test]
fn free_refusal_is_recognised_as_the_duration_limit() {
    let message = check_duration_limit(FREE_TRANSCRIBE_MAX_SECS + 1, false).unwrap_err();
    assert!(is_duration_limit_message(&message));
    assert_eq!(ERROR_DURATION_LIMIT, "E_DURATION_LIMIT");
}

#[test]
fn the_sentence_stays_the_message() {
    let message = check_duration_limit(FREE_TRANSCRIBE_MAX_SECS + 1, false).unwrap_err();
    assert_eq!(
        message,
        "Free transcription is limited to 10 minutes per file. Upgrade to Pro for unlimited file length."
    );
}

#[test]
fn other_errors_are_not_the_duration_limit() {
    assert!(!is_duration_limit_message(
        "ffmpeg could not read this file"
    ));
    assert!(!is_duration_limit_message(""));
}

#[test]
fn pro_and_short_files_pass() {
    assert!(check_duration_limit(FREE_TRANSCRIBE_MAX_SECS * 10, true).is_ok());
    assert!(check_duration_limit(FREE_TRANSCRIBE_MAX_SECS, false).is_ok());
}
