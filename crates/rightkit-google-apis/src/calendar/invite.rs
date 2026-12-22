//! A calendar invite inside a mail: what it says, the matching event on the
//! user's primary calendar, and the user's own answer to it.
//!
//! The invite's text is untrusted. When Google holds the event (matched by
//! `iCalUID`), the card shows Google's copy, so the user answers what they see.

use super::invite_ics::{self, Ics};
use super::*;
use rightkit_time::DateTime;

/// What the reader draws for a mail that carries an invite. Every string is plain
/// text from the sender or Google, never markup.
#[derive(Debug, Clone, Serialize)]
pub struct MessageInvite {
    /// `REQUEST`, `CANCEL`, `REPLY`, another method, or "".
    pub method: String,
    pub title: String,
    pub location: String,
    pub organizer: String,
    /// RFC 3339 with an offset, `YYYY-MM-DD` (all day), or a local
    /// `YYYY-MM-DDTHH:MM:SS` in `time_zone`.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub time_zone: String,
    /// The `TZID` of a local `end`, else "".
    pub end_time_zone: String,
    pub recurring: bool,
    /// Who answered what, for a `REPLY`.
    pub replies: Vec<Attendee>,
    /// The user's current answer on the calendar, or "".
    pub my_response: String,
    /// True when `answer_invite` can change the user's answer.
    pub can_answer: bool,
    pub html_link: String,
    /// Why the calendar's copy is not shown, or "".
    pub note: String,
}

/// The event and attendee an answer is written to.
struct Target {
    event_id: String,
    self_email: String,
}

#[derive(Deserialize)]
struct FoundEvent {
    #[serde(default)]
    status: String,
    #[serde(rename = "originalStartTime", default)]
    original_start: Option<EventTime>,
    #[serde(flatten)]
    event: RawEvent,
}

#[derive(Deserialize)]
struct FoundResp {
    #[serde(default)]
    items: Vec<FoundEvent>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
}

fn client(client_id: &str, client_secret: &str, refresh_token: &str) -> Google {
    Google::new(
        client_id.to_string(),
        client_secret.to_string(),
        refresh_token.to_string(),
    )
}

/// The invite carried by `message_id`, or `None` when the mail has none. A failed
/// calendar lookup still returns the invite, with `note` saying why.
pub async fn message_invite(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    message_id: &str,
) -> Result<Option<MessageInvite>, String> {
    let g = client(client_id, client_secret, refresh_token);
    let Some(ics) = read_ics(&g, message_id).await? else {
        return Ok(None);
    };
    let mut card = from_ics(&ics);
    match find_event(&g, &ics).await {
        Ok(Some(found)) => {
            apply_event(&mut card, found);
        }
        Ok(None) => card.note = "This event is not on your primary calendar.".to_string(),
        Err(e) => card.note = format!("The calendar could not be read: {e}"),
    }
    Ok(Some(card))
}

/// Set the user's own answer (`accepted`, `tentative` or `declined`) to the event
/// invited by `message_id`. Only that attendee entry is sent
/// (`attendeesOmitted`), so no other guest or field changes; Google notifies the
/// organiser.
pub async fn answer_invite(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    message_id: &str,
    response: &str,
) -> Result<MessageInvite, String> {
    if !matches!(response, "accepted" | "tentative" | "declined") {
        return Err("unknown answer".to_string());
    }
    let g = client(client_id, client_secret, refresh_token);
    let Some(ics) = read_ics(&g, message_id).await? else {
        return Err("this mail carries no invite".to_string());
    };
    let mut card = from_ics(&ics);
    let target = match find_event(&g, &ics).await? {
        Some(found) => apply_event(&mut card, found),
        None => None,
    };
    let Some(target) = target else {
        return Err("this invite cannot be answered here; open it in Google Calendar".to_string());
    };
    let url = format!(
        "{BASE}/calendars/primary/events/{}?sendUpdates=all",
        rightkit_http::percent_encode_component(&target.event_id)
    );
    let body = json!({
        "attendeesOmitted": true,
        "attendees": [{ "email": target.self_email, "responseStatus": response }],
    });
    let _: Value = g.patch_json(&url, &body).await.map_err(String::from)?;
    card.my_response = response.to_string();
    Ok(card)
}

