# Changelog

## 0.1.0 (unpublished)

- First release: the Tauri shell of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`src-tauri`).
- Tests: `tests/engine_recovery.rs` runs the supervisor over the real engine process, which it starts from `examples/recovery_engine_host.rs` (`engine_main` under a neutral host identity). Dev-dependencies: `rightkit-ingest-engine`, `rightkit-speech-client`, `tempfile`.
