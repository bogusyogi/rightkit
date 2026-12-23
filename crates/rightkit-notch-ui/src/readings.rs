//! The figures a card shows, reduced to what a host words: how long ago, how long until a reset,
//! and the sizes, rates and temperatures of a machine reading.

/// A span of time gone by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elapsed {
    JustNow,
    Minutes(u64),
    Hours(u64),
    HoursMinutes(u64, u64),
}

pub fn elapsed(seconds: u64) -> Elapsed {
    if seconds < 45 {
        return Elapsed::JustNow;
    }
    let minutes = ((seconds as f64 / 60.0).round() as u64).max(1);
    if minutes < 60 {
        return Elapsed::Minutes(minutes);
    }
    match (minutes / 60, minutes % 60) {
        (hours, 0) => Elapsed::Hours(hours),
        (hours, rest) => Elapsed::HoursMinutes(hours, rest),
    }
}

/// When a limit resets. Days are counted from 1970-01-01 in local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetIn {
    Due,
    Seconds(u64),
    Minutes(u64),
    /// The next three only when the time left is asked for.
    HoursMinutes(u64, u64),
    OneDay {
        hours: u64,
    },
    Days {
        days: u64,
        hours: u64,
    },
    /// A week or more away.
    Date {
        day: i64,
    },
    /// Within the week; 0 is Sunday.
    Weekday {
        weekday: usize,
    },
}

/// `remaining` asks for the time left; otherwise a reset an hour or more away is given as its day.
pub fn reset_in(resets_at: u64, now: u64, utc_offset_secs: i64, remaining: bool) -> ResetIn {
    if resets_at <= now {
        return ResetIn::Due;
    }
    let seconds = resets_at - now;
    if seconds < 60 {
        return ResetIn::Seconds(seconds.max(1));
    }
    let minutes = (seconds as f64 / 60.0).round() as u64;
    if remaining {
        let minutes = minutes.max(1);
        let hours = minutes / 60;
        let days = hours / 24;
        return match (days, hours) {
            (0, 0) => ResetIn::Minutes(minutes),
            (0, _) => ResetIn::HoursMinutes(hours, minutes % 60),
            (1, _) => ResetIn::OneDay { hours: hours % 24 },
            _ => ResetIn::Days {
                days,
                hours: hours % 24,
            },
        };
    }
    if minutes < 60 {
        return ResetIn::Minutes(minutes.max(1));
    }
    let day_of = |secs: u64| (secs as i64 + utc_offset_secs).div_euclid(86_400);
    let (reset_day, today) = (day_of(resets_at), day_of(now));
    if reset_day - today >= 7 {
        return ResetIn::Date { day: reset_day };
    }
    ResetIn::Weekday {
        weekday: (reset_day + 4).rem_euclid(7) as usize,
    }
}

/// A share of a whole as a percentage, `--` when unknown.
pub fn percent_text(fraction: Option<f32>) -> String {
    fraction.map_or_else(
        || "--".to_string(),
        |f| format!("{}%", (f.clamp(0.0, 1.0) * 100.0).round() as u32),
    )
}

/// The whole percentages used and left.
pub fn halves(fraction: f32) -> (u32, u32) {
    let used = (fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
    (used, 100 - used)
}

pub fn rate_text(bytes_per_second: f64) -> String {
    let value = bytes_per_second.max(0.0);
    if value >= 1e9 {
        format!("{:.1} GB/s", value / 1e9)
    } else if value >= 1e6 {
        format!("{:.1} MB/s", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.0} KB/s", value / 1e3)
    } else {
        format!("{value:.0} B/s")
    }
}

/// Memory in use with one decimal below 100 GiB; `larger` words anything above.
pub fn used_size_text(bytes: u64, larger: impl FnOnce(u64) -> String) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let gib = bytes as f64 / GIB;
    if gib < 100.0 {
        format!("{gib:.1} GB")
    } else {
        larger(bytes)
    }
}

/// The temperature to head a card with: the `preferred` sensor's, else the first, named.
pub fn headline_temperature<'a>(
    mut temps: impl Iterator<Item = (&'a str, f32)> + Clone,
    preferred: &str,
) -> Option<String> {
    let (source, celsius, named) = match temps.clone().find(|(source, _)| *source == preferred) {
        Some((source, celsius)) => (source, celsius, false),
        None => {
            let (source, celsius) = temps.next()?;
            (source, celsius, true)
        }
    };
    let degrees = celsius.round();
    Some(if named {
        format!("{source} {degrees} \u{b0}C")
    } else {
        format!("{degrees} \u{b0}C")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_rounds_to_minutes_and_hours() {
        assert_eq!(elapsed(44), Elapsed::JustNow);
        assert_eq!(elapsed(45), Elapsed::Minutes(1));
        assert_eq!(elapsed(3600), Elapsed::Hours(1));
        assert_eq!(elapsed(3900), Elapsed::HoursMinutes(1, 5));
    }

    #[test]
    fn a_reset_is_a_countdown_or_a_day() {
        assert_eq!(reset_in(5, 5, 0, false), ResetIn::Due);
        assert_eq!(reset_in(30, 0, 0, false), ResetIn::Seconds(30));
        assert_eq!(reset_in(90_000, 0, 0, true), ResetIn::OneDay { hours: 1 });
        assert_eq!(
            reset_in(86_400, 0, 0, false),
            ResetIn::Weekday { weekday: 5 }
        );
        assert_eq!(reset_in(7 * 86_400, 0, 0, false), ResetIn::Date { day: 7 });
    }

    #[test]
    fn the_preferred_sensor_is_not_named() {
        let temps = [("GPU", 40.4), ("CPU", 51.6)];
        let all = temps.iter().copied();
        assert_eq!(
            headline_temperature(all.clone(), "CPU").as_deref(),
            Some("52 \u{b0}C")
        );
        assert_eq!(
            headline_temperature(all, "SSD").as_deref(),
            Some("GPU 40 \u{b0}C")
        );
    }
}
