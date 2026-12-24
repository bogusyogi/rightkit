# Changelog

## 0.1.0 (unpublished)
- Fixed, not compiled: the text of an X post is saved as written. The web page filters removed a line that said "share" or "terms", or was shorter than 15 characters.
- Fixed, not compiled: saving the images of an X, TikTok or Instagram post again no longer loses the images saved earlier when the run fails or is cancelled. They were deleted before the first download (X, TikTok) or after a failed reading (Instagram). Files the user added to the folder stay.
- Fixed, not compiled: a download uses `rightkit-media-fetch`'s `publish_staged_media`. The engine's own older copy could overwrite the backup of a file that an earlier run could not put back.

- The yt-dlp version check of Doctor and the licence question to the app end with the engine, also when it is killed (macOS and Linux).
- First release: the engine process of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`crates/engine`, `crates/ocr`, `crates/speech`, `crates/ort_common`).
- Tests: `tests/engine_protocol.rs` runs the real engine process over its stdio protocol. The program starts itself as the engine: `engine_main` under a neutral host identity. Dev-dependency: `tempfile`.
