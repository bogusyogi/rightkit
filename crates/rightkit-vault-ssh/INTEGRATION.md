# SSH signing agent (W4-06): integration notes

Nothing here has been built, tested or compiled. Every edit below is for the integration owner, who runs the build.
Synthetic data only. This file describes what replaces the `vault.agent.ssh_sign` stub (`unavailable`) in
`vault-agent/agent.rs`, the window methods the UI needs, the host's listener, and registration.

## 0. Decisions made, and one returned

Made inside the brief:

1. **No `ssh-key` / `ssh-encoding` in this crate.** The wire grammar used (byte, uint32, string, boolean, mpint) is
   about 100 lines in `wire.rs`, every read bounds-checked. That keeps the unverified dependency surface to
   `ed25519-dalek` 2, `p256` 0.13, `sha2` and `zeroize`. The engine may use `ssh-key` (features `ed25519`, `p256`)
   to import an OpenSSH private key file; that stays outside this crate and never needs RSA.
2. **RSA is refused.** When this was decided, the only RSA code in the RustCrypto tree was `rsa` 0.9, which carries
   RUSTSEC-2023-0071 (Marvin timing side channel). An RSA identity is never listed, `rsa-sha2-256/512` flags (2, 4) and
   `ssh-rsa` are `FAILURE`. Owners with an RSA key generate an ed25519 key. `rsa` 0.10 fixes the side channel, so
   accepting RSA can be looked at again; until that is decided, it stays refused.
3. **Session-bind covers ed25519 and ecdsa-sha2-nistp256 host keys.** A host key of another type cannot be verified
   without RSA or P-384, so its `session-bind` answers `FAILURE` and a host-constrained key is refused for that
   server. The owner pins `HostKeyAlgorithms ssh-ed25519` for such a host. Unconstrained keys still sign.
4. **The crate has no listener.** It is `serve(reader, writer, &dyn SshSigner, &PeerInfo, &Limits)`. A listener needs
   unsafe code on Windows (pipe DACL), and the suite already has the owner-only transport in `rightkit-daemon`; the
   engine hosts it (section 4).
5. **Strict defaults.** `KeyConstraints::default()` requires session-bind and confirmation, no forwarding. A new key
   is imported `exposable: false`.

Returned (a material tradeoff, not decided here): **what `vault.agent.ssh_sign` governs** (section 3). In the
standard protocol a signing request arrives on the socket from an `ssh` process, and nothing in it names the MCP
principal that started it. I implement the intent-and-receipt form below. The alternative, a separate socket per
principal that lists only that principal's paired keys, is stronger and more work; say if it is wanted.

## 1. Engine data model

An SSH key is a vault item, so it is sealed like any other (`ItemKind::SshKey`, no schema change):

| Part | Where | Content |
| --- | --- | --- |
| private seed | secret field `seed` | 64 lowercase hex characters: the ed25519 seed or the P-256 scalar |
| algorithm | field `algorithm` | `ssh-ed25519` or `ecdsa-sha2-nistp256` |
| public key | field `public_key` | the `authorized_keys` line, no comment, no private data |
| comment | field `comment` | what `REQUEST_IDENTITIES` shows; the server cleans it to printable ASCII, 128 chars |
| exposable | field `exposable` | `"true"` or `"false"`; anything else reads as false |
| constraints | field `constraints` | JSON: `{"hosts": ["SHA256:..."]\|null, "require_bind": bool, "confirm": bool, "expires_at": u64\|null, "allow_forwarded": bool}` |

A missing or unparsable `constraints` reads as `KeyConstraints::default()` (strict). `hosts` entries must pass
`fingerprint_is_well_formed` on save; a malformed one already fails closed at use (it matches nothing).

`KeySource` over the vault, in the engine (`VaultAccess::with`, the lock held for one call each):

- `keys()`: `Err(Refusal::Locked)` when the vault is locked; otherwise one `KeyEntry` per `SshKey` item whose
  `public_key` field parses (`parse_public_blob` after base64). It reads no secret.
