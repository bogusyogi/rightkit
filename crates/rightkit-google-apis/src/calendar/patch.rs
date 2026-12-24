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
    /// Set for an edit of a whole series, which has no use for the two times above.
    pub series: Option<SeriesMove>,
    pub add_attendees: Vec<String>,
    pub remove_attendees: Vec<String>,
    pub reminder_minutes: Option<i64>,
    /// `true` adds a Meet link, `false` removes it.
    pub add_meet: Option<bool>,
    /// A single RRULE line.
    pub recurrence: Option<String>,
}

/// How far the user moved the occurrence they saw, in seconds on the clock on the wall: three days
/// later at the same hour is 72 hours, also when summer time starts in between. The whole series moves
/// as far, and its first event keeps its place in it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SeriesMove {
    pub start_shift: i64,
    pub end_shift: i64,
}

impl EventPatch {
    pub fn is_empty(&self) -> bool {
        // None of these changes anything by itself.
        *self
            == Self {
                all_day: self.all_day,
                time_zone: self.time_zone.clone(),
                series: self.series.clone(),
                ..Self::default()
            }
            && !self.moves_series()
    }

    pub(super) fn moves_series(&self) -> bool {
        self.series
            .as_ref()
            .is_some_and(|series| series.start_shift != 0 || series.end_shift != 0)
    }

    /// Whether the body needs the event as it is on Google now.
    pub(super) fn needs_current(&self) -> bool {
        !self.add_attendees.is_empty() || !self.remove_attendees.is_empty() || self.moves_series()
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
    if let Some(series) = &patch.series {
        if patch.moves_series() {
            let shifts = [("start", series.start_shift), ("end", series.end_shift)];
            for (key, shift) in shifts {
                body[key] = moved(current, key, shift, patch)?;
            }
        }
    } else {
        for (key, value) in [("start", &patch.start_rfc3339), ("end", &patch.end_rfc3339)] {
            let Some(value) = value else { continue };
            body[key] = if patch.all_day {
                json!({ "date": value, "dateTime": null, "timeZone": null })
            } else {
                json!({ "dateTime": value, "date": null })
            };
            if let (Some(zone), false) = (&patch.time_zone, patch.all_day) {
                body[key]["timeZone"] = json!(zone);
            }
        }
    }
    if !patch.add_attendees.is_empty() || !patch.remove_attendees.is_empty() {
        body["attendees"] = json!(guests(&current["attendees"], patch)?);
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
fn guests(current: &Value, patch: &EventPatch) -> Result<Vec<Value>, String> {
    let is = |guest: &Value, email: &str| {
        guest["email"]
            .as_str()
            .is_some_and(|known| known.eq_ignore_ascii_case(email))
    };
    let mut guests: Vec<Value> = current.as_array().cloned().unwrap_or_default();
    for email in &patch.remove_attendees {
        let before = guests.len();
        guests.retain(|guest| !is(guest, email));
        if guests.len() == before && patch.series.is_some() {
            return Err(format!(
                "{email} is invited to single events of this series only. Open that event to remove them."
            ));
        }
    }
    for email in &patch.add_attendees {
        if !guests.iter().any(|guest| is(guest, email)) {
            guests.push(json!({ "email": email }));
        }
    }
    Ok(guests)
}

/// One end of a series, moved by `shift`. `current` was read in the time zone of its start.
fn moved(current: &Value, key: &str, shift: i64, patch: &EventPatch) -> Result<Value, String> {
    let kind = if patch.all_day { "date" } else { "dateTime" };
    let Some(first) = current[key][kind].as_str() else {
        return Err("A whole series cannot change between all day and set times.".into());
    };
    let bad = || format!("bad event time '{first}'");
    // The clock on the wall, without its offset: summer time may differ at the new date.
    let wall = match patch.all_day {
        true => format!("{first}T00:00:00"),
        false => first.get(..19).ok_or_else(bad)?.to_string(),
    };
    let at = DateTime::parse_rfc3339(&format!("{wall}Z"))
        .ok_or_else(bad)?
        .unix_seconds();
    let time = DateTime::from_unix(at + shift, 0)
        .ok_or_else(bad)?
        .format_rfc3339();
    let (day, time) = (
        time.get(..10).ok_or_else(bad)?,
        time.get(..19).ok_or_else(bad)?,
    );
    let on_named_days = current["recurrence"].as_array().is_some_and(|rules| {
        rules
            .iter()
            .filter_map(Value::as_str)
            .any(|rule| rule.contains("BYDAY=") || rule.contains("BYMONTHDAY="))
    });
    if key == "start" && !wall.starts_with(day) && on_named_days && patch.recurrence.is_none() {
        return Err("This series repeats on fixed days. Set its repeat days to move it.".into());
    }
    Ok(
        match (patch.all_day, current["start"]["timeZone"].as_str()) {
            (true, _) => json!({ "date": day }),
            (false, Some(zone)) => json!({ "dateTime": time, "timeZone": zone }),
            (false, None) => json!({ "dateTime": format!("{time}{}", &first[19..]) }),
        },
    )
}
