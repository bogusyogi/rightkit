//! The user's side: card, Approve and Deny. The only thing that makes the fake Gmail "send" is
//! `approval::approve`; every other path must leave it idle.

use super::*;
use crate::approval;
use crate::approval_store::{HOUR_MS, TIMEOUT_MS};
use crate::draft_view::AttachmentInfo;
use rightkit_approvals::Store;

#[test]
fn approve_sends_once_and_the_agent_sees_sent() {
    let s = sender();
    let id = s.request("d1");
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    assert_eq!(card.agent_name, "test agent");
    assert_eq!(card.account, ALLOWED);
    assert_eq!(card.to, vec![RCPT.to_string()]);
    assert_eq!(card.bcc, vec!["hidden-marker@example.com".to_string()]);
    assert_eq!((card.subject.as_str(), card.body.as_str()), (SUBJECT, BODY));
    assert!(card.attachments.is_empty());
    assert!(s.mailer.sent().is_empty(), "showing the card sends nothing");
    let done = s.approve(&id, &card.content_hash).unwrap();
    assert_eq!((done.status, done.reason), ("sent", None));
    assert_eq!(
        s.mailer.sent(),
        vec![(ALLOWED.to_string(), "d1".to_string())]
    );
    assert_eq!(s.status(&id).unwrap()["status"], "sent");
    assert_eq!(decisions(&s, "send"), ["approved", "sent"]);
}

#[test]
fn the_card_lists_attachment_names_and_flags_an_edited_draft() {
    let s = sender();
    let id = s.request("d1");
    // The agent's recorded hash is "hash": the fetched draft differs.
    s.mailer.edit(|d| {
        d.attachments = vec![AttachmentInfo {
            name: "plan.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 10,
        }]
    });
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    assert_eq!(card.attachments[0].name, "plan.pdf");
    assert!(card.edited_since_created);
}

#[test]
fn nothing_is_sent_without_an_approve() {
    let s = sender();
    let id = s.request("d1");
    // Reading, polling, listing and time passing never send.
    let _ = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).unwrap();
    let _ = approval::pending(&s.w.acc, &s.clock).unwrap();
    for _ in 0..3 {
        let _ = s.status(&id);
    }
    s.clock.advance(TIMEOUT_MS * 2);
    let _ = s.status(&id);
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn a_changed_draft_is_refused_and_nothing_is_sent() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.mailer
        .edit(|d| d.to.push("evil-marker@example.com".into()));
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("failed", Some("draft_changed"))
    );
    assert!(s.mailer.sent().is_empty());
    let err = s.status(&id).unwrap_err();
    assert_eq!(err, AgentError::DraftChanged);
    assert_eq!(err.code(), "draft_changed");
    assert_eq!(decisions(&s, "send"), ["approved", "send_failed"]);
    // It is final: another Approve does not retry.
    s.mailer.edit(|d| {
        d.to.pop();
    });
    let again = s.approve(&id, &shown).unwrap();
    assert_eq!(again.status, "failed");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn deny_is_final_and_reported_with_reason_user() {
    let s = sender();
    let id = s.request("d1");
    let done = s.deny(&id).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("denied", Some("user"))
    );
    let err = s.status(&id).unwrap_err();
    assert_eq!(err, AgentError::ApprovalDenied("user"));
    assert_eq!(err.code(), "approval_denied");
    assert_eq!(
        crate::outcome::to_json(&Err(err))["error"]["reason"],
        "user"
    );
    // Approving a denied request does nothing.
    let late = s.approve(&id, "anything").unwrap();
    assert_eq!(late.status, "denied");
    assert!(s.mailer.sent().is_empty());
    assert_eq!(s.mailer.fetches.load(Ordering::SeqCst), 0);
    assert_eq!(decisions(&s, "send"), ["denied"]);
}

