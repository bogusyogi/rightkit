# Changelog

## 0.1.0 (unpublished)

- `paths::canonical_nearest_existing` is public, for a command line that compares the paths it was given.
- `request::wait_until` and `request::follow_job`; `health::resident_service` and `health::health_summary`. Not compiled.
- `report` (values that may be missing, from a JSON report), `health` (fresh state files), `out` (stdout that ends quietly on a closed pipe) and `stamp` (the build stamp), taken over from the app. Not compiled here.
- New crate: `text`, with terminal-safe escaping and binary byte counts. Not compiled here.
- `capture` (a command run with a bounded view and a kept full output), `devices` (picking a nearby device) and decimal byte counts.
- `args` (typed durations) and `text::age_text`.
- `args` also takes flags and options from an argument list; `paths` resolves command-line paths and keeps a state directory outside scanned roots.
- `args`: `take_first_option`, `take_long_value`, `named_values`; an overflowing duration is `TooLarge`.
- `engine` (a call's failure, its error body and receipts), `request` (filing a request the owner answers, polling it, withdrawing it and printing a finished command) and `text::without_controls`. Not compiled here.
