# Changelog

## 0.1.2

- Fixed (not compiled): `stream` passed on only the first event of each received piece, so text and `Completed` could be lost.

- `tokio` comes from the shared RightKit entry with the same `full` list and minimum version. No source change.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-provider-sdk` (engine).
