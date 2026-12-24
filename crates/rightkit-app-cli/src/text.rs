//! Text for a terminal: safe characters and byte counts.

use std::fmt::Write;

/// `text` with control, bidirectional-override and line-separator characters spelled out, so it
/// cannot move the cursor or reorder a terminal line.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let n = c as u32;
        if n < 0x20 || (0x7f..=0x9f).contains(&n) {
            let _ = write!(out, "\\x{n:02x}");
        } else if (0x202a..=0x202e).contains(&n)
            || (0x2066..=0x2069).contains(&n)
            || n == 0x200e
            || n == 0x200f
            || n == 0x2028
            || n == 0x2029
        {
            let _ = write!(out, "\\u{{{n:04x}}}");
        } else {
            out.push(c);
        }
    }
    out
}

/// A byte count in binary units, one decimal above 1023 B.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// A signed change in bytes, always with its sign.
pub fn signed_bytes(n: i128) -> String {
    let magnitude = n.unsigned_abs();
    let clamped = u64::try_from(magnitude).unwrap_or(u64::MAX);
    let shown = if magnitude > u128::from(u64::MAX) {
        format!("over {}", bytes(clamped))
    } else {
        bytes(clamped)
    };
    if n < 0 {
        format!("-{shown}")
    } else {
        format!("+{shown}")
    }
}

/// A byte count in decimal units, one decimal above 999 B.
pub fn decimal_bytes(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// An age in the coarsest useful units.
pub fn age_text(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3_600 {
        format!("{} min", seconds / 60)
    } else if seconds < 86_400 {
        format!("{} h {} min", seconds / 3_600, (seconds % 3_600) / 60)
    } else {
        format!("{} days", seconds / 86_400)
    }
}

/// `text` with every control character dropped, for printing what another party wrote.
pub fn without_controls(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// How long ago something started, in the coarsest whole unit from a minute up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elapsed {
    Hours(i64),
    Minutes(i64),
}

/// The time since `since` (Unix seconds); `None` under a minute.
pub fn elapsed_since(since: i64) -> Option<Elapsed> {
    let now = crate::health::since_epoch().map_or(0, |d| d.as_secs() as i64);
    match (now - since).max(0) {
        secs if secs >= 3600 => Some(Elapsed::Hours(secs / 3600)),
        secs if secs >= 60 => Some(Elapsed::Minutes(secs / 60)),
        _ => None,
    }
}
