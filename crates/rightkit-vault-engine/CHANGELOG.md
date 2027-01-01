# Changelog

## 0.8.6 (unreleased)

- Needs `rightkit-passkeys` 0.3.0.

## 0.8.5

- A plain update names the login it showed: `popup.offer` answers `{kind: "update", title, offer, id}` and `popup.keep {offer, id}` changes that login only, unchanged since. An extension that sends no `id` is refused with `conflict` where the decision would now change another login, or another revision, than the one offered.

## 0.8.4

- A sign-in no longer picks the login to update by itself unless exactly one login of the origin has the captured user name. With no user name (even for a site with one login), or several logins with it, `popup.offer` answers `{kind: "new", title: "", offer, candidates: [{id, title, username}]}` (at most 10, no password). `popup.keep {origin, username, password, offer, id}` changes the picked login, only if it was among the offered, for that origin, unchanged since (`not_offered`, `conflict`). Without `id` a new login is saved, which is what an older extension does.
- `popup.keep {new: true}` only ever creates a login. An offer belongs to the browser that asked for it, at most 4 for one origin and 32 in all, and a lock of the vault or the pop-up drops it.

## 0.8.3

- "Never for this site" can be undone: the window's `vault.browser.never_list` answers `{origins}` and `vault.browser.never_remove {origin}` removes one. Both need an unlocked vault; the extension, agents and the command line cannot call them.

## 0.8.2

- The window's methods include `vault.sync.set_aside` (`rightkit-vault-sync` 0.3.7): the vault of a removed device or a restored backup is moved aside, so it can sign in again. The AutoFill copy and its key go before the answer.

## 0.8.1

- A forgotten master password is reset at the site and then taken into the vault already here: `vault.account.browser_begin {forgot: true}` (the window must be locked, the account must be this vault's), then `browser_finish` and `browser_open` as before. Nothing is replaced and no device is enrolled; an open extension stays open. The password goes only to the sync server the vault already has (`other_server`), and a lock, cancel, new sign-in or shutdown during `browser_open` refuses it (`locked_meanwhile`). `vault.account.reset_page {}` gives the page.

## 0.8.0

- `popup.unlock_in_app` asks the window for the master password; the pairing check takes the browser family and extension id from the native host.
- **Breaking:** the pop-up has its own lock: `popup.unlock` answers a `session` that later requests carry. New `popup.keep_unlocked` and `popup.keep_unlocked.set`.
- A locked or sleeping computer spares a surface kept unlocked; sign-out and a user switch spare none.
- The AutoFill root key is written only while device unlock is on, behind a fingerprint or, on a Mac without one, the login password.

## 0.7.0

- Breaking: the browser comes before the master password. `vault.account.browser_finish` takes nothing and waits for the sign-in at the site; `vault.account.browser_open {password}` then opens the vault, as often as it takes, until the sign-in ends (`signed_out`). An account without a vault is refused before a master password is asked for.
- `vault.account.browser_begin {new: true}` opens the site at a new account, and the wait is long enough to make a vault there.
- `vault.account.browser_cancel {}`: the person left the sign-in; nothing waits and nothing is kept.
- This computer is put on the account's device list before the vault is written here: a lost connection leaves nothing behind, and the next try works.

## 0.6.1

- `vault.account.browser_begin` and `vault.account.browser_finish`: a person whose account is the site's signs in through their browser.

## 0.6.0

- Follows the passkey backup state while the AutoFill copy is served.
- `vault.alias.providers` and `.create` work (`rightkit-email-alias`); `vault.passkey.all` includes `user_handle`; health answers include `checkup`.
- **Breaking:** `assembly::VaultConfig::passkey_sync`: on Windows the provider program is run with `--sync` after an unlock or a passkey change.
- Added `vault.account.sign_in`: an existing vault on a new computer with the account and the master password (L2's `vault.sync.sign_in`).
- Added `vault.account.create`: signs up with the account service and makes the vault for that account, refusing an account password equal to the master password.
- A page click token is for one page load (document id and frame) as well as site and item. Added `popup.create`, `popup.recent` and `popup.copy`, which the app copies and clears itself. **Breaking:** `assembly::VaultFiles::recent_file`.
- Added `vault.passkey.all` (names and ids) and `vault.passkey.unlock` (the device's own check) on the passkey provider's service.
- **Breaking:** `assembly::VaultConfig::autofill_copy`: on macOS the engine keeps the sealed vault copy in the app's App Group for the AutoFill extension. It writes no key.
- **Breaking:** follows file format 3: `DeviceKeyStore` and `DriverConfig::device_key`; there is no Secret Key. The agent endpoint carries the nine `vault.grant.*` methods.
- An offer reads the vault through the engine's own handle, so a page that causes one does not put off the idle lock. At most 8 paired browsers, so the record fits one Windows credential.
- Added `popup.offer`, `popup.keep` and `popup.never`: the engine decides whether a browser sign-in is new, a changed password or neither, and keeps the sites never to ask about. **Breaking:** `assembly::VaultFiles` gains `never_file`.
- Added the extension pop-up's requests (`popup`): status, device unlock, lock, search, item, reveal, one-time code, save and generate, as the window's own commands; reveal, code and save need a click token.
- **Breaking:** `assembly::run` refuses `--stdio` without a launch secret in `RIGHTKIT_ENGINE_LAUNCH`; the app sets `assembly::new_launch_secret()` on every engine it starts.
- **Breaking:** the browser extension is paired with the app (`pairing::BrowserPairing`): signed requests with a rising counter, a 15-second single-use click token before a password fill, and pairing approved in the window. `assembly::VaultCredentials` gains `browser`, and the browser host's sibling service also answers `vault.browser.authorize` and `vault.browser.pair`.
- Added stubs that refuse, for other lanes to build behind: `vault.grant.*` handed to the agent hook (`grants::GrantHost` carries the window's `list`, `show`, `revoke`, `log`), the owner's system SSH agent switch `vault.agent.ssh_system` / `.set` (`agent_ssh::system_ssh_commands`), and `vault.alias.providers` / `vault.alias.create` (`alias::AliasHost`).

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
