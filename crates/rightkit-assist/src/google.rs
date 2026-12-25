//! Google mail discovery, messages and calendar events as the assistant's inputs.

use rightkit_google_apis::discovery::{Checked, Discovery, RawEvent, RawMail};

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

/// `owner` is the addresses that are the user's own.
pub fn events(raw: Vec<RawEvent>, owner: &[String]) -> Vec<InboundEvent> {
    raw.into_iter()
        .map(|e| {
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
                cancelled: false,
                organizer_is_self: mine,
            }
        })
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
}
