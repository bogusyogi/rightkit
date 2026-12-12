# Changelog

## 0.1.0 (unreleased)

- New crate: the generic feedback transport moved out of `rightkit-dictation-telemetry` (rightkit#2316). Endpoint configuration, message and optional contact validation, a per-submission id, the diagnostics archive upload, the 202 report id, and diagnostic-upload failures reported separately.
- `http_client` moved with it: the shared HTTP plumbing the transport uses.
- `rightkit-dictation-telemetry` re-exports both modules, so its public API is unchanged.
