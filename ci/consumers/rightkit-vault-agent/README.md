# rightkit-vault-agent 0.2.1 registry consumer (draft, W4-04 to W4-06)

Standalone consumer, outside the workspace, pinning `rightkit-vault-agent =0.2.1` exactly, with
`rightkit-password-vault =0.3.0` (features `engine`, `broker`), `rightkit-vault-connectors =0.2.0` (the `Transport`
types of its recording transport), `rightkit-vault-ssh =0.2.0` and `rightkit-daemon =0.9.5`. It builds a real vault, a
real `VaultCommands` with the agent module installed through `with_agent`, a recording transport and an injected clock,
and proves from outside the crates that no secret reaches an agent. Synthetic values only: an API token canary and
synthetic ed25519 seeds.

What it proves:

- **Method lists.** `METHODS` holds every `AGENT_METHODS` and `AGENT_WINDOW_METHODS` entry and no other `vault.agent.*`.
- **Broker labels.** A real `Broker` with `agent_app`: the agent label's allowed set is exactly `AGENT_METHODS` (compared
  with the service record's method list) and it gets `request_not_allowed` on the nine window-only agent methods and on
  `vault.reveal`, `save`, `list`, `unlock`, `lock`, `status`, `delete`, `generate`, `unlock_device`; the window and CLI
  labels get none of the agent endpoint's methods; the CLI list is unchanged. The consumer is unsigned, so a call a label
  may make reaches the handler and is refused `forbidden`.
- **Hook level.** The agent channel, and a window channel on a connection that said hello, are `forbidden` on the six
  window methods; the window, the window's stdio and the CLI channel are `forbidden` on every agent method.
- **Approval.** `decide` approves only with the request's `plan_hash` (`plan_mismatch` otherwise) and only once
  (`already_decided`).
- **No secret out.** After pairing, approving and running an allowed `vault.agent.call`, every answer, error and receipt
  of every `vault.agent.*` method on every channel holds the canary neither raw, percent-encoded nor lowercased
  percent-encoded. The allowed answer shows `[redacted]` (so the proof is not vacuous); the transport saw the canary once,
  as the declared bearer token and nowhere else in the request; no agent-visible value begins `gr_`.
- **Lock, revoke, idempotency.** A lock cancels the pending queue and every binding (`no_session` until hello again) and
  keeps the grants; a revoked principal loses its grants and its binding and cannot say hello again; a repeated
  idempotency key answers `duplicate_key` with the first receipt and sends nothing.
- **SSH.** Two principals, two keys, per-principal signers: `ssh_principals`, identities, signatures that verify under
  the key's public blob, refusal of another principal's key and of every call after a revoke, confirmation by
  `plan_hash`, deny, a 120 s expiry on the injected clock, revoke and lock during the wait, constraint changes during the
  wait, receipts that hold the fingerprint and the host or `unbound` and no data and no signature, no seed in any
  answer, receipt or refusal text, and the rate limit of 30 per 60 s.

Differences from the written spec, kept visible rather than hidden: a revoked principal's bound connection answers
`no_session` (its binding is dropped), and `denied` on the next hello; a signer waiting for confirmation when its
principal is revoked is released with `UnknownKey` (the pairing is re-checked first) where the spec says
`ApprovalUnavailable`, and the check accepts either; the window label calling an agent method is `request_not_allowed`
at the daemon (it is not on the window's allowlist) and `forbidden` at the hook.

State: temporary vault files under the OS temporary directory, removed at the end. No network, no process, no real user
data. Run only by the CI consumer lane.

Not covered: the real HTTPS transport, a signed peer through the daemon, the host's SSH endpoint threads, and the
connectors' DNS and redirect defences.
