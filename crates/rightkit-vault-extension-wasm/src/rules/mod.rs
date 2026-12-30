pub mod accounts;
pub mod forms;
pub mod frames;
pub mod generate;
pub mod holds;
pub mod lockdown;
pub mod login;
pub mod page;
pub mod plan;
pub mod popup;
pub mod routing;
pub mod sites;
pub mod wire;

#[cfg(test)]
mod tests;

use serde_json::Value;

/// A number as TypeScript reads it: a whole, non-negative or negative integer that a double holds exactly.
pub(crate) fn safe_integer(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).then_some(number as i64)
}

/// The length JavaScript reports for a string (UTF-16 code units).
pub(crate) fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// No C0 or C1 control character.
pub(crate) fn no_controls(text: &str) -> bool {
    !text.chars().any(char::is_control)
}
