//! Mail discovery for a noticing loop: which messages are new since a Gmail history cursor, one
//! message read whole, and the events of a calendar window. Plain values in, plain values out: no
//! library type, error text or token crosses to the caller except as a [`Fault`], which the caller
//! maps to its own failure codes.
//!
//! * **Discovery** ([`discover`]) never lists more than it must. With no cursor it only takes the
//!   account's current history id as a baseline ([`Discovery::Baseline`]): mail that arrived
//!   before the loop was switched on is not read. With a cursor it asks Gmail what changed
//!   ([`Discovery::Delta`]). A cursor Gmail has forgotten, or more than [`DELTA_MAX`] changed
//!   messages, forces one reconcile ([`Discovery::Reconcile`]): the newest messages of the label
//!   again and a fresh cursor, the baseline taken before the listing so mail that arrives meanwhile
//!   is replayed by the next delta.
//! * **A message that cannot be read** is not silently skipped. A delta keeps the old cursor, so
//!   the next one names it again. A reconcile lists its id with the others, and [`fetch`] on that
//!   id reports the failure. What the cursor does then depends on the call. [`discover`] does not
//!   say which id was not read, so it keeps the old cursor and the next pass reconciles again.
//!   [`discover_checked`] names it ([`Checked::unread`]) and returns the fresh cursor, so newer
//!   mail keeps arriving by delta while that message stays unreadable. **Its caller must keep the
//!   id and read it again**: no later discovery is bound to name it, and the caller decides when
//!   to give up.
//! * **A delta that turns into a reconcile** takes the ids it failed to read with it: each is read
//!   again and listed if it has the label or still cannot be read. If Gmail throttled a read, the
//!   id is not known, so the discovery fails and the cursor stays.
//! * **What a reconcile does not cover.** It lists the newest `reconcile_max` of the label, so
//!   older mail that arrived since the old cursor is not listed, and the cursor moves past it. After
//!   more than [`DELTA_MAX`] changes that includes mail the delta had already read. Only
//!   [`discover_checked`] tells: those ids ([`Checked::left_out`]), the ids it could not read
//!   ([`Checked::unread`]) and whether the listing was full ([`Checked::listing_full`]).
//! * **Not before.** Gmail reports a changed message for any label change (read, archived), so a
//!   delta also names old mail the owner touched. Only messages Gmail received at or after
//!   `not_before_ms` are returned (an id a reconcile could not read has no known time and is
//!   listed: check [`RawMail::internal_ms`] once it reads).
//! * **Reading** ([`fetch`]) returns the headers a loop sorts on, the plain and HTML bodies and
//!   nothing else: no attachment content.
//!
//! The functions are async and take the shared client; the caller owns the runtime and deadlines.

use crate::calendar::{self, PageCap};
use crate::gmail::{self, FetchedMessage, FullSyncApi};
use crate::google::{Google, GoogleError};

/// More changed messages than this since a cursor are not read one by one: the pass reconciles instead.
pub const DELTA_MAX: usize = 100;
/// Most ids a delta returns. A reconcile returns every id it listed or carried over.
pub const IDS_MAX: usize = 100;
/// Pages of events one read follows.
pub const EVENT_PAGES: usize = 4;

/// Why a read did not complete. The text a library error carries can hold a response body, so the
/// caller classifies it and drops it.
#[derive(Debug)]
pub enum Fault {
    /// A typed library failure.
    Google(GoogleError),
    /// Gmail no longer has that message (HTTP 404).
    NotFound,
    /// A time could not be written as RFC 3339.
    BadTime,
}

/// One message as a loop needs it. Every text field was written by the sender (outside text).
#[derive(Clone, Debug)]
pub struct RawMail {
    pub id: String,
    pub from_name: String,
    pub from_addr: String,
    pub to: String,
    pub cc: String,
    pub reply_to: Option<String>,
    pub list_unsubscribe: Option<String>,
    pub auth_results: Option<String>,
    pub subject: String,
    /// Gmail's receive time, Unix milliseconds.
    pub internal_ms: i64,
    pub plain: Option<String>,
    pub html: Option<String>,
}

