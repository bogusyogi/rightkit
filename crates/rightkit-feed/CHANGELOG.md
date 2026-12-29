# Changelog

## 0.1.1

- Fixed RFC 822 clock field parsing in `date::parse_rfc822` to require unsigned ASCII digits (rejecting signed values such as `-1:00:00` or `+1:00:00`) while preserving range and leap-second checks.

## 0.1.0 (unpublished)

- New crate (rightkit#1498, PostRight #436): RSS 2.0 / RSS 1.0 / Atom parser with item extraction, RFC 3339 and RFC 822 dates, no entity expansion, DOCTYPE skipped, size, item, field and depth limits. Depends on `rightkit-time`. Not compiled when written; verification is the gate.
