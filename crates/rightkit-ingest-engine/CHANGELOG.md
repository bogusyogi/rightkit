# Changelog

## 0.1.3

- A JSON request can carry one platform's sign-in: `auth`, an `AuthStateSnapshot`, on standard input (`--request -`). One-shot runs always dropped it, so X, TikTok and private posts failed. The paths must be absolute and exist; a sign-in inside a command-line payload is refused.
- A host with an empty `licence.entitlements_arg` has no paid features: a headless run asks no desktop app and everything is open.

## 0.1.2

- Fixed: a picture or slide with a transparent background and dark text was reported as having no text.

## 0.1.1

- Fixed: with pdfium-render 0.9.8 no PDF opened, because the engine asked PDFium for functions that the library of an app (chromium/8021) does not have. It asks for the interface of chromium/7881 now; every PDFium from there on works.

## 0.1.0 (unpublished)
- Fixed, not compiled: an Instagram post behind the sign-in is tried again with the signed-in browser profile, when the user has one and signed-in sources are allowed. The first try stays without it, so a post that opens without a sign-in never opens the profile. A sign-in that exported only a cookies file (in the app on macOS) does not reach this browser yet.
- Fixed, not compiled: the text of an X post is saved as written. The web page filters removed a line that said "share" or "terms", or was shorter than 15 characters.
- Fixed, not compiled: saving the images of an X, TikTok or Instagram post again no longer loses the images saved earlier when the run fails or is cancelled. They were deleted before the first download (X, TikTok) or after a failed reading (Instagram). Files the user added to the folder stay.
- Fixed, not compiled: a download uses `rightkit-media-fetch`'s `publish_staged_media`. The engine's own older copy could overwrite the backup of a file that an earlier run could not put back.

- The yt-dlp version check of Doctor and the licence question to the app end with the engine, also when it is killed (macOS and Linux).
- First release: the engine process of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`crates/engine`, `crates/ocr`, `crates/speech`, `crates/ort_common`).
- Tests: `tests/engine_protocol.rs` runs the real engine process over its stdio protocol. The program starts itself as the engine: `engine_main` under a neutral host identity. Dev-dependency: `tempfile`.
