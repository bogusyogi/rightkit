# Changelog

## 0.1.0 (unpublished)

- The yt-dlp version check of Doctor and the licence question to the app end with the engine, also when it is killed (macOS and Linux).
- First release: the engine process of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`crates/engine`, `crates/ocr`, `crates/speech`, `crates/ort_common`).
- Tests: `tests/engine_protocol.rs` runs the real engine process over its stdio protocol. The program starts itself as the engine: `engine_main` under a neutral host identity. Dev-dependency: `tempfile`.
