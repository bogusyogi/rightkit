//! Sizes and ages as a sharing card shows them. The host supplies the words and unit letters.

use std::time::{SystemTime, UNIX_EPOCH};

/// A size in decimal units. `under_kilo` words a count of less than 1000 bytes.
pub fn bytes_text(bytes: u64, under_kilo: impl FnOnce(u64) -> String) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return under_kilo(bytes);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// How long ago something happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    JustNow,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

fn since(at_secs: u64) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .saturating_sub(at_secs)
}

/// The age of the Unix time `at_secs`: just now under 45 seconds, then whole minutes (rounded,
/// at least one), hours and days.
pub fn age(at_secs: u64) -> Age {
    let seconds = since(at_secs);
    if seconds < 45 {
        Age::JustNow
    } else if seconds < 3600 {
        Age::Minutes(((seconds + 30) / 60).max(1))
    } else if seconds < 86_400 {
        Age::Hours(seconds / 3600)
    } else {
        Age::Days(seconds / 86_400)
    }
}

/// The age of the Unix time `at_ms` in one number and a unit, from `units` for seconds, minutes,
/// hours and days.
pub fn short_age(at_ms: u64, units: [&str; 4]) -> String {
    let secs = since(at_ms / 1000);
    let [second, minute, hour, day] = units;
    if secs < 60 {
        format!("{secs}{second}")
    } else if secs < 3600 {
        format!("{}{minute}", secs / 60)
    } else if secs < 86_400 {
        format!("{}{hour}", secs / 3600)
    } else {
        format!("{}{day}", secs / 86_400)
    }
}
