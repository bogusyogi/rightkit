//! Review fixes for forward and delete: the delete card binds to the messages it showed, forward
//! attachment headers are made safe, a denial blocks a repeat of the same request for 10 minutes
//! (a timeout does not), the forward attachment digest is kept with the draft record, and a
//! forward holds no process-wide lock.

use super::*;
use crate::approval_request::DECLINED_MESSAGE;
use crate::approval_store::{DECLINE_COOLDOWN_MS, TIMEOUT_MS};
use crate::forward::{attachments_digest, safe_filename, safe_mime, target_key};

fn decline_message(r: crate::gate::Handled) -> (String, String) {
    let e = r.result.unwrap_err();
    (e.code().to_string(), e.message())
}

/// Add one message to `ALLOWED`.
fn arrive(s: &Sw, thread: &str, date: i64) {
    s.w.acc.raw(|c| {
        db::apply_messages(c, ALLOWED, &[fm(thread, date, "Re: later", "a new reply")]).unwrap();
    });
}

// 1. The delete card binds to what is trashed.

#[test]
fn a_message_arriving_after_the_card_refuses_the_trash() {
    let s = sender();
    let id = s.del_request("t1");
    let shown = s.card_hash(&id);
    arrive(&s, "t1", 11);
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("failed", Some("draft_changed"))
    );
    assert!(s.trasher.trashed().is_empty(), "nothing was moved");
    let err = s.status(&id).unwrap_err();
    assert_eq!(err, AgentError::TrashFailed("draft_changed"));
    assert!(err.message().contains("Nothing was moved to Trash"));
}

#[test]
fn a_wrong_or_empty_delete_hash_trashes_nothing() {
    for wrong in ["", "not-the-hash"] {
        let s = sender();
        let id = s.del_request("t1");
        let done = s.approve(&id, wrong).unwrap();
        assert_eq!(
            (done.status, done.reason.as_deref()),
            ("failed", Some("draft_changed")),
            "{wrong:?}"
        );
        assert!(s.trasher.trashed().is_empty());
    }
}

#[test]
fn the_delete_hash_covers_the_thread_and_its_message_ids() {
    let s = sender();
    let hash = |thread: &str| {
        s.w.acc.raw(|c| {
            crate::approval_trash::thread_binding(c, ALLOWED, thread)
                .unwrap()
                .0
        })
    };
    let before = hash("t1");
    assert_eq!(hash("t1"), before, "the hash is stable");
    arrive(&s, "t2", 12);
    assert_ne!(hash("t2"), before, "another thread hashes differently");
    arrive(&s, "t1", 13);
    assert_ne!(hash("t1"), before, "a new message changes the hash");
}

// 2. Forward attachment headers.

#[test]
fn hostile_mime_types_become_octet_stream() {
    let octet = "application/octet-stream";
    let long_ok = format!("a/{}", "b".repeat(125));
    assert_eq!(long_ok.len(), 127);
    assert_eq!(safe_mime(&long_ok), long_ok);
    for ok in [
        "application/pdf",
        "image/svg+xml",
        "application/vnd.ms-excel",
        "text/x-c++src",
    ] {
        assert_eq!(safe_mime(ok), ok);
    }
    let too_long = format!("a/{}", "b".repeat(126));
    for hostile in [
        "",
        "text",
        "/plain",
        "text/",
        "a/b/c",
        "text/plain; charset=utf-8",
        "text/plain\r\nBcc: x@example.com",
        "text/pl ain",
        "text/plain ",
        "text/\"x\"",
        "text/a(b)",
        "t\u{00eb}xt/plain",
        "text/plain\u{202e}",
        "text/plain\0",
        too_long.as_str(),
    ] {
        assert_eq!(safe_mime(hostile), octet, "{hostile:?}");
    }
}

#[test]
fn hostile_filenames_are_made_safe_for_a_quoted_header() {
    for plain in ["report (final) v2.pdf", "r\u{00e9}sum\u{00e9}.pdf"] {
        assert_eq!(safe_filename(plain), plain);
    }
    assert_eq!(safe_filename("a\"b\\c\r\nd\u{202e}e"), "a_b_c__d_e");
    assert_eq!(safe_filename("tab\there\u{0}nul"), "tab_here_nul");
    assert_eq!(safe_filename(&"x".repeat(300)).chars().count(), 200);
    assert_eq!(safe_filename("   "), "attachment");
    assert_eq!(safe_filename(""), "attachment");
    for name in ["a\"; x=\"y", "\\\"", "\r\nBcc: z@example.com"] {
        let out = safe_filename(name);
        assert!(!out.contains(['"', '\\', '\r', '\n']), "{out:?}");
    }
}

