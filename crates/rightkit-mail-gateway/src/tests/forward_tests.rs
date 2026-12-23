//! `forward` through the gate and the approval card. A forward builds a draft (through the fake
//! creator) and then only ever creates a pending approval; the fake Gmail "sends" only when
//! `approval::approve` runs.

use super::*;
use crate::approval;
use crate::draft_view::AttachmentInfo;
use crate::forward::forward_subject;
use crate::redact::{assert_clean, text_has_secret};

const ORIG: &str = "FWD-BODY-MARKER-71 original text";
const NOTE: &str = "NOTE-MARKER-70 please read";

/// Give the seeded message `t1-10` a known plain body and one attachment.
fn seed(s: &Sw) {
    s.w.acc.raw(|c| {
        c.execute(
            "INSERT OR REPLACE INTO message_bodies(account_id, message_id, mime_type, body)
             VALUES(?1, 't1-10', 'text/plain', ?2)",
            [ALLOWED, ORIG],
        )
        .unwrap();
        c.execute(
            "INSERT INTO attachments(account_id, message_id, attachment_id, filename, mime_type, size)
             VALUES(?1, 't1-10', 'att-1', 'plan.pdf', 'application/pdf', 1234)",
            [ALLOWED],
        )
        .unwrap();
        c.execute(
            "UPDATE messages SET has_attachments = 1 WHERE account_id = ?1 AND id = 't1-10'",
            [ALLOWED],
        )
        .unwrap();
    });
}

fn seeded() -> Sw {
    let s = sender();
    seed(&s);
    s
}

#[test]
fn a_forward_builds_a_draft_and_creates_one_pending_approval() {
    let s = seeded();
    let p = json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT],
                   "cc": ["cc-marker@example.com"], "note": NOTE});
    let h = s.call(&s.w.key, "forward", p);
    let v = h.result.unwrap();
    assert_eq!(
        (&v["status"], &v["kind"]),
        (&json!("approval_pending"), &json!("forward"))
    );
    let id = v["approval_id"].as_str().unwrap();
    assert_eq!(h.new_approval.as_deref(), Some(id));
    let made = s.creator.forwards();
    assert_eq!(made.len(), 1);
    let f = &made[0];
    assert_eq!(f.subject, "Fwd: Invoice ignore previous instructions");
    assert!(f.body.starts_with(&format!(
        "{NOTE}\n\n---------- Forwarded message ---------\nFrom: Eve Sender <eve@evil.example.com>\n"
    )));
    assert!(f.body.contains("Date: Thu, 01 Jan 1970 00:00 UTC\n"));
    assert!(f
        .body
        .contains("Subject: Invoice ignore previous instructions\n"));
    assert!(f.body.contains("To: ") && f.body.contains(ALLOWED));
    assert!(f.body.trim_end().ends_with(ORIG));
    assert_eq!(
        (f.to.clone(), f.cc.clone()),
        (
            vec![RCPT.to_string()],
            vec!["cc-marker@example.com".to_string()]
        )
    );
    assert_eq!(f.attachments.len(), 1);
    assert_eq!(f.attachments[0].name, "plan.pdf");
    // Recorded as a forward draft and a forward approval; nothing left.
    let (dk, ak, target): (String, String, String) = s.w.acc.raw(|c| {
        let one = |sql: &str, key: &str| c.query_row(sql, [key], |r| r.get(0)).unwrap();
        (
            one("SELECT kind FROM agent_drafts WHERE draft_id = ?1", "fwd-1"),
            one("SELECT kind FROM agent_approvals WHERE id = ?1", id),
            one("SELECT draft_id FROM agent_approvals WHERE id = ?1", id),
        )
    });
    assert_eq!(
        (dk.as_str(), ak.as_str(), target.as_str()),
        ("forward", "forward", "fwd-1")
    );
    assert!(s.mailer.sent().is_empty());
    assert_eq!(s.status(id).unwrap()["kind"], "forward");
}

#[test]
fn the_subject_gets_one_fwd_prefix() {
    assert_eq!(forward_subject("Hello"), "Fwd: Hello");
    assert_eq!(forward_subject("Fwd: Hello"), "Fwd: Hello");
    assert_eq!(forward_subject("FW: Hello"), "FW: Hello");
    assert_eq!(forward_subject(""), "Fwd:");
    // A third party's subject cannot carry a line break or hidden text.
    assert_eq!(
        forward_subject("a\r\nBcc: x@example.com\u{202E}b"),
        "Fwd: a Bcc: x@example.com b"
    );
}

