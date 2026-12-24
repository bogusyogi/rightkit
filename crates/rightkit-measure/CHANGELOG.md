# Changelog

## 0.1.0 (unpublished)
- Additive, moved from a host: `steps::StepTimers::switch_on_if_marked` and `own_usage::{Budget, report}`. Not compiled.
- Additive, moved from an app, not compiled: `note_command`, which records only a known command and only into an existing state folder.
- Additive, moved from a host, not compiled: `areas::{of_method, of_thread, of_gauge}` and `report::INDEX_BUDGET`.
- `steps::StepTimers`: per-step time and call counts of a repeating loop, reported once per interval. Moved from a host. Not compiled.

- Additive, moved from a host, written, not compiled: `recorder` (live samples, minute windows, roll-up and the per-minute series record).
- `build` reads the stamp through `rightkit-app-cli` (new dependency) and names a commit only when it is 40 lowercase hex characters. Not compiled.
- `knobs`: the setting and constant row types, the published values and the rows of one subsystem; `note_run` records one
  command run. Moved from a host. Not compiled.
- `cli`: the `measure` command (table, show, live, knobs, compare, run, self, export), taken over from the app. Not compiled here.
- `runs`: span and time words, the run list, knob values at a time, and the change between two tables. Not compiled here.
- New crate. Minute, quarter-hour and hour stores, window merging and rolling, latency percentiles, footprint slopes, and table, show, self-cost and soak reports over subsystems the host names.
