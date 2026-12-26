//! Asking the owner for a login, a one-time code or a virtual card in the system's own prompt, and
//! handing it to the engine's `remote.secure.put`. A prompt the owner closes answers
//! `{"cancelled": true}` and stores nothing.

use rightkit_credentials::secure_prompt::{ask, ask_locked};
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, String>;

/// The caption and the text of one prompt.
pub type Words = (&'static str, &'static str);

/// One host's words and its engine call.
pub struct SecureEntry {
    /// What the system says the prompt is for.
    pub target: &'static str,
    pub put: fn(Value) -> Result<Value>,
    /// Refuses when nothing could be stored, so no secret is ever asked for and then dropped.
    pub ready: fn() -> Result<()>,
    pub pin_missing: &'static str,
    pub login_missing: &'static str,
    pub login_caption: &'static str,
    /// The text for the site.
    pub login_text: fn(&str) -> String,
    pub code_host_missing: &'static str,
    pub code_item_missing: &'static str,
    pub code_caption: &'static str,
    pub code_text: fn(&str) -> String,
    pub card_missing: &'static str,
    /// Asks for the name and the number.
    pub card_number: Words,
    /// Asks for the expiry and the security code.
    pub card_expiry: Words,
    pub expiry_invalid: &'static str,
}

/// What the owner's page says about a card. The amounts are cents.
pub struct CardLimits {
    pub label: String,
    pub hosts: Vec<String>,
    pub zip: String,
    pub max: u64,
    pub auto: u64,
    pub month: u64,
}

fn cancelled() -> Value {
    json!({ "cancelled": true })
}

/// The month and year of `MM/YY` or `MM/YYYY`.
fn expiry(text: &str) -> Option<(u64, u64)> {
    let (month, year) = text.trim().split_once('/')?;
    let month: u64 = month.trim().parse().ok()?;
    let year = year.trim();
    ((1..=12).contains(&month) && matches!(year.len(), 2 | 4))
        .then(|| year.parse().ok())
        .flatten()
        .map(|year| (month, year))
}

impl SecureEntry {
    /// Asked before every prompt: the host is ready to store, and the owner gave a PIN.
    fn need_pin(&self, pin: &str) -> Result<()> {
        (self.ready)()?;
        if pin.is_empty() {
            return Err(self.pin_missing.to_string());
        }
        Ok(())
    }

    fn code(&self, host: &str) -> Result<Option<String>> {
        if host.trim().is_empty() {
            return Err(self.code_host_missing.to_string());
        }
        let text = (self.code_text)(host);
        Ok(ask_locked(self.target, self.code_caption, &text, host)?
            .map(|typed| typed.masked.to_string()))
    }

    /// Blocks until the owner has answered.
    pub fn save_login(&self, label: &str, host: &str, pin: &str, with_code: bool) -> Result<Value> {
        self.need_pin(pin)?;
        if label.trim().is_empty() || host.trim().is_empty() {
            return Err(self.login_missing.to_string());
        }
        let text = (self.login_text)(host);
        let Some(typed) = ask(self.target, self.login_caption, &text)? else {
            return Ok(cancelled());
        };
        let mut params = json!({
            "kind": "login", "label": label, "host": host, "pin": pin,
            "username": typed.visible, "password": typed.masked.as_str(),
        });
        if with_code {
            let Some(code) = self.code(host)? else {
                return Ok(cancelled());
            };
            params["totp"] = json!(code);
        }
        (self.put)(params)
    }

    /// Adds a one-time code to the saved login `id`. Blocks until the owner has answered.
    pub fn save_code(&self, id: &str, host: &str, pin: &str) -> Result<Value> {
        self.need_pin(pin)?;
        if id.trim().is_empty() {
            return Err(self.code_item_missing.to_string());
        }
        let Some(code) = self.code(host)? else {
            return Ok(cancelled());
        };
        (self.put)(json!({ "kind": "login", "id": id, "totp": code, "pin": pin }))
    }

    /// Blocks until the owner has answered both prompts.
    pub fn save_card(&self, card: &CardLimits, pin: &str) -> Result<Value> {
        self.need_pin(pin)?;
        if card.label.trim().is_empty() || card.hosts.is_empty() {
            return Err(self.card_missing.to_string());
        }
        let Some(first) = ask(self.target, self.card_number.0, self.card_number.1)? else {
            return Ok(cancelled());
        };
        let Some(second) = ask(self.target, self.card_expiry.0, self.card_expiry.1)? else {
            return Ok(cancelled());
        };
        let (month, year) = expiry(&second.visible).ok_or(self.expiry_invalid)?;
        (self.put)(json!({
            "kind": "card", "label": card.label, "hosts": card.hosts, "zip": card.zip,
            "virtual": true, "maxCents": card.max, "autoCents": card.auto,
            "monthCents": card.month, "pin": pin,
            "name": first.visible, "number": first.masked.as_str(),
            "expMonth": month, "expYear": year, "cvv": second.masked.as_str(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_asked_or_sent_without_a_pin_and_a_name() {
        const ENTRY: SecureEntry = SecureEntry {
            target: "t",
            put: |_| Err("sent".to_string()),
            ready: || Ok(()),
            pin_missing: "pin",
            login_missing: "login",
            login_caption: "",
            login_text: str::to_string,
            code_host_missing: "host",
            code_item_missing: "item",
            code_caption: "",
            code_text: str::to_string,
            card_missing: "card",
            card_number: ("", ""),
            card_expiry: ("", ""),
            expiry_invalid: "",
        };
        let card = CardLimits {
            label: "c".to_string(),
            hosts: Vec::new(),
            zip: String::new(),
            max: 1,
            auto: 0,
            month: 1,
        };
        let refused = |answer: Result<Value>| answer.expect_err("refused");
        assert_eq!(refused(ENTRY.save_login("", "h", "", false)), "pin");
        assert_eq!(refused(ENTRY.save_login(" ", "h", "1", false)), "login");
        assert_eq!(refused(ENTRY.save_code("", "h", "")), "pin");
        assert_eq!(refused(ENTRY.save_code(" ", "h", "1")), "item");
        assert_eq!(refused(ENTRY.save_code("i", " ", "1")), "host");
        assert_eq!(refused(ENTRY.save_card(&card, "")), "pin");
        assert_eq!(refused(ENTRY.save_card(&card, "1")), "card");
        let unready = SecureEntry {
            ready: || Err("not ready".to_string()),
            ..ENTRY
        };
        assert_eq!(
            refused(unready.save_login("l", "h", "", false)),
            "not ready"
        );
        assert_eq!(refused(unready.save_code("i", "h", "1")), "not ready");
        assert_eq!(refused(unready.save_card(&card, "1")), "not ready");
    }

    #[test]
    fn an_expiry_is_a_month_and_a_two_or_four_digit_year() {
        assert_eq!(expiry("08/29"), Some((8, 29)));
        assert_eq!(expiry(" 8 / 2029 "), Some((8, 2029)));
        for bad in ["", "0829", "13/29", "0/29", "08/029", "aa/29", "08/b9"] {
            assert_eq!(expiry(bad), None, "{bad}");
        }
    }
}
