#[allow(unused_imports)]
use super::*;

/// Parse an ISO 8601 datetime string to a Unix timestamp.
/// Handles: `2026-06-02T14:30:00Z`, `2026-06-02T14:30:00+05:30`, `2026-06-02T14:30:00` (UTC).
pub(crate) fn parse_iso8601(s: &str) -> Option<i64> {
    // Tool rule: no zone means UTC. The strict RFC 3339 parse (ranges, fraction, offset) is the owner's.
    let tail = s.get(19..)?;
    let zoned = tail.contains(['Z', 'z', '+', '-']);
    let input = if zoned {
        s.to_string()
    } else {
        format!("{s}Z")
    };
    rightkit_time::DateTime::parse_rfc3339(&input).map(|dt| dt.unix_seconds())
}

#[cfg(test)]
pub(crate) mod parsing_tests {
    use super::*;

    #[test]
    fn parse_iso8601_utc() {
        // 2026-06-02T00:00:00Z = 20606 * 86400 = 1780358400
        assert_eq!(parse_iso8601("2026-06-02T00:00:00Z"), Some(1780358400));
    }

    #[test]
    fn parse_iso8601_with_offset() {
        // 2026-06-02T05:30:00+05:30 is the same UTC moment as 2026-06-02T00:00:00Z
        let base = parse_iso8601("2026-06-02T05:30:00+05:30").unwrap();
        assert_eq!(base, 1780358400);
    }

    #[test]
    fn parse_iso8601_without_zone_is_utc_and_rejects_bad_ranges() {
        assert_eq!(parse_iso8601("2026-06-02T00:00:00"), Some(1780358400));
        assert_eq!(parse_iso8601("2026-06-02T00:00:00.5Z"), Some(1780358400));
        assert_eq!(parse_iso8601("2026-13-02T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-06-02T25:00:00"), None);
        assert_eq!(parse_iso8601("not a date at all"), None);
    }
}
