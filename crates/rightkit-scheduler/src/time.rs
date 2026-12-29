use crate::timezone::time_zone_offset_minutes_at;

use crate::model::UtcMinute;

/// How far back to look for the first occurrence of a repeated wall minute (a DST fold is at most
/// two hours).
const FOLD_LOOKBACK_MINUTES: i64 = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalMinuteResolution {
    Gap,
    Unique(i64),
    Overlap { earlier: i64, later: i64 },
}

/// Resolve one nominal local epoch-minute against IANA offsets. Scanning the
/// bounded UTC neighbourhood makes DST gaps/overlaps explicit instead of
/// silently picking whichever offset happens to be current.
pub fn resolve_local_epoch_minute(
    time_zone: &str,
    local_epoch_minute: i64,
) -> Result<LocalMinuteResolution, String> {
    let time_zone = normalize_time_zone(time_zone)?;
    let mut matches = Vec::new();
    for utc in (local_epoch_minute - 1_440)..=(local_epoch_minute + 1_440) {
        if utc + i64::from(time_zone_offset_minutes_at(&time_zone, utc)?) == local_epoch_minute {
            matches.push(utc);
        }
    }
    Ok(match matches.as_slice() {
        [] => LocalMinuteResolution::Gap,
        [only] => LocalMinuteResolution::Unique(*only),
        many => LocalMinuteResolution::Overlap {
            earlier: many[0],
            later: many[many.len().saturating_sub(1)],
        },
    })
}

pub fn current_epoch_minute() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 60) as i64)
        .unwrap_or_default()
}

pub fn current_epoch_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

/// Whether the wall minute at UTC minute `u` (offset `cur`) already happened once at an earlier
/// UTC minute: the second pass through a fall-back overlap.
fn is_second_occurrence(zone: &str, u: i64, cur: i32) -> Result<bool, String> {
    if time_zone_offset_minutes_at(zone, u - FOLD_LOOKBACK_MINUTES)? <= cur {
        return Ok(false);
    }
    let local = u + i64::from(cur);
    for back in 1..=FOLD_LOOKBACK_MINUTES {
        let earlier = u - back;
        if earlier + i64::from(time_zone_offset_minutes_at(zone, earlier)?) == local {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Shared DST-aware cron occurrence rule used by both preview ([`next_due_epoch_minute_in_time_zone`])
/// and execution ([`crate::runner::cron_due`]).
///
/// * Spring-forward gap (`cur_offset > prev_offset`): any wall minute skipped in the gap runs once
///   at `u` (the first minute after the gap), together with `u + cur_offset`.
/// * Fall-back overlap: the second pass through a repeated wall minute is suppressed unless
///   `every_hour` is true (a bare `*` hour field).
pub(crate) fn cron_occurrence_at_minute(
    expr: &str,
    zone: &str,
    every_hour: bool,
    u: i64,
    prev_offset: i32,
    cur_offset: i32,
) -> Result<bool, String> {
    if cur_offset > prev_offset {
        ((u + i64::from(prev_offset))..=(u + i64::from(cur_offset)))
            .try_fold(false, |hit, local| {
                cron_matches_local_minute(expr, local).map(|m| hit || m)
            })
    } else {
        // The match first: it is the cheap half, and a preview may search a year of minutes.
        Ok(cron_matches_local_minute(expr, u + i64::from(cur_offset))?
            && (every_hour || !is_second_occurrence(zone, u, cur_offset)?))
    }
}

pub fn next_due_epoch_minute_in_time_zone(
    expr: &str,
    time_zone: &str,
    after_epoch_minute: i64,
    search_limit_minutes: i64,
) -> Result<Option<i64>, String> {
    if search_limit_minutes <= 0 {
        return Ok(None);
    }
    let time_zone = normalize_time_zone(time_zone)?;
    // Validate the expression even when no minute matches.
    cron_matches_local_minute(expr, 0)?;
    let every_hour = expr.split_whitespace().nth(1) == Some("*");
    let mut prev = time_zone_offset_minutes_at(&time_zone, after_epoch_minute)?;
    for offset in 1..=search_limit_minutes {
        let candidate = after_epoch_minute + offset;
        let cur = time_zone_offset_minutes_at(&time_zone, candidate)?;
        if cron_occurrence_at_minute(expr, &time_zone, every_hour, candidate, prev, cur)? {
            return Ok(Some(candidate));
        }
        prev = cur;
    }
    Ok(None)
}

pub fn normalize_time_zone(time_zone: &str) -> Result<String, String> {
    crate::timezone::normalize_time_zone(time_zone)
}

pub fn local_epoch_minute(time_zone: &str, utc_epoch_minute: i64) -> Result<i64, String> {
    let time_zone = normalize_time_zone(time_zone)?;
    Ok(utc_epoch_minute + i64::from(time_zone_offset_minutes_at(&time_zone, utc_epoch_minute)?))
}

/// Whether `expr` is a 5-field cron expression this crate can run. Every item of every field is
/// checked, so one that the matcher would only reach on some days is refused too.
pub fn validate_cron(expr: &str) -> Result<(), String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("cron expression must have exactly 5 fields".to_string());
    }
    let month = month_names(parts[3]);
    let weekday = weekday_names(parts[4]);
    for (field, min, max) in [
        (parts[0], 0, 59),
        (parts[1], 0, 23),
        (parts[2], 1, 31),
        (month.as_str(), 1, 12),
        (weekday.as_str(), 0, 7),
    ] {
        for item in field.split(',') {
            values_for_field(item, min, max)?;
        }
    }
    Ok(())
}

pub fn cron_matches_in_time_zone(
    expr: &str,
    epoch_minute: i64,
    time_zone: &str,
) -> Result<bool, String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("cron expression must have exactly 5 fields".to_string());
    }
    let local_epoch_minute =
        epoch_minute + time_zone_offset_minutes_at(time_zone, epoch_minute)? as i64;
    cron_matches_local_minute(expr, local_epoch_minute)
}

