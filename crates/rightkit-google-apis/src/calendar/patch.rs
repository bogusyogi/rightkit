//! The edit of an existing event: only what the user changed is sent. Google writes every field of a
//! PATCH, mails the guests about it, and keeps what is left out.

use super::*;
use rightkit_time::DateTime;

/// What the user changed. A field that is left out stays as it is on Google. Unknown fields are
/// refused, so a caller that sends a whole [`EventInput`] with its guest list learns it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct EventPatch {
    pub summary: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    /// RFC 3339, or `YYYY-MM-DD` with `all_day`.
    pub start_rfc3339: Option<String>,
    pub end_rfc3339: Option<String>,
    /// How to read the two times above.
    pub all_day: bool,
    pub time_zone: Option<String>,
    /// For an edit of a whole series: the times of the occurrence the user saw. The series moves by
    /// the difference; its first event keeps its own date.
    pub series_shown: Option<ShownTimes>,
    pub add_attendees: Vec<String>,
    pub remove_attendees: Vec<String>,
    pub reminder_minutes: Option<i64>,
    /// `true` adds a Meet link, `false` removes it.
    pub add_meet: Option<bool>,
    /// A single RRULE line.
    pub recurrence: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownTimes {
    pub start_rfc3339: String,
    pub end_rfc3339: String,
}

impl EventPatch {
    pub fn is_empty(&self) -> bool {
        // Neither field changes anything by itself.
        *self
            == Self {
                all_day: self.all_day,
                time_zone: self.time_zone.clone(),
                series_shown: self.series_shown.clone(),
                ..Self::default()
            }
    }

    /// Whether the body needs the event as it is on Google now.
    pub(super) fn needs_current(&self) -> bool {
        let times = self.start_rfc3339.is_some() || self.end_rfc3339.is_some();
        !self.add_attendees.is_empty()
            || !self.remove_attendees.is_empty()
            || (times && self.series_shown.is_some())
    }
}

/// The PATCH body for `patch`. `current` is the event on Google; see [`EventPatch::needs_current`].
pub(super) fn patch_body(patch: &EventPatch, current: &Value) -> Result<Value, String> {
    let mut body = json!({});
    for (key, value) in [
        ("summary", &patch.summary),
        ("description", &patch.description),
        ("location", &patch.location),
    ] {
        if let Some(value) = value {
            body[key] = json!(value);
        }
    }
    for (key, value, shown) in [
        (
            "start",
            &patch.start_rfc3339,
            patch.series_shown.as_ref().map(|s| &s.start_rfc3339),
        ),
        (
            "end",
            &patch.end_rfc3339,
            patch.series_shown.as_ref().map(|s| &s.end_rfc3339),
        ),
    ] {
        let Some(value) = value else { continue };
        body[key] = match shown {
            Some(shown) => moved(&current[key], shown, value, patch.all_day)?,
            None if patch.all_day => json!({ "date": value, "dateTime": null, "timeZone": null }),
            None => {
                let mut block = json!({ "dateTime": value, "date": null });
                if let Some(zone) = &patch.time_zone {
                    block["timeZone"] = json!(zone);
                }
                block
            }
        };
    }
    if !patch.add_attendees.is_empty() || !patch.remove_attendees.is_empty() {
        body["attendees"] = json!(guests(&current["attendees"], patch));
    }
    if let Some(minutes) = patch.reminder_minutes {
        body["reminders"] = reminders(minutes);
    }
    if let Some(rule) = &patch.recurrence {
        body["recurrence"] = json!([rule]);
    }
    match patch.add_meet {
        Some(true) => body["conferenceData"] = new_meet(),
        Some(false) => body["conferenceData"] = Value::Null,
        None => {}
    }
    Ok(body)
}

/// The guests on Google with their answers, without the removed ones and with the new ones.
fn guests(current: &Value, patch: &EventPatch) -> Vec<Value> {
    let is = |guest: &Value, email: &String| {
        guest["email"]
            .as_str()
            .is_some_and(|known| known.eq_ignore_ascii_case(email))
    };
    let mut guests: Vec<Value> = current.as_array().cloned().unwrap_or_default();
    guests.retain(|guest| !patch.remove_attendees.iter().any(|email| is(guest, email)));
    for email in &patch.add_attendees {
        if !guests.iter().any(|guest| is(guest, email)) {
            guests.push(json!({ "email": email }));
        }
    }
    guests
}

/// One end of a series, moved by as much as the user moved the occurrence.
fn moved(current: &Value, shown: &str, wanted: &str, all_day: bool) -> Result<Value, String> {
    let key = if all_day { "date" } else { "dateTime" };
    let Some(first) = current[key].as_str() else {
        return Err("A whole series cannot change between all day and set times.".into());
    };
    let secs = |value: &str| {
        let full = match value.contains('T') {
            true => value.to_string(),
            false => format!("{value}T00:00:00Z"),
        };
        DateTime::parse_rfc3339(&full)
            .map(|time| time.unix_seconds())
            .ok_or_else(|| format!("bad event time '{value}'"))
    };
    let at = secs(first)? + secs(wanted)? - secs(shown)?;
    let time = DateTime::from_unix(at, 0)
        .ok_or_else(|| format!("bad event time '{wanted}'"))?
        .format_rfc3339();
    Ok(match all_day {
        true => json!({ "date": time.chars().take(10).collect::<String>() }),
        false => json!({ "dateTime": time, "timeZone": current["timeZone"] }),
    })
}
