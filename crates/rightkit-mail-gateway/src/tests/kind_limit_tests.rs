//! Limits for forward and delete on the injected clock. A forward shares the send allowance; a
//! delete has its own; the pending cap is shared by all three.
use super::*;
use crate::approval_store::{
    DAY_MS, DELETE_DAILY_LIMIT, DELETE_HOURLY_LIMIT, HOUR_MS, PENDING_CAP,
};

#[derive(Clone, Copy)]
enum Ask {
    Send,
    Forward,
    Delete,
}

/// Make one request of `kind` and deny it at once, so the pending cap never interferes with
/// the limits. Returns the reply code.
fn ask_and_deny(s: &Sw, kind: Ask, n: usize) -> &'static str {
    let r = match kind {
        Ask::Send => {
            let id = format!("draft-{n}");
            s.own_draft(&id);
            s.send(&id).result
        }
        Ask::Forward => s.forward().result,
        Ask::Delete => s.delete("t1").result,
    };
    let c = code(&r);
    if let Ok(v) = r {
        let id = v["approval_id"].as_str().unwrap();
        s.deny(id).unwrap();
        // One target is repeated to count requests, so the decline cooldown (see
        // hardening_tests) is taken out of the way.
        s.w.acc.raw(|c| {
            c.execute(
                "UPDATE agent_approvals SET target_key = NULL WHERE id = ?1",
                [id],
            )
            .unwrap();
        });
    }
    c
}

#[test]
fn ten_forwards_an_hour_and_an_over_limit_one_builds_no_draft() {
    let s = sender();
    for n in 0..10 {
        assert_eq!(ask_and_deny(&s, Ask::Forward, n), "ok", "request {n}");
    }
    assert_eq!(ask_and_deny(&s, Ask::Forward, 10), "rate_limited");
    assert_eq!(s.approvals(), 10);
    assert_eq!(s.creator.forwards().len(), 10);
    s.clock.advance(HOUR_MS - 1);
    assert_eq!(ask_and_deny(&s, Ask::Forward, 11), "rate_limited");
    s.clock.advance(1);
    assert_eq!(ask_and_deny(&s, Ask::Forward, 12), "ok");
}

#[test]
fn sends_and_forwards_share_one_allowance() {
    let s = sender();
    for n in 0..5 {
        assert_eq!(ask_and_deny(&s, Ask::Send, n), "ok");
        assert_eq!(ask_and_deny(&s, Ask::Forward, n), "ok");
    }
    assert_eq!(ask_and_deny(&s, Ask::Send, 5), "rate_limited");
    assert_eq!(ask_and_deny(&s, Ask::Forward, 5), "rate_limited");
    // Deletes are counted apart: still free.
    assert_eq!(ask_and_deny(&s, Ask::Delete, 0), "ok");
}

#[test]
fn twenty_deletes_an_hour_per_agent_and_the_window_rolls() {
    let s = sender();
    for n in 0..DELETE_HOURLY_LIMIT as usize {
        assert_eq!(ask_and_deny(&s, Ask::Delete, n), "ok", "request {n}");
    }
    assert_eq!(ask_and_deny(&s, Ask::Delete, 20), "rate_limited");
    assert_eq!(s.approvals(), 20);
    s.clock.advance(HOUR_MS - 1);
    assert_eq!(ask_and_deny(&s, Ask::Delete, 21), "rate_limited");
    s.clock.advance(1);
    assert_eq!(ask_and_deny(&s, Ask::Delete, 22), "ok");
}

#[test]
fn a_hundred_deletes_a_day_per_agent() {
    let s = sender();
    for n in 0..DELETE_DAILY_LIMIT as usize {
        assert_eq!(ask_and_deny(&s, Ask::Delete, n), "ok", "request {n}");
        if n % 20 == 19 {
            s.clock.advance(HOUR_MS);
        }
    }
    // 100 in the last 5 hours, none in the last hour: only the day cap bites.
    assert_eq!(ask_and_deny(&s, Ask::Delete, 100), "rate_limited");
    assert_eq!(s.approvals(), 100);
    s.clock.advance(DAY_MS - 5 * HOUR_MS - 1);
    assert_eq!(ask_and_deny(&s, Ask::Delete, 101), "rate_limited");
    s.clock.advance(1);
    assert_eq!(ask_and_deny(&s, Ask::Delete, 102), "ok");
}

#[test]
fn the_delete_limit_counts_every_agent_on_the_account_and_not_the_send_limit() {
    let s = sender();
    for n in 0..20 {
        assert_eq!(ask_and_deny(&s, Ask::Delete, n), "ok");
    }
    // The send allowance is untouched by deletes.
    assert_eq!(ask_and_deny(&s, Ask::Send, 0), "ok");
    assert_eq!(ask_and_deny(&s, Ask::Forward, 0), "ok");
    let (_, other_key) = second_agent(&s.w, ALLOWED, Profile::SendWithApproval);
    let p = json!({"account": ALLOWED, "thread_id": "t1"});
    assert_eq!(
        code(&s.call(&other_key, "delete", p.clone()).result),
        "rate_limited"
    );
    s.clock.advance(HOUR_MS);
    assert_eq!(code(&s.call(&other_key, "delete", p).result), "ok");
}

#[test]
fn at_most_five_pending_across_all_three_kinds() {
    let s = sender();
    let ids = [
        s.request("p0"),
        s.request("p1"),
        s.fwd_request(),
        s.del_request("t1"),
        s.fwd_request(),
    ];
    assert_eq!(ids.len() as i64, PENDING_CAP);
    s.own_draft("p-extra");
    assert_eq!(code(&s.send("p-extra").result), "rate_limited");
    assert_eq!(code(&s.forward().result), "rate_limited");
    assert_eq!(
        s.creator.forwards().len(),
        2,
        "no draft was built for the refused forward"
    );
    // A repeat of the pending delete is the same approval, not a new one.
    assert_eq!(
        s.delete("t1").result.unwrap()["approval_id"],
        ids[3].as_str()
    );
    assert_eq!(s.approvals(), PENDING_CAP);
    // Another thread's delete is a new request and hits the cap.
    s.w.acc.raw(|c| {
        db::apply_messages(c, ALLOWED, &[fm("t2", 12, "Second", "second body")]).unwrap();
    });
    assert_eq!(code(&s.delete("t2").result), "rate_limited");
    // Deciding one frees a slot, whatever its kind.
    s.deny(&ids[3]).unwrap();
    assert_eq!(code(&s.delete("t2").result), "ok");
}
