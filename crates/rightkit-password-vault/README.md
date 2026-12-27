# rightkit-password-vault

A local encrypted credential vault for a password manager: one file that opens only with the account password and a device-held Secret Key.

**Status: unreviewed.** The key hierarchy and file format (`rightkit-password-vault/1`) have had no independent cryptographic review. Use synthetic data until one has passed.

## What it does

- `Vault::create(path, password, first_collection, kdf)` writes a new vault and returns it unlocked with an `EmergencyKit` (the account id and the `SecretKey`). It never overwrites a file.
- `Vault::open(path)` reads a vault, locked. `unlock(password, &secret_key)` opens it; a wrong password, a wrong Secret Key and an altered file all answer `Error::UnlockFailed`. `lock()` drops every key.
- `add_collection`, `collections`: groups of items, each with its own key.
- `save(ItemDraft, now)` creates an item or writes a new revision under a fresh item key. `list` and `get` return `ItemSummary`, which names an item's secret fields but never holds their values. `reveal(id, field)` returns one secret as a `SecretString`. `delete` removes an item.
- `matches_for(page_url)`: the items saved for exactly that https origin. `Origin::parse` and `fills_on` are the rule: same host and port, nothing looser. Userinfo, non-https, non-ASCII hosts and malformed ports are refused.
- `change_password(new, &secret_key)` re-wraps the root key under a new salt.
- `generate_password(PasswordOptions)`: uniform random choice, at least one character of each chosen class, look-alike characters left out.
- `policy::authorize(now, &request, resource_id, &principal, &grants)`: the pure decision for an agent or workload request. Default deny. A connector call must match one grant's host, method and path template. An agent is never allowed plaintext, credential management or a run profile, whatever its grants say.

## Engine command set (feature `engine`)

`engine::VaultCommands::new(path, kdf, key_store)` is the vault as a `rightkit-job-queue` `CommandSet`, so an app's engine adds it to its dispatcher and gets the `vault.*` methods (`status`, `create`, `unlock`, `lock`, `change_password`, `collections`, `collection.add`, `list`, `get`, `matches`, `reveal`, `save`, `delete`, `generate`). It owns the vault and its lock state for the life of the process. Summaries carry no secret value; a secret crosses only as the answer to `vault.reveal` or `vault.generate`, and `vault.create` returns the Secret Key once for the Emergency Kit.

The host says where the device Secret Key is kept by implementing `engine::SecretKeyStore`. Feature `os-keystore` adds `engine::OsKeyStore`, which keeps it in the OS credential store through `rightkit-credentials`. A device with no stored Secret Key answers `secret_key_needed` until the owner types it from the kit.

### Agent hook

`engine::AgentHook` is the extension point for agent access; this crate knows no connector. `VaultCommands::with_agent(hook)` installs it and hands it a `VaultHandle` once (`AgentHook::attach_vault`). The module that implements it is `rightkit-vault-agent`. Every `vault.agent.*` call goes to the hook with a `Caller` (`Channel::Window`, `Channel::Agent` or `Channel::Other`, a connection id and a `PeerCheck` over the OS-verified peer) before the vault lock is taken; without a hook it answers `agent_unavailable`. `engine::AGENT_METHODS` are the nine the agent endpoint may call, `AGENT_WINDOW_METHODS` the six only the window may (approvals, decide, principals, pair, revoke, receipts). `AgentHook::on_lock` runs under the vault lock on `vault.lock`, the idle lock, session events and shutdown. The hook keeps its sealed state in the reserved collection `AGENT_COLLECTION`, which the window methods neither list, show, edit nor delete (`reserved`).

## Matching

A credential fills only where the owner saved it: the exact scheme, host and port, or an alias the owner listed. There are no
wildcards and no registrable-domain matches, `http` is refused (loopback only when `MatchPolicy::allow_loopback` is set), and
mixed-script, look-alike, IP-literal and ambiguous hosts are refused. Apps match on explicit identifiers (bundle id plus team id,
package family name or signed publisher plus exe name, package plus signing certificate), never on a window title.
`validate_rp_id` needs a `PublicSuffixList` from the host. `corpus_check` runs the phishing corpus.