- `with_secret(id, f)`: `reveal(id, "seed")`, hex-decode into `Zeroizing<Vec<u8>>`, call `f(&bytes)` once, drop (zeroize),
  return. No lock is held while `f` runs more than the reveal; the crate calls `sign_with` inside `f`.

Build the signer and wire it:

```rust
let signer = GuardedSigner::new(VaultKeys::new(access), EngineApprover::new(queue, Duration::from_secs(60)));
```

## 2. Approvals (the existing queue)

`EngineApprover::approve(&ApprovalPrompt)` (engine side, blocking, deadline at most 120 s):

1. Files a pending entry of kind `ssh_sign` in the agent module's queue (`agent.rs` `pending`) with: key title,
   `key_fingerprint`, `host_key_fingerprint` (verified, or "not verified"), `claimed` user and service (shown as
   "the client says"), `client` pid and executable, `data_sha256`, `expires_at`. `plan_hash` is SHA-256 over those
   fields and a fresh 16-byte nonce, so `vault.agent.decide` approves one exact request and answers `plan_mismatch`
   otherwise.
2. Waits on a `Condvar` with the deadline. No vault lock is held while it waits.
3. `decide` approve returns `Approved`; deny `Denied`; deadline `TimedOut`; a vault lock, a key removal or the
   endpoint stopping `Unavailable` (`AgentHook::on_lock` already clears the queue: make it wake these waiters).

`vault.agent.approvals` gains entries with `kind: "ssh_sign"`; `vault.agent.decide` is unchanged. Neither is reachable
from the agent endpoint, so a requester cannot approve itself.

## 3. Engine methods

### Agent endpoint, replacing the stub

`vault.agent.ssh_sign` `{key, request_id, task_id}` (the `schemas/mcp-tools.json` shape, unchanged) answers
`{status, request_id, receipt_id?, error_code?, expires_at?, result?: {signed: bool}}`. It never returns a signature or
key material: a signature goes only to the `ssh` client over the agent socket.

- `key` is an alias the owner paired for this principal (`vault.agent.pair`, alias with `connector: "ssh"` and the
  `item_id` of an `SshKey` item). An unknown alias, an unpaired one, a non-exposable key and a revoked principal
  answer `denied`.
- `request_id` is the agent's own handle, 1 to 64 characters of `[A-Za-z0-9_-]`; the same (principal, `request_id`)
  returns the same state (idempotent).
- The engine builds a `policy::Request` with `Operation::SshSign`, `resource_alias` = `key`, `canonical_target`
  `"ssh-agent"`, no method or path, and calls `policy::authorize` with the principal's `SshSign` grants.
  `Allow` records an armed intent (120 s); `ApprovalRequired` files a pending entry of kind `ssh_intent`
  (`vault.agent.request.status` polls it); `Deny` answers `denied`. Status `unavailable` when the SSH endpoint is off or
  the vault is locked.
- When a sign request then arrives on the socket for that key while an intent is armed, `EngineApprover` adds the
  principal and `task_id` to the prompt and the receipt, and the intent's use budget is decremented once per signature.
  `result.signed` turns true and `receipt_id` is set when it happens.
- What this does not do: it does not stop a same-user process from signing with an exposable key without an intent.
  That request is judged by the key's own constraints and confirmation alone. This is the tradeoff returned in
  section 0.

Add `vault.agent.ssh_sign` to nothing new: it is already in `METHODS` and `AGENT_METHODS`.

### Window-only methods (new, `vault.ssh.*`)

Add to `METHODS` and to a new `SSH_WINDOW_METHODS` list that `BrokerConfig::method_table` gives to `window_app` only
(same rule as `AGENT_WINDOW_METHODS`). None is on the CLI list or the agent endpoint.

