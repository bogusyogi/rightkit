# Changelog

## 0.1.0 (unreleased)

- First release, moved from PostRight (`crates/engine/src/digest.rs` and its protocol shapes). Calendar calls go through `rightkit-content-plan` unchanged. The host supplies the three digest tables through `DigestStore` and the copy through `DigestConfig`. Taken slots come from `CalendarStore::list_entries` with open bounds, so no new calendar method was needed.
