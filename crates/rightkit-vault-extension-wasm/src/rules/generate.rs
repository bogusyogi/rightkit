//! A page's password requirements as the vault's SitePolicy: the passwordrules attribute (the Apple format) and the
//! minlength and maxlength attributes. The pattern attribute is deliberately NOT read.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::js_len;

#[derive(Debug, Serialize)]
pub struct SitePolicy {
    pub min_length: u32,
    pub max_length: u32,
    pub allowed_symbols: String,
    pub require_lower: bool,
    pub require_upper: bool,
    pub require_digits: bool,
    pub require_symbols: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct PolicyField {
    pub minlength: Option<String>,
    pub maxlength: Option<String>,
    pub passwordrules: Option<String>,
}

pub const ASCII_SYMBOLS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
pub const DEFAULT_MIN_LENGTH: u32 = 16;
pub const DEFAULT_MAX_LENGTH: u32 = 64;
pub const MAX_LENGTH_CEILING: u32 = 1024;
pub const MAX_RULES_CHARS: usize = 1024;

#[derive(Default)]
struct Rules {
    minlength: Option<u32>,
    maxlength: Option<u32>,
    lower: bool,
    upper: bool,
    digits: bool,
    symbols: bool,
    allowed: Option<BTreeSet<char>>,
    required_symbols: BTreeSet<char>,
}

/// A whole number from 0 to the ceiling. Anything else is malformed.
fn limit(text: &str) -> Option<u32> {
    let text = text.trim();
    if !(1..=4).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|v| *v <= MAX_LENGTH_CEILING)
}

fn class(value: &str) -> Option<&str> {
    value.strip_prefix('[')?.strip_suffix(']')
}

/// Unknown keys and values are ignored, as a browser would; a malformed length is not.
fn parse_rules(text: &str) -> Result<Rules, &'static str> {
    if js_len(text) > MAX_RULES_CHARS {
        return Err("rules_too_long");
    }
    let mut rules = Rules::default();
    for piece in text.split(';') {
        let Some((key, value)) = piece.trim().split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim().to_lowercase(), value.trim());
        match key.as_str() {
            "minlength" => rules.minlength = Some(limit(value).ok_or("bad_rules")?),
            "maxlength" => rules.maxlength = Some(limit(value).ok_or("bad_rules")?),
            "required" => match class(value) {
                Some(chars) => {
                    for ch in chars.chars() {
                        if ch.is_ascii_lowercase() {
                            rules.lower = true;
                        } else if ch.is_ascii_uppercase() {
                            rules.upper = true;
                        } else if ch.is_ascii_digit() {
                            rules.digits = true;
                        } else if ASCII_SYMBOLS.contains(ch) {
                            rules.symbols = true;
                            rules.required_symbols.insert(ch);
                        }
                    }
                }
                None => match value {
                    "lower" => rules.lower = true,
                    "upper" => rules.upper = true,
                    "digit" => rules.digits = true,
                    "special" => rules.symbols = true,
                    _ => {}
                },
            },
            "allowed" => {
                if value == "ascii-printable" {
                    rules.allowed = Some(ASCII_SYMBOLS.chars().collect());
                } else if let Some(chars) = class(value) {
                    rules
                        .allowed
                        .get_or_insert_with(BTreeSet::new)
                        .extend(chars.chars().filter(|c| ASCII_SYMBOLS.contains(*c)));
                }
            }
            _ => {}
        }
    }
    Ok(rules)
}

pub fn policy_for(field: &PolicyField) -> Result<SitePolicy, &'static str> {
    let read = |raw: &Option<String>| match raw {
        None => Ok(None),
        Some(text) => limit(text).map(Some).ok_or("bad_length"),
    };
    let field_min = read(&field.minlength)?;
    let field_max = read(&field.maxlength)?;
    let rules = field
        .passwordrules
        .as_deref()
        .map(parse_rules)
        .transpose()?;
    let of_rules = |pick: fn(&Rules) -> Option<u32>| rules.as_ref().and_then(pick);
    let min = [field_min, of_rules(|r| r.minlength)]
        .into_iter()
        .flatten()
        .max();
    let min = min.unwrap_or(DEFAULT_MIN_LENGTH).max(1);
    let max = [field_max, of_rules(|r| r.maxlength)]
        .into_iter()
        .flatten()
        .min();
    let max = max.unwrap_or_else(|| DEFAULT_MAX_LENGTH.max(min));
    if max < min || max < 1 {
        return Err("conflicting_limits");
    }
    let mut allowed: BTreeSet<char> = rules
        .as_ref()
        .and_then(|r| r.allowed.clone())
        .unwrap_or_else(|| ASCII_SYMBOLS.chars().collect());
    if let Some(r) = &rules {
        allowed.extend(r.required_symbols.iter().copied());
    }
    let policy = SitePolicy {
        min_length: min,
        max_length: max,
        allowed_symbols: ASCII_SYMBOLS
            .chars()
            .filter(|c| allowed.contains(c))
            .collect(),
        require_lower: rules.as_ref().is_none_or(|r| r.lower),
        require_upper: rules.as_ref().is_none_or(|r| r.upper),
        require_digits: rules.as_ref().is_none_or(|r| r.digits),
        require_symbols: rules.as_ref().is_some_and(|r| r.symbols),
    };
    if policy.require_symbols && policy.allowed_symbols.is_empty() {
        return Err("no_symbols_allowed");
    }
    Ok(policy)
}

pub fn policy_json(field: &PolicyField) -> Value {
    match policy_for(field) {
        Ok(policy) => json!({ "ok": true, "policy": policy }),
        Err(reason) => json!({ "ok": false, "reason": reason }),
    }
}