| Method | Params | Answer |
| --- | --- | --- |
| `vault.ssh.keys` | | `{keys: [{key_id, title, algorithm, fingerprint, comment, exposable, constraints, public_key}]}` no secret |
| `vault.ssh.generate` | `{title, algorithm: "ed25519"\|"ecdsa-p256", comment?, collection?}` | `{key_id, public_key, fingerprint}`; the key is made inside the engine, exposable false, strict constraints |
| `vault.ssh.import` | `{title, private_key (secret, OpenSSH PEM), passphrase? (secret), comment?}` | as `generate`; RSA, nistp384, `sk-` answer `unsupported_algorithm`; the PEM is dropped after parsing |
| `vault.ssh.update` | `{key_id, comment?, exposable?, constraints?}` | `{key_id, exposable, constraints}`; validates fingerprints and `expires_at` |
| `vault.ssh.public` | `{key_id}` | `{public_key}` the `authorized_keys` line |
| `vault.ssh.endpoint` | | `{state: "stopped"\|"running"\|"conflict"\|"unsupported", path, mode}` |
| `vault.ssh.endpoint.set` | `{enabled: bool}` | as `vault.ssh.endpoint` |

Delete a key with the existing `vault.delete`. `vault.list` and `vault.get` already show an `SshKey` without its seed.
There is no method that returns a private key: `vault.reveal` of `seed` is the one existing path and stays window-only;
consider refusing it for `SshKey` items in `engine.rs` so even the window cannot display it (recommended).

Receipts: each socket decision writes one receipt of operation `ssh_sign` with outcome `ok` or `Refusal::code()`,
the key fingerprint, the verified host fingerprint or `unbound`, the client pid and executable, the data SHA-256 and the
client's claimed user and service labelled as claims. Never the data, the signature or a key.

## 4. The host's listener

One accept loop (a declared continuous resource of the engine, not of this crate). Per accepted connection, on its own
bounded worker (at most 8 at once; the ninth is closed unread): confirm the peer is the owner, build `PeerInfo`, set a
read timeout of 30 s on the stream, then `serve(&mut reader, &mut writer, &signer, &peer, &Limits::default())`. On any
`Err` drop the connection. Do not use `std::thread::sleep`; the timeout is the stream's.

Owner-only, as `rightkit-daemon`'s transport does it:

- **Unix (macOS, Linux).** A socket in a private directory (`0700`, owned by the user; created with a check that it is
  not a symlink and not group- or world-accessible), the socket itself `0600`, path at most 103 bytes
  (`MAX_UNIX_SOCKET_PATH`). Peer uid from `getpeereid` / `SO_PEERCRED` must equal the effective uid; pid from
  `LOCAL_PEERPID` (macOS) or `SO_PEERCRED` (Linux) goes into `PeerInfo`. Unlink a stale socket only after a connect probe
  shows nobody answers.
