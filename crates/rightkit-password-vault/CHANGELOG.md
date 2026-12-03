# Changelog

## 0.1.0

- First release: `Vault` (create, open, unlock, lock, collections, save, list, get, reveal, delete, exact-origin matching, password change), `SecretKey` with its Emergency Kit form, `KdfParams`, `Origin`, `generate_password`, and `policy::authorize` with its request, principal and grant types.
- Feature `engine`: `engine::VaultCommands`, the `vault.*` command set for an app's engine, with the `SecretKeyStore` trait. Feature `os-keystore`: `engine::OsKeyStore` over `rightkit-credentials`.
- File format `rightkit-password-vault/1`. Unreviewed: no independent cryptographic review has been done.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-password-vault`). No unit tests, per the 2026-11-03 rule.
