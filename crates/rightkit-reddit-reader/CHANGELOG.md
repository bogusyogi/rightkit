# Changelog

## 0.1.0 (unreleased)

- First release, moved from PostRight (`crates/engine/src/reddit_reader.rs` and its protocol shapes). The host keeps the on/off gate, the role gate, the store and its migration, and the endpoint settings; the crate takes the platform key and user agent as `ReaderConfig`.
