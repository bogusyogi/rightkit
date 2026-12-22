# rightkit-vault-workload registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-workload` exactly. It runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves, offline and with made-up values: a signed credential opens only under the pinned owner key; a sealed share opens only for its machine and its slot; a revocation list names what it revokes; admission refuses a revoked, expired or stale credential; a job policy with a pattern is refused; an unreadable token is refused.

It does not run the broker, the owner's commands or a network call.
