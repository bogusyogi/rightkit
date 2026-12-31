# Changelog

## 0.6.4

- `rkvp_phone_sync`: `enc_seed_b64` may be absent once an answer said `enc_seed_kept: true`. `wipe_sent` then takes `root_key_b64`. ABI 10 is unchanged.
- Requires `rightkit-vault-provider` 0.2.7.

## 0.6.3

- `rkvp_phone_prepare` signs in and downloads for the next `rkvp_phone_sync`. Both take `autofill: true` from the AutoFill extension. ABI 10 is unchanged.
- `rkvp_phone_prepare(NULL)` drops what it holds. `rkvp_phone_live_begin` and `rkvp_phone_live_wait` wait until another device changes something.
- `rkvp_phone_prepare` and `rkvp_phone_live_begin` take `{state_path, account, origin, sign_seed_b64}` and refuse the device's other seed.

## 0.6.2

- `rkvp_phone_account` takes `op: "check_recovery_code"` and `op: "strength"`. `recover` refuses a code of the wrong form before it spends the Cloudflare proof.
- `rkvp_phone_sync` answers `waiting_to_upload` and, when the connection or the sign-in stopped the pass, `blocked_by`.
- Requires `rightkit-vault-provider` 0.2.5 and `rightkit-vault-sync` 0.3.9. ABI 10 is unchanged.

## 0.6.1

- Requires `rightkit-vault-provider` 0.2.4. ABI 10 is unchanged.

## 0.6.0

- **Breaking:** ABI 10. Adds `rkvp_login_update_candidate` and `rkvp_update_login` (both defined by `export_layout_abi!`) and `RKVP_ITEM_CHANGED`. No earlier call changed.
- `rkvp_phone_account` takes `op: "wipe_sent"`.
- Requires `rightkit-vault-provider` 0.2.3.

## 0.5.0

- **Breaking:** ABI 9. `rkvp_vault_items` (defined by `export_layout_abi!`) reads and changes every item of the vault.
- Requires `rightkit-vault-provider` 0.2.0.

## 0.4.0

- **Breaking:** ABI 8. A phone signs in at the site: `site_begin` and `site_finish` answer `signed_in`, which `sign_in` and `rkvp_join_begin` take in place of an email and a password. `sign_up` and `recover_bind_email` are gone: accounts are made and mended at the site.
- Requires `rightkit-vault-provider` 0.1.5.

## 0.3.2

- `cf_begin` and `cf_finish`; pairing calls the shared `rightkit-vault-provider::pairing` behind the same symbols, and a refused step carries `open_screen`.
- Added phone sign-in, Contracts 1.2 recovery (returning rotated `new_recovery_code`), sync pass, and wipe C ABI entry points (`phone_ffi` / `phone_flow`).
- Requires `rightkit-vault-provider` 0.1.4 and `rightkit-vault-sync` 0.3.0.

## 0.3.1

- Requires `rightkit-vault-sync` 0.2.0. The native sync driver signs a device in again at once when the server asks for the device's own token, instead of up to a minute later.

## 0.3.0

- **Breaking:** `ABI_VERSION` bumped from 5 to 6 for the sans-IO pairing, recovery, and sync C ABI over `rightkit-vault-sync` (`rkvp_pair_join_*`, `rkvp_recovery_*`, `rkvp_sync_*` opaque session entry points with Rust-verified SAS, sealed `EnrollTranscript` bundles, signed `RosterEntry` chains, `v2_log` ops, apply-before-checkpoint gating, and signed-roster revocation proof).
- Requires `rightkit-vault-provider` 0.1.3 and `rightkit-vault-sync` 0.1.10.

## 0.2.1

- Tests: added record-store C ABI contract coverage for incremental encrypted chooser index lookups, exact-origin selected password fills, missing-vault refusal without file creation, and hot rollback journal fail-closed status (`Status::RecoveryRequired = 13`) with owner-only recovery.
- Additive: the C header names status 13, `RKVP_RECOVERY_REQUIRED`. The ABI version stays 5.
- Requires `rightkit-vault-provider` 0.1.3.

## 0.2.0

- **Breaking:** `ABI_VERSION` bumped from 3 to 5 for the typed selected-fill and indexed chooser C ABI (`RkvpChooserRequest`, `rkvp_password_fill_at`, `rkvp_password_candidates_at`) and optional `feature = "record-store"`.
- Requires `rightkit-vault-provider` 0.1.2.

## 0.1.0

- First release (#2521): the C ABI over `rightkit-vault-provider`, ABI version 3, with `rkvp_` symbols and a hand-written header.
- `export_layout_abi!`: the host's vault file and field names, stated once; the crate names no product.
