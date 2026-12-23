//! Send limits (10 per hour, 50 per day, per agent and per account), the pending cap and the
//! rolling windows, all on an injected clock.

use super::*;
use crate::approval_store::{record_draft, DAY_MS, HOUR_MS, PENDING_CAP};

/// Request a send for a fresh draft and deny it at once, so the pending cap never interferes
/// with the limits.
fn ask_and_deny(s: &Sw, n: usize) -> Result<(), AgentError> {
    let id = format!("draft-{n}");
    s.own_draft(&id);
    let v = s.send(&id).result?;
    s.deny(v["approval_id"].as_str().unwrap()).unwrap();
    Ok(())
}

#[test]
fn ten_per_hour_per_agent_and_the_window_rolls() {
    let s = sender();
    for n in 0..10 {
        assert_eq!(ask_and_deny(&s, n), Ok(()), "request {n}");
    }
    assert_eq!(ask_and_deny(&s, 10), Err(AgentError::RateLimited));
    assert_eq!(
        s.approvals(),
        10,
        "an over-limit request creates no approval"
    );
    // One millisecond short of the hour: still limited. At the hour: free.
    s.clock.advance(HOUR_MS - 1);
    assert_eq!(ask_and_deny(&s, 11), Err(AgentError::RateLimited));
    s.clock.advance(1);
    assert_eq!(ask_and_deny(&s, 12), Ok(()));
}

#[test]
fn fifty_per_day_per_agent() {
    let s = sender();
    let mut n = 0;
    for _hour in 0..5 {
        for _ in 0..10 {
            assert_eq!(ask_and_deny(&s, n), Ok(()), "request {n}");
            n += 1;
        }
        s.clock.advance(HOUR_MS);
    }
    // 50 in the last 5 hours, none in the last hour: only the day cap bites.
    assert_eq!(ask_and_deny(&s, n), Err(AgentError::RateLimited));
    assert_eq!(s.approvals(), 50);
    // The first batch leaves the 24 hour window exactly at 24 hours.
    s.clock.advance(DAY_MS - 5 * HOUR_MS - 1);
    assert_eq!(ask_and_deny(&s, n + 1), Err(AgentError::RateLimited));
    s.clock.advance(1);
    assert_eq!(ask_and_deny(&s, n + 2), Ok(()));
}

#[test]
fn the_per_account_limit_counts_every_agent() {
    let s = sender();
    for n in 0..10 {
        assert_eq!(ask_and_deny(&s, n), Ok(()));
    }
    // A second agent with no requests of its own is still stopped by the
    // account's hourly total.
    let (other_id, other_key) = second_agent(&s.w, ALLOWED, Profile::SendWithApproval);
    s.w.acc
        .raw(|c| record_draft(c, &other_id, ALLOWED, "theirs", "h", 1).unwrap());
    let p = json!({"account": ALLOWED, "draft_id": "theirs"});
    let r = s.call(&other_key, "send", p.clone()).result;
    assert_eq!(r.unwrap_err(), AgentError::RateLimited);
    assert_eq!(s.approvals(), 10);
    s.clock.advance(HOUR_MS);
    assert_eq!(code(&s.call(&other_key, "send", p).result), "ok");
}

#[test]
fn the_per_agent_limit_is_not_shared_with_other_agents() {
    let s = sender();
    // A second account the first agent cannot use: the second agent fills it.
    let (other_id, other_key) = second_agent(&s.w, OTHER, Profile::SendWithApproval);
    for n in 0..10 {
        let d = format!("o{n}");
        s.w.acc
            .raw(|c| record_draft(c, &other_id, OTHER, &d, "h", 1).unwrap());
        let p = json!({"account": OTHER, "draft_id": d});
        let v = s.call(&other_key, "send", p).result.unwrap();
        s.deny(v["approval_id"].as_str().unwrap()).unwrap();
    }
    // The first agent, on another account, is unaffected.
    assert_eq!(ask_and_deny(&s, 0), Ok(()));
}

#[test]
fn at_most_five_pending_per_agent() {
    let s = sender();
    let mut ids = Vec::new();
    for n in 0..PENDING_CAP {
        ids.push(s.request(&format!("p{n}")));
    }
    s.own_draft("p-extra");
    assert_eq!(
        s.send("p-extra").result.unwrap_err(),
        AgentError::RateLimited
    );
    assert_eq!(s.approvals(), PENDING_CAP);
    assert!(s.mailer.sent().is_empty());
    // Deciding one frees a slot.
    s.deny(&ids[0]).unwrap();
    assert_eq!(code(&s.send("p-extra").result), "ok");
}
