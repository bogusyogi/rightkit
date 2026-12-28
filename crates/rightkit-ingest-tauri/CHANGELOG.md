# Changelog

## 0.2.0

- Breaking: needs `rightkit-tauri-shell` 0.10 and tauri 2.13. No other change. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.1.0 (unpublished)

- Fixed: an engine Init that cannot be encoded is logged as an error saying the engine will not start. Not compiled.
- **Breaking:** `Queue::snapshot` returns `Result<Vec<JobInfo>, String>`; `get_jobs` and `subscribe` return the error instead of an empty job list. Not compiled.
- Fixed: `whisper_runtime_status` returns an error when the engine probe fails, instead of a status with no backend and no model. Not compiled.
- Fixed: on Linux the sign-in and cookie-import browsers are found on PATH; before, none was ever found. Not compiled.
- Fixed: when the sync thread cannot start, sync reports Unavailable and cannot be switched on. Not compiled.
- Fixed: the yt-dlp cookie import gives up after 60 s and reports a failed import. Not compiled.
- Fixed: cookies of look-alike hosts such as notinstagram.com are no longer sent to Instagram. Not compiled.
- Fixed: a failed engine resync is retried at most every 500 ms, not on every poll. Not compiled.
- Fixed: history and transcript errors keep their [code] prefix, so a stopped engine is not read as a bad id. Not compiled.
- Security (not compiled): a Pro token is sent only to the update service's own domain over https; a missing helper program is never looked for in the temporary folder; a prepared file outside the playback cache is not shown to the page.
- Security (not compiled): `/v1/%2e%2e/...` left the `/v1/` scope of the brand API command; the path is now read with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4).
- The package's own test programs load on Windows: a build script asks for Common Controls 6. A host app is not touched. Not compiled.
- Fix: require `rightkit-license` 0.3.7; this crate calls what 0.3.6 does not have, so a kept lock could not compile.
- `contract::work_paths`: the saved-transcript folder and the job queue files of a data root, moved from a host tester entry point. Not compiled or run.
- Fix: the licence folder was made with the system's default permissions. It is now owner-only, also when it already exists. A folder that cannot be made owner-only (a link, an access list) is still used and a warning is logged. Not compiled.
- Fix: the update check and download accepted plain HTTP and followed redirects. They now use the shell updater's client policy (feature `update`), so a feed or artifact address that is not HTTPS or that redirects fails. There is still no release status, and the check and download have no time limit. Not compiled.
- Fixed, not compiled: the default output folder (`<data root>/transcripts`) is no longer refused as private. On a new installation every settings save failed and the web view got no access to the slides and media in it. The data root and its other folders stay refused, also through a link.
- Fixed, not compiled: `cloud_sync_status` reports `supported` only when the signed CloudKit helper is in the app; it was true on every Mac.

- A playlist listing is no longer cut off after 120 s, which reported a timeout, killed the engine and left the listed jobs queued. The request decides how long `EngineSupervisor::call` waits; `call_long` is gone.
- First release: the Tauri shell of a desktop ingestion app over a host-supplied identity, moved from ScrapeRight (`src-tauri`).
- Tests: `tests/engine_recovery.rs` runs the supervisor over the real engine process, which is the test program itself (`engine_main` under a neutral host identity). Dev-dependencies: `rightkit-ingest-engine`, `rightkit-speech-client`, `tempfile`.
- The Apple-device Pro bridge is `rightkit-tauri-shell`'s (feature `pro-bridge`); the moved copy `pro_bridge` is gone. Same state file, commands and helper checks; the commands now answer the `main` window only.
- Closing a profile's browsers on Windows waits its full half second before the profile is reopened. Not compiled.