## Broker (feature `broker`)

`broker::Broker::start(suite, commands, BrokerConfig::new(service, version, window_app, cli_app, signer))` hosts the
command set as a local Right Suite service (rightkit-daemon), so the app's engine is the one process holding the keys and the
window and the CLI are thin clients.

- Owner-only socket or named pipe; the peer's uid or SID is checked on every accept.
- Every call checks that the caller is signed by `signer` (`PeerPolicy`: macOS team identifier, Windows Authenticode
  signer). The `hello` app label only picks the method list.
- The window app may call every `vault.*` method except the agent endpoint's. The CLI app may call `CLI_METHODS` only:
  `vault.status`, `vault.lock`, `vault.list`, `vault.matches`, `vault.generate`. It can never unlock, save or
  delete, and it gets no `vault.agent.*` method. Beside them it has `OWNER_LINE_METHODS`: it asks for named fields with
  `vault.owner.request`, the window shows the request (`vault.owner.pending`) and answers it (`vault.owner.decide`), and
  `vault.owner.result` gives the values once, on that connection, within two minutes. The program and arguments of a run are
  the caller's own words: the window must say so.
- `BrokerConfig::stdio_owner(extension_executable)` is the profile for a direct window channel. It omits the
  socket window role and every `OWNER_LINE_METHODS` route; the UI's private `Broker::command_set` still permits
  a deliberate reveal and owner approval. The CLI has only status, lock and fresh password generation; status
  and lock outputs name only vault existence and lock state. The browser label also requires its installed sibling executable on
  each call. The application is responsible for authenticating its direct window channel; identifying a binary
  doesn't distinguish a hostile process with equivalent OS access.
- `BrokerConfig::agent_app(label)` adds the agent endpoint (the MCP server). That label may call `AGENT_METHODS` only and
  none of the window's or the CLI's methods; its calls do not refresh the idle lock. Unset, there is no agent endpoint.
- `BrokerConfig::extension_app(label)` adds the browser extension's endpoint (the native messaging host). That label may call `EXTENSION_METHODS` only: `vault.status`, `vault.matches`, `vault.reveal`, `vault.totp`, `vault.capture`, `vault.generate`, `vault.fill.list` and `vault.fill.reveal`. The engine limits its `vault.reveal` to the `password` of a login the `url` parameter matches exactly, and `vault.capture` only queues a login in memory for the owner (the window empties the queue with `vault.capture.take`). An empty, `*` or colliding label is ignored. Unset, there is no extension endpoint.
- The keys drop after `idle_lock` without a call (5 minutes by default; checked every 5 s), on `Broker::lock_now` (call it
  on session lock, suspend and user switch) and when the broker drops.

## Client (feature `client`)

`client::VaultClient::connect(&ClientOptions::new(service, cli_app, expectation))` is the CLI's side of the broker.

- **The host is checked first.** It connects with `rightkit-daemon`'s `Client::connect_expecting`: the OS names the process
  on the listening end and its executable must be one `expectation` (a `HostExpectation`) names, before the first byte is
  sent. Build the expectation from the CLI's own install layout, for example `HostExpectation::sibling_executable`. A
  program that merely bound the socket gets a connection that closes empty, and the CLI reports transport failure.
- **Release builds ignore the environment.** The suite root comes from the account database unless
  `ClientOptions::honour_env_overrides(true)` is set (QA only) or an explicit `Suite` is passed.
- **Only CLI methods.** `status`, `lock`, `list`, `matches(origin)`, `generate(options)`. No reveal, unlock, save or delete.
- **Bounded, never prompting.** Every connect and call ends within `ClientOptions::deadline` (10 s by default).
- **The output contract.** Each method returns an `Outcome`: `{ version, request_id, status, error_code?, result?,
  receipt_id?, expires_at? }`, printed with `to_json()`, exit code from `exit_code()`:

  | Status | Exit code |
  | --- | --- |
  | `ok` | 0 |
  | `approval_required` | 10 |
  | `denied` | 11 |
  | `unavailable` (locked, no vault, no engine running) | 12 |
  | `expired` | 13 |
  | `invalid_request` | 14 |
  | `transport_failure` (connect, timeout, wrong host) | 15 |

