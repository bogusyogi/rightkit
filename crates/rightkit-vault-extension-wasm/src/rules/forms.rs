//! Form classification and which fields may be fill targets. A hidden, disabled, zero-size or off-screen field neither
//! counts toward the kind of a form nor is ever a fill target.

use std::sync::OnceLock;

use regex_lite::Regex;
use serde::{Deserialize, Deserializer, Serialize};

use super::js_len;

/// JSON has no NaN or Infinity: a number that crossed as `null` is not finite.
pub(crate) fn number<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Rect {
    #[serde(deserialize_with = "number")]
    pub x: f64,
    #[serde(deserialize_with = "number")]
    pub y: f64,
    #[serde(deserialize_with = "number")]
    pub width: f64,
    #[serde(deserialize_with = "number")]
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Viewport {
    #[serde(deserialize_with = "number")]
    pub width: f64,
    #[serde(deserialize_with = "number")]
    pub height: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub autocomplete: String,
    pub name: String,
    pub id: String,
    pub visible: bool,
    pub enabled: bool,
    #[serde(rename = "box")]
    pub rect: Rect,
    pub in_open_shadow_root: bool,
}

/// A fill target must be at least this many pixels on each side.
pub const MIN_FILL_SIDE: f64 = 8.0;
const MAX_AUTOCOMPLETE_CHARS: usize = 512;

/// Lowercase tokens. A value that is absurdly long is read as no hints at all, never partly.
pub fn autocomplete_tokens(value: &str) -> Vec<String> {
    if js_len(value) > MAX_AUTOCOMPLETE_CHARS {
        return Vec::new();
    }
    value
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

pub fn is_fill_target(field: &Field, viewport: Viewport) -> bool {
    let Viewport {
        width: vw,
        height: vh,
    } = viewport;
    if !(vw.is_finite() && vh.is_finite() && vw > 0.0 && vh > 0.0) {
        return false;
    }
    if field.kind.eq_ignore_ascii_case("hidden") || !field.visible || !field.enabled {
        return false;
    }
    let Rect {
        x,
        y,
        width,
        height,
    } = field.rect;
    if ![x, y, width, height].iter().all(|n| n.is_finite()) {
        return false;
    }
    if width < MIN_FILL_SIDE || height < MIN_FILL_SIDE {
        return false;
    }
    !(x + width <= 0.0 || y + height <= 0.0 || x >= vw || y >= vh)
}

pub fn fill_targets(fields: &[Field], viewport: Viewport) -> Vec<&Field> {
    fields
        .iter()
        .filter(|f| is_fill_target(f, viewport))
        .collect()
}

/// Fields partly in an open shadow root and partly in the light DOM are not one form the reader can prove.
pub fn mixed_roots<'a>(targets: impl IntoIterator<Item = &'a Field>) -> bool {
    let (mut shadow, mut light) = (false, false);
    for field in targets {
        if field.in_open_shadow_root {
            shadow = true;
        } else {
            light = true;
        }
    }
    shadow && light
}

fn matches(cell: &'static OnceLock<Option<Regex>>, pattern: &str, text: &str) -> bool {
    cell.get_or_init(|| Regex::new(pattern).ok())
        .as_ref()
        .is_some_and(|r| r.is_match(text))
}

macro_rules! found {
    ($pattern:literal, $text:expr) => {{
        static CELL: OnceLock<Option<Regex>> = OnceLock::new();
        matches(&CELL, $pattern, $text)
    }};
}

fn hint(field: &Field) -> String {
    format!("{} {}", field.name, field.id).to_lowercase()
}

/// From the autocomplete tokens. Without any "cc-" token the name and id are read, for the card patterns listed here only.
pub fn card_role_of(field: &Field) -> Option<&'static str> {
    let tokens = autocomplete_tokens(&field.autocomplete);
    let has = |name: &str| tokens.iter().any(|t| t == name);
    if tokens.iter().any(|t| t.starts_with("cc-")) {
        return [
            ("cc-number", "number"),
            ("cc-csc", "cvc"),
            ("cc-exp-month", "expiry-month"),
            ("cc-exp-year", "expiry-year"),
            ("cc-exp", "expiry"),
            ("cc-name", "holder"),
        ]
        .into_iter()
        .find(|(token, _)| has(token))
        .map(|(_, role)| role);
    }
    let text = hint(field);
    if found!("card.?num|cc[-_]?number", &text) {
        Some("number")
    } else if found!("cvc|cvv|csc|security.?code", &text) {
        Some("cvc")
    } else if found!("exp(iry|iration)|exp[-_ ]?(date|month|year)", &text) {
        if text.contains("month") {
            Some("expiry-month")
        } else if text.contains("year") {
            Some("expiry-year")
        } else {
            Some("expiry")
        }
    } else if found!("card.?holder|name.?on.?card|cc[-_]?name", &text) {
        Some("holder")
    } else {
        None
    }
}

