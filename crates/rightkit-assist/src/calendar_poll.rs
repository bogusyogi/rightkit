//! The calendar half of the poll: read the owner's calendar a day back and 90 days ahead, and run each event the loop has not
//! seen, or has seen change, through the calendar loop (code only, never a model). Same neutral rules as [`crate::poll`]: the host
//! supplies the events and takes the findings.

use std::collections::BTreeMap;

use crate::calendar::{new_signal, InboundEvent};
use crate::pipeline;
use crate::poll::{Pass, PollHost, ACCOUNT};
use crate::state::AssistStore;

/// A day back.
pub const CALENDAR_BACK_SECS: i64 = 86_400;
/// 90 days ahead.
pub const CALENDAR_AHEAD_SECS: i64 = 90 * 86_400;

/// What changes an event's facts: its title, place, times, all-day flag, cancellation and the owner's answer.
pub fn event_print(event: &InboundEvent) -> String {
    let text = format!(
        "event\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        event.summary,
        event.location,
        event.start,
        event.end,
        event.all_day,
        event.my_response,
        event.cancelled
    );
    rightkit_fs::digest::sha256_bytes(text.as_bytes())
}

/// Reads the owner's calendar and runs each event the loop has not seen, or has seen change: one signal per event, the event as a
/// typed fact, and the checks over every fact the loop holds. Findings go to the host's Inbox as for mail. Returns how many events
/// were run.
pub fn calendar_pass<H: PollHost, S: AssistStore>(
    host: &H,
    store: &S,
    pass: &mut Pass,
    now: i64,
) -> Result<usize, String> {
    let owner = store.snapshot()?.sender_lists.owner_addresses;
    let found = host.events(
        now.saturating_sub(CALENDAR_BACK_SECS),
        now.saturating_add(CALENDAR_AHEAD_SECS),
        &owner,
    )?;
    let mut prints = BTreeMap::new();
    let mut run = 0;
    for event in &found {
        let new = new_signal(ACCOUNT, event, now);
        let print = event_print(event);
        prints.insert(new.message_id.clone(), print.clone());
        let admission = store.update(|state| state.admit(&new))?;
        let report = if admission.created {
            store.update(|state| {
                pipeline::prepare_calendar(state, &admission.signal_id, event, now)
            })??
        } else if pass.poll.event_prints.get(&new.message_id) != Some(&print) {
            store.update(|state| {
                pipeline::refresh_calendar(state, &admission.signal_id, event, now)
            })??
        } else {
            continue;
        };
        run += 1;
        host.deliver(report);
    }
    pass.poll.event_prints = prints;
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar_checks::CALENDAR_CONFLICT;
    use crate::pipeline::RunReport;
    use crate::poll::{Found, PollState};
    use crate::sort::InboundMail;
    use crate::state::MemoryAssistStore;
    use std::path::PathBuf;
    use std::sync::Mutex;

    struct CalendarHost {
        events: Mutex<Vec<InboundEvent>>,
        delivered: Mutex<Vec<RunReport>>,
    }

    impl CalendarHost {
        fn new(events: Vec<InboundEvent>) -> Self {
            Self {
                events: Mutex::new(events),
                delivered: Mutex::new(Vec::new()),
            }
        }

        fn set_events(&self, events: Vec<InboundEvent>) {
            *self.events.lock().unwrap() = events;
        }
    }

    impl PollHost for CalendarHost {
        fn discover(&self, _: Option<&str>, _: i64, _: usize) -> Result<Found, String> {
            Ok(Found::default())
        }
        fn fetch(&self, _: &str) -> Result<InboundMail, String> {
            Err("unused".into())
        }
        fn events(&self, _: i64, _: i64, _: &[String]) -> Result<Vec<InboundEvent>, String> {
            Ok(self.events.lock().unwrap().clone())
        }
        fn model_switch_on(&self) -> bool {
            false
        }
        fn answer(&self, _: &str, _: &str) -> Result<String, String> {
            Err("unused".into())
        }
        fn deliver(&self, report: RunReport) -> usize {
            let count = report.findings.len();
            self.delivered.lock().unwrap().push(report);
            count
        }
        fn warn(&self, _: &str, _: &str) {}
    }

    fn timed_event(id: &str, start: &str, end: &str, cancelled: bool) -> InboundEvent {
        InboundEvent {
            id: id.into(),
            calendar_id: "primary".into(),
            summary: format!("Meeting {id}"),
            location: "Room A".into(),
            start: start.into(),
            end: end.into(),
            all_day: false,
            my_response: "accepted".into(),
            cancelled,
            organizer_is_self: true,
        }
    }

    #[test]
    fn cancellation_only_update_changes_fingerprint_and_retires_fact() {
        let live = timed_event("e1", "2026-06-15T10:00:00Z", "2026-06-15T11:00:00Z", false);
        let mut cancelled = live.clone();
        cancelled.cancelled = true;
        assert_ne!(event_print(&live), event_print(&cancelled));

        let store = MemoryAssistStore::default();
        let host = CalendarHost::new(vec![live.clone()]);
        let mut pass = Pass::new(PathBuf::from("."), PollState::default());
        let now = rightkit_time::DateTime::parse_rfc3339("2026-06-15T08:00:00Z")
            .unwrap()
            .unix_seconds();

        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 1);
        assert_eq!(store.snapshot().unwrap().facts.len(), 1);

        // Same event fields with only `cancelled` flipped to true must re-run and drop the fact.
        host.set_events(vec![cancelled]);
        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 1);
        assert!(
            store.snapshot().unwrap().facts.is_empty(),
            "cancelled event fact must be retired"
        );

        // A later meeting at the same time must not conflict against the cancelled event.
        let overlap = timed_event("e2", "2026-06-15T10:30:00Z", "2026-06-15T11:30:00Z", false);
        host.set_events(vec![overlap]);
        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 1);
        let delivered = host.delivered.lock().unwrap();
        let last = delivered.last().unwrap();
        assert!(
            !last
                .findings
                .iter()
                .any(|f| f.check_id == CALENDAR_CONFLICT),
            "cancelled event must not trigger a conflict: {:?}",
            last.findings
        );
    }

    #[test]
    fn truncated_page_omitting_live_event_keeps_its_fact_until_explicit_cancellation() {
        let e1 = timed_event("e1", "2026-06-15T10:00:00Z", "2026-06-15T11:00:00Z", false);
        let e2 = timed_event("e2", "2026-06-15T14:00:00Z", "2026-06-15T15:00:00Z", false);
        let store = MemoryAssistStore::default();
        let host = CalendarHost::new(vec![e1.clone(), e2.clone()]);
        let mut pass = Pass::new(PathBuf::from("."), PollState::default());
        let now = rightkit_time::DateTime::parse_rfc3339("2026-06-15T08:00:00Z")
            .unwrap()
            .unix_seconds();

        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 2);
        assert_eq!(store.snapshot().unwrap().facts.len(), 2);

        // Pass 2: truncated listing returns only e1; e2 is omitted, NOT cancelled.
        host.set_events(vec![e1.clone()]);
        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 0);
        assert_eq!(
            store.snapshot().unwrap().facts.len(),
            2,
            "missing live event on a truncated page must keep its fact"
        );

        // Pass 3: explicit cancellation arrives for e2 -> now e2's fact is retired.
        let mut e2_cancelled = e2.clone();
        e2_cancelled.cancelled = true;
        host.set_events(vec![e1, e2_cancelled]);
        assert_eq!(calendar_pass(&host, &store, &mut pass, now).unwrap(), 1);
        assert_eq!(store.snapshot().unwrap().facts.len(), 1);
    }
}
