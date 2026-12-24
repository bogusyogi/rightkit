//! What a host shows the owner from the engine's waiting lists: which requests are still open,
//! what a payment request claims, which privileged commands and phone messages wait, and whether
//! a decision was really taken. Wording and cards are the host's.

use serde_json::Value;

/// A request older than this is not offered; the engine has expired it.
pub const VALID_SECONDS: u64 = 10 * 60;
const PAYMENT_SCOPE: &str = "payment.fill";

pub struct Request {
    pub id: String,
    pub origin: String,
    pub summary: String,
    pub client: String,
    pub digest: String,
    pub unlock: bool,
    pub payment: Option<Payment>,
}

/// What the agent claims about a purchase.
#[derive(Default)]
pub struct Payment {
    pub merchant: Option<String>,
    pub amount_cents: Option<u64>,
    pub card_label: Option<String>,
    pub card_last4: Option<String>,
    pub host: Option<String>,
    pub month_left_cents: Option<u64>,
    pub auto_cents: Option<u64>,
    pub cap_cents: Option<u64>,
}

/// Cents as a dollar amount.
pub fn dollars(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

impl Payment {
    /// The card the agent names, worded by the host from the label and last digits it gave.
    pub fn card_text(
        &self,
        both: impl FnOnce(&str, &str) -> String,
        digits: impl FnOnce(&str) -> String,
    ) -> Option<String> {
        match (&self.card_label, &self.card_last4) {
            (Some(label), Some(last4)) => Some(both(label, last4)),
            (None, Some(last4)) => Some(digits(last4)),
            (Some(label), None) => Some(label.clone()),
            (None, None) => None,
        }
    }

    pub fn of(row: &Value) -> Self {
        let row = row.get("detail").filter(|d| d.is_object()).unwrap_or(row);
        let text = |key: &str| {
            row.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let cents = |key: &str| row.get(key).and_then(Value::as_u64);
        Payment {
            merchant: text("merchant"),
            amount_cents: cents("amountCents"),
            card_label: text("cardLabel"),
            card_last4: text("last4"),
            host: text("host"),
            month_left_cents: cents("monthLeftCents"),
            auto_cents: cents("autoCents"),
            cap_cents: cents("capCents"),
        }
    }
}

/// A privileged command waiting for the owner.
pub struct Waiting {
    pub id: String,
    pub summary: String,
    pub requester: String,
    pub age_seconds: u64,
}

pub fn waiting_of(reply: &Value) -> Vec<Waiting> {
    let Some(rows) = reply.get("requests").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| row.get("state").and_then(Value::as_str) == Some("pending"))
        .filter_map(|row| {
            let text = |key: &str| row.get(key).and_then(Value::as_str).map(str::to_string);
            Some(Waiting {
                id: text("id").filter(|id| !id.is_empty())?,
                summary: text("summary").unwrap_or_default(),
                requester: text("requester").unwrap_or_default(),
                age_seconds: row.get("ageMs").and_then(Value::as_u64).unwrap_or(0) / 1000,
            })
        })
        .collect()
}

/// True only when the reply names this request, this verdict and that it was decided.
pub fn decision_confirmed(reply: &Value, id: &str, approve: bool) -> bool {
    reply.get("id").and_then(Value::as_str) == Some(id)
        && reply.get("approve").and_then(Value::as_bool) == Some(approve)
        && reply.get("decided").and_then(Value::as_bool) == Some(true)
}

/// The pending requests in `reply`, expired ones left out; `now` is Unix seconds.
pub fn requests_of(reply: &Value, now: u64) -> Vec<Request> {
    let Some(rows) = reply.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| row.get("state").and_then(Value::as_str) == Some("pending"))
        .filter(|row| {
            let created = row.get("created").and_then(Value::as_u64).unwrap_or(0);
            created == 0 || now.saturating_sub(created) <= VALID_SECONDS
        })
        .filter_map(|row| {
            let text = |key: &str| row.get(key).and_then(Value::as_str).map(str::to_string);
            Some(Request {
                id: text("id").filter(|id| !id.is_empty())?,
                origin: text("origin").unwrap_or_default(),
                summary: text("summary").unwrap_or_default(),
                client: text("client").unwrap_or_default(),
                digest: text("digest").unwrap_or_default(),
                unlock: text("scope").as_deref() == Some("unlock")
                    && text("kind").as_deref() == Some("session"),
                payment: (text("scope").as_deref() == Some(PAYMENT_SCOPE))
                    .then(|| Payment::of(row)),
            })
        })
        .collect()
}

/// A message a phone wants to send, waiting for the owner.
#[derive(Clone)]
pub struct Ask {
    pub id: String,
    pub device: String,
    pub chat: String,
    pub preview: String,
}

pub fn asks_of(reply: &Value) -> Vec<Ask> {
    reply
        .get("asks")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let id = text(row, "askId").filter(|id| !id.is_empty())?;
                    Some(Ask {
                        id,
                        device: text(row, "deviceName").unwrap_or_default(),
                        chat: text(row, "chatName").unwrap_or_default(),
                        preview: text(row, "preview").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The first line of `text`, cut at a word near `limit` characters with an ellipsis.
pub fn clip_line(text: &str, limit: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= limit {
        return line.to_string();
    }
    let cut: String = line.chars().take(limit).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head);
    format!("{words}…")
}

pub(crate) fn text(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}