/// What a discovery found. `cursor` is the history id to keep for the next one.
#[derive(Clone, Debug)]
pub enum Discovery {
    /// First pass: nothing is read, the cursor is the baseline.
    Baseline { cursor: String },
    /// What changed since the cursor, oldest first as Gmail lists it.
    Delta {
        cursor: String,
        ids: Vec<String>,
        /// The cursor moved. False when a message failed to fetch, so the next pass tries it again.
        advanced: bool,
    },
    /// The cursor was too old or too much changed: the newest messages again. `ids` also names
    /// those that could not be read this time. `cursor` has moved past them from
    /// [`discover_checked`]; [`discover`] keeps the old one instead.
    Reconcile {
        cursor: String,
        ids: Vec<String>,
        reason: &'static str,
    },
}

/// A [`Discovery`] with what it may not cover, from [`discover_checked`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Checked {
    pub discovery: Discovery,
    /// Ids of a reconcile that could not be read. They are also in its `ids`, and the cursor has
    /// moved past them. Empty otherwise (a delta says this with `advanced: false`).
    pub unread: Vec<String>,
    /// Ids of new messages in the label that a delta named and the reconcile it turned into did not
    /// list. They are not in its `ids`, and the cursor has moved past them.
    pub left_out: Vec<String>,
    /// A reconcile's listing reached `reconcile_max`, so older mail may not have been listed.
    pub listing_full: bool,
}

impl Checked {
    fn whole(discovery: Discovery) -> Checked {
        Checked {
            discovery,
            unread: Vec::new(),
            left_out: Vec::new(),
            listing_full: false,
        }
    }
}

/// Which messages of `label` are new. `cursor` is what the last `Discovery` returned (none the
/// first time), `not_before_ms` the oldest receive time worth reading, `reconcile_max` how many of
/// the newest a reconcile lists. A reconcile that could not read a message keeps the old cursor, so
/// the next pass reconciles again. [`discover_checked`] also says what the result may not cover.
pub async fn discover(
    g: Google,
    cursor: Option<String>,
    label: String,
    not_before_ms: i64,
    reconcile_max: usize,
) -> Result<Discovery, Fault> {
    let kept = cursor.clone();
    let checked = discover_checked(g, cursor, label, not_before_ms, reconcile_max).await?;
    Ok(match checked.discovery {
        // This caller is not told which id was not read, and no delta after a fresh baseline
        // would name it again.
        Discovery::Reconcile {
            cursor: fresh,
            ids,
            reason,
        } => Discovery::Reconcile {
            cursor: kept.filter(|_| !checked.unread.is_empty()).unwrap_or(fresh),
            ids,
            reason,
        },
        other => other,
    })
}