/// Whether the 5-field cron `expr` matches the wall-clock minute `local_epoch_minute` (minutes
/// since 1970-01-01 on the zone's own clock). No zone work: the caller supplies the local minute.
pub(crate) fn cron_matches_local_minute(
    expr: &str,
    local_epoch_minute: i64,
) -> Result<bool, String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("cron expression must have exactly 5 fields".to_string());
    }
    let t = utc_minute(local_epoch_minute);
    // Standard cron: when both day-of-month and day-of-week are restricted, either one matching
    // is enough; when one is `*` the other alone decides.
    let day_of_month = field_matches(parts[2], 1, 31, t.day)?;
    let day_of_week = weekday_matches(parts[4], t.weekday)?;
    let day = match (parts[2].starts_with('*'), parts[4].starts_with('*')) {
        (false, false) => day_of_month || day_of_week,
        _ => day_of_month && day_of_week,
    };
    Ok(field_matches(parts[0], 0, 59, t.minute)?
        && field_matches(parts[1], 0, 23, t.hour)?
        && field_matches(&month_names(parts[3]), 1, 12, t.month)?
        && day)
}

/// Weekday field: `0`-`6` and `7` all name a day (7 is Sunday), and `SUN`-`SAT` work as numbers.
fn weekday_matches(field: &str, actual: u8) -> Result<bool, String> {
    let field = weekday_names(field);
    for part in field.split(',') {
        let mut values = values_for_field(part, 0, 7)?;
        if values.contains(&7) {
            values.push(0);
        }
        if values.contains(&actual) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn replace_names(field: &str, names: &[&str], first: u8) -> String {
    let mut out = field.to_ascii_lowercase();
    for (index, name) in names.iter().enumerate() {
        out = out.replace(name, &(index as u8 + first).to_string());
    }
    out
}

fn weekday_names(field: &str) -> String {
    replace_names(field, &["sun", "mon", "tue", "wed", "thu", "fri", "sat"], 0)
}

fn month_names(field: &str) -> String {
    replace_names(
        field,
        &[
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ],
        1,
    )
}

pub fn default_time_zone() -> String {
    "UTC".to_string()
}

fn field_matches(field: &str, min: u8, max: u8, actual: u8) -> Result<bool, String> {
    for part in field.split(',') {
        if values_for_field(part, min, max)?.contains(&actual) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn values_for_field(field: &str, min: u8, max: u8) -> Result<Vec<u8>, String> {
    if let Some((base, step)) = field.split_once('/') {
        let step: usize = step
            .parse::<usize>()
            .map_err(|_| format!("invalid step value: {step}"))?;
        if step == 0 {
            return Err("cron step must be greater than zero".to_string());
        }
        return Ok(values_for_field(base, min, max)?
            .into_iter()
            .step_by(step)
            .collect());
    }
    if field == "*" {
        return Ok((min..=max).collect());
    }
    if let Some((start, end)) = field.split_once('-') {
        let start: u8 = start
            .parse()
            .map_err(|_| format!("invalid range start: {start}"))?;
        let end: u8 = end
            .parse()
            .map_err(|_| format!("invalid range end: {end}"))?;
        if start > end || start < min || end > max {
            return Err(format!("range {start}-{end} outside {min}-{max}"));
        }
        return Ok((start..=end).collect());
    }
    let value: u8 = field
        .parse()
        .map_err(|_| format!("invalid value: {field}"))?;
    if value < min || value > max {
        return Err(format!("value {value} outside {min}-{max}"));
    }
    Ok(vec![value])
}

fn utc_minute(epoch_minute: i64) -> UtcMinute {
    let days = epoch_minute.div_euclid(1440);
    let minute_of_day = epoch_minute.rem_euclid(1440);
    let (_, month, day) = rightkit_time::civil_from_days(days);
    UtcMinute {
        minute: (minute_of_day % 60) as u8,
        hour: (minute_of_day / 60) as u8,
        day: day as u8,
        month: month as u8,
        weekday: (days + 4).rem_euclid(7) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_for_field_star_covers_full_range() {
        assert_eq!(values_for_field("*", 0, 4).unwrap(), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn values_for_field_range_is_inclusive() {
        assert_eq!(values_for_field("2-4", 0, 10).unwrap(), vec![2, 3, 4]);
    }

    #[test]
    fn values_for_field_range_out_of_bounds_errors() {
        assert!(values_for_field("2-20", 0, 10).is_err());
    }

    #[test]
    fn values_for_field_reversed_range_errors() {
        assert!(values_for_field("5-2", 0, 10).is_err());
    }

    #[test]
    fn values_for_field_single_value() {
        assert_eq!(values_for_field("7", 0, 59).unwrap(), vec![7]);
    }

    #[test]
    fn values_for_field_single_value_out_of_bounds_errors() {
        assert!(values_for_field("100", 0, 59).is_err());
    }

    #[test]
    fn values_for_field_step_applies_to_base_range() {
        assert_eq!(values_for_field("0-10/3", 0, 59).unwrap(), vec![0, 3, 6, 9]);
    }

    #[test]
    fn values_for_field_step_zero_errors() {
        assert!(values_for_field("*/0", 0, 59).is_err());
    }

    #[test]
    fn values_for_field_non_numeric_errors() {
        assert!(values_for_field("abc", 0, 59).is_err());
    }

    #[test]
    fn field_matches_comma_separated_list() {
        assert!(field_matches("1,3,5", 0, 59, 3).unwrap());
        assert!(!field_matches("1,3,5", 0, 59, 4).unwrap());
    }

    #[test]
    fn cron_matches_in_time_zone_requires_exactly_five_fields() {
        assert!(cron_matches_in_time_zone("* * * *", 0, "UTC").is_err());
        assert!(cron_matches_in_time_zone("* * * * * *", 0, "UTC").is_err());
    }

    #[test]
    fn validate_cron_takes_what_the_matcher_runs_and_nothing_else() {
        for good in [
            "0 9,17 * * *",
            "0 9 * * MON-FRI",
            "0 0 1 jan,jul 7",
            "*/5 * * * *",
        ] {
            assert!(validate_cron(good).is_ok(), "{good}");
        }
        for bad in ["*/0 * * * *", "0 9,25 * * *", "0 9 * * MON,XYZ", "* * * *"] {
            assert!(validate_cron(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cron_matches_in_time_zone_exact_minute_boundary() {
        // epoch minute 0 = 1970-01-01T00:00 UTC.
        assert!(cron_matches_in_time_zone("0 0 * * *", 0, "UTC").unwrap());
        assert!(!cron_matches_in_time_zone("1 0 * * *", 0, "UTC").unwrap());
    }

    #[test]
    fn next_due_epoch_minute_finds_next_matching_minute() {
        // "* * * * *" always matches, so the very next minute after `after`
        // is the answer.
        let next = next_due_epoch_minute_in_time_zone("* * * * *", "UTC", 100, 10)
            .unwrap()
            .unwrap();
        assert_eq!(next, 101);
    }

    #[test]
    fn next_due_epoch_minute_returns_none_when_search_limit_zero() {
        assert_eq!(
            next_due_epoch_minute_in_time_zone("* * * * *", "UTC", 0, 0).unwrap(),
            None
        );
    }

    #[test]
    fn next_due_epoch_minute_errors_on_out_of_range_field() {
        // minute field "70" is out of range and every value_for_field call
        // errors, so the whole search errors rather than silently matching.
        assert!(next_due_epoch_minute_in_time_zone("70 * * * *", "UTC", 0, 5).is_err());
    }

    #[test]
    fn resolve_local_epoch_minute_unique_in_utc() {
        // UTC has no DST, so every local minute maps to exactly one UTC
        // minute (itself).
        let resolved = resolve_local_epoch_minute("UTC", 1_000_000).unwrap();
        assert_eq!(resolved, LocalMinuteResolution::Unique(1_000_000));
    }

    #[test]
    fn normalize_time_zone_rejects_unknown_zone() {
        assert!(normalize_time_zone("Not/A_Real_Zone").is_err());
    }

    #[test]
    fn utc_minute_one_day_after_epoch_is_friday_the_second() {
        let t = utc_minute(1440);
        assert_eq!((t.month, t.day, t.weekday), (1, 2, 5));
    }

    #[test]
    fn utc_minute_finds_the_leap_day() {
        // Day 19_782 since the epoch is Thursday 2024-02-29; 01:02 is minute 62 of the day.
        let t = utc_minute(19_782 * 1440 + 62);
        assert_eq!(
            (t.month, t.day, t.weekday, t.hour, t.minute),
            (2, 29, 4, 1, 2)
        );
    }

    #[test]
    fn utc_minute_decomposes_epoch_zero() {
        let t = utc_minute(0);
        assert_eq!(t.minute, 0);
        assert_eq!(t.hour, 0);
        assert_eq!(t.day, 1);
        assert_eq!(t.month, 1);
        // 1970-01-01 was a Thursday; weekday convention here is 0-6 with
        // epoch day (days+4) rem 7.
        assert_eq!(t.weekday, 4);
    }

    #[test]
    fn local_epoch_minute_in_utc_is_the_utc_minute() {
        assert_eq!(local_epoch_minute("UTC", 500_000).unwrap(), 500_000);
    }
}
