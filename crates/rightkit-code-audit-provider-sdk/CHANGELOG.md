# Changelog

## 0.1.3

- Fixed: `normalize_coverage` now records explicit gaps when the reported `denominator_digest` disagrees with the requested digest or when `examined > expected`, and requires exact count equality (`examined == expected`) with no gaps to mark coverage complete.

## 0.1.2

- Fixed: the inference client refuses redirects, so the bearer token is not resent to another host. Not compiled.
- Fixed: a request header with an invalid name or value is an error, not silently dropped. Not compiled.
- Fixed (not compiled): `stream` passed on only the first event of each received piece, so text and `Completed` could be lost.

- `tokio` comes from the shared RightKit entry with the same `full` list and minimum version. No source change.
- Fixed: when a retry is followed by a refused answer, the call reports that last answer, not the first failure. Not compiled. Not compiled.
- Fixed: a response body cut off after the provider answered is not retried, so a call is not billed twice. Not compiled. Not compiled.
- Fixed: normalizing a provider result with no denominator digest is an error, not a placeholder digest. Not compiled. Not compiled.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-provider-sdk` (engine).
