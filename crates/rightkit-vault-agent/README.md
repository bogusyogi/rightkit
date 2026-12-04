# rightkit-vault-agent

The engine side of agent access to a `rightkit-password-vault`. The app's engine attaches it to `VaultCommands`
through `engine::AgentHook`.

- **Pairing.** Agent principals, each bound to an OS peer (executable and user) and to the service aliases it may see.
- **Grants and approvals.** `policy::Grant`s, and a pending-request queue whose approvals bind to a `plan_hash`. Only the
  window may approve, and never from the requester's own connection.
- **`vault.agent.call`.** Runs the `rightkit-vault-connectors` gateway inside the engine. The secret is read only after
  an allow and never leaves the engine; the agent gets a redacted result and a receipt.
- **SSH.** A per-principal `rightkit_vault_ssh::SshSigner`. The key is read, used and zeroized in one critical section.

No method returns a secret to any client.