/// [`discover`], with what a reconcile could not read or may not have listed. A reconcile's cursor
/// moves past an unread message here: the caller keeps [`Checked::unread`] and reads it again.
pub async fn discover_checked(
    g: Google,
    cursor: Option<String>,
    label: String,
    not_before_ms: i64,
    reconcile_max: usize,
) -> Result<Checked, Fault> {
    // Ids a delta failed to read before it turned into a reconcile.
    let mut carried: Vec<String> = Vec::new();
    // Ids it did read, which the listing may not hold.
    let mut left_out: Vec<String> = Vec::new();
    let mut reason = "cursor_too_old";
    if let Some(start) = cursor.as_deref() {
        let delta = gmail::run_delta_sync_typed(&g, start)
            .await
            .map_err(Fault::Google)?;
        if !delta.stale {
            let matching: Vec<&FetchedMessage> = delta
                .changed
                .iter()
                .filter(|m| m.label_ids.contains(&label))
                .collect();
            let ids: Vec<String> = matching
                .iter()
                .filter(|m| m.internal_date >= not_before_ms)
                .map(|m| m.id.clone())
                .collect();
            if matching.len() <= DELTA_MAX {
                let moved = delta.new_history_id.clone();
                // At most `DELTA_MAX` ids, so none is cut off behind a cursor that moves.
                return Ok(Checked::whole(Discovery::Delta {
                    advanced: moved.is_some(),
                    cursor: moved.unwrap_or_else(|| start.to_string()),
                    ids,
                }));
            }
            // A throttled read is counted but not named: it cannot be carried over, so hold the
            // cursor until it reads.
            if delta.failed > delta.failed_ids.len() {
                return Err(Fault::Google(GoogleError::RateLimited(
                    "changed messages were throttled before a reconcile".to_string(),
                )));
            }
            carried = delta.failed_ids;
            left_out = ids;
            reason = "too_many_changes";
        }
    }
    // The baseline is taken BEFORE the listing, so mail that arrives while the fetch runs is replayed by
    // the next delta.
    let baseline = g.profile_history_id().await.map_err(Fault::Google)?;
    if cursor.is_none() {
        return Ok(Checked::whole(Discovery::Baseline { cursor: baseline }));
    }
    let listed = g
        .label_ids(&label, u32::try_from(reconcile_max).unwrap_or(1))
        .await
        .map_err(Fault::Google)?;
    let listing_full = listed.len() >= reconcile_max;
    carried.retain(|id| !listed.contains(id));
    left_out.retain(|id| !listed.contains(id));
    let mut ids: Vec<String> = Vec::with_capacity(listed.len() + carried.len());
    let mut unread: Vec<String> = Vec::new();
    let from_listing = listed.iter().map(|id| (id, true));
    for (id, was_listed) in from_listing.chain(carried.iter().map(|id| (id, false))) {
        match g.message(id).await {
            // A carried id has not been matched to the label yet.
            Ok(m)
                if m.internal_date >= not_before_ms
                    && (was_listed || m.label_ids.contains(&label)) =>
            {
                ids.push(m.id);
            }
            Ok(_) => {}
            Err(error @ GoogleError::Auth(_)) => return Err(Fault::Google(error)),
            // Deleted since it was named: there is nothing left to fetch.
            Err(GoogleError::Http { status: 404, .. }) => {}
            // Not read: the caller still gets the id, because the cursor moves on.
            Err(_) => {
                ids.push(id.clone());
                unread.push(id.clone());
            }
        }
    }
    Ok(Checked {
        discovery: Discovery::Reconcile {
            cursor: baseline,
            ids,
            reason,
        },
        unread,
        left_out,
        listing_full,
    })
}

/// One message, whole. A message Gmail no longer has is [`Fault::NotFound`].
pub async fn fetch(g: Google, id: String) -> Result<RawMail, Fault> {
    let m = g.message(&id).await.map_err(|e| match e {
        GoogleError::Http { status: 404, .. } => Fault::NotFound,
        other => Fault::Google(other),
    })?;
    Ok(RawMail {
        id: m.id,
        from_name: m.from_name,
        from_addr: m.from_addr,
        to: m.to_addrs,
        cc: m.cc_addrs,
        reply_to: m.reply_to,
        list_unsubscribe: m.list_unsubscribe,
        auth_results: m.auth_results,
        subject: m.subject,
        internal_ms: m.internal_date,
        plain: m.body_plain,
        html: m.body_html,
    })
}

/// One calendar event as a loop needs it. Every text field was written by the event's author
/// (outside text unless the owner made the event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub id: String,
    pub calendar_id: String,
    pub summary: String,
    pub location: String,
    /// An RFC 3339 date-time, or `YYYY-MM-DD` for an all-day event (whose `end` is the day after its last day).
    pub start: String,
    pub end: String,
    pub all_day: bool,
    /// The owner's own answer (`accepted`, `declined`, ...), or empty when he is not an attendee.
    pub my_response: String,
    pub organizer: String,
    pub attendee_count: usize,
}