// 3. Cooldown after a denial.

#[test]
fn a_denied_send_cannot_be_asked_again_for_ten_minutes() {
    let s = sender();
    let id = s.request("d1");
    s.deny(&id).unwrap();
    let (c, m) = decline_message(s.send("d1"));
    assert_eq!((c.as_str(), m.as_str()), ("rate_limited", DECLINED_MESSAGE));
    assert_eq!(m, "The user declined this request. Do not ask again.");
    s.clock.advance(DECLINE_COOLDOWN_MS - 1);
    assert_eq!(
        s.send("d1").result.unwrap_err(),
        AgentError::Quota(DECLINED_MESSAGE)
    );
    assert_eq!(s.approvals(), 1);
    s.clock.advance(1);
    assert_eq!(code(&s.send("d1").result), "ok");
    // Another draft was never blocked.
    s.own_draft("d2");
    assert_eq!(code(&s.send("d2").result), "ok");
}

#[test]
fn a_denied_delete_blocks_that_thread_only_and_only_for_that_agent() {
    let s = sender();
    arrive(&s, "t2", 12);
    let id = s.del_request("t1");
    s.deny(&id).unwrap();
    let (c, m) = decline_message(s.delete("t1"));
    assert_eq!((c.as_str(), m.as_str()), ("rate_limited", DECLINED_MESSAGE));
    assert_eq!(code(&s.delete("t2").result), "ok");
    let (_, other_key) = second_agent(&s.w, ALLOWED, Profile::SendWithApproval);
    let p = json!({"account": ALLOWED, "thread_id": "t1"});
    assert_eq!(code(&s.call(&other_key, "delete", p).result), "ok");
    s.clock.advance(DECLINE_COOLDOWN_MS - 1);
    assert_eq!(
        s.delete("t1").result.unwrap_err(),
        AgentError::Quota(DECLINED_MESSAGE)
    );
    s.clock.advance(1);
    assert_eq!(code(&s.delete("t1").result), "ok");
    assert!(s.trasher.trashed().is_empty());
}