- **Windows.** A named pipe created with `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, a DACL granting
  only the current user's SID, and the client's token SID checked after `ImpersonateNamedPipeClient` /
  `GetNamedPipeClientProcessId`, the same checks `rightkit-daemon` applies to its own pipe. Executable path of the client
  (from its pid) goes into `PeerInfo.executable`. Lock the endpoint on session lock and suspend (the engine already
  calls `lock_now`); close open connections then.

### Windows: the OpenSSH named pipe

Windows' built-in OpenSSH client (`ssh.exe`, `ssh-add.exe`) uses `\\.\pipe\openssh-ssh-agent` when no `IdentityAgent` is
set, and the "OpenSSH Authentication Agent" service (`ssh-agent`) owns that name when it is running (it is often
enabled, sometimes disabled). Consequences and rules:

- Default to **our own name**, `\\.\pipe\rightpass-ssh-agent`, and tell the owner to set
  `IdentityAgent \\.\pipe\rightpass-ssh-agent` in `%USERPROFILE%\.ssh\config` (or `SSH_AUTH_SOCK`). Verify the exact
  `IdentityAgent` pipe-path syntax with Win32-OpenSSH on a real machine; the draft for this file did not.
- Taking over `openssh-ssh-agent` is an explicit owner opt-in, and only when the name is free. The engine never stops,
  disables or reconfigures the Windows service (that needs administrator rights and breaks the owner's other keys). If
  the service holds the name, the endpoint reports `conflict` and shows the instruction. With
  `FILE_FLAG_FIRST_PIPE_INSTANCE` a second creator fails instead of joining the existing pipe.
- A hostile program that creates the pipe name first would receive identity and sign requests (public data, no secret
  held by this side). `FIRST_PIPE_INSTANCE` detects a squat at start (report `conflict`); a squat after our endpoint is
  stopped cannot be detected by clients, which is why the default is our own name and the app shows its state.
- Not covered: Git for Windows' bundled `ssh` (MSYS) uses an emulated `SSH_AUTH_SOCK` and does not speak the named
  pipe; WSL needs a relay. Say so in the UI rather than imply they work.

### macOS

`launchd` sets `SSH_AUTH_SOCK` to the system agent's socket for GUI sessions; leave it alone. Put the socket at a short
path such as `~/.rightpass/ssh-agent.sock` (directory `0700`) and tell the owner to add `IdentityAgent
~/.rightpass/ssh-agent.sock` under the hosts they want, rather than exporting `SSH_AUTH_SOCK` globally. A sandboxed host
needs an app-group container path (watch the 103-byte limit). The owner's own approval prompt is the engine's window;
use `session-bind` capable OpenSSH (8.9 or newer; Apple's `ssh` is) for host constraints.

## 5. Registration steps

1. Copy `rightkit-vault-ssh/` into `crates/` of the RightKit workspace. It has no path dependencies. Add it to the
   workspace members; run the usual metadata and ownership checks (`rightkit-ownership.json` is declaration-only like
   its siblings; `[package.metadata.rightkit] continuous = false` with its reason is already set).
2. New third-party dependencies: `ed25519-dalek` 2 and `p256` 0.13 (both RustCrypto, `zeroize` on). They bring a second
   `sha2` (0.10) beside the vault's 0.11: expected, not a mistake. Check `cargo deny` and the lockfile.
3. Move `consumers/rightkit-vault-ssh/` to `ci/consumers/rightkit-vault-ssh/`; switch its dependency from the path to
   `rightkit-vault-ssh = { version = "=0.1.0" }` for the offline registry; add it to the consumer matrix.
4. `rightkit-vault-agent`: depend on `rightkit-vault-ssh` (direction agent -> ssh; this crate has no path
   dependency, so no cycle). **Built as decided in INTEGRATION-DECISIONS 4, replacing the intent design of section 3:**
   `ssh_sign` stays status-only; one SSH endpoint per principal; `AgentEngine::ssh_principals()` and
   `AgentEngine::ssh_signer(&Arc<Self>, principal)` return that principal's `SshSigner` (`PrincipalSigner` in
   `vault-agent/agent.rs`). It does not use `GuardedSigner`/`KeySource`/`Approver`: it reads the vault through the
   `VaultHandle` that `VaultCommands::with_agent` gives the hook (`vault-agent/INTEGRATION.md` 2.3, 2.4), checks the
   pairing, policy and key and reads the seed in one critical section, and queues confirmations in the agent module's
   own approval queue. Keys are paired with `vault.agent.pair` `ssh_keys: [item_id]`, not as `connector: "ssh"`
   aliases. See `vault-agent/INTEGRATION.md` 5.1 and 6.1. Still to add: the `vault.ssh.*` window methods and
   `SSH_WINDOW_METHODS` in `engine.rs`, `broker.rs`, `CommandSet::methods`.
5. Build, then run the consumer. Run it once against a real OpenSSH client too: `ssh -v` against a test `sshd` with the
   key pinned to that `sshd`'s host-key fingerprint, then to a wrong one. The consumer builds the `session-bind` bytes from
   the draft's layout; a real client is the proof of that layout.
6. Update `vault-agent/INTEGRATION.md` section 6 with: pinned key refused on the wrong host through the broker, no
   `vault.ssh.*` or `vault.agent.decide` reachable with the agent label, and the canary assertion extended to every
   `vault.ssh.*` answer (no `seed`, no PEM, no key bytes).

## 6. Open risks

1. A same-user process can sign with any exposable key that is unconstrained or whose owner approves a prompt it
   caused. Confirm-each-use and host constraints are the answer; exposable defaults to false.
2. A local client can open a real session to a real pinned host and get a valid bind, so it can obtain signatures for
   that host. The host pin stops other hosts, not a hostile client of the right one; the approval prompt (verified host,
   client executable) and the peer check are what answer that.
3. An SSHSIG request (git signing, `ssh-keygen -Y sign`) needs the owner's confirmation on every key, unless the key
   lists its namespace in `KeyConstraints::sshsig_namespaces`. Any other data (`RequestKind::Unknown`) also needs
   confirmation on every key. A key with any host pin refuses both kinds (`Refusal::KindNotAllowed`).
4. `session-bind` forwarding detail: any forwarding bind on a connection marks it forwarded for keys that do not allow
   forwarding. OpenSSH's own destination constraints are not implemented.
5. Approval waits occupy a worker; eight stuck prompts block the endpoint until their deadlines (at most 120 s).
6. Not compiled. APIs to check first: `ed25519_dalek::Signature::from_slice` and `VerifyingKey::verify_strict`,
   `p256::ecdsa::{SigningKey::from_slice, VerifyingKey::to_encoded_point, Signature::{from_slice, to_bytes}}`, `sha2` 0.11
   output as `AsRef<[u8]>`, `usize::split_at_checked` (Rust 1.80+).

## 7. The system agent (audit P6.7, contract C6 seam 2): what the engine wires

Built and tested in this crate (`src/system.rs`, `tests/openssh.rs`): the socket, the peer check, the protocol, the
confirm-every-signature rule and the prompt text. It supersedes the Unix half of section 4 for this endpoint only; the
per-principal agent endpoints (`engine/src/ssh.rs`) are unchanged.

1. **Switch.** An engine config switch for the system agent, off by default. On: keep
   `SystemAgent::start(path, keys, approver)?` alive. Off, or engine exit: drop it. Use a path such as
   `<ssh root>/system.agent.sock` (a principal id cannot contain `.`, so it cannot collide). Report
   `Occupied` as the `conflict` state and `Unsupported` as `unsupported`. Restart it if `is_running()` is false.
2. **`KeySource`**, over the owner's vault through the agent hook: every `SshKey` item as a `KeyEntry` (the
   owner's keys, not a principal's pairing); `Err(Refusal::Locked)` when the vault is locked or agents are halted by a
   lock; `with_secret` reads the seed for one call.
3. **`Approver`**: file an `ssh_sign` entry in the window's approval queue showing `prompt.lines()`, block until
   decided with a deadline of at most 120 s, and answer `Unavailable` as soon as the vault locks or no window can show
   it.
4. **Lock (R3).** Nothing else is needed for refusal: a locked `KeySource` lists and signs nothing, and the key is read
   again after the approval.
5. **Owner's side.** Show `path()` and tell the owner to set `IdentityAgent <path>` in `~/.ssh/config` or export
   `SSH_AUTH_SOCK`. Keys need `exposable: true`; the default constraints also require session binding (OpenSSH 8.9+).
6. **Receipts.** The signer writes none. Record in `approve` (what was asked and answered) and in `with_secret` (a
   signature was made). A refusal by key policy happens before both and leaves no record.
7. **Windows** stays the engine's named pipe (section 4); `start` answers `Unsupported`. A system pipe there must apply
   the same confirm-every-signature rule itself.
