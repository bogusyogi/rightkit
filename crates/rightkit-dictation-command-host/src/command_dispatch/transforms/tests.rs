#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;
use rightkit_dictation_core::engine::LastPasteCase;

#[test]
fn transform_upper() {
    assert_eq!(
        transform_last_text("hello World", LastPasteCase::Upper),
        "HELLO WORLD"
    );
}

#[test]
fn transform_lower() {
    assert_eq!(
        transform_last_text("Hello WORLD", LastPasteCase::Lower),
        "hello world"
    );
}

#[test]
fn transform_title() {
    assert_eq!(
        transform_last_text("hello world foo", LastPasteCase::Title),
        "Hello World Foo"
    );
}

#[test]
fn transform_title_preserves_punctuation_word_breaks() {
    assert_eq!(
        transform_last_text("hello-world's test", LastPasteCase::Title),
        "Hello-World'S Test"
    );
}

#[test]
fn transform_capitalize() {
    assert_eq!(
        transform_last_text("hello world", LastPasteCase::Capitalize),
        "Hello world"
    );
}

#[test]
fn transform_capitalize_empty_string() {
    assert_eq!(transform_last_text("", LastPasteCase::Capitalize), "");
}

#[test]
fn transform_unknown_is_bad_transform() {
    let result = dispatch_last_paste_transform("reverse", Some("hi"));
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().code, "E_BAD_TRANSFORM");
}

#[test]
fn dispatch_special_unknown_op_is_bad_special_op() {
    let result = dispatch_special("teleport", None);
    assert!(result.is_err());
    assert_eq!(result.unwrap_err().code, "E_BAD_SPECIAL_OP");
}

#[test]
fn dispatch_last_paste_transform_none_last_text_is_noop() {
    let result = dispatch_last_paste_transform("upper", None);
    assert!(result.is_ok());
    assert_eq!(result.unwrap().detail, "nothing to transform");
}

#[test]
fn dispatch_last_paste_transform_empty_last_text_is_noop() {
    let result = dispatch_last_paste_transform("upper", Some("   "));
    assert!(result.is_ok());
    assert_eq!(result.unwrap().detail, "nothing to transform");
}

// Calls only the verdict, never `dispatch_special`, which would send Undo if it passed.
#[test]
fn backspace_last_without_a_recorded_paste_is_refused_not_sent() {
    let err = verify_field_ends_with_paste(None, None).unwrap_err();
    assert_eq!(err.code, "E_UNDO_NO_RECORDED_PASTE");
    let err = verify_field_ends_with_paste(None, Some("  ")).unwrap_err();
    assert_eq!(err.code, "E_UNDO_NO_RECORDED_PASTE");
}
