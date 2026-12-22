# rightkit-vault-engine 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-engine =0.1.0` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves, over a vault file with made-up data: the import, export and health methods are in the window's command set and not in the vault's own; a preview shows no secret; an import saves; a report names reuse without a password; an open export needs a yes.

It does not prove the breach service (no network), the passkey and browser services (they need a signed sibling program) or the SSH endpoints (they need a paired agent).

State: one folder in the temporary directory, removed at the end.
