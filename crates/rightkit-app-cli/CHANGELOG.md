# Changelog

## 0.1.0 (unpublished)

- New crate: `text`, with terminal-safe escaping and binary byte counts. Not compiled here.
- `capture` (a command run with a bounded view and a kept full output), `devices` (picking a nearby device) and decimal byte counts.
- `args` (typed durations) and `text::age_text`.
- `args` also takes flags and options from an argument list; `paths` resolves command-line paths and keeps a state directory outside scanned roots.
- `args`: `take_first_option`, `take_long_value`, `named_values`; an overflowing duration is `TooLarge`.
