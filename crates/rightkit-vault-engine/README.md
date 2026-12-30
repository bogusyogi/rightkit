# rightkit-vault-engine

What an app's engine process adds around the vault command set of `rightkit-password-vault`. The app keeps its names, its trusted signers and every word a person reads.

| Module | Adds | Who can call it |
| --- | --- | --- |
| `import::ImportHost` | `vault.import.preview`, `vault.import.commit`, `vault.export.sealed`, `vault.export.open` | the window |
| `health::HealthHost` | `vault.health.report`, `vault.health.breach_check`, `vault.health.dev_files` | the window |
| `pairing::BrowserPairing` | `vault.browser.pairings`, `.pair_decide`, `.unpair` | the window; `authorize` and `pair` to the browser host |
| `alias::AliasHost` | `vault.alias.providers`, `vault.alias.create` (refused until built) | the window |
| `grants::GrantHost` | `vault.grant.list`, `.show`, `.revoke`, `.log`, handed to the agent hook | the window |
| `passkey::PasskeyHost` | `vault.passkey.*` | one sibling program: the passkey provider |
| `browser::BrowserGuard` | `vault.browser.lockdown` | one sibling program: the browser host |
| `ssh::SshHost` | one SSH agent endpoint for each paired agent | that agent's own processes |
| `agent_ssh::notifying_hook`, `agent_ssh::ssh_directory` | the agent module as the vault's hook, waking the SSH endpoints after a change, and as their directory | the host |
| `session::watch_session` | a lock on every session lock, suspend and sign-out | the host |
| `contract::declaration` (feature `assembly`) | the app's command-line contract for agents | the engine's `contract` word |

## Use

```rust,ignore
let import = ImportHost::new(&data_root, "Example Vault", changed.clone());
let health = HealthHost::new();
// The hook gives each module the vault and tells it when the vault locks.
let agent = hook(health.clone(), hook(import.clone(), agent));
let vault = Arc::new(VaultCommands::new(file, kdf, keys).with_agent(agent));
// Build the agents' broker from `vault`, then add the window's methods: the broker has none of them.
let window = commands(health, commands(import, vault));
```

The host must call `session::watch_session(broker, process_name)` once. If the vault cannot then be locked, it ends the whole process with exit code 1, so that no keys stay in memory.

## Rules

- `assembly::run` uses the stdio owner profile. The public local socket exposes no window label or plaintext-return
  CLI approval routes. The CLI offers only minimal status, lock and fresh password generation. Owner reveal remains on the direct sidecar channel; agents use the existing paired connector
  methods. Browser access still serves only the installed native-host sibling and its constrained extension methods.
  This method separation does not establish hostile same-user isolation or a protected agent browser sign-in.

- The vault lock is held for short pieces only. Parsing, key derivation, analysis and requests run without it.
- No password, hash or hash prefix is in an answer. A preview returns no secret. `breached: null` means unknown, never safe.
- `vault.export.open`, `vault.health.breach_check` and `vault.health.dev_files` need `confirm: true`, as a boolean.
- An export is never written into the app's own data folder, and replaces a file only with `overwrite: true`.
- `SiblingService` checks on EVERY call that the process at the other end is signed by the app's signers and is the named file beside the engine. A test build that is not signed by them can call nothing.
- An SSH signature is asked for by one paired agent, for a key it holds a grant for; `rightkit-vault-ssh` holds those rules.

## Limits

- A process running as the same person can start the signed sibling programs. What they answer must be safe to give to that person's own session.
- Not reviewed by an outside specialist. Use synthetic data until it is.
