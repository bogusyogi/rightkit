# Changelog

## 0.3.4

- `verify_ffmpeg_path` also accepts the catalog's approved plain `decode` FFmpeg on macOS, so an app that bundles that build for dictation needs no second FFmpeg. Any other FFmpeg is refused as before.

## 0.3.3

- `EgressProxy` is public.

## 0.3.2

- Fixed on Windows: a connection of the download proxy could stay open after its other end had closed, until the idle limit.

## 0.3.1

- A remote yt-dlp run (download and playlist listing) goes through a loopback proxy that lives for that run: every destination, redirect hops included, is resolved once, held to the public-web address policy and connected by the vetted address.
- Only `http://` and `https://` URLs are handed to yt-dlp.
- A remote yt-dlp run takes `--ignore-config`, so no yt-dlp configuration file applies to it.
- Proxy variables of the environment are removed from the yt-dlp process, so an environment proxy no longer applies to it.

## 0.3.0 (unpublished)

- Fixed, not compiled: the Instagram scrape opens the browser with the profile it is given. The profile was ignored, so a post behind the sign-in asked for the sign-in every time.
- Fixed, not compiled: reading an X post no longer panics on a page with non-ASCII text at the edge of the searched part or after a backslash.
- Fixed, not compiled: an Instagram original that is a PNG no longer deletes itself after its download.
- Fixed, not compiled: `slide_folder::SlideFolder` saves a post's images in a folder beside the earlier one and swaps it in when they are complete. A run that fails or is cancelled, also after the swap, leaves the earlier images; files the user added or changed stay, and so do the images of a folder saved before folders had a record. One run at a time works on a post, also across processes. **Breaking:** it replaces `extraction::SlideDirGuard`, and `carousel::scrape_carousel*_cancelable` write into the existing folder they are given.
- yt-dlp ends with the process that started it, also when that process is killed or quits without cleaning up (macOS and Linux; Windows already did).
- The crate compiles again: the download progress callback passes the host's sentences (two merged changes disagreed).
- **Breaking:** the host supplies the sentences the user reads (`text::FetchText`). `ExtractionError::{unsupported, needs_auth}`, `images_unsupported`, `reject_images_for_media`, `carousel_text_gate`, `carousel_err`, `auth_required_error`, `social_error` and `protocol::validate_media_spec` take it, `BatchContext` holds it in place of `product`, and `publish_staged_media` takes the sentence for a file in use. `ScrapeErr` has a new variant, `Unavailable`; `ListErr` has `NotAProfile` and `Unavailable`, `PlaylistErr` has `NotAPlaylist`.
- `extraction::publish_staged_media` never overwrites a backup an earlier run could not put back.
- `extraction::publish_staged_media` retries putting a replaced file back, and when that fails its error names where the backup is. **Breaking:** `PublishedMedia::rollback` returns a `Result`.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.14. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Requires `rightkit-http` 0.4.0 (a breaking release), so this release is breaking too.

## 0.1.3

- `extraction::publish_replacing` is now a re-export of `rightkit_fs::publish_replacing` (needs `rightkit-fs` 0.4.13), and the private copy in `carousel` is gone: one implementation, in `rightkit-fs`. Same signature and behaviour.
- `protocol::Kind` is now the only copy of the job-kind enum: `rightkit-library` 0.2.0 deleted its duplicate and stores the host's tag string (`Kind::as_str`).
- Shape review 2026-11-11 (`rightkit-library` row), taken on the recommended option, pending the owner's confirmation.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1

- Added `protocol`, `web`, `source_auth`, `x_post`, `tiktok`, `playlist_batch`, `profile_batch`, `carousel` and `extraction` (platform extraction logic from ScrapeRight) behind `PublicWeb`, `BrowserHost` and closures for the host queue. Additive. New dependencies: `rightkit-web-extract`, `rightkit-fs`, `scraper`, `serde_json`, `tracing`.

## 0.1.0 (unreleased)

- First RightKit release, moved from ScrapeRight (scraperight-audio, scraperight-detect, scraperight-protocol ytdlp).
