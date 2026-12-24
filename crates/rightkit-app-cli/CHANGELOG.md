# Changelog

## 0.1.0 (unpublished)
- **Breaking**, not compiled: `PeerCommand::transient` is gone; `peer_job::TRANSIENT` names the refusals that are waited out.
- Additive, moved from a host, not compiled: `devices::{listed_device, DeviceWords}`.
- Additive, moved from an app, not compiled: `health::{Cause, CauseStanding, cause_standing}`, a health record whose details stand in for its reasons.
- Additive, moved from an app, not compiled: `account_cmd::{AccountCommand, BadAccount}`, `args::help_asked`, `health::{Standing, standing}` and `engine::Failure::coded_line`.

- Additive, moved from an app, not compiled: `args::bad_argument`, the sentences for a refused argument.
- Moved from an app, written, not compiled:
  - `args`: `sole`, `none_left`, `whole_number`, `take_paging`, `parse_options`, `named_options`, `split_literal`, `take_machine_flag` and `CliFailure`. `take_long_value` now refuses with `BadArgument`, which names the option.
  - `engine`: `print_answer`, `print_said`, `print_receipt`, `refused`, `failed`, `dry_run`, `act`, `Failure::engine_body` and `StepFailure::report`; `out::error_body`; `devices::active_device`.
  - `request::{OwnerCommand, owner_command, report_step, approval}`, `owner_run` (run and sign command lines, the codesign list) and `peer_job` (remote job client).
  - `contract`, `stamp::version_value`, `health::add_health` and `text::elapsed_since`.
- Additive. `stamp::{commit, hex_field, short_commit, versioned_build}`, from the app; written, not compiled.
- `paths::canonical_nearest_existing` is public, for a command line that compares the paths it was given.
- `request::wait_until` and `request::follow_job`; `health::resident_service` and `health::health_summary`. Not compiled.
- `report` (values that may be missing, from a JSON report), `health` (fresh state files), `out` (stdout that ends quietly on a closed pipe) and `stamp` (the build stamp), taken over from the app. Not compiled here.
- New crate: `text`, with terminal-safe escaping and binary byte counts. Not compiled here.
- `capture` (a command run with a bounded view and a kept full output), `devices` (picking a nearby device) and decimal byte counts.
- `args` (typed durations) and `text::age_text`.
- `args` also takes flags and options from an argument list; `paths` resolves command-line paths and keeps a state directory outside scanned roots.
- `args`: `take_first_option`, `take_long_value`, `named_values`; an overflowing duration is `TooLarge`.
- `engine` (a call's failure, its error body and receipts), `request` (filing a request the owner answers, polling it, withdrawing it and printing a finished command) and `text::without_controls`. Not compiled here.
