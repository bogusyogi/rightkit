# rightkit-feedback

Shared feedback transport for RightKit apps: endpoint configuration, message and optional contact validation, a per-submission id, the diagnostics archive, and the 202 report id, with diagnostic-upload failures reported separately.

The host configures the endpoint once (`feedback::configure_feedback_endpoint`) and, when its app version is known at runtime, installs the app-version provider (`feedback::configure_feedback_app_version`). The explicit Send click is the consent: nothing is queued and nothing is stored.

`rightkit-dictation-telemetry` re-exports both `feedback` and `http_client` from this crate.