/// One calendar event returned by [`events_with_deleted`], carrying Google's `status == "cancelled"`
/// flag so a noticing loop can retire facts for deleted events without retiring live events omitted
/// by pagination.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CalendarEventRecord {
    pub event: RawEvent,
    pub cancelled: bool,
}

impl CalendarEventRecord {
    pub fn new(event: RawEvent, cancelled: bool) -> Self {
        Self { event, cancelled }
    }
}

fn raw_event_from_cal(e: calendar::CalEvent) -> RawEvent {
    RawEvent {
        id: e.id,
        calendar_id: e.calendar_id,
        summary: e.summary,
        location: e.location,
        start: e.start,
        end: e.end,
        all_day: e.all_day,
        my_response: e.my_response,
        organizer: e.organizer,
        attendee_count: e.attendees.len(),
    }
}

/// The two ends of a window (Unix seconds) written as RFC 3339, or [`Fault::BadTime`]. Do this
/// before the client is built, so a bad time fails first.
pub fn window(from_secs: i64, to_secs: i64) -> Result<(String, String), Fault> {
    let rfc = |secs: i64| {
        rightkit_time::DateTime::from_unix(secs, 0)
            .map(|d| d.format_rfc3339())
            .ok_or(Fault::BadTime)
    };
    Ok((rfc(from_secs)?, rfc(to_secs)?))
}

/// The events of `calendar_id` between `min` and `max` (RFC 3339, from [`window`]), at most
/// `limit`, with recurring events as their instances. Read only. Cancelled events are not listed by
/// Google's default query; use [`events_with_deleted`] to receive explicit cancellation records.
pub async fn events(
    g: Google,
    calendar_id: String,
    min: String,
    max: String,
    limit: usize,
) -> Result<Vec<RawEvent>, Fault> {
    let paged = calendar::list_events_with(
        &g,
        &calendar_id,
        &min,
        &max,
        PageCap::new(EVENT_PAGES, limit),
    )
    .await
    .map_err(Fault::Google)?;
    Ok(paged.items.into_iter().map(raw_event_from_cal).collect())
}

