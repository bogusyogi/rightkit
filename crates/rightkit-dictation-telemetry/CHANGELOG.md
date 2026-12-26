# Changelog

## 0.3.0 (unpublished)

- `diagnostics::DEFAULT_OMIT`, the projected settings a bundle leaves out by default. Moved from a host app. Additive. Not compiled.
- `diagnostics::{BundleSpec, engine_sources, settings_projection_without}`: the redacted log bundle as JSON, read or exported and shown. Moved from a host app. Additive. Written, not compiled.
- **Breaking:** requires `rightkit-dictation-core` 0.4; its `EngineTimeline` is in the public API.
- `diagnostics::Diagnostics` adds the dictation runtime's and its framework's thread names and crates to the report allow list, so an application lists only its own. Moved from a host app. (bogusyogi/heardright#349)
- `diagnostics::settings_projection`: the non-secret dictation settings a report carries. Moved from HeardRight. Additive. (bogusyogi/heardright#349)
- Content already written to the diagnostics log is stripped once.

## 0.2.6

- New module `diagnostics` (moved from HeardRight, heardright#349): `Diagnostics` collects, exports, reveals, sends and reads the dictation logs and crash reports as one redacted archive; `TelemetrySink` writes the renderer's records through the telemetry writer. The app gives its name, settings, allow list and wording in `DiagnosticsSpec`. Additive.

## 0.2.5

- `feedback` and `http_client` are re-exports of the new `rightkit-feedback` crate (rightkit#2316); the public API is unchanged. The manifest requires `rightkit-feedback` 0.1.0 and no longer requires `rightkit-http`. `rightkit-feedback` 0.1.0 publishes first.

## 0.2.4

- Add `feedback::submit_feedback_with_diagnostics`: sends the note first, then the diagnostics archive the host builds, under one submission id. A diagnostics failure goes to the host's callback and the report id is still returned.
- Additive only: no existing item changes.

## 0.2.3 (unpublished)

- Added `feedback::upload_diagnostics_archive` for user-triggered diagnostics uploads: bounded archive read, best-effort deletion after reading, existing metadata headers, 202 status requirement & report ID response. Hosts supply upload URL, byte limit & app version. Requires `rightkit-crash` 0.4.2.

## 0.2.2 (unpublished)

- `http_client::build` uses `ClientConfig::single_deadline` and `Client::try_new_or_direct` (rightkit-http 0.4.0) instead of setting the five timeout fields and direct-connection retry by hand. Same behavior; no API change.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-crash` 0.3 -> 0.4, `rightkit-dictation-core` 0.2 -> 0.3, `rightkit-logs` 0.3 -> 0.4. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Removed `crash_retention_for_test` and the `test_binary_data_root` re-export (Adrian, 2026-11-03: "My decision was no unit tests. Only e2e."; "dev mode, is mine ... real data. snapshot and restore.").
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `heardright-telemetry` (tauri-app-next).
