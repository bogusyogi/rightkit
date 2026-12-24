# Changelog

## 0.1.6
- Additive, moved from a host: `month_day_year`, a UTC day with the caller's month words. Not compiled.
- Additive, moved from a host: `twelve_hour`, the 12-hour time of day with the caller's AM and PM words. Not compiled.

## 0.1.5

- Added `zones::offset_at(zone, unix) -> Result<i32, ZoneError>`: the UTC offset a zone observes at a UTC instant, from the same tables as `to_utc` (UTC, Asia/Kolkata, Europe/London, America/New_York; DST zones for 2026 and 2027 only, else `time_out_of_table`). Additive. Written, not compiled.

## 0.1.4

- Manifest only: dependency requirements and workspace metadata changed since 0.1.3 was published; no source change.

## 0.1.3 (unpublished)

- Added `clock`: an injectable `Clock` trait (`SystemClock` default). `DateTime::now_utc()` / `DateTime::now_utc_with(&dyn Clock)` return the current UTC time with nanoseconds; `unix_millis_now()` / `unix_millis_with(&dyn Clock)` return Unix milliseconds (#992). Replaces the app-side clock reads in MailRight `utc_stamp.rs` and the `now_ms` re-export. Existing API unchanged.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- `zones`: local wall time to UTC for UTC, Asia/Kolkata, Europe/London and America/New_York (DST tables for 2026 and 2027), with fold handling for ambiguous times and `parse_instant` / `format_instant` / `now_secs`. Moved from PostRight (engine calendar_time.rs).
- `stamp`: system-clock UTC stamps (`rfc3339_secs`, `rfc3339_millis`, `rfc3339_precise`, `compact`). Moved from MailRight (utc_stamp.rs).
- Existing API unchanged.

## 0.1.0 (2026-10-17)

- New crate 0.1.0 (Orthic-Labs/rightkit#367, #369). `days_from_civil` / `civil_from_days` (Hinnant), `is_leap_year`, `days_in_month`, `weekday`, `Date::add_days`, `DateTime` with `parse_rfc3339` / `format_rfc3339` / `unix_seconds` / `from_unix`, and `format_http_date` / `parse_http_date` (RFC 7231 IMF-fixdate). std only.
- Not covered: a named-zone tz database (#367 mentions jiff, blocked on the allowlist); callers pass fixed offsets.
- Not compiled or run when written; verification is the CI run.