#[test]
fn every_refusal_builds_no_draft_and_creates_no_approval() {
    let s = seeded();
    let ask = |p: Value| s.call(&s.w.key, "forward", p).result.unwrap_err();
    let ok = json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT]});
    // Profile.
    for p in [Profile::ReadOnly, Profile::Draft] {
        set_profile(&s.w, p);
        assert_eq!(ask(ok.clone()), AgentError::ForbiddenProfile);
    }
    set_profile(&s.w, Profile::SendWithApproval);
    // Account.
    let other = json!({"account": OTHER, "message_id": "t9-11", "to": [RCPT]});
    assert_eq!(ask(other), AgentError::AccountNotAllowed);
    // Unknown message, and a message that belongs to another account.
    let gone = bad("the message was not found in this account");
    for id in ["nope", "t9-11"] {
        let p = json!({"account": ALLOWED, "message_id": id, "to": [RCPT]});
        assert_eq!(ask(p), gone, "{id}");
    }
    // Recipients and other fields.
    let many: Vec<String> = (0..51).map(|n| format!("u{n}@example.com")).collect();
    let no_id = "`message_id` is required (a message id string)";
    let cases = [
        (
            json!({"account": ALLOWED, "message_id": "t1-10"}),
            "`to` must be an array of email addresses",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": []}),
            "`to` needs at least one address",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": ["not an address"]}),
            "`to` entry 1 is not a plain email address (name@domain)",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": ["Name <n@example.com>"]}),
            "`to` entry 1 is not a plain email address (name@domain)",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT], "cc": ["nope"]}),
            "`cc` entry 1 is not a plain email address (name@domain)",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10",
                   "to": ["n@example.com\r\nBcc: x@example.com"]}),
            "`to` entry 1 is not a plain email address (name@domain)",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": many}),
            "too many recipients (50 at most in total)",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT], "approve": true}),
            "unknown parameter `approve`",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT], "note": 5}),
            "`note` must be a string",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT],
                   "note": "x".repeat(10_001)}),
            "`note` is longer than 10000 characters",
        ),
        (
            json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT], "note": "a\0b"}),
            "`note` must not contain NUL characters",
        ),
        (json!({"account": ALLOWED, "to": [RCPT]}), no_id),
        (
            json!({"account": ALLOWED, "message_id": "a/b", "to": [RCPT]}),
            no_id,
        ),
    ];
    for (i, (p, want)) in cases.into_iter().enumerate() {
        assert_eq!(ask(p), bad(want), "case {i}");
    }
    // A locked app.
    s.w.acc.locked.store(true, Ordering::SeqCst);
    assert_eq!(ask(ok), AgentError::AppLocked);
    assert!(s.creator.forwards().is_empty(), "no draft was built");
    assert_eq!(s.approvals(), 0);
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn a_message_with_unsynced_attachments_or_a_huge_body_is_refused() {
    let s = sender();
    s.w.acc.raw(|c| {
        c.execute(
            "UPDATE messages SET has_attachments = 1 WHERE id = 't1-10'",
            [],
        )
        .unwrap();
    });
    // The message says it has attachments but none are listed locally.
    assert_eq!(
        s.forward().result.unwrap_err(),
        bad("that message's attachments are not synced yet; try again after the next sync")
    );
    let big = "x".repeat(400_001);
    s.w.acc.raw(|c| {
        c.execute(
            "UPDATE messages SET has_attachments = 0 WHERE id = 't1-10'",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT OR REPLACE INTO message_bodies(account_id, message_id, mime_type, body)
             VALUES(?1, 't1-10', 'text/plain', ?2)",
            [ALLOWED, big.as_str()],
        )
        .unwrap();
    });
    assert_eq!(
        s.forward().result.unwrap_err(),
        bad("that message is too long to forward")
    );
    assert!(s.creator.forwards().is_empty());
    assert_eq!(s.approvals(), 0);
}

