# Changelog

## Unreleased

- Tests: added record-store C ABI contract coverage for incremental encrypted chooser index lookups, exact-origin selected password fills, missing-vault refusal without file creation, and hot rollback journal fail-closed status (`Status::RecoveryRequired = 13`) with owner-only recovery.

## 0.2.0

- **Breaking:** `ABI_VERSION` bumped from 3 to 5 for the typed selected-fill and indexed chooser C ABI (`RkvpChooserRequest`, `rkvp_password_fill_at`, `rkvp_password_candidates_at`) and optional `feature = "record-store"`.
- Requires `rightkit-vault-provider` 0.1.2.

## 0.1.0

- First release (#2521): the C ABI over `rightkit-vault-provider`, ABI version 3, with `rkvp_` symbols and a hand-written header.
- `export_layout_abi!`: the host's vault file and field names, stated once; the crate names no product.
