# Changelog

## 0.1.2

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- Added, not compiled: `ReceiptStore::try_append` reports a receipt that could not be read back or written; `append` panics in every such case, where it could drop a failed write.

## 0.1.1

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-arcane` (engine).