async fn read_ics(g: &Google, message_id: &str) -> Result<Option<Ics>, String> {
    let text = crate::attachments::calendar_text(g, message_id, invite_ics::MAX_ICS_BYTES).await?;
    Ok(text.and_then(|t| invite_ics::parse(&t)))
}

fn from_ics(ics: &Ics) -> MessageInvite {
    MessageInvite {
        method: ics.method.clone(),
        title: ics.summary.clone(),
        location: ics.location.clone(),
        organizer: ics.organizer.clone(),
        start: ics.start.clone(),
        end: ics.end.clone(),
        all_day: ics.all_day,
        time_zone: ics.time_zone.clone(),
        end_time_zone: ics.end_time_zone.clone(),
        recurring: ics.recurring,
        replies: if ics.method == "REPLY" {
            ics.attendees.clone()
        } else {
            Vec::new()
        },
        my_response: String::new(),
        can_answer: false,
        html_link: String::new(),
        note: String::new(),
    }
}

/// Put Google's copy on the card and return where an answer goes, if it can.
fn apply_event(card: &mut MessageInvite, found: FoundEvent) -> Option<Target> {
    let target = found
        .event
        .attendees
        .iter()
        .find(|a| a.is_self)
        .map(|a| Target {
            event_id: found.event.id.clone(),
            self_email: a.email.clone(),
        });
    let event = parse_event(found.event, "primary");
    // A cancelled or reply mail keeps its own wording and is never answered.
    let answerable = !matches!(card.method.as_str(), "CANCEL" | "REPLY");
    card.can_answer = answerable && target.is_some();
    card.my_response = event.my_response;
    card.html_link = event.html_link;
    if answerable {
        card.title = event.summary;
        card.location = event.location;
        card.start = event.start;
        card.end = event.end;
        card.all_day = event.all_day;
        card.time_zone = String::new();
        card.end_time_zone = String::new();
        if !event.organizer.is_empty() {
            card.organizer = event.organizer;
        }
    }
    target.filter(|_| answerable)
}

/// The series or single event for the invite's `UID`; for an invite to one
/// occurrence, exactly that occurrence or nothing (never the whole series).
async fn find_event(g: &Google, ics: &Ics) -> Result<Option<FoundEvent>, String> {
    let url = format!("{BASE}/calendars/primary/events");
    let mut query = vec![("iCalUID", ics.uid.clone())];
    // An IANA zone name makes Google answer in the invite's own wall clock.
    if ics.recurrence_zone.contains('/') {
        query.push(("timeZone", ics.recurrence_zone.clone()));
    }
    let found = read_pages(g, &url, &query, PageCap::new(5, 1_000), |r: FoundResp| {
        (r.items, r.next_page_token)
    })
    .await
    .map_err(String::from)?;
    Ok(found.items.into_iter().find(|e| {
        if e.status == "cancelled" {
            return false;
        }
        if ics.recurrence_id.is_empty() {
            return e.event.recurring_event_id.is_none();
        }
        e.original_start
            .as_ref()
            .is_some_and(|t| same_start(t, ics))
    }))
}

fn same_start(original: &EventTime, ics: &Ics) -> bool {
    let wanted = ics.recurrence_id.as_str();
    if let Some(date) = &original.date {
        return date == wanted;
    }
    let Some(at) = &original.date_time else {
        return false;
    };
    if wanted.ends_with('Z') {
        let unix = |s: &str| DateTime::parse_rfc3339(s).map(|d| d.unix_seconds());
        return unix(at).is_some() && unix(at) == unix(wanted);
    }
    ics.recurrence_zone.contains('/') && wanted.len() == 19 && at.starts_with(wanted)
}
