//! Values as typed on a command line.

/// Why a duration could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadDuration {
    /// The trailing letter is not `s`, `m`, `h` or `d`.
    Unit,
    /// What precedes it is not a whole number that fits.
    Number,
}

/// Seconds in `90`, `90s`, `15m`, `2h` or `7d`.
pub fn duration_secs(text: &str) -> Result<i64, BadDuration> {
    let (digits, unit) = match text.char_indices().last() {
        Some((at, c)) if c.is_ascii_alphabetic() => (&text[..at], c),
        _ => (text, 's'),
    };
    let unit = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => return Err(BadDuration::Unit),
    };
    digits
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or(BadDuration::Number)
}
