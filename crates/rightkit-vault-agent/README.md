# rightkit-vault-agent

The engine side of agent access to a `rightkit-password-vault`. The app's engine attaches it to `VaultCommands`
through `engine::AgentHook`.

- **Pairing.** Agent principals, each bound to an OS peer (executable and user) and to the service aliases it may see.
- **Grants and approvals.** `policy::Grant`s, and a pending-request queue whose approvals bind to a `plan_hash`. Only the
  window may approve, and never from the requester's own connection.
- **`vault.agent.call`.** Runs the `rightkit-vault-connectors` gateway inside the engine. The secret is read only after
  an allow and never leaves the engine; the agent gets a redacted result and a receipt.
- **SSH.** A per-principal `rightkit_vault_ssh::SshSigner`. The key is read, used and zeroized in one critical section.
- **Owner halt.** `AgentEngine::halt()` refuses every agent method until `resume()`, clears queued approvals and
  bindings, and survives a restart. A halt while the vault is locked needs `AgentConfig::halt_marker` for that; `halt()` answers
  whether the halt is on disk.
  `is_halted()` fails closed until then. The host calls it from its owner side; no agent method can.
- **Confirmed writes.** An action marked `owner_confirms_each_use` runs once for the exact request the owner was shown
  (`once` in `vault.agent.approvals`), and never from a grant.
- **Replay safety.** An idempotency key whose record was pruned is refused and never runs again. A receipt left
  `started` by a stop reads as `unknown_outcome`, never as a success or a failure.
- **Pairing identity.** A pairing names the OS user as well as the executable. A stored pairing without a user must be
  paired again before its grants, SSH keys or approvals are used.

No method returns a secret to any client. The owner's grant list (`vault.agent.grants`) shows scope, uses and last use
and no secret.