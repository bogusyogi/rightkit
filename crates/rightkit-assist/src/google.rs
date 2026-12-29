//! Google mail discovery, messages and calendar events as the assistant's inputs.

use rightkit_google_apis::discovery::{CalendarEventRecord, Checked, Discovery, RawEvent, RawMail};

use crate::calendar::{organizer_is_self, InboundEvent};
use crate::poll::Found;
use crate::sort::InboundMail;

/// Takes what `discover_checked` returns, not a plain `Discovery`: the loop keeps or reports what a reconcile did not
/// read, and `discover` cannot say what that is.
pub fn found(checked: Checked) -> Found {
    marked(
        checked.discovery,
        checked.unread,
        checked.left_out,
        checked.listing_full,
    )
}

fn marked(
    discovery: Discovery,
    unread: Vec<String>,
    left_out: Vec<String>,
    listing_full: bool,
) -> Found {
    let found = match discovery {
        Discovery::Baseline { cursor } => Found {
            cursor,
            ids: Vec::new(),
            baseline: true,
            advanced: true,
            ..Found::default()
        },
        Discovery::Delta {
            cursor,
            ids,
            advanced,
        } => Found {
            cursor,
            ids,
            baseline: false,
            advanced,
            ..Found::default()
        },
        Discovery::Reconcile { cursor, ids, .. } => Found {
            cursor,
            ids,
            baseline: false,
            advanced: true,
            ..Found::default()
        },
    };
    Found {
        unread,
        left_out,
        listing_full,
        ..found
    }
}

fn inbound_event(e: RawEvent, cancelled: bool, owner: &[String]) -> InboundEvent {
    let mine = organizer_is_self(&e.organizer, &e.my_response, e.attendee_count, owner);
    InboundEvent {
        id: e.id,
        calendar_id: e.calendar_id,
        summary: e.summary,
        location: e.location,
        start: e.start,
        end: e.end,
        all_day: e.all_day,
        my_response: e.my_response,
        cancelled,
        organizer_is_self: mine,
    }
}

/// `owner` is the addresses that are the user's own.
pub fn events(raw: Vec<RawEvent>, owner: &[String]) -> Vec<InboundEvent> {
    raw.into_iter()
        .map(|e| inbound_event(e, false, owner))
        .collect()
}

/// Like [`events`], preserving explicit cancellation records from
/// [`rightkit_google_apis::discovery::events_with_deleted`] so cancelled Google Calendar events
/// retire their facts without retiring live events omitted by pagination.
pub fn events_with_deleted(raw: Vec<CalendarEventRecord>, owner: &[String]) -> Vec<InboundEvent> {
    raw.into_iter()
        .map(|record| inbound_event(record.event, record.cancelled, owner))
        .collect()
}

pub fn inbound(raw: RawMail) -> InboundMail {
    let from = if raw.from_name.trim().is_empty() {
        raw.from_addr.clone()
    } else {
        format!("{} <{}>", raw.from_name, raw.from_addr)
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut put = |name: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
            headers.push((name.to_string(), value));
        }
    };
    put("To", Some(raw.to));
    put("Cc", Some(raw.cc));
    put("Reply-To", raw.reply_to);
    put("List-Unsubscribe", raw.list_unsubscribe);
    put("Authentication-Results", raw.auth_results);
    InboundMail {
        from,
        subject: raw.subject,
        headers,
        plain_text: raw.plain.unwrap_or_default(),
        html: raw.html,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cursor is past all of these: what is dropped here is never read and never reported.
    #[test]
    fn a_reconcile_keeps_what_it_did_not_read() {
        let found = marked(
            Discovery::Reconcile {
                cursor: "9".into(),
                ids: vec!["a".into()],
                reason: "cursor_too_old",
            },
            vec!["unread".into()],
            vec!["left".into()],
            true,
        );
        assert_eq!(found.unread, ["unread"]);
        assert_eq!(found.left_out, ["left"]);
        assert!(found.listing_full);
    }

    #[test]
    fn propagated_google_cancellation_retires_calendar_fact() {
        let raw = RawEvent {
            id: "evt-1".into(),
            calendar_id: "primary".into(),
            summary: "Planning".into(),
            location: String::new(),
            start: "2026-06-15T10:00:00Z".into(),
            end: "2026-06-15T11:00:00Z".into(),
            all_day: false,
            my_response: "accepted".into(),
            organizer: "owner@example.com".into(),
            attendee_count: 1,
        };
        let owner = vec!["owner@example.com".to_string()];
        let live = events_with_deleted(vec![CalendarEventRecord::new(raw.clone(), false)], &owner);
        let deleted = events_with_deleted(vec![CalendarEventRecord::new(raw, true)], &owner);
        assert!(!live[0].cancelled);
        assert!(deleted[0].cancelled);
        assert_ne!(
            crate::calendar_poll::event_print(&live[0]),
            crate::calendar_poll::event_print(&deleted[0])
        );
        assert!(crate::calendar::extract(&live[0]).is_some());
        assert!(crate::calendar::extract(&deleted[0]).is_none());
    }
}
