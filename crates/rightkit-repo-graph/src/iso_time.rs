//! ISO-8601 instants without a date-time dependency: `YYYY-MM-DDTHH:MM:SS.mmmZ` text from epoch
//! milliseconds, and epoch milliseconds from the ISO forms a rule exception or baseline carries.

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ` for `milliseconds` since the Unix epoch.
pub(crate) fn iso_from_ms(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
    let of_day = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3600,
        (of_day % 3600) / 60,
        of_day % 60,
        milliseconds % 1000
    )
}

/// The current instant as ISO text.
pub(crate) fn iso_now() -> String {
    iso_from_ms(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0),
    )
}

fn number(text: &str, width: std::ops::RangeInclusive<usize>) -> Option<(i64, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if !width.contains(&digits) {
        return None;
    }
    Some((text[..digits].parse().ok()?, &text[digits..]))
}

/// Epoch milliseconds of an ISO-8601 date (`2026-12-31`) or date-time with an optional zone
/// (`Z`, `+02:00`, `-0500`); a date-time with no zone is read as UTC. `None` when malformed.
pub(crate) fn parse_iso_ms(text: &str) -> Option<i64> {
    let text = text.trim();
    let (year, rest) = number(text, 4..=4)?;
    let rest = rest.strip_prefix('-')?;
    let (month, rest) = number(rest, 2..=2)?;
    let rest = rest.strip_prefix('-')?;
    let (day, rest) = number(rest, 2..=2)?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut seconds = days_from_civil(year, month, day) * 86_400;
    let mut millis = 0i64;
    let mut rest = rest;
    if let Some(time) = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' ')) {
        let (hour, time) = number(time, 2..=2)?;
        let time = time.strip_prefix(':')?;
        let (minute, time) = number(time, 2..=2)?;
        if hour > 23 || minute > 59 {
            return None;
        }
        seconds += hour * 3600 + minute * 60;
        rest = time;
        if let Some(time) = rest.strip_prefix(':') {
            let (second, time) = number(time, 2..=2)?;
            if second > 60 {
                return None;
            }
            seconds += second;
            rest = time;
            if let Some(time) = rest.strip_prefix('.') {
                let digits = time.bytes().take_while(u8::is_ascii_digit).count();
                if digits == 0 {
                    return None;
                }
                let fraction = format!("{:0<3}", &time[..digits.min(3)]);
                millis = fraction.parse().ok()?;
                rest = &time[digits..];
            }
        }
        if rest == "Z" || rest == "z" || rest.is_empty() {
            rest = "";
        } else {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let zone = &rest[1..];
            let (offset_hour, zone) = number(zone, 2..=2)?;
            let zone = zone.strip_prefix(':').unwrap_or(zone);
            let (offset_minute, zone) = number(zone, 2..=2)?;
            if !zone.is_empty() {
                return None;
            }
            seconds -= sign * (offset_hour * 3600 + offset_minute * 60);
            rest = "";
        }
    }
    if !rest.is_empty() {
        return None;
    }
    Some(seconds * 1000 + millis)
}
