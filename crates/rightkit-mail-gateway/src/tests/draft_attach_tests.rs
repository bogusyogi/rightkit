//! `draft` with `attachments`: bare names of files in this agent's own export folder only, read
//! in the effect step from scratch directories.

use super::*;
use crate::audit;
use crate::draft;
use crate::draft_files::{self, DraftAttachment};
use crate::draft_view::request_hash;
use crate::gate::handle;
use crate::redact::{assert_clean, text_has_secret};

struct Fx {
    w: World,
    c: FakeCreator,
    tmp: TempDir,
}

fn fixture() -> Fx {
    let w = world();
    set_profile(&w, Profile::Draft);
    let tmp = TempDir::new("draftatt");
    let c = FakeCreator::ok();
    c.set_root(&tmp.0.join("agent-exports"));
    Fx { w, c, tmp }
}

impl Fx {
    fn root(&self) -> PathBuf {
        self.tmp.0.join("agent-exports")
    }
    fn dir(&self) -> PathBuf {
        self.root().join(&self.w.agent_id)
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::create_dir_all(self.dir()).unwrap();
        std::fs::write(self.dir().join(name), bytes).unwrap();
    }
    fn ask(&self, names: Value) -> Result<Value, AgentError> {
        let p = json!({
            "account": ALLOWED,
            "to": [RCPT],
            "subject": SUBJECT,
            "body": "BODY-MARKER-92 hello",
            "attachments": names,
        });
        handle(&self.w.acc, &self.c, &req(&self.w.key, "draft", p))
    }
    fn detail(&self) -> String {
        let r = self.w.acc.raw(|c| audit::recent(c, 1).unwrap().remove(0));
        r.detail.unwrap_or_default()
    }
    fn recorded(&self) -> (String, Option<String>) {
        self.w.acc.raw(|c| {
            c.query_row(
                "SELECT content_hash, attachment_digest FROM agent_drafts WHERE draft_id = 'd-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        })
    }
}

fn not_found() -> AgentError {
    bad("an attachment was not found in this agent's export folder")
}

fn not_plain() -> AgentError {
    bad("an attachment is not a plain file in this agent's export folder")
}

fn too_large() -> AgentError {
    bad("attachments are too large (25 MiB each, 18 MiB in total)")
}

fn file(name: &str, mime: &'static str, data: &[u8]) -> DraftAttachment {
    DraftAttachment {
        name: name.into(),
        mime,
        data: data.to_vec(),
    }
}

#[test]
fn a_bare_name_in_the_agents_own_folder_is_attached() {
    let f = fixture();
    f.put("attachment-1.pdf", b"%PDF-fake-bytes");
    let out = f.ask(json!(["attachment-1.pdf"])).unwrap();
    assert_eq!(out["draft_id"], "d-1");
    let calls = f.c.calls();
    assert_eq!(calls.len(), 1);
    let a = &calls[0].0.attachments;
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].name, "attachment-1.pdf");
    assert_eq!(a[0].mime, "application/pdf");
    assert_eq!(a[0].data, b"%PDF-fake-bytes");
    assert_eq!(f.detail(), {
        let n = "BODY-MARKER-92 hello".chars().count();
        format!("to=1 cc=0 bcc=0 body_chars={n} attachments=1 attachment_bytes=15 labelled=false")
    });
    // Absent, null and empty mean no attachments and leave the audit text alone.
    for v in [json!([]), Value::Null] {
        f.ask(v).unwrap();
        assert!(!f.detail().contains("attachments="), "{}", f.detail());
    }
}

#[test]
fn names_that_are_not_bare_are_refused_with_a_clear_message() {
    let f = fixture();
    f.put("attachment-1.pdf", b"x");
    let names = [
        "../attachment-1.pdf",
        "..",
        ".",
        "a/attachment-1.pdf",
        "a\\attachment-1.pdf",
        "/attachment-1.pdf",
        "/etc/passwd",
        "\\\\server\\share\\attachment-1.pdf",
        "//server/share/attachment-1.pdf",
        "C:attachment-1.pdf",
        "C:\\attachment-1.pdf",
        "C:/attachment-1.pdf",
        "attachment-1.pdf:stream",
        "attachment-1.pdf::$DATA",
        "attachment-1.pdf.",
        "attachment-1.pdf ",
        " attachment-1.pdf",
        "attachment-.pdf",
        "attachment-1.tar.gz",
        "attachment-1\u{0}.pdf",
        "report.pdf",
        "",
    ];
    for name in names {
        let r = f.ask(json!([name]));
        assert_eq!(code(&r), "bad_request", "{name:?}");
        let msg = r.unwrap_err().message();
        assert!(msg.contains("bare file names"), "{msg}");
        assert!(msg.contains("Paths are not accepted"), "{msg}");
        assert!(!msg.contains("server"), "a name is never echoed: {msg}");
    }
    for v in [json!([5]), json!([{"path": "attachment-1.pdf"}])] {
        let msg = f.ask(v).unwrap_err().message();
        assert!(msg.contains("Paths are not accepted"), "{msg}");
    }
    for v in [json!(5), json!("x")] {
        assert_eq!(
            f.ask(v).unwrap_err(),
            bad("`attachments` must be an array of file names")
        );
    }
    assert!(f.c.calls().is_empty());
}

#[test]
fn a_name_listed_twice_is_refused() {
    let f = fixture();
    f.put("attachment-1.pdf", b"x");
    let r = f.ask(json!(["attachment-1.pdf", "attachment-1.pdf"]));
    assert_eq!(r.unwrap_err(), bad("each attachment can be listed once"));
    assert!(f.c.calls().is_empty());
}

#[test]
fn another_agents_file_and_a_missing_file_are_refused() {
    let f = fixture();
    let other = f.root().join("some-other-agent");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("attachment-7.pdf"), b"theirs").unwrap();
    // Own folder absent, then present but without that file.
    assert_eq!(f.ask(json!(["attachment-7.pdf"])).unwrap_err(), not_found());
    f.put("attachment-1.pdf", b"mine");
    let r = f.ask(json!(["attachment-7.pdf"]));
    assert_eq!(r.unwrap_err(), not_found());
    assert!(f.c.calls().is_empty());
    assert!(
        f.detail().ends_with("reason=attachment_missing"),
        "{}",
        f.detail()
    );
    // A folder where the file should be is not a file.
    std::fs::create_dir_all(f.dir().join("attachment-2.pdf")).unwrap();
    assert_eq!(f.ask(json!(["attachment-2.pdf"])).unwrap_err(), not_plain());
    assert!(f.c.calls().is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_in_or_for_the_export_folder_is_refused() {
    let f = fixture();
    let outside = f.tmp.0.join("outside.txt");
    std::fs::write(&outside, b"secret").unwrap();
    std::fs::create_dir_all(f.dir()).unwrap();
    std::os::unix::fs::symlink(&outside, f.dir().join("attachment-1.txt")).unwrap();
    let r = f.ask(json!(["attachment-1.txt"]));
    assert_eq!(r.unwrap_err(), not_plain());
    assert!(
        f.detail().ends_with("reason=attachment_unsafe"),
        "{}",
        f.detail()
    );
    // The agent folder itself is a link to another folder.
    let g = fixture();
    let real = g.tmp.0.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("attachment-1.txt"), b"x").unwrap();
    std::fs::create_dir_all(g.root()).unwrap();
    std::os::unix::fs::symlink(&real, g.dir()).unwrap();
    assert_eq!(g.ask(json!(["attachment-1.txt"])).unwrap_err(), not_plain());
    assert!(f.c.calls().is_empty() && g.c.calls().is_empty());
}

#[test]
fn blocked_and_unlisted_types_cannot_be_attached() {
    let f = fixture();
    f.put("attachment-1.blocked", b"MZ");
    f.put("attachment-2.exe", b"MZ");
    for name in [
        "attachment-1.blocked",
        "attachment-2.exe",
        "attachment-3.js",
    ] {
        assert_eq!(
            f.ask(json!([name])).unwrap_err(),
            bad("that attachment type is not allowed: types that can run code cannot be attached"),
            "{name}"
        );
    }
    assert!(f.c.calls().is_empty());
}

#[test]
fn count_and_size_caps_are_enforced() {
    let f = fixture();
    let names: Vec<String> = (1..=11).map(|i| format!("attachment-{i}.txt")).collect();
    for n in &names {
        f.put(n, b"x");
    }
    assert_eq!(
        f.ask(json!(names)).unwrap_err(),
        bad("too many attachments (10 at most)")
    );
    assert_eq!(code(&f.ask(json!(&names[..10]))), "ok");
    let before = f.c.calls().len();
    // One file over the 18 MiB total.
    f.put("attachment-20.zip", &vec![7u8; 19 * 1024 * 1024]);
    let r = f.ask(json!(["attachment-20.zip"]));
    assert_eq!(r.unwrap_err(), too_large());
    // Two files that fit alone but not together.
    f.put("attachment-21.zip", &vec![7u8; 10 * 1024 * 1024]);
    f.put("attachment-22.zip", &vec![7u8; 10 * 1024 * 1024]);
    assert_eq!(code(&f.ask(json!(["attachment-21.zip"]))), "ok");
    let r = f.ask(json!(["attachment-21.zip", "attachment-22.zip"]));
    assert_eq!(r.unwrap_err(), too_large());
    assert!(
        f.detail().ends_with("reason=attachment_too_large"),
        "{}",
        f.detail()
    );
    assert_eq!(
        f.c.calls().len(),
        before + 1,
        "only the allowed draft reached the creator"
    );
}

#[test]
fn the_type_comes_from_the_fixed_table_never_from_the_bytes() {
    let table = [
        ("pdf", "application/pdf"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("txt", "text/plain"),
        ("zip", "application/zip"),
        (
            "docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
    ];
    let f = fixture();
    for (i, (ext, mime)) in table.iter().enumerate() {
        let name = format!("attachment-{}.{ext}", i + 1);
        // Bytes that claim to be something else change nothing.
        f.put(&name, b"<html><script>MZ</script>");
        f.ask(json!([name])).unwrap();
        assert_eq!(f.c.calls().last().unwrap().0.attachments[0].mime, *mime);
    }
    f.put("attachment-9", b"no extension");
    f.ask(json!(["attachment-9"])).unwrap();
    let last = f.c.calls().last().unwrap().0.clone();
    assert_eq!(last.attachments[0].mime, "application/octet-stream");
    assert_eq!(draft_files::mime_for_ext("exe"), None);
    assert_eq!(draft_files::mime_for_ext("blocked"), None);
}

#[test]
fn the_recorded_hash_and_digest_cover_name_type_size_and_bytes() {
    let f = fixture();
    f.put("attachment-1.pdf", b"AAAA");
    f.ask(json!(["attachment-1.pdf"])).unwrap();
    let (hash_a, digest_a) = f.recorded();
    f.put("attachment-1.pdf", b"AAAB");
    f.ask(json!(["attachment-1.pdf"])).unwrap();
    let (hash_b, digest_b) = f.recorded();
    assert_ne!(digest_a, digest_b, "one changed byte changes the digest");
    assert_eq!(
        hash_a, hash_b,
        "the Gmail-comparable hash covers name, type and size"
    );
    assert!(digest_a.is_some_and(|d| d.len() == 64));
    // The Gmail-comparable hash moves with name, type and size.
    let base = vec![file("attachment-1.pdf", "application/pdf", b"AAAA")];
    let variants = [
        vec![file("attachment-2.pdf", "application/pdf", b"AAAA")],
        vec![file("attachment-1.pdf", "text/plain", b"AAAA")],
        vec![file("attachment-1.pdf", "application/pdf", b"AAAAA")],
        Vec::new(),
    ];
    let request = |files: Vec<DraftAttachment>| -> DraftRequest {
        let mut r = draft::validate(
            ALLOWED,
            &json!({"to": ["a@example.com"], "subject": "s", "body": "b"}),
        )
        .unwrap();
        r.attachments = files;
        r
    };
    let h0 = request_hash(&request(base.clone()));
    for v in variants {
        assert_ne!(request_hash(&request(v)), h0);
    }
    // The digest moves with the bytes, the name, the type and the order.
    let d0 = draft_files::digest(&base);
    assert_eq!(d0, draft_files::digest(&base));
    let two = vec![
        file("attachment-1.pdf", "application/pdf", b"AAAA"),
        file("attachment-2.txt", "text/plain", b"B"),
    ];
    let swapped = vec![two[1].clone(), two[0].clone()];
    for other in [
        vec![file("attachment-1.pdf", "application/pdf", b"AAAB")],
        vec![file("attachment-3.pdf", "application/pdf", b"AAAA")],
        vec![file("attachment-1.pdf", "text/plain", b"AAAA")],
        two.clone(),
        swapped.clone(),
    ] {
        assert_ne!(draft_files::digest(&other), d0);
    }
    assert_ne!(draft_files::digest(&two), draft_files::digest(&swapped));
}

#[test]
fn the_recorded_hash_matches_the_draft_gmail_hands_back() {
    let f = fixture();
    f.put("attachment-1.pdf", b"AAAA");
    f.ask(json!(["attachment-1.pdf"])).unwrap();
    let sent = f.c.calls()[0].0.clone();
    let fetched = FetchedDraft {
        from: "me@example.com".into(),
        reply_to: String::new(),
        html: None,
        to: sent.to.clone(),
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: sent.subject.clone(),
        body: sent.body.clone(),
        html_only: false,
        attachments: draft_files::infos(&sent.attachments),
    };
    assert_eq!(fetched.creation_hash(), f.recorded().0);
    // A different attachment shows up as an edit.
    let mut edited = fetched.clone();
    edited.attachments[0].size += 1;
    assert_ne!(edited.creation_hash(), f.recorded().0);
    // Dropping the attachment shows up as an edit too.
    let plain = FetchedDraft {
        attachments: Vec::new(),
        ..fetched
    };
    assert_ne!(plain.creation_hash(), f.recorded().0);
}

#[test]
fn audit_and_replies_hold_counts_only() {
    let f = fixture();
    f.put("attachment-1.txt", b"FILE-MARKER-77 contents");
    let out = f.ask(json!(["attachment-1.txt"])).unwrap();
    let extra = ["MARKER", "marker", "attachment-1", ".txt", "@example.com"];
    assert_clean(&out, &extra);
    let d = f.detail();
    assert!(d.contains("attachments=1 attachment_bytes=23"), "{d}");
    assert!(
        !text_has_secret(&d, &extra),
        "audit detail leaked content: {d}"
    );
    let rows = f.w.acc.raw(|c| audit::recent(c, 10).unwrap());
    for r in rows {
        let cols = [r.detail, Some(r.method), Some(r.outcome)];
        for s in cols.into_iter().flatten() {
            assert!(!text_has_secret(&s, &extra));
        }
    }
    // A request debug-printed holds counts, not bytes.
    let shown = format!("{:?}", f.c.calls()[0].0);
    assert!(
        !shown.contains("MARKER") && shown.contains("attachments=1"),
        "{shown}"
    );
}

#[test]
fn a_context_without_an_export_folder_refuses_attachments() {
    let w = world();
    set_profile(&w, Profile::Draft);
    let c = FakeCreator::ok();
    let p = json!({
        "account": ALLOWED, "to": ["a@example.com"], "subject": "s", "body": "b",
        "attachments": ["attachment-1.pdf"],
    });
    let r = handle(&w.acc, &c, &req(&w.key, "draft", p));
    assert_eq!(
        r.unwrap_err(),
        bad("attachments are not available in this context")
    );
    assert!(c.calls().is_empty());
}
