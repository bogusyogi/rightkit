//! Parsing Gmail's draft JSON into what the card shows, and the content hash.
use crate::draft_view::{content_hash, parse_gmail_draft, AttachmentInfo, FetchedDraft};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use serde_json::{json, Value};

fn b64(s: &str) -> String {
    B64.encode(s.as_bytes())
}

fn gmail(headers: Value, parts: Value) -> Value {
    json!({"id": "dr-1", "message": {"id": "m-1", "payload": {
        "mimeType": "multipart/mixed", "headers": headers, "parts": parts}}})
}

fn text(s: &str) -> Value {
    json!({"mimeType": "text/plain", "filename": "", "body": {"data": b64(s), "size": s.len()}})
}

#[test]
fn recipients_subject_body_and_attachments_are_read_in_full() {
    let json = gmail(
        json!([
            {"name": "To", "value": "a@example.com, \"Doe, Jane\" <jane@example.com>"},
            {"name": "CC", "value": "c@example.com"},
            {"name": "Bcc", "value": "hidden@example.com"},
            {"name": "Subject", "value": "=?UTF-8?B?Q2Fmw6k=?= plans"},
        ]),
        json!([
            text("line one\r\nline two"),
            {"mimeType": "text/html", "filename": "", "body": {"data": b64("<b>no</b>")}},
            {"mimeType": "application/pdf", "filename": "plan.pdf",
             "body": {"attachmentId": "att", "size": 10}},
        ]),
    );
    let (id, d) = parse_gmail_draft(&json).unwrap();
    assert_eq!(id, "m-1");
    assert_eq!(d.to, ["a@example.com", "\"Doe, Jane\" <jane@example.com>"]);
    assert_eq!(d.cc, ["c@example.com"]);
    assert_eq!(d.bcc, ["hidden@example.com"]);
    assert_eq!(d.subject, "Café plans");
    assert_eq!(d.body, "line one\r\nline two");
    assert!(!d.html_only);
    assert_eq!(d.attachments.len(), 1);
    let a = &d.attachments[0];
    assert_eq!(
        (a.name.as_str(), a.mime_type.as_str(), a.size),
        ("plan.pdf", "application/pdf", 10)
    );
    assert_eq!(d.html.as_deref(), Some("<b>no</b>"));
}

#[test]
fn a_draft_with_only_html_shows_its_source_as_text() {
    let json = json!({"message": {"id": "m", "payload": {
        "mimeType": "text/html", "headers": [{"name": "To", "value": "a@example.com"}],
        "body": {"data": b64("<p>hi</p>")}}}});
    let (_, d) = parse_gmail_draft(&json).unwrap();
    assert!(d.html_only);
    assert_eq!(d.body, "<p>hi</p>");
}

#[test]
fn a_response_without_a_message_is_rejected() {
    assert!(parse_gmail_draft(&json!({"id": "x"})).is_none());
    assert!(parse_gmail_draft(&json!("nope")).is_none());
}

#[test]
fn quoted_printable_words_and_unknown_charsets() {
    let json = gmail(
        json!([{"name": "Subject", "value": "=?UTF-8?Q?caf=C3=A9_ok?= =?ISO-8859-1?Q?x?="}]),
        json!([text("b")]),
    );
    let (_, d) = parse_gmail_draft(&json).unwrap();
    assert!(d.subject.starts_with("café ok"));
    assert!(
        d.subject.contains("=?ISO-8859-1?Q?x?="),
        "other charsets stay as written"
    );
}

fn part(name: &str, mime: &str, size: i64) -> AttachmentInfo {
    AttachmentInfo {
        name: name.into(),
        mime_type: mime.into(),
        size,
    }
}

#[test]
fn the_hash_binds_every_field_and_ignores_line_ending_style() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let to = s(&["a@example.com"]);
    let hash = |subject: &str, body: &str, files: &[AttachmentInfo]| {
        content_hash(&to, &[], &[], subject, body, files)
    };
    let base = hash("subj", "body\n", &[]);
    assert_eq!(base, hash("subj", "body\r\n", &[]));
    let two = s(&["a@example.com", "b@example.com"]);
    let joined = s(&["a@example.comb@example.com"]);
    let variants = [
        content_hash(&s(&["b@example.com"]), &[], &[], "subj", "body", &[]),
        content_hash(&to, &to, &[], "subj", "body", &[]),
        content_hash(&to, &[], &to, "subj", "body", &[]),
        hash("subj2", "body", &[]),
        hash("subj", "body2", &[]),
        hash("subj", "body", &[part("f.pdf", "application/pdf", 3)]),
        hash("subj", "body", &[part("f.pdf", "text/plain", 3)]),
        hash("subj", "body", &[part("f.pdf", "application/pdf", 4)]),
        // Field boundaries cannot be shifted.
        content_hash(&two, &[], &[], "subj", "body", &[]),
        content_hash(&joined, &[], &[], "subj", "body", &[]),
    ];
    for (i, v) in variants.iter().enumerate() {
        assert_ne!(*v, base, "variant {i}");
    }
    assert_ne!(variants[8], variants[9]);
    assert_eq!(base.len(), 64);
}

fn hash_of(parts: Value, reply_to: &str) -> (String, FetchedDraft) {
    let json = gmail(
        json!([
            {"name": "From", "value": "me@example.com"},
            {"name": "Reply-To", "value": reply_to},
            {"name": "To", "value": "a@example.com"},
            {"name": "Subject", "value": "s"},
        ]),
        parts,
    );
    let d = parse_gmail_draft(&json).unwrap().1;
    (d.hash(), d)
}

fn html(s: &str) -> Value {
    json!({"mimeType": "text/html", "filename": "", "body": {"data": b64(s)}})
}

#[test]
fn html_only_or_reply_to_or_nameless_part_changes_alter_the_hash() {
    let (base, _) = hash_of(json!([text("hi"), html("<p>hi</p>")]), "");
    let (html_changed, _) = hash_of(json!([text("hi"), html("<p>hi!</p>")]), "");
    let (no_html, _) = hash_of(json!([text("hi")]), "");
    let (reply, d) = hash_of(json!([text("hi"), html("<p>hi</p>")]), "x@evil.example.com");
    assert_eq!(d.reply_to, "x@evil.example.com");
    let nameless = json!({"mimeType": "image/png", "filename": "",
        "body": {"attachmentId": "att", "size": 7}});
    let (with_part, d) = hash_of(json!([text("hi"), html("<p>hi</p>"), nameless]), "");
    assert_eq!(d.attachments.len(), 1);
    assert_eq!(d.attachments[0].name, "");
    assert_eq!(d.attachments[0].mime_type, "image/png");
    for (i, v) in [html_changed, no_html, reply, with_part].iter().enumerate() {
        assert_ne!(*v, base, "variant {i}");
    }
    // Same draft hashes the same.
    assert_eq!(base, hash_of(json!([text("hi"), html("<p>hi</p>")]), "").0);
}

#[test]
fn html_differs_only_when_the_html_reads_differently() {
    // The HTML is turned into text by the gateway's host.
    super::install_hosts();
    let (_, same) = hash_of(
        json!([text("Hello   there"), html("<p>Hello there</p>")]),
        "",
    );
    assert!(same.html_text_if_different().is_none());
    let (_, other) = hash_of(json!([text("Hello"), html("<p>Send money</p>")]), "");
    assert!(other
        .html_text_if_different()
        .unwrap()
        .contains("Send money"));
    let (_, plain_only) = hash_of(json!([text("Hello")]), "");
    assert!(plain_only.html_text_if_different().is_none());
}