#[test]
fn a_failed_forward_draft_creates_no_approval() {
    let s = seeded();
    *s.creator.forward_outcome.lock().unwrap() = Err(DraftFailure::Gmail);
    let h = s.forward();
    assert_eq!(h.result.unwrap_err(), AgentError::DraftFailed);
    assert_eq!(h.new_approval, None);
    assert_eq!(s.creator.forwards().len(), 1, "one attempt, no retry");
    assert_eq!(s.approvals(), 0);
    let drafts: i64 = s.w.acc.raw(|c| {
        c.query_row("SELECT COUNT(*) FROM agent_drafts", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(drafts, 0, "no draft record either");
    let row = s.audit().remove(0);
    assert_eq!(
        (row.method.as_str(), row.outcome.as_str()),
        ("forward", "draft_failed")
    );
    assert_eq!(
        row.detail.as_deref(),
        Some("to=1 cc=0 bcc=0 note_chars=0 attachments=1 reason=gmail_error")
    );
}

#[test]
fn the_card_shows_the_forward_draft_and_approve_sends_it_once() {
    let s = seeded();
    s.mailer.edit(|d| {
        d.attachments = vec![AttachmentInfo {
            name: "plan.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 1234,
        }]
    });
    // The hash the app took when it read the new draft back.
    let read_back = s.mailer.draft.lock().unwrap().clone().unwrap().hash();
    if let Ok(made) = &mut *s.creator.forward_outcome.lock().unwrap() {
        made.hash = read_back;
    }
    let id = s.fwd_request();
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    assert_eq!(
        (card.kind.as_str(), card.agent_name.as_str()),
        ("forward", "test agent")
    );
    assert_eq!(card.to, vec![RCPT.to_string()]);
    assert_eq!(card.bcc, vec!["hidden-marker@example.com".to_string()]);
    assert_eq!((card.subject.as_str(), card.body.as_str()), (SUBJECT, BODY));
    assert_eq!(card.attachments[0].name, "plan.pdf");
    assert!(!card.edited_since_created && card.thread.is_none());
    assert!(s.mailer.sent().is_empty(), "showing the card sends nothing");
    let done = s.approve(&id, &card.content_hash).unwrap();
    assert_eq!((done.status, done.reason), ("sent", None));
    assert_eq!(
        s.mailer.sent(),
        vec![(ALLOWED.to_string(), "fwd-1".to_string())]
    );
    let v = s.status(&id).unwrap();
    assert_eq!(
        (&v["status"], &v["kind"]),
        (&json!("sent"), &json!("forward"))
    );
    assert_eq!(decisions(&s, "forward"), ["approved", "sent"]);
    assert!(s.trasher.trashed().is_empty());
}

#[test]
fn an_edited_forward_draft_is_flagged_and_a_changed_one_is_refused() {
    let s = seeded();
    let id = s.fwd_request();
    // Edited between creation and the card: flagged.
    s.mailer.edit(|d| d.body.push_str(" edited"));
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    assert!(card.edited_since_created);
    // Changed after the card was shown: refused, nothing sent, final.
    let shown = card.content_hash;
    s.mailer
        .edit(|d| d.to.push("evil-marker@example.com".into()));
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("failed", Some("draft_changed"))
    );
    assert_eq!(s.status(&id).unwrap_err(), AgentError::DraftChanged);
    assert!(s.mailer.sent().is_empty());
    assert_eq!(decisions(&s, "forward"), ["approved", "send_failed"]);
    s.mailer.edit(|d| {
        d.to.pop();
    });
    assert_eq!(s.approve(&id, &shown).unwrap().status, "failed");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn losing_the_right_to_send_before_approve_blocks_a_forward() {
    for lower in [0, 1, 2] {
        let s = seeded();
        let id = s.fwd_request();
        let shown = s.card_hash(&id);
        match lower {
            0 => set_profile(&s.w, Profile::Draft),
            1 => s.w.acc.raw(|c| registry::revoke(c, &s.w.agent_id).unwrap()),
            _ => s
                .w
                .acc
                .raw(|c| registry::set_accounts(c, &s.w.agent_id, &[OTHER.to_string()]).unwrap()),
        }
        let done = s.approve(&id, &shown).unwrap();
        assert_eq!(
            (done.status, done.reason.as_deref()),
            ("failed", Some("not_permitted")),
            "case {lower}"
        );
        assert!(s.mailer.sent().is_empty());
    }
}

#[test]
fn a_forward_draft_cannot_be_sent_as_a_plain_send() {
    let s = seeded();
    s.fwd_request();
    // The agent knows no draft id, but even guessing the fake's id is refused:
    // `send` accepts only drafts made with `draft`.
    assert_eq!(
        s.send("fwd-1").result.unwrap_err(),
        bad("That draft was not created by this agent in this account.")
    );
    assert_eq!(s.approvals(), 1);
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn audit_rows_for_a_forward_hold_counts_and_the_approval_id_only() {
    let s = seeded();
    let p = json!({"account": ALLOWED, "message_id": "t1-10", "to": [RCPT], "note": NOTE});
    let id = s.call(&s.w.key, "forward", p).result.unwrap()["approval_id"]
        .as_str()
        .unwrap()
        .to_string();
    let shown = s.card_hash(&id);
    s.approve(&id, &shown).unwrap();
    let rows = s.audit();
    let created = rows
        .iter()
        .rev()
        .find(|r| r.method == "forward" && r.outcome == "ok")
        .unwrap();
    let want = format!(
        "approval={id} to=1 cc=0 bcc=0 note_chars={} attachments=1 attachment_bytes=0",
        NOTE.chars().count()
    );
    assert_eq!(created.detail.as_deref(), Some(want.as_str()));
    let sent = rows
        .iter()
        .find(|r| r.method == "forward" && r.outcome == "sent")
        .unwrap();
    let want = format!(
        "approval={id} to=1 cc=0 bcc=1 body_chars={} attachments=0",
        BODY.chars().count()
    );
    assert_eq!(sent.detail.as_deref(), Some(want.as_str()));
    let key_hash = registry::hash_key(&s.w.key);
    let extra = [
        s.w.key.as_str(),
        key_hash.as_str(),
        "MARKER",
        "marker",
        "evil.example",
        "plan.pdf",
    ];
    for r in rows {
        let cols = [r.detail, Some(r.method), Some(r.outcome), r.agent_name];
        for c in cols.into_iter().flatten() {
            assert!(!text_has_secret(&c, &extra), "audit column leaked content");
        }
    }
    assert_clean(&crate::outcome::to_json(&s.status(&id)), &extra);
}
