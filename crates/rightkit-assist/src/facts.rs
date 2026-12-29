//! Facts: typed working rows with provenance and the source message id. A date is a local date plus a zone.

use crate::digest;
use crate::signal::{Signal, Trust};
use rightkit_agent_task_contract::principal::RecordOrigin;
use rightkit_time::Date;
use serde::{Deserialize, Serialize};

/// A local calendar date, an optional local time and an optional zone. The date and time are as written at
/// the place (a flight's arrival is in the arrival city's time); the zone is `UTC`, a fixed offset such as
/// `+05:30`, or a zone name such as `Asia/Kolkata`. No conversion happens here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDateTime {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM`.
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub zone: Option<String>,
}

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

fn valid_zone(zone: &str) -> bool {
    !zone.is_empty()
        && zone.len() <= 40
        && zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'+' | b'-' | b':'))
}

impl LocalDateTime {
    /// Validated construction from parts. `None` when the date is not a real calendar date, the time is not
    /// `HH:MM`, or the zone has odd characters.
    pub fn from_parts(date: &str, time: Option<&str>, zone: Option<&str>) -> Option<LocalDateTime> {
        let y = date.get(0..4).and_then(digits)?;
        let m = date.get(5..7).and_then(digits)?;
        let d = date.get(8..10).and_then(digits)?;
        if date.len() != 10 || date.get(4..5) != Some("-") || date.get(7..8) != Some("-") {
            return None;
        }
        Date::new(i64::from(y), m, d)?;
        let time = match time {
            Some(t) => {
                let h = t.get(0..2).and_then(digits)?;
                let mi = t.get(3..5).and_then(digits)?;
                if t.len() != 5 || t.get(2..3) != Some(":") || h > 23 || mi > 59 {
                    return None;
                }
                Some(t.to_string())
            }
            None => None,
        };
        let zone = match zone {
            Some(z) => {
                if !valid_zone(z) {
                    return None;
                }
                Some(z.to_string())
            }
            None => None,
        };
        Some(LocalDateTime {
            date: date.to_string(),
            time,
            zone,
        })
    }

