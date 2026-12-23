#![cfg(feature = "json")]

use super::{days_from_civil, format_rfc3339_secs, parse_rfc3339_ms};

#[test]
fn known_dates_round_trip() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(
        format_rfc3339_secs(1_577_836_800_000),
        "2020-01-01T00:00:00Z"
    );
    assert_eq!(
        parse_rfc3339_ms("2020-01-01T00:00:00Z"),
        Some(1_577_836_800_000)
    );
    // Leap day and end of year.
    assert_eq!(
        format_rfc3339_secs(parse_rfc3339_ms("2024-02-29T23:59:59Z").unwrap()),
        "2024-02-29T23:59:59Z"
    );
    assert_eq!(
        format_rfc3339_secs(parse_rfc3339_ms("1999-12-31T23:59:59Z").unwrap()),
        "1999-12-31T23:59:59Z"
    );
}

#[test]
fn offsets_fractions_and_bad_input() {
    assert_eq!(
        parse_rfc3339_ms("2020-01-01T01:00:00+01:00"),
        parse_rfc3339_ms("2020-01-01T00:00:00Z")
    );
    assert_eq!(
        parse_rfc3339_ms("2020-01-01T00:00:00.5Z"),
        Some(1_577_836_800_500)
    );
    assert_eq!(
        parse_rfc3339_ms("2020-01-01t00:00:00.123456z"),
        Some(1_577_836_800_123)
    );
    assert_eq!(parse_rfc3339_ms("2020-02-30T00:00:00Z"), None);
    assert_eq!(parse_rfc3339_ms("2019-02-29T00:00:00Z"), None);
    assert_eq!(parse_rfc3339_ms("2020-01-01T00:00:00"), None);
    assert_eq!(parse_rfc3339_ms("2020-01-01 00:00:00Z"), None);
    assert_eq!(parse_rfc3339_ms("2020-01-0\u{e9}T00:00:00Z"), None);
    assert_eq!(parse_rfc3339_ms("1969-12-31T23:59:59Z"), None);
    assert_eq!(parse_rfc3339_ms("not a time"), None);
}