#[test]
fn timeout_before_the_boundary_is_approvable_and_at_it_is_not() {
    // One millisecond before the 15 minutes: Approve still works.
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.clock.advance(TIMEOUT_MS - 1);
    assert_eq!(s.approve(&id, &shown).unwrap().status, "sent");
    // Exactly at 15 minutes: denied with reason timeout, never approved.
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.clock.advance(TIMEOUT_MS);
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("denied", Some("timeout"))
    );
    assert!(s.mailer.sent().is_empty());
    assert_eq!(
        s.status(&id).unwrap_err(),
        AgentError::ApprovalDenied("timeout")
    );
}

#[test]
fn a_late_approve_after_the_timeout_never_sends() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.clock.advance(TIMEOUT_MS + HOUR_MS);
    let fetches = s.mailer.fetches.load(Ordering::SeqCst);
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("denied", Some("timeout"))
    );
    assert!(s.mailer.sent().is_empty());
    assert_eq!(
        s.mailer.fetches.load(Ordering::SeqCst),
        fetches,
        "no fetch either"
    );
    assert_eq!(decisions(&s, "send"), ["denied"]);
    // The card is gone and the list is empty; the draft was not touched.
    assert!(approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id).is_err());
    assert!(approval::pending(&s.w.acc, &s.clock).unwrap().is_empty());
}

#[test]
fn a_restart_turns_pending_into_timeout() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.clock.restart();
    assert!(approval::pending(&s.w.acc, &s.clock).unwrap().is_empty());
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(
        (done.status, done.reason.as_deref()),
        ("denied", Some("timeout"))
    );
    assert!(s.mailer.sent().is_empty());
    assert_eq!(
        s.status(&id).unwrap_err(),
        AgentError::ApprovalDenied("timeout")
    );
}

#[test]
fn a_send_left_in_flight_by_a_crash_is_failed_not_retried() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.claim_without_effect(&id);
    assert_eq!(s.status(&id).unwrap()["status"], "approved");
    s.clock.restart();
    let err = s.status(&id).unwrap_err();
    assert_eq!(err, AgentError::SendFailed("unknown_outcome"));
    assert_eq!(s.approve(&id, &shown).unwrap().status, "failed");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn a_locked_app_decides_and_shows_nothing() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.w.acc.locked.store(true, Ordering::SeqCst);
    let locked = crate::access::LOCKED_MESSAGE;
    assert_eq!(s.approve(&id, &shown).unwrap_err(), locked);
    assert_eq!(s.deny(&id).unwrap_err(), locked);
    assert_eq!(approval::pending(&s.w.acc, &s.clock).unwrap_err(), locked);
    let card = approval::card(&s.w.acc, &s.mailer, &s.files, &s.clock, &id);
    assert_eq!(card.unwrap_err(), locked);
    // Agents are refused too.
    assert_eq!(s.status(&id).unwrap_err(), AgentError::AppLocked);
    assert_eq!(s.send("d1").result.unwrap_err(), AgentError::AppLocked);
    assert!(s.mailer.sent().is_empty());
    s.w.acc.locked.store(false, Ordering::SeqCst);
    assert_eq!(s.approve(&id, &shown).unwrap().status, "sent");
}

#[test]
fn a_double_approve_sends_once() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    let first = s.approve(&id, &shown).unwrap();
    let second = s.approve(&id, &shown).unwrap();
    assert_eq!(first.status, "sent");
    assert_ne!(second.status, "failed");
    assert_eq!(s.mailer.sent().len(), 1);
    // Two windows clicking at the same moment: still exactly one send.
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    std::thread::scope(|t| {
        for _ in 0..4 {
            t.spawn(|| {
                let _ = s.approve(&id, &shown);
            });
        }
    });
    assert_eq!(s.mailer.sent().len(), 1);
    assert_eq!(decisions(&s, "send"), ["approved", "sent"]);
}

#[test]
fn a_denial_and_an_approval_racing_decide_once() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    std::thread::scope(|t| {
        t.spawn(|| {
            let _ = s.approve(&id, &shown);
        });
        t.spawn(|| {
            let _ = s.deny(&id);
        });
    });
    let sent = s.mailer.sent().len();
    let status = s.status(&id).map(|v| v["status"].clone());
    match status {
        Ok(v) => assert_eq!((v, sent), ("sent".into(), 1)),
        Err(e) => assert_eq!((e, sent), (AgentError::ApprovalDenied("user"), 0)),
    }
}

