# Changelog

## 0.1.0 (unpublished)

- First release: the Tauri shell of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`src-tauri`).
- Tests: `tests/engine_recovery.rs` runs the supervisor over the real engine process, which is the test program itself (`engine_main` under a neutral host identity). Dev-dependencies: `rightkit-ingest-engine`, `rightkit-speech-client`, `tempfile`.
- The Apple-device Pro bridge is `rightkit-tauri-shell`'s (feature `pro-bridge`); the moved copy `pro_bridge` is gone. Same state file, commands and helper checks; the commands now answer the `main` window only.
