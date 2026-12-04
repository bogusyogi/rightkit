# Changelog

## 0.2.0

- Feature `broker`: `broker::Broker` hosts `engine::VaultCommands` as a local Right Suite service over rightkit-daemon (RightPass W1-04). Owner-only socket or pipe; every call checks that the caller is signed by `BrokerConfig::signer`; the window app may call every `vault.*` method, the CLI app only `CLI_METHODS` (status, lock, list, matches, generate: no reveal, unlock, save or delete); the keys drop after `idle_lock` without a call (5 minutes by default), on `Broker::lock_now` (session lock, suspend, user switch) and when the broker drops.
- Proven by the registry consumer recipe: the broker starts, refuses an unsigned caller and a method off the CLI list, and locks on the host's signal.

## 0.1.0

- First release: `Vault` (create, open, unlock, lock, collections, save, list, get, reveal, delete, exact-origin matching, password change), `SecretKey` with its Emergency Kit form, `KdfParams`, `Origin`, `generate_password`, and `policy::authorize` with its request, principal and grant types.
- Feature `engine`: `engine::VaultCommands`, the `vault.*` command set for an app's engine, with the `SecretKeyStore` trait. Feature `os-keystore`: `engine::OsKeyStore` over `rightkit-credentials`.
- File format `rightkit-password-vault/1`. Unreviewed: no independent cryptographic review has been done.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-password-vault`). No unit tests, per the 2026-11-03 rule.