#[test]
fn an_unknown_outcome_is_never_retried() {
    for why in [MailFailure::Timeout, MailFailure::Gmail] {
        let s = sender();
        let id = s.request("d1");
        let shown = s.card_hash(&id);
        *s.mailer.deliver_result.lock().unwrap() = Err(why);
        let done = s.approve(&id, &shown).unwrap();
        assert_eq!(
            (done.status, done.reason.as_deref()),
            ("failed", Some("unknown_outcome"))
        );
        assert_eq!(
            s.status(&id).unwrap_err(),
            AgentError::SendFailed("unknown_outcome")
        );
        // A second Approve, even with a good Gmail, does not send again.
        *s.mailer.deliver_result.lock().unwrap() = Ok("m".into());
        assert_eq!(s.approve(&id, &shown).unwrap().status, "failed");
        assert_eq!(s.mailer.sent().len(), 1);
        assert_eq!(decisions(&s, "send"), ["approved", "send_failed"]);
    }
}

#[test]
fn missing_credentials_fail_cleanly() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    *s.mailer.deliver_result.lock().unwrap() = Err(MailFailure::NoCredentials);
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(done.reason.as_deref(), Some("no_credentials"));
    assert_eq!(
        s.status(&id).unwrap_err(),
        AgentError::SendFailed("no_credentials")
    );
}

#[test]
fn an_unreadable_draft_fails_without_sending() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    *s.mailer.draft.lock().unwrap() = Err(MailFailure::Gmail);
    let done = s.approve(&id, &shown).unwrap();
    assert_eq!(done.reason.as_deref(), Some("fetch_failed"));
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn losing_the_right_to_send_before_approve_blocks_the_send() {
    for lower in [0, 1, 2] {
        let s = sender();
        let id = s.request("d1");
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
fn pending_lists_ids_without_content() {
    let s = sender();
    let a = s.request("d1");
    let b = s.request("d2");
    let list = approval::pending(&s.w.acc, &s.clock).unwrap();
    assert_eq!(
        list.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
        vec![a, b]
    );
    assert_eq!(list[0].agent_name, "test agent");
    let text = serde_json::to_string(&list).unwrap();
    // The account id is listed; nothing from the draft is.
    for m in ["MARKER", "marker"] {
        assert!(!text.contains(m));
    }
    assert_eq!(s.mailer.fetches.load(Ordering::SeqCst), 0);
}

#[test]
fn audit_rows_for_decisions_hold_counts_and_the_approval_id_only() {
    let s = sender();
    let id = s.request("d1");
    let shown = s.card_hash(&id);
    s.approve(&id, &shown).unwrap();
    let rows = s.audit();
    let sent = rows.iter().find(|r| r.outcome == "sent").unwrap();
    assert_eq!(sent.method, "send");
    assert_eq!(sent.scope.as_deref(), Some(ALLOWED));
    assert_eq!(sent.agent_id.as_deref(), Some(s.w.agent_id.as_str()));
    let want = format!(
        "approval={id} to=1 cc=0 bcc=1 body_chars={} attachments=0",
        BODY.chars().count()
    );
    assert_eq!(sent.detail.as_deref(), Some(want.as_str()));
    // The gate refuses to log anything that is not an id, a count or a code.
    let a =
        s.w.acc
            .raw(|c| SqlStore::new(c, "boot-a").get(&id).unwrap().unwrap());
    s.w.acc.raw(|c| {
        crate::gate::record_decision(
            c,
            &a,
            crate::gate::Decision::Denied,
            "to=someone@example.com",
        )
        .unwrap()
    });
    let last = &s.audit()[0];
    assert!(last.detail.as_deref().unwrap().ends_with("detail=withheld"));
}
