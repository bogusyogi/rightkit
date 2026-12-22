# Changelog

## 0.2.0

- Requires `rightkit-password-vault` 0.3.0.

- Owner halt: `AgentEngine::halt`, `resume`, `is_halted` and `halt_state`. A halt refuses every agent method with
  `halted`, clears live bindings, pending approvals and queued SSH waits, and bumps the epoch. It is in memory at once,
  even while the vault is locked, and is stored at the next unlock, so a restart stays halted. `is_halted` fails closed
  (`true`) while a process that started locked has not unlocked; `halt_state` answers `None` then. The window has
  `vault.agent.halt` and `vault.agent.resume`; no agent method can reach them.
- Sealed state format 2, with a migration from 1 that drops no principal, grant or key record. Grants record
  `last_used_at`.
- Idempotency keys survive their pruning: a used key is refused with `duplicate_key` for 30 days, as 64 bits of its
  hash (15000 in all, 5000 for one principal). When either bound is full, new keyed calls are refused with
  `too_many_keys`; revoking a principal clears its keys.
- A receipt still `started` at a load becomes `unknown_outcome` (agent status and error code `unknown_outcome`), never
  `transport_failure` or `ok`.
- Pairings require an OS user (`user_required`). A stored pairing without one answers `repair_required` for calls,
  requests, approvals and SSH signing and listing until it is paired again with a user; its grants are kept.
- `vault.agent.grants` (window only): each grant's principal, scope, uses left, expiry and last use, with no grant ID
  and no secret, and whether access is halted.
- The collection is found with `Vault::collection_names`, which opens no item. A collection named like the agent
  collection but not exactly (case or surrounding spaces) refuses every agent and window method with
  `collection_conflict`.

## 0.1.0

- First release: pairing, grants, the approval queue bound to a plan hash, receipts, `vault.agent.call` with the
  connector gateway in the engine, and per-principal SSH signing (RightPass W4-04, W4-05, W4-06).