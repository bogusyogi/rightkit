//! What the mail index needs from HTML. The HTML to text conversion itself lives in
//! `rightkit_search::html_text`.

/// Indexable plain text of an HTML body.
///
/// Deprecated path, kept for hosts: use `rightkit_search::html_text::html_to_text`.
pub use rightkit_search::html_text::html_to_text;

/// Whether `text` is HTML source: a document or layout tag and a closing tag. A lone `<` or an
/// address in angle brackets is text.
pub(crate) fn is_markup(text: &str) -> bool {
    const TAGS: [&[u8]; 7] = [
        b"<!doctype html",
        b"<html",
        b"<body",
        b"<table",
        b"<td",
        b"<div",
        b"<p>",
    ];
    let bytes = text.as_bytes();
    text.contains("</")
        && bytes.iter().enumerate().any(|(i, &c)| {
            c == b'<'
                && TAGS.iter().any(|tag| {
                    bytes
                        .get(i..i + tag.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(tag))
                })
        })
}

/// Gmail's preview text with its entities decoded (`&#39;` becomes an apostrophe). Stored as Gmail sends it.
pub(crate) fn decode_snippet(snippet: &str) -> String {
    rightkit_search::html_text::decode_entities(snippet)
}