/// From autocomplete tokens only.
pub fn address_role_of(field: &Field) -> Option<&'static str> {
    autocomplete_tokens(&field.autocomplete)
        .iter()
        .find_map(|token| {
            Some(match token.as_str() {
                "name" => "fullName",
                "given-name" => "givenName",
                "family-name" => "familyName",
                "organization" => "organization",
                "street-address" | "address-line1" => "line1",
                "address-line2" => "line2",
                "address-level2" => "city",
                "address-level1" => "region",
                "postal-code" => "postalCode",
                "country" | "country-name" => "country",
                "email" => "email",
                "tel" => "phone",
                _ => return None,
            })
        })
}

fn is_address_field(field: &Field) -> bool {
    autocomplete_tokens(&field.autocomplete).iter().any(|t| {
        t.starts_with("address-")
            || matches!(
                t.as_str(),
                "street-address" | "postal-code" | "country" | "country-name"
            )
    })
}

fn is_username_field(field: &Field) -> bool {
    let tokens = autocomplete_tokens(&field.autocomplete);
    if tokens.iter().any(|t| t == "username" || t == "email") {
        return true;
    }
    let kind = field.kind.to_lowercase();
    matches!(kind.as_str(), "" | "text" | "email")
        && found!("user|login|email|account", &hint(field))
}

fn is_current_password(field: &Field) -> bool {
    autocomplete_tokens(&field.autocomplete)
        .iter()
        .any(|t| t == "current-password")
        || found!("(old|current|existing)[-_ ]?(pass|pwd)", &hint(field))
}

pub fn is_password(field: &Field) -> bool {
    field.kind.eq_ignore_ascii_case("password")
}

/// Password fields decide first; then card fields, address fields, and a user name field.
pub fn classify_form(fields: &[Field], viewport: Viewport) -> &'static str {
    let usable = fill_targets(fields, viewport);
    let passwords: Vec<&Field> = usable.iter().copied().filter(|f| is_password(f)).collect();
    if passwords.is_empty() {
        return if usable.iter().any(|f| card_role_of(f).is_some()) {
            "card"
        } else if usable.iter().any(|f| is_address_field(f)) {
            "address"
        } else if usable.iter().any(|f| is_username_field(f)) {
            "sign-in"
        } else {
            "none"
        };
    }
    let count = passwords.len();
    let has_current = passwords.iter().any(|f| is_current_password(f));
    let has_new = passwords.iter().any(|f| {
        autocomplete_tokens(&f.autocomplete)
            .iter()
            .any(|t| t == "new-password")
    });
    let change = "change-password";
    if has_current && has_new {
        change
    } else if has_new {
        if count >= 3 {
            change
        } else {
            "sign-up"
        }
    } else if has_current {
        if count >= 2 {
            change
        } else {
            "sign-in"
        }
    } else if count >= 3 {
        change
    } else if count == 2 {
        "sign-up"
    } else {
        "sign-in"
    }
}
