//! Observed editor representations, including the 776-word rich-editor case.
//! All text is synthetic. Native address & focus checks run in the desktop journey.
use rightkit_automation::proof::{
    confirm_insertion, replacement_editor_may_receive, text_fingerprint,
};

#[test]
fn full_long_insert_survives_paragraph_normalization_but_never_a_stale_or_partial_read() {
    let words: Vec<_> = (0..776).map(|i| format!("résumé-{i}")).collect();
    let text = format!("{}\n\n{}", words[..388].join(" "), words[388..].join(" "));
    let observed = text.replace("\n\n", "\r\n");
    let caret = Some((0, 0));
    assert!(confirm_insertion("", caret, &observed, &text));
    assert!(!confirm_insertion("", caret, "", &text));
    assert!(!confirm_insertion(
        "",
        caret,
        &observed[..observed.len() - 1],
        &text
    ));
    assert!(!confirm_insertion(&observed, caret, &observed, &text));
    assert!(!confirm_insertion(
        "",
        caret,
        &observed.replace("résumé-157 ", ""),
        &text
    ));
}

#[test]
fn readback_requires_a_new_insertion_in_a_nonempty_editor() {
    let old = "📎 draft — keep me";
    let range = Some(("📎 ".encode_utf16().count(), 5));
    let inserted = "new text";
    assert!(confirm_insertion(
        old,
        range,
        "📎 new text — keep me",
        inserted
    ));
    assert!(!confirm_insertion(
        old,
        range,
        "📎 new text new text — keep me",
        inserted
    ));
    assert!(!confirm_insertion(
        old,
        range,
        "📎 draft — keep me!",
        "draft"
    ));
    assert!(!confirm_insertion(
        old,
        range,
        "📎 draFt — keep me",
        inserted
    ));
}

#[test]
fn new_editor_cannot_inherit_proof_from_a_slow_different_or_unknown_field() {
    let pin = Some(text_fingerprint("📎 draft\r\nwith two lines"));
    let observed = Some(text_fingerprint("📎 draft\nwith two lines"));
    let safe = Some(false);
    assert!(replacement_editor_may_receive(
        true, true, safe, observed, pin
    ));
    for (gone, same, secure, actual) in [
        (false, true, safe, observed),
        (true, false, safe, observed),
        (true, true, None, observed),
        (true, true, Some(true), observed),
        (true, true, safe, None),
        (true, true, safe, Some(text_fingerprint("different draft"))),
    ] {
        assert!(!replacement_editor_may_receive(
            gone, same, secure, actual, pin
        ));
    }
}
