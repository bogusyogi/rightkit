# Changelog

## 0.1.3

- Fixed: `migrate_reader` now reads line-by-line as bytes via `BufRead::read_until`, returning `DecisionError::Io` on underlying read errors instead of looping forever on persistent I/O failures while preserving per-line diagnostics for invalid UTF-8 lines.

## 0.1.2

- Dependency: `rusqlite` 0.41 -> 0.43, with fixes for use-after-free bugs. A consumer that names `rusqlite` types directly moves to 0.43 with this release.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-decisions` (engine).
