//! The machine's offset from UTC.

#[cfg(windows)]
use windows::Win32::Foundation::SYSTEMTIME;
#[cfg(windows)]
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
#[cfg(windows)]
use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;

/// Calendar date and wall-clock time to the second, used to compute a local-vs-UTC offset
/// without folding across the ±12-hour boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CivilDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl CivilDateTime {
    /// Days since the Unix epoch (1970-01-01) using Howard Hinnant's proleptic Gregorian formula.
    fn days_since_epoch(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(self.month);
        let d = i64::from(self.day);
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    fn secs_since_epoch(self) -> i64 {
        self.days_since_epoch() * 86_400
            + i64::from(self.hour) * 3_600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }
}

/// Signed offset `local - utc` in seconds, including the full calendar date so time zones at
/// UTC+12, UTC+13, UTC+14 (and UTC-12) keep their exact sign and magnitude across local midnight,
/// leap days and year boundaries.
pub(crate) fn offset_secs_between(utc: CivilDateTime, local: CivilDateTime) -> i64 {
    local.secs_since_epoch() - utc.secs_since_epoch()
}

#[cfg(windows)]
fn from_system_time(st: SYSTEMTIME) -> CivilDateTime {
    CivilDateTime {
        year: i32::from(st.wYear),
        month: st.wMonth as u8,
        day: st.wDay as u8,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
        second: st.wSecond as u8,
    }
}

/// The machine's offset from UTC in seconds, computed by converting a single UTC instant to local
/// time under Windows timezone rules (preserving the full calendar date).
#[cfg(windows)]
pub fn local_offset_secs() -> i64 {
    // SAFETY: GetSystemTime has no preconditions.
    let utc = unsafe { GetSystemTime() };
    let mut local = SYSTEMTIME::default();
    // SAFETY: `None` selects the machine's current timezone rules; both pointers are valid.
    if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_ok() {
        return offset_secs_between(from_system_time(utc), from_system_time(local));
    }
    // Fallback if timezone conversion fails: read local wall time directly (still including the
    // full calendar date without ±12h folding) and round to whole minutes to absorb call skew.
    // SAFETY: GetLocalTime has no preconditions.
    let local = unsafe { GetLocalTime() };
    let delta = offset_secs_between(from_system_time(utc), from_system_time(local));
    (delta as f64 / 60.0).round() as i64 * 60
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> CivilDateTime {
        CivilDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn utc_plus_12_13_14_preserve_positive_offset_across_local_midnight() {
        // UTC+12 before, at, and after local midnight.
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 0, 0, 0), dt(2026, 6, 15, 12, 0, 0)),
            12 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 11, 59, 59), dt(2026, 6, 15, 23, 59, 59)),
            12 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 12, 0, 0), dt(2026, 6, 16, 0, 0, 0)),
            12 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 12, 30, 0), dt(2026, 6, 16, 0, 30, 0)),
            12 * 3_600
        );

        // UTC+13 (e.g. Pacific/Auckland DST, Pacific/Apia): previously folded to -11h.
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 0, 0, 0), dt(2026, 6, 15, 13, 0, 0)),
            13 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 10, 59, 0), dt(2026, 6, 15, 23, 59, 0)),
            13 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 11, 0, 0), dt(2026, 6, 16, 0, 0, 0)),
            13 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 12, 0, 0), dt(2026, 6, 16, 1, 0, 0)),
            13 * 3_600
        );

        // UTC+14 (Pacific/Kiritimati): previously folded to -10h.
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 0, 0, 0), dt(2026, 6, 15, 14, 0, 0)),
            14 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 9, 59, 59), dt(2026, 6, 15, 23, 59, 59)),
            14 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 10, 0, 0), dt(2026, 6, 16, 0, 0, 0)),
            14 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 10, 30, 0), dt(2026, 6, 16, 0, 30, 0)),
            14 * 3_600
        );
    }

    #[test]
    fn offset_handles_leap_days_year_boundaries_negative_and_quarter_hour_zones() {
        // Leap day and post-leap-day crossings at UTC+14.
        assert_eq!(
            offset_secs_between(dt(2024, 2, 28, 10, 30, 0), dt(2024, 2, 29, 0, 30, 0)),
            14 * 3_600
        );
        assert_eq!(
            offset_secs_between(dt(2024, 2, 29, 10, 30, 0), dt(2024, 3, 1, 0, 30, 0)),
            14 * 3_600
        );
        // Non-leap February -> March at UTC+13.
        assert_eq!(
            offset_secs_between(dt(2025, 2, 28, 11, 15, 0), dt(2025, 3, 1, 0, 15, 0)),
            13 * 3_600
        );
        // Year boundary Dec 31 -> Jan 1 at UTC+13.
        assert_eq!(
            offset_secs_between(dt(2026, 12, 31, 11, 30, 0), dt(2027, 1, 1, 0, 30, 0)),
            13 * 3_600
        );
        // UTC-12 across midnight backward into previous year.
        assert_eq!(
            offset_secs_between(dt(2027, 1, 1, 5, 0, 0), dt(2026, 12, 31, 17, 0, 0)),
            -12 * 3_600
        );
        // Quarter-hour zone (UTC+12:45 Chatham Islands) across local midnight.
        assert_eq!(
            offset_secs_between(dt(2026, 6, 15, 11, 30, 0), dt(2026, 6, 16, 0, 15, 0)),
            12 * 3_600 + 45 * 60
        );
    }
}
