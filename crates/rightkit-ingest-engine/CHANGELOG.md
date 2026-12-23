# Changelog

## 0.1.0 (unpublished)

- First release: the engine process of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`crates/engine`, `crates/ocr`, `crates/speech`, `crates/ort_common`).
- Tests: `tests/engine_protocol.rs` runs the real engine process over its stdio protocol. It starts `examples/engine_host.rs`, which calls `engine_main` under a neutral host identity. Dev-dependency: `tempfile`.
