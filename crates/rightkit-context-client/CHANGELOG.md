# Changelog

## 0.3.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, and types of that crate are in the public API.

## 0.2.1 (unpublished)

- Added on `ClientError`: `certainly_not_sent`, `may_run_in_process(write)` and `write_outcome_unknown`. They state once when a failed request may run in process instead and when a write's outcome is unknown (rightkit#2103). Nothing else changed.
- Added: `ResidentClient::connect_to`, for a program that is not the resident's own (it names the executable, the connect budget and the request deadline), and `ClientError::message`. Written, not compiled.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-context-protocol` 0.1 -> 0.2, `rightkit-daemon` 0.5 -> 0.8. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `membrane-client` (engine).