/// Like [`events`], requesting `showDeleted=true` so explicit cancellation records (`cancelled: true`)
/// are returned alongside live events without forcing callers to infer deletions from missing items.
pub async fn events_with_deleted(
    g: Google,
    calendar_id: String,
    min: String,
    max: String,
    limit: usize,
) -> Result<Vec<CalendarEventRecord>, Fault> {
    let paged = calendar::list_events_with_deleted(
        &g,
        &calendar_id,
        &min,
        &max,
        PageCap::new(EVENT_PAGES, limit),
    )
    .await
    .map_err(Fault::Google)?;
    Ok(paged
        .items
        .into_iter()
        .map(|(e, cancelled)| CalendarEventRecord::new(raw_event_from_cal(e), cancelled))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// A loopback server that answers each request target with what `answer` says.
    fn serve(mut answer: impl FnMut(&str) -> (&'static str, String) + Send + 'static) -> Google {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head);
                let target = head.split_whitespace().nth(1).unwrap_or_default();
                let (status, body) = answer(target);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Google::for_loopback(&address).unwrap()
    }

    fn message(id: &str, label: &str) -> (&'static str, String) {
        let body = format!(
            r#"{{"id":"{id}","threadId":"t","labelIds":["{label}"],"internalDate":"5","payload":{{}}}}"#
        );
        ("200 OK", body)
    }

    fn listing(ids: &[String]) -> (&'static str, String) {
        let ids: Vec<String> = ids.iter().map(|id| format!(r#"{{"id":"{id}"}}"#)).collect();
        ("200 OK", format!(r#"{{"messages":[{}]}}"#, ids.join(",")))
    }

    fn history(ids: &[String]) -> (&'static str, String) {
        let ids: Vec<String> = ids
            .iter()
            .map(|id| format!(r#"{{"message":{{"id":"{id}"}}}}"#))
            .collect();
        let body = format!(
            r#"{{"history":[{{"messagesAdded":[{}]}}],"historyId":"950"}}"#,
            ids.join(",")
        );
        ("200 OK", body)
    }

    fn names(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn numbered(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("m{n}")).collect()
    }

    /// Gmail's stand-in: history since "100" is forgotten, the label first lists `a`, `b` and `c`,
    /// the first `b_fails` reads of `b` answer `b_status`, history since the profile's "900" names
    /// four newer messages, `d` to `g`, and later listings hold only `e`, `f` and `g`.
    fn stand_in(b_status: &'static str, mut b_fails: usize) -> Google {
        let mut listings = 0;
        serve(move |target| {
            let path = target.split('?').next().unwrap_or_default();
            match path.strip_prefix("/gmail/v1/users/me/") {
                Some("history") if target.contains("startHistoryId=900") => {
                    history(&names(&["d", "e", "f", "g"]))
                }
                Some("history") => ("404 Not Found", String::new()),
                Some("profile") => ("200 OK", r#"{"historyId":"900"}"#.to_string()),
                Some("messages") => {
                    listings += 1;
                    if listings == 1 {
                        listing(&names(&["a", "b", "c"]))
                    } else {
                        listing(&names(&["e", "f", "g"]))
                    }
                }
                Some("messages/b") if b_fails > 0 => {
                    b_fails -= 1;
                    (b_status, String::new())
                }
                Some(other) => message(other.trim_start_matches("messages/"), "INBOX"),
                None => ("500 Internal Server Error", String::new()),
            }
        })
    }

    /// History since "100" names `changed` and the label lists `listed`. The first `x_fails` reads
    /// of `x` answer `x_status`; the first read of `y` fails and then it turns out to be sent mail.
    fn busy(
        changed: Vec<String>,
        listed: Vec<String>,
        x_status: &'static str,
        mut x_fails: usize,
    ) -> Google {
        let mut y_fails = 1;
        serve(move |target| {
            let path = target.split('?').next().unwrap_or_default();
            match path.strip_prefix("/gmail/v1/users/me/") {
                Some("history") => history(&changed),
                Some("profile") => ("200 OK", r#"{"historyId":"900"}"#.to_string()),
                Some("messages") => listing(&listed),
                Some("messages/x") if x_fails > 0 => {
                    x_fails -= 1;
                    let body = r#"{"error":{"errors":[{"reason":"rateLimitExceeded"}]}}"#;
                    (x_status, body.to_string())
                }
                Some("messages/y") if y_fails > 0 => {
                    y_fails -= 1;
                    ("400 Bad Request", String::new())
                }
                Some("messages/y") => message("y", "SENT"),
                Some(other) => message(other.trim_start_matches("messages/"), "INBOX"),
                None => ("500 Internal Server Error", String::new()),
            }
        })
    }

    async fn checked(g: Google, reconcile_max: usize) -> Checked {
        let cursor = Some("100".to_string());
        discover_checked(g, cursor, "INBOX".to_string(), 0, reconcile_max)
            .await
            .unwrap()
    }

    fn ids_of(discovery: Discovery) -> Vec<String> {
        match discovery {
            Discovery::Reconcile { ids, .. } => ids,
            other => panic!("{other:?}"),
        }
    }

    async fn pass(g: Google, cursor: &str) -> Discovery {
        discover_checked(g, Some(cursor.to_string()), "INBOX".to_string(), 0, 3)
            .await
            .unwrap()
            .discovery
    }

    async fn reconcile(g: Google) -> (String, Vec<String>) {
        match pass(g, "100").await {
            Discovery::Reconcile { cursor, ids, .. } => (cursor, ids),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_reconcile_names_a_message_it_cannot_read_so_it_can_be_read_again() {
        let g = stand_in("400 Bad Request", 2);
        let (cursor, ids) = reconcile(g.clone()).await;
        assert_eq!(cursor, "900");
        assert_eq!(ids, ["a", "b", "c"]);
        assert!(fetch(g.clone(), "b".to_string()).await.is_err());
        assert_eq!(fetch(g, "b".to_string()).await.unwrap().id, "b");
    }

    #[tokio::test]
    async fn newer_mail_still_arrives_while_a_message_stays_unreadable() {
        let g = stand_in("400 Bad Request", usize::MAX);
        let (cursor, _) = reconcile(g.clone()).await;
        match pass(g, &cursor).await {
            Discovery::Delta { mut ids, .. } => {
                ids.sort();
                assert_eq!(ids, ["d", "e", "f", "g"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_unread_message_is_recovered_by_id_after_it_leaves_the_listing() {
        let g = stand_in("400 Bad Request", 1);
        let (_, first) = reconcile(g.clone()).await;
        assert!(first.contains(&"b".to_string()));
        let (_, second) = reconcile(g.clone()).await;
        assert_eq!(second, ["e", "f", "g"]);
        assert_eq!(fetch(g, "b".to_string()).await.unwrap().id, "b");
    }

    #[tokio::test]
    async fn a_reconcile_returns_every_id_it_lists_past_a_hundred() {
        let listed = numbered(150);
        // More than `DELTA_MAX` changes turn the delta into a reconcile.
        let g = busy(numbered(101), listed.clone(), "200 OK", 0);
        assert_eq!(ids_of(checked(g, 150).await.discovery), listed);
    }

    #[tokio::test]
    async fn ids_a_delta_could_not_read_survive_the_switch_to_a_reconcile() {
        let mut changed = numbered(101);
        changed.extend(names(&["x", "y"]));
        // `x` has left the listing; `y` reads on the second try and is not in the label.
        let g = busy(changed.clone(), names(&["a"]), "400 Bad Request", 1);
        assert_eq!(ids_of(checked(g, 3).await.discovery), ["a", "x"]);
        // Still unreadable, and listed too: named once.
        let g = busy(changed, names(&["a", "x"]), "400 Bad Request", usize::MAX);
        let again = checked(g, 3).await;
        assert_eq!(again.unread, ["x"]);
        assert_eq!(ids_of(again.discovery), ["a", "x"]);
    }

    #[tokio::test]
    async fn mail_a_delta_read_and_the_reconcile_did_not_list_is_named_as_left_out() {
        let g = busy(numbered(101), names(&["m0", "m1", "m2"]), "200 OK", 0);
        let found = checked(g, 3).await;
        let mut left_out = found.left_out;
        left_out.sort();
        let mut expected = numbered(101).split_off(3);
        expected.sort();
        assert_eq!(left_out, expected);
        assert_eq!(ids_of(found.discovery), ["m0", "m1", "m2"]);
    }

    #[tokio::test]
    async fn a_throttled_read_holds_the_cursor_instead_of_reconciling_past_it() {
        let mut changed = numbered(101);
        changed.push("x".to_string());
        // A wait too long to sit out, so no retry sleeps here.
        let status = "429 Too Many Requests\r\nRetry-After: 120";
        let g = busy(changed, names(&["a"]), status, usize::MAX);
        let found = discover(g, Some("100".to_string()), "INBOX".to_string(), 0, 3).await;
        assert!(matches!(
            found,
            Err(Fault::Google(GoogleError::RateLimited(_)))
        ));
    }

    #[tokio::test]
    async fn a_reconcile_says_what_it_could_not_read_or_list() {
        let full = checked(stand_in("400 Bad Request", 1), 3).await;
        assert_eq!(full.unread, ["b"]);
        assert!(full.listing_full);
        let whole = checked(stand_in("400 Bad Request", 0), 4).await;
        assert!(whole.unread.is_empty());
        assert!(!whole.listing_full);
    }

    #[tokio::test]
    async fn a_reconcile_does_not_name_a_message_gmail_no_longer_has() {
        let (cursor, ids) = reconcile(stand_in("404 Not Found", usize::MAX)).await;
        assert_eq!(cursor, "900");
        assert_eq!(ids, ["a", "c"]);
    }
}