- **No secret in an error.** A failure carries one of a fixed set of `error_code`s; `describe` gives its fixed text. The
  host's own message is dropped. `Debug` of an `Outcome` hides `result`, which for `generate` holds the new password.

## Device unlock (feature `protected-unlock`)

`device::DeviceUnlock::new(&namespace, vault_path, account)` unlocks with Touch ID or Windows Hello instead of the password. It builds on `rightkit-credentials` `protected-key`.

- **Enrol** (`enroll`, vault unlocked): the Account Root Key is sealed by an OS-bound key and the blob is kept in `<vault file name>.device` beside the vault. The blob is opened once before it is kept. The vault file itself does not change.
- **Unlock** (`unlock`): the OS verifies the person and releases the key; only then does the root key exist in the process.
- **Fallback**: if the biometric set changed, Hello was reset, or the record is damaged or stale, the record is removed and `DeviceError::Invalidated` is returned. The password with the Secret Key always works, and the person can enrol again.
- **Unenrol** (`unenroll`): removes the record and the OS key; needs no prompt.
- `state()` never prompts: `unsupported`, `available`, `enrolled`, `invalidated`, `unavailable`.
- **Limits.** It does not protect against a compromised OS or code running as the same user while the vault is unlocked. No biometric data is ever seen. On Windows the key is derived from a Hello-gated signature, not a documented key release, so `LESS_PROTECTED` is true and a host must present it as the weaker mode. There is no PIN, file or memory fallback. Not verified on real hardware.
- **Engine**: `vault.unlock_device`, `vault.enroll_device`, `vault.unenroll_device`, and `device_unlock {state, mechanism, less_protected}` in `vault.status`. They are not CLI methods. The host's `SecretKeyStore::device_namespace` says where the OS key lives (`OsKeyStore` does).

## Keys

| Key | Made from | Protects |
| --- | --- | --- |
| Account Unlock Key | Argon2id over the password, then HKDF-SHA256 keyed by the Secret Key. Never stored | The root key |
| Account Root Key | Random | Collection keys |
| Collection key | Random, one per collection | Item keys and the collection name |
| Item key | Random, one per item revision | The item body |

Every sealed value is XChaCha20-Poly1305 with a fresh random nonce. Its associated data binds the format, account, purpose, collection, item and revision, so a record moved to another slot fails authentication. `KdfParams` is bounded both ways: a file asking for less than 19 MiB or more than 1 GiB of Argon2id memory is refused.

## Attachments

`attachment::Attachment::seal(name, input, output)` seals a file of up to 50 MB in 64 KiB chunks: STREAM over XChaCha20-Poly1305 (`aead-stream`), with a new random key for each file. `open` and `verify` refuse a file that was changed, cut short, reordered or added to. The key, name and size go into a secret field of the item, `attachment.<id>`.

The engine keeps the sealed files in `<vault file name>.attachments`, each named by a random id. Anyone who can read that folder sees how many there are and how large each is. A sealed file is deleted when no item and no earlier version refers to it.

## What the file shows

Item ids, revision counters, update times and which collection an item is in. Kind, title, user name, origins, fields, secrets and collection names are sealed.

## Not here

- Sync, sharing, device rosters and recovery beyond the Secret Key.
- Passkeys (`rightkit-passkeys`) and OS-bound key release (`rightkit-credentials` `protected-key`). A host keeps the Secret Key with `SecretKey::expose_bytes` and `from_bytes` in its own credential store.
- Moving sealed attachments between devices.
- Protection against code running as the same OS user while the vault is unlocked.

## Dependencies

`argon2`, `chacha20poly1305`, `aead-stream`, `hkdf`, `sha2`, `getrandom`, `zeroize`, `serde`, `serde_json`, `thiserror`, and `rightkit-fs` for the private atomic write. Optional: `rightkit-job-queue` (`engine`), `rightkit-credentials` (`os-keystore`).
