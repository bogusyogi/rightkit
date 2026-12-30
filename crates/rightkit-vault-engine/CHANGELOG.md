# Changelog

## 0.5.3

- Requires `rightkit-vault-agent` 0.3.0 (hello needs a capability token), `rightkit-vault-workload` 0.2.0 and `rightkit-vault-native-host` 0.2.1.

## 0.5.2

- Fixed: `ImportHost` exports (`vault.export.sealed`, `vault.export.open`) now publish with private `ReplaceMode::NoReplace` when `overwrite` is false and map `FsError::AlreadyExists` to `exists`, preventing races from replacing a concurrently created destination file.
- Fixed: `vault.import.preview` uses `rightkit-vault-import` 0.2.3 `commit::plan_detailed` so preview counts match commit and include per-item placement validation failures.

## 0.5.1

- Requires `rightkit-vault-sync` 0.2.0. The native sync driver signs a device in again at once when the server asks for the device's own token, instead of up to a minute later.

## 0.5.0

- **Breaking:** `assembly` now enables the native SQLite record store (`record-store`) by default for all fresh vaults and restores, and `assembly::run_dev_record_store` is removed; existing portable vaults continue to open without on-device migration.
- Requires `rightkit-password-vault` 0.3.7 and `rightkit-vault-sync` 0.1.10.

## 0.4.0

- **Breaking:** `assembly::run` now sets `BrokerConfig::stdio_owner` on the local broker socket, and `contract::declaration` drops the disclosing CLI tools (`list`, `match`, `read`, `totp`, `run`, `inject`) along with the `has_secret_key`, `device_unlock`, and `account` fields from the `status` output schema.
- Additive: opt-in `feature = "record-store"` and `assembly::run_dev_record_store` for synthetic record-store qualification.
- Requires `rightkit-password-vault` 0.3.6 and `rightkit-vault-sync` 0.1.9.

## 0.3.0

- **Breaking:** requires `rightkit-vault-native-host` 0.2.0; `EngineConfig::browsers` exposes `BrowserCommands`, whose `BrowserCommands::new` and `BrowserCommands::for_copy` now require the app's native-messaging `host_name` argument.

## 0.2.2

- Additive: `assembly::VaultFiles::STANDARD`. Moved from RightPass. Not compiled.
- New `contract` (feature `assembly`): `contract::declaration` is the whole command-line contract for agents (exit codes, tool effects, arguments and output shapes) over the names, version, conventions and tool summaries the app gives. Moved from an app.
- `assembly` also enables `rightkit-password-vault/client`; requires `rightkit-agent-tools` 0.4.11.

## 0.2.1

- New `host`: starts the vault host, refuses to start without a running idle lock, and shuts down in order (lock the keys, close SSH, stop the sibling services, then the exit code).
- `sibling_file` follows `rightkit_daemon::executable_name`.
- New feature `assembly`: `assembly::run` is the whole engine process (stdio sidecar and one-shot command line) over names, file layout, signers and words the app gives, and `assembly::window_methods` is the window's method list. Moved from an app.

## 0.2.0

- New `agent_ssh`: the SSH side of the agent module, with a hook that wakes the endpoints when pairing changes.
- New `session`: locks the vault on sleep, screen lock and user switch, and ends the process if a lock fails.
- Requires `rightkit-password-vault` 0.3.3 (`broker`), `rightkit-vault-import` 0.2.1 and `rightkit-vault-agent` 0.2.1; new dependency `rightkit-power`.
- Fixed by `rightkit-vault-import` 0.2.1: `vault.import.commit` with 10,000 items outlasted a 30-second answer limit.

## 0.1.0

- First release. What RightPass kept in its own engine and any vault app needs: `ImportHost` (`vault.import.*`, `vault.export.*`), `HealthHost` (`vault.health.*`), `PasskeyHost` (`vault.passkey.*` for one signed sibling program), `BrowserGuard` (is an agent at work?) and `ssh::SshHost` (one SSH agent endpoint for each paired agent).
- `WindowModule` with `hook` and `commands`: adds a module's methods to the window's command set and to nothing else.
- `SiblingService`: a local service for one program, checked on every call by its signature and by being the file beside the engine.
- No product name: services, programs, signers, the exporter's name and folder prefixes come from the app.