    /// Parse ISO 8601 as schema.org writes it: `2026-12-14`, `2026-12-14T15:00`, `2026-12-14T15:00:00-05:00`,
    /// `...Z`. A trailing offset becomes the zone. Anything else is `None`.
    pub fn parse(raw: &str) -> Option<LocalDateTime> {
        let raw = raw.trim();
        let date = raw.get(0..10)?;
        let rest = raw.get(10..)?;
        if rest.is_empty() {
            return LocalDateTime::from_parts(date, None, None);
        }
        let rest = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' '))?;
        let hhmm = rest.get(0..5)?;
        let mut tail = rest.get(5..)?;
        if let Some(t) = tail.strip_prefix(':') {
            // Seconds: two digits.
            digits(t.get(0..2)?)?;
            tail = t.get(2..)?;
            if let Some(frac) = tail.strip_prefix('.') {
                let n = frac.bytes().take_while(|b| b.is_ascii_digit()).count();
                tail = frac.get(n..)?;
            }
        }
        let zone: Option<String> = if tail.is_empty() {
            None
        } else if tail == "Z" || tail == "z" {
            Some("UTC".to_string())
        } else if tail.starts_with('+') || tail.starts_with('-') {
            let sign = &tail[..1];
            let body = &tail[1..];
            let (h, m) = if let Some((h, m)) = body.split_once(':') {
                (h, m)
            } else if body.len() == 4 {
                (body.get(0..2)?, body.get(2..4)?)
            } else if body.len() == 2 {
                (body, "00")
            } else {
                return None;
            };
            let (hv, mv) = (digits(h)?, digits(m)?);
            if h.len() != 2 || m.len() != 2 || hv > 23 || mv > 59 {
                return None;
            }
            Some(format!("{sign}{h}:{m}"))
        } else {
            return None;
        };
        LocalDateTime::from_parts(date, Some(hhmm), zone.as_deref())
    }

    pub fn date_value(&self) -> Option<Date> {
        let y = self.date.get(0..4).and_then(digits)?;
        let m = self.date.get(5..7).and_then(digits)?;
        let d = self.date.get(8..10).and_then(digits)?;
        Date::new(i64::from(y), m, d)
    }

    /// Days since 1970-01-01 of the local date, for comparing dates.
    pub fn day_number(&self) -> Option<i64> {
        self.date_value().map(|d| d.days_since_epoch())
    }

    /// Fixed UTC offset in seconds when `zone` is `"UTC"`/`"Z"` or a `±HH:MM` offset
    /// (`+05:30` -> `19800`, `-05:00` -> `-18000`), or `None` when absent or a named zone.
    pub fn utc_offset_secs(&self) -> Option<i64> {
        let zone = self.zone.as_deref()?;
        if zone == "UTC" || zone == "Z" || zone == "z" {
            return Some(0);
        }
        let (sign, rest) = if let Some(rest) = zone.strip_prefix('+') {
            (1i64, rest)
        } else if let Some(rest) = zone.strip_prefix('-') {
            (-1i64, rest)
        } else {
            return None;
        };
        let (h, m) = rest.split_once(':')?;
        if h.len() != 2 || m.len() != 2 {
            return None;
        }
        let hv = digits(h)?;
        let mv = digits(m)?;
        if hv > 23 || mv > 59 {
            return None;
        }
        Some(sign * (i64::from(hv) * 3600 + i64::from(mv) * 60))
    }

    /// Absolute Unix seconds when this value carries a local time and a fixed UTC offset
    /// (`UTC` or `±HH:MM`), or `None` otherwise.
    pub fn utc_unix_secs(&self) -> Option<i64> {
        let day = self.day_number()?;
        let time = self.time.as_deref()?;
        if time.len() != 5 || time.get(2..3) != Some(":") {
            return None;
        }
        let hours = i64::from(time.get(0..2).and_then(digits)?);
        let minutes = i64::from(time.get(3..5).and_then(digits)?);
        if hours > 23 || minutes > 59 {
            return None;
        }
        let offset = self.utc_offset_secs()?;
        Some(day * 86_400 + hours * 3600 + minutes * 60 - offset)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookingKind {
    Hotel,
    Flight,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    /// An airport code for a flight end.
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
}

impl Place {
    pub fn is_empty(&self) -> bool {
        self.code.is_none() && self.name.is_none() && self.city.is_none()
    }
}

/// A hotel stay or a flight. A hotel's `start` is check-in and `end` check-out; a flight's `start` is its
/// departure and `end` its arrival, each in the local time of that airport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Booking {
    pub kind: BookingKind,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub start: Option<LocalDateTime>,
    #[serde(default)]
    pub end: Option<LocalDateTime>,
    /// A hotel's place.
    #[serde(default)]
    pub place: Option<Place>,
    /// A flight's departure airport.
    #[serde(default)]
    pub from: Option<Place>,
    /// A flight's arrival airport.
    #[serde(default)]
    pub to: Option<Place>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartyRole {
    Customer,
    Vendor,
    Colleague,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Party {
    /// Display text from outside. Never used as an instruction or a tool argument.
    pub name: String,
    pub role: PartyRole,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitmentKind {
    ReplyNeeded,
    Deliver,
    Attend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commitment {
    pub kind: CommitmentKind,
    #[serde(default)]
    pub due: Option<LocalDateTime>,
    /// Display text from outside. Never used as an instruction or a tool argument.
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoneyDirection {
    OwedByOwner,
    OwedToOwner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Money {
    /// Minor units (cents, paise).
    pub amount_minor: i64,
    /// Three uppercase ASCII letters.
    pub currency: String,
    pub direction: MoneyDirection,
    #[serde(default)]
    pub due: Option<LocalDateTime>,
    /// Display text from outside. Never used as an instruction or a tool argument.
    pub label: String,
}

/// A bill the owner owes: who bills, how much, and when it is due. The fields a standing mandate is checked
/// against (a bill within the approved amount is paid and reported; one above it is a Needs You item and nothing
/// is paid). Derived from a typed `Money` fact the owner owes with a due date and the vendor party of the same
/// signal ([`Bill::from_batch`]); never read straight from outside text. `biller` is display text from outside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bill {
    /// The vendor's name as written. Display text from outside. Never used as an instruction or a tool argument.
    pub biller: String,
    /// Minor units (cents, paise), above zero.
    pub amount_minor: i64,
    /// Three uppercase ASCII letters.
    pub currency: String,
    pub due: LocalDateTime,
}

impl Bill {
    /// The bills one signal's typed facts make: each money fact the owner owes, with an amount above zero and a
    /// due date, billed by the first vendor party among them. Money with no due date, money owed to the owner,
    /// and a signal with no vendor make no bill (the money fact stays as it is).
    pub fn from_batch(bodies: &[FactBody]) -> Vec<Bill> {
        let biller = bodies.iter().find_map(|body| match body {
            FactBody::Party(party) if party.role == PartyRole::Vendor => {
                let name = party.name.trim();
                (!name.is_empty()).then(|| name.to_string())
            }
            _ => None,
        });
        let Some(biller) = biller else {
            return Vec::new();
        };
        bodies
            .iter()
            .filter_map(|body| match body {
                FactBody::Money(money)
                    if money.direction == MoneyDirection::OwedByOwner && money.amount_minor > 0 =>
                {
                    Some(Bill {
                        biller: biller.clone(),
                        amount_minor: money.amount_minor,
                        currency: money.currency.clone(),
                        due: money.due.clone()?,
                    })
                }
                _ => None,
            })
            .collect()
    }
}

/// A calendar entry, read by code from the calendar's own fields. `start` and `end` are local dates, with a
/// time and a zone for a timed entry; an all-day entry has dates only, and its `end` is the last day it covers
/// (Google's exclusive end date is already turned back one day).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEntry {
    /// Display text from outside (anyone can invite the owner). Never used as an instruction or a tool
    /// argument, and never copied into a finding.
    pub title: String,
    /// The location text, same rule as the title. Checks only compare it with the places of bookings.
    #[serde(default)]
    pub place: Option<String>,
    pub start: LocalDateTime,
    #[serde(default)]
    pub end: Option<LocalDateTime>,
    pub all_day: bool,
    /// The owner declined it: it is on the calendar but he is not going.
    pub declined: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum FactBody {
    Booking(Booking),
    Party(Party),
    Commitment(Commitment),
    Money(Money),
    Event(CalendarEntry),
    Bill(Bill),
}

impl FactBody {
    /// Whether the same body from a second signal is the same fact, not a second one: a booking or a bill that
    /// arrives again in another message (a forward, a reminder, a resend) is the one trip or the one bill.
    /// Parties, commitments, money and calendar entries are kept per signal.
    pub fn is_kept_once(&self) -> bool {
        matches!(self, FactBody::Booking(_) | FactBody::Bill(_))
    }
}

/// Where a fact came from: `Owner` (the owner said it), `KnownSender` (a sender on the owner's lists, authenticated)
/// or `Untrusted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Owner,
    KnownSender,
    Untrusted,
}

/// What produced the fact's content: code reading structured data, or a model's checked answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Code,
    Model,
}

pub fn provenance_of(signal: &Signal) -> Provenance {
    if signal.trust == Trust::Owner {
        Provenance::Owner
    } else if signal.sender_known {
        Provenance::KnownSender
    } else {
        Provenance::Untrusted
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fact {
    pub id: String,
    pub signal_id: String,
    pub source_message_id: String,
    pub provenance: Provenance,
    pub origin: Origin,
    pub created_at: i64,
    pub body: FactBody,
}

impl Fact {
    /// The id is a digest of the signal and the body, so the same fact from the same signal is the same row:
    /// a replay or a repeated poll inserts nothing new.
    pub fn new(signal: &Signal, origin: Origin, body: FactBody, now: i64) -> Fact {
        let canonical = serde_json::to_string(&body).unwrap_or_default();
        let id = format!("fact-{}", digest::short(&["fact", &signal.id, &canonical]));
        Fact {
            id,
            signal_id: signal.id.clone(),
            source_message_id: signal.message_id.clone(),
            provenance: provenance_of(signal),
            origin,
            created_at: now,
            body,
        }
    }

    /// The fact's origin on the shared scale (R11 A16; binding section 4b). The owner's own
    /// channel read by code is the owner's; a model's answer about it is the agent's; anything
    /// from another sender is third-party, whoever extracted it.
    pub fn record_origin(&self) -> RecordOrigin {
        RecordOrigin::inherit([record_origin_of(self.provenance), origin_level(self.origin)])
    }

    pub fn booking(&self) -> Option<&Booking> {
        match &self.body {
            FactBody::Booking(b) => Some(b),
            _ => None,
        }
    }

    pub fn bill(&self) -> Option<&Bill> {
        match &self.body {
            FactBody::Bill(b) => Some(b),
            _ => None,
        }
    }

    pub fn event(&self) -> Option<&CalendarEntry> {
        match &self.body {
            FactBody::Event(e) => Some(e),
            _ => None,
        }
    }
}

/// A signal's provenance on the shared origin scale (R11 A16).
pub fn record_origin_of(provenance: Provenance) -> RecordOrigin {
    match provenance {
        Provenance::Owner => RecordOrigin::Owner,
        Provenance::KnownSender | Provenance::Untrusted => RecordOrigin::ThirdParty,
    }
}

fn origin_level(origin: Origin) -> RecordOrigin {
    match origin {
        Origin::Code => RecordOrigin::Owner,
        Origin::Model => RecordOrigin::Agent,
    }
}

/// The origin a finding, occurrence or summary made from `facts` inherits: the lowest among them.
/// Made from no fact, it is third-party.
pub fn inherited_origin<'a, I: IntoIterator<Item = &'a Fact>>(facts: I) -> RecordOrigin {
    RecordOrigin::inherit(facts.into_iter().map(Fact::record_origin))
}
