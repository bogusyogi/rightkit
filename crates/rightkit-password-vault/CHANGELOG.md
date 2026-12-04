# Changelog

## 0.2.0

- Feature `broker`: `broker::Broker` hosts `engine::VaultCommands` as a local Right Suite service over rightkit-daemon (RightPass W1-04). Owner-only socket or pipe; every call checks that the caller is signed by `BrokerConfig::signer`; the window app may call every `vault.*` method, the CLI app only `CLI_METHODS` (status, lock, list, matches, generate: no reveal, unlock, save or delete); the keys drop after `idle_lock` without a call (5 minutes by default), on `Broker::lock_now` (session lock, suspend, user switch) and when the broker drops.
- Proven by the registry consumer recipe: the broker starts, refuses an unsigned caller and a method off the CLI list, and locks on the host's signal.
- Feature `client`: `client::VaultClient`, the CLI's side of the broker. It connects with `Client::connect_expecting`, so the program serving the vault must be the expected engine executable before any byte is sent; the suite root ignores the environment unless `ClientOptions::honour_env_overrides` is set; every connect and call is bounded (10 s by default); only the CLI methods are reachable. Answers are `client::Outcome`, the CLI output contract (`version`, `request_id`, `status`, `error_code?`, `result?`, `receipt_id?`, `expires_at?`) with exit codes ok 0, approval_required 10, denied 11, unavailable 12, expired 13, invalid_request 14, transport failure 15. An error carries a fixed code, never the host's message.
- Proven by the registry consumer recipe: a client whose expectation names another program is refused with transport failure (exit 15), and the exit code table.
- `Broker::command_set`: the broker's vault as a command set for the window's own channel to the engine, so the window and the service share one vault and window calls keep the idle lock's clock.
- Credential matcher (RightPass W2-01): `WebOrigin`, `WebBinding` (exact scheme, host and port plus explicit owner-declared aliases; no wildcards, no registrable-domain match), punycode normalisation with mixed-script and look-alike refusal, `http` and loopback only under `MatchPolicy::allow_loopback`, IP literals refused. `AppId` and `decide_app` (macOS bundle id plus team id, Windows package family name or signed publisher plus exe name, Android package plus signing certificate SHA-256). `validate_rp_id` with a host-supplied `PublicSuffixList`. A phishing corpus (`WEB_CORPUS`, `RP_CORPUS`, `APP_CORPUS`) and `corpus_check()`, run by the registry consumer. `Vault::matches_for` still uses `Origin`.

## 0.1.0

- First release: `Vault` (create, open, unlock, lock, collections, save, list, get, reveal, delete, exact-origin matching, password change), `SecretKey` with its Emergency Kit form, `KdfParams`, `Origin`, `generate_password`, and `policy::authorize` with its request, principal and grant types.
- Feature `engine`: `engine::VaultCommands`, the `vault.*` command set for an app's engine, with the `SecretKeyStore` trait. Feature `os-keystore`: `engine::OsKeyStore` over `rightkit-credentials`.
- File format `rightkit-password-vault/1`. Unreviewed: no independent cryptographic review has been done.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-password-vault`). No unit tests, per the 2026-11-03 rule.
