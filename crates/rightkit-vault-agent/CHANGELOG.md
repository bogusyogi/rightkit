# Changelog

## 0.4.0

- Added grant lifecycle (`vault.grant.*`), owner presence checks (`OwnerCheck` / `SystemOwnerCheck`), system SSH agent host (`vault.agent.ssh_system.*`), Ed25519 per-request signing (`wire`), browser fill sink (`FillSink`), and persisted 15-minute Tier-2 token revocation leases.
- Updated to `rightkit-password-vault` 0.4.0 and `rightkit-vault-ssh` 0.2.2.

## 0.3.0

- **Breaking:** `vault.agent.hello` needs `principal_token`, the capability token of that pairing, as well as the paired program and OS user. Missing answers `token_required`, wrong answers `denied`.
- `vault.agent.pair` returns `principal_token` once: for a new pairing, for a stored one that has none, or with `rotate_token: true`. Only its SHA-256 digest is stored.
- **Upgrade:** pairings made by earlier versions answer `re_pair_required` until the owner pairs them again (`principals` marks them `re_pair_required`). The app must show the issued token and the harness must pass it to the server. Needs `rightkit-vault-mcp` 0.4.0 or another client that sends the token.
- `AgentEngine::bind_in_process` for a host that runs the engine itself.

## 0.2.1

- `vault.agent.decide` refuses to approve a one-time request the owner could not see in full (cut, or with hidden
  characters), with `not_shown_in_full`. Before, only the window's own button stopped it.

## 0.2.0

- Requires `rightkit-password-vault` 0.3.0.

- Owner halt: `AgentEngine::halt`, `resume`, `is_halted` and `halt_state`. A halt refuses every agent method with
  `halted`, clears live bindings, pending approvals and queued SSH waits, and bumps the epoch. It is in memory at once,
  even while the vault is locked, and is stored at the next unlock. `AgentConfig::halt_marker` names a file that keeps
  a halt made while locked over a restart; `halt` and `resume` answer whether the change is on disk. `is_halted` fails closed
  (`true`) while a process that started locked has not unlocked; `halt_state` answers `None` then. The window has
  `vault.agent.halt` and `vault.agent.resume`; no agent method can reach them.
- Sealed state format 2, with a migration from 1 that drops no principal, grant or key record. Grants record
  `last_used_at`.
- Idempotency keys survive their pruning: a used key is refused with `duplicate_key` for 30 days, as 64 bits of its
  hash (14000 in all, 5000 for one principal). When either bound is full, new keyed calls are refused with
  `too_many_keys`; revoking a principal clears its keys.
- A receipt still `started` at a load becomes `unknown_outcome` (agent status and error code `unknown_outcome`), never
  `transport_failure` or `ok`.
- Actions marked `owner_confirms_each_use` can run: the owner is shown the query and body, and an approval releases that
  exact request once. `vault.agent.request` answers `confirmed_per_call` for them.
- An SSH approval and its receipt say what is signed: `login`, `signature` with its namespace, or `unknown_data`.
- The receipts log is bounded by size (400 KiB) as well as by count, so a busy agent cannot stop later writes.
- A revocation that lands before a secret is read always stops the read.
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