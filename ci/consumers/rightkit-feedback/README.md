# rightkit-feedback 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-feedback` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Offline public API surface: the endpoint and app-version providers configure once and refuse a second call,
the message and contact limits refuse before any request, a submission id is fresh on every call, the
diagnostics upload headers carry the configured prefix and the feedback id, and `status_display` spells a
status as the `http` crate does. No request is sent.

Proof row: each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
rightkit-feedback must be published before rightkit-dictation-telemetry 0.2.5, which depends on it.
