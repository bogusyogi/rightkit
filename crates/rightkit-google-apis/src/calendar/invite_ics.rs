//! The few iCalendar (RFC 5545) properties a mail invite card needs, read from
//! untrusted input. Size, line, line-count and nesting limits are fixed; anything
//! past them is dropped. Only the first `VEVENT` is read. Time zones are never
//! converted here: a zoned time stays the sender's wall clock with its `TZID`.

use super::Attendee;
use rightkit_time::DateTime;

/// Largest calendar part read at all.
pub(crate) const MAX_ICS_BYTES: usize = 256 * 1024;
const MAX_LINES: usize = 5_000;
const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_TEXT_CHARS: usize = 1_000;
const MAX_REPLIES: usize = 20;

#[derive(Debug, Default, Clone)]
pub(crate) struct Ics {
    /// `REQUEST`, `CANCEL`, `REPLY`, another method, or "".
    pub method: String,
    pub uid: String,
    pub summary: String,
    pub location: String,
    pub organizer: String,
    /// RFC 3339 with `Z`, `YYYY-MM-DD` (all day), or a local `YYYY-MM-DDTHH:MM:SS`.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    /// The `TZID` of a local `start`, else "".
    pub time_zone: String,
    /// The `TZID` of a local `end`, else "".
    pub end_time_zone: String,
    /// `RECURRENCE-ID` in the same form as `start`, else "".
    pub recurrence_id: String,
    pub recurrence_zone: String,
    pub recurring: bool,
    pub attendees: Vec<Attendee>,
}

/// `None` when the input is too large or holds no event with a `UID`.
pub(crate) fn parse(text: &str) -> Option<Ics> {
    if text.len() > MAX_ICS_BYTES {
        return None;
    }
    let mut out = Ics::default();
    let mut stack: Vec<String> = Vec::new();
    let mut events = 0usize;
    for line in unfold(text) {
        let Some((name, params, value)) = property(&line) else {
            continue;
        };
        if name == "BEGIN" {
            if stack.len() >= MAX_DEPTH {
                return None;
            }
            let component = value.trim().to_ascii_uppercase();
            if component == "VEVENT" {
                events += 1;
            }
            stack.push(component);
            continue;
        }
        if name == "END" {
            stack.pop();
            continue;
        }
        match stack.last().map(String::as_str) {
            Some("VCALENDAR") if name == "METHOD" => {
                out.method = value.trim().to_ascii_uppercase();
            }
            // Only the event's own properties, never an alarm's inside it.
            Some("VEVENT") if events == 1 => event_property(&mut out, &name, &params, value),
            _ => {}
        }
    }
    (!out.uid.is_empty()).then_some(out)
}

fn event_property(out: &mut Ics, name: &str, params: &[(String, String)], value: &str) {
    match name {
        "UID" => out.uid = clean(value.trim()),
        "SUMMARY" => out.summary = unescape(value),
        "LOCATION" => out.location = unescape(value),
        "RRULE" => out.recurring = true,
        "DTSTART" => {
            if let Some((when, all_day, zone)) = when(params, value) {
                out.start = when;
                out.all_day = all_day;
                out.time_zone = zone;
            }
        }
        "DTEND" => {
            if let Some((when, _, zone)) = when(params, value) {
                out.end = when;
                out.end_time_zone = zone;
            }
        }
        "RECURRENCE-ID" => {
            out.recurring = true;
            // Unreadable still marks one occurrence, so the series is never answered for it.
            let (when, _, zone) = when(params, value).unwrap_or(("?".into(), false, String::new()));
            out.recurrence_id = when;
            out.recurrence_zone = zone;
        }
        "ORGANIZER" => {
            let email = clean(mail_address(value));
            out.organizer = match param(params, "CN").map(clean) {
                Some(cn) if !cn.is_empty() && cn != email => format!("{cn} <{email}>"),
                _ => email,
            };
        }
        "ATTENDEE" if out.attendees.len() < MAX_REPLIES => {
            let status = match param(params, "PARTSTAT")
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str()
            {
                "ACCEPTED" => "accepted",
                "DECLINED" => "declined",
                "TENTATIVE" => "tentative",
                _ => "needsAction",
            };
            out.attendees.push(Attendee {
                email: clean(mail_address(value)),
                response_status: status.to_string(),
            });
        }
        _ => {}
    }
}

/// Join folded lines (a leading space or tab continues the previous line).
fn unfold(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t']) {
            if let Some(last) = lines.last_mut() {
                if last.len() + rest.len() <= MAX_LINE_BYTES {
                    last.push_str(rest);
                }
            }
            continue;
        }
        if lines.len() >= MAX_LINES {
            break;
        }
        lines.push(if raw.len() <= MAX_LINE_BYTES {
            raw.to_string()
        } else {
            String::new()
        });
    }
    lines
}

/// Split at `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            return Some((s.get(..i)?, s.get(i + c.len_utf8()..)?));
        }
    }
    None
}

type Property<'a> = (String, Vec<(String, String)>, &'a str);

fn property(line: &str) -> Option<Property<'_>> {
    let (head, value) = split_unquoted(line, ':')?;
    let (name, mut rest) = split_unquoted(head, ';').unwrap_or((head, ""));
    let mut params = Vec::new();
    while !rest.is_empty() && params.len() < 16 {
        let (one, next) = split_unquoted(rest, ';').unwrap_or((rest, ""));
        if let Some((key, val)) = one.split_once('=') {
            params.push((key.to_ascii_uppercase(), val.trim_matches('"').to_string()));
        }
        rest = next;
    }
    Some((name.to_ascii_uppercase(), params, value))
}

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn mail_address(value: &str) -> &str {
    let value = value.trim();
    match value.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("mailto:") => value.get(7..).unwrap_or(""),
        _ => value,
    }
}

/// Drop control and text-direction characters and cap the length.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            (!c.is_control() || *c == '\n')
                && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_TEXT_CHARS)
        .collect()
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len().min(MAX_TEXT_CHARS * 4));
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    clean(&out)
}

/// `(value, all_day, tzid)`; `None` for anything that is not a real date or time.
fn when(params: &[(String, String)], value: &str) -> Option<(String, bool, String)> {
    let v = value.trim();
    let digits = |from: usize, to: usize| {
        v.get(from..to)
            .filter(|p| p.bytes().all(|b| b.is_ascii_digit()))
    };
    let date = format!("{}-{}-{}", digits(0, 4)?, digits(4, 6)?, digits(6, 8)?);
    if v.len() == 8 {
        DateTime::parse_rfc3339(&format!("{date}T00:00:00Z"))?;
        return Some((date, true, String::new()));
    }
    if v.get(8..9)? != "T" {
        return None;
    }
    let local = format!(
        "{date}T{}:{}:{}",
        digits(9, 11)?,
        digits(11, 13)?,
        digits(13, 15)?
    );
    DateTime::parse_rfc3339(&format!("{local}Z"))?;
    match v.get(15..)? {
        "Z" => Some((format!("{local}Z"), false, String::new())),
        "" => Some((
            local,
            false,
            clean(param(params, "TZID").unwrap_or_default()),
        )),
        _ => None,
    }
}
