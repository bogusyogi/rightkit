//! The push check a host runs before a memory leaves: which made-up values count, the class a
//! refusal names, and where the value is. The values here are invented.

use rightkit_memory_client::secret_check::{detect, find_spans, SecretSpan};

#[test]
fn a_named_value_is_found_with_its_class_and_place() {
    let text = "GITHUB_TOKEN=abcdef123456";
    assert_eq!(
        find_spans(text),
        vec![SecretSpan {
            start: 13,
            end: 25,
            class: "credential_assignment",
        }]
    );
    assert_eq!(&text[13..25], "abcdef123456");
    assert_eq!(detect(text), Some("credential_assignment"));
}

#[test]
fn a_named_value_in_prose_is_judged_by_its_first_word() {
    let text = "note: password=hunter2hunter2 was on the whiteboard";
    let spans = find_spans(text);
    assert_eq!(spans.len(), 1, "{spans:?}");
    assert_eq!(spans[0].class, "credential_assignment");
    assert!(text[spans[0].start..].starts_with("hunter2hunter2"));
}

#[test]
fn short_wordlike_and_address_values_are_left() {
    for text in [
        "the kettle is blue and the tea is hot",
        "password=short1",
        "token=abcdefghijklmnop",
        "secret=123456789012345",
        "api_key=https1234567890ab",
    ] {
        assert_eq!(find_spans(text), Vec::new(), "{text}");
        assert_eq!(detect(text), None, "{text}");
    }
}