#[test]
fn a_denied_forward_blocks_the_same_message_and_recipient_set() {
    let s = sender();
    let id = s.fwd_request();
    s.deny(&id).unwrap();
    assert_eq!(s.creator.forwards().len(), 1);
    let (c, m) = decline_message(s.forward());
    assert_eq!((c.as_str(), m.as_str()), ("rate_limited", DECLINED_MESSAGE));
    assert_eq!(s.creator.forwards().len(), 1, "no draft was built");
    // The same set written another way is the same request.
    let shouted = json!({
        "account": ALLOWED, "message_id": "t1-10",
        "to": [RCPT.to_uppercase()], "cc": [], "bcc": []
    });
    let again = s.call(&s.w.key, "forward", shouted).result;
    assert_eq!(again.unwrap_err(), AgentError::Quota(DECLINED_MESSAGE));
    // Another recipient is another request.
    let other = json!({"account": ALLOWED, "message_id": "t1-10", "to": ["else@example.com"]});
    assert_eq!(code(&s.call(&s.w.key, "forward", other).result), "ok");
    s.clock.advance(DECLINE_COOLDOWN_MS - 1);
    assert_eq!(
        s.forward().result.unwrap_err(),
        AgentError::Quota(DECLINED_MESSAGE)
    );
    s.clock.advance(1);
    assert_eq!(code(&s.forward().result), "ok");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn a_timeout_does_not_start_the_cooldown() {
    let s = sender();
    let id = s.request("d1");
    s.clock.advance(TIMEOUT_MS);
    let again = s.send("d1");
    assert_ne!(again.result.unwrap()["approval_id"], id.as_str());
    let id = s.del_request("t1");
    s.clock.advance(TIMEOUT_MS);
    let again = s.delete("t1").result.unwrap();
    assert_ne!(again["approval_id"], id.as_str());
    let id = s.fwd_request();
    s.clock.advance(TIMEOUT_MS);
    let again = s.forward().result.unwrap();
    assert_ne!(again["approval_id"], id.as_str());
}

// 4. Forward attachment digest.

fn req_for(to: &[&str], bcc: &[&str], message: &str) -> ForwardRequest {
    let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    ForwardRequest {
        account: ALLOWED.into(),
        message_id: message.into(),
        to: list(to),
        cc: Vec::new(),
        bcc: list(bcc),
        subject: "s".into(),
        body: "b".into(),
        note_chars: 0,
        attachments: Vec::new(),
    }
}

#[test]
fn the_target_key_ignores_order_case_and_repeats_but_not_the_message() {
    let key = |to: &[&str], bcc: &[&str], m: &str| target_key(&req_for(to, bcc, m));
    let a = key(&["A@example.com", "b@example.com"], &[], "m1");
    assert_eq!(a, key(&["b@example.com"], &["a@Example.com"], "m1"));
    assert_eq!(
        a,
        key(
            &["b@example.com", "a@example.com", "a@example.com"],
            &[],
            "m1"
        )
    );
    assert_ne!(a, key(&["a@example.com", "b@example.com"], &[], "m2"));
    assert_ne!(a, key(&["a@example.com"], &[], "m1"));
    assert!(!a.contains("example") && a.len() == 64);
}

#[test]
fn the_attachment_digest_depends_on_every_file_and_their_order() {
    let (a, b) = ([1u8; 32], [2u8; 32]);
    assert_eq!(attachments_digest(&[a, b]), attachments_digest(&[a, b]));
    assert_ne!(attachments_digest(&[a, b]), attachments_digest(&[b, a]));
    assert_ne!(attachments_digest(&[a]), attachments_digest(&[a, a]));
    assert_ne!(attachments_digest(&[]), attachments_digest(&[a]));
    assert_eq!(attachments_digest(&[a]).len(), 64);
}

#[test]
fn the_digest_is_stored_and_only_byte_counts_reach_the_audit_log() {
    let s = sender();
    if let Ok(made) = &mut *s.creator.forward_outcome.lock().unwrap() {
        made.attachment_digest = "digest-marker-xyz".into();
        made.attachment_bytes = 42;
    }
    let id = s.fwd_request();
    let stored: Option<String> = s.w.acc.raw(|c| {
        c.query_row(
            "SELECT attachment_digest FROM agent_drafts WHERE draft_id = 'fwd-1'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(stored.as_deref(), Some("digest-marker-xyz"));
    let created = s
        .audit()
        .into_iter()
        .find(|r| r.method == "forward" && r.outcome == "ok")
        .unwrap();
    let detail = created.detail.unwrap();
    assert!(detail.contains(&format!("approval={id}")), "{detail}");
    assert!(detail.contains("attachment_bytes=42"), "{detail}");
    assert!(!detail.contains("digest-marker"), "{detail}");
}

// 5. A forward holds no process-wide lock.

#[test]
fn a_forward_does_not_wait_for_the_mutation_lock() {
    let held = crate::gate_effects::hold_mutation_for(Duration::from_secs(60))
        .expect("the lock is free in time");
    let s = sender();
    let started = std::time::Instant::now();
    let r = s.forward().result;
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(held);
    assert_eq!(code(&r), "ok");
}

#[test]
fn forward_still_obeys_the_pending_cap_without_the_lock() {
    let s = sender();
    for n in 0..5 {
        s.request(&format!("p{n}"));
    }
    assert_eq!(s.forward().result.unwrap_err(), AgentError::RateLimited);
    assert!(s.creator.forwards().is_empty(), "no draft was built");
    assert_eq!(s.approvals(), 5);
}

// Golden vectors: the shared digest helpers must keep producing the exact bytes
// the approval, cooldown and key records were bound to.

#[test]
fn digest_helpers_keep_their_exact_output() {
    assert_eq!(
        registry::hash_key("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        target_key(&req_for(&["a@example.com", "b@example.com"], &[], "m1")),
        "2d12106a55a4d11e506aaa48e3f3611136a366d4e8c79c5f900cbd595dbf460e"
    );
    assert_eq!(
        attachments_digest(&[[1u8; 32], [2u8; 32]]),
        "b757142ae195559ae0470352b6ca09d20b088f42c9d8cc15df71b90025a5ca4c"
    );
    assert_eq!(
        crate::draft_view::content_hash(&["a@example.com".to_string()], &[], &[], "s", "b", &[]),
        "800bb7e918a761b34533076768eeaec8ef5a3f813ddaef674c658ddf018a7cc9"
    );
}
