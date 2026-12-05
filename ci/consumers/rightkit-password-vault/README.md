# rightkit-password-vault 0.2.3 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-password-vault =0.2.3` exactly with features `engine`, `broker`, `client` and `root-key`. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

## What it proves

- `Vault::create` refuses a short password and never overwrites; a new vault is unlocked.
- `save`, `list`, `get`, `reveal`: a summary names secret fields without their values, an update is a new revision, an unknown collection or secret field is an error.
- The vault file contains none of the titles, user names, origins, collection names or secrets written to it.
- `lock` stops `list` and `reveal`. `unlock` fails the same way for a wrong password and a wrong Secret Key, and succeeds with the Secret Key typed back from its kit form.
- `matches_for`: the exact origin matches; a look-alike host, a suffix host, a subdomain, another port and a non-https page do not.
- `change_password`, `delete`, and that a sealed record moved to another item id fails authentication.
- A file asking for too little key-derivation work is refused.
- Sync (0.2.2): `create_in_memory`, `to_bytes` and `open_from_bytes` (locked, sealed); a revision exported on one device imports on another as `Attached` and reveals there, and a replay is `AlreadyKnown`; concurrent edits import as two heads, `conflicts` names the item, a plain `save` is refused and `resolve` keeps the chosen head's content; `delete_at` writes a tombstone that travels, hides the item on the other device and is purged only after `TOMBSTONE_RETENTION_SECS`; a revision of another vault is refused.
- `root-key` (0.2.2): a vault opened from bytes unlocks with the root key exported from another unlocked copy and reveals an item; another vault's root key answers `UnlockFailed` and leaves it locked.
- `Origin::parse` refusals, `generate_password` classes and bounds, and that a secret does not print.
- `policy::authorize`: allow on a matching standing grant; approval for no, expired, spent or fresh-every-use grants and for another host, method or path; deny for an incomplete call, a revoked or mismatched principal, a passed deadline, and the three operations an agent may never hold. `path_matches` refusals.

- Feature `engine`: `VaultCommands` over an in-memory Secret Key store: create returns the kit string once, summaries and lists carry no secret value, reveal, matches, dry run, lock, the refusal codes (`no_vault`, `locked`, `unlock_failed`, `secret_key_needed`, `invalid`, `unknown_method`), and a second device that unlocks only after the Secret Key is typed from the kit.

## What it deliberately does not prove
- The `os-keystore` feature.

- Any OS credential store, the sync transport (`rightkit-vault-sync`) or any network path.
- The format against an independent cryptographic review.
- Anything about a particular OS.

State: one vault file in a fresh directory under the OS temporary directory, removed at the end; no network, no process, no user data.
- `client`: the exit code table (ok 0, approval_required 10, denied 11, unavailable 12, expired 13, invalid_request 14, transport failure 15) and the snake_case status names; an `Outcome` leaves absent optional fields out of its JSON and hides `result` from `Debug`; a client with no broker running is `unavailable` (12); a client whose `HostExpectation` names a program that is not the one serving the vault (here, this process) is refused with `transport_failure` (15, `host_identity`), without a panic, and so is an expectation that names no path. Not proved here: a successful call to the genuine signed engine (needs the signed app).
- `broker` extension endpoint (0.2.3): `BrokerConfig::extension_app` gives that label exactly `EXTENSION_METHODS` (`vault.status`, `vault.matches`, `vault.reveal`, `vault.capture`) and no window-only, CLI-only or agent method (and no `vault.capture.take`); the window, CLI and agent labels get no `vault.capture`; the window label keeps `vault.capture.take`; an empty, `*`, window, CLI or agent-colliding extension label gets no endpoint (a collision with the agent label drops the agent endpoint too); the CLI and agent lists are unchanged; the extension label calling a method off its list is refused by the daemon (`request_not_allowed`) and an on-list call reaches the handler, which refuses this unsigned process. Engine: the window channel cannot call `vault.capture` (`forbidden`) and `vault.capture.take` returns an empty queue. Not proved here: a signed extension host's reveal limit (password only, page-matched login) and a successful capture, which need a signed caller.
- `broker`: the vault hosted on rightkit-daemon under a temporary suite starts with its idle lock running; this unsigned process is refused with `forbidden`; `vault.reveal` is not on the CLI list; `lock_now` drops the keys. Not proved here: a signed caller's successful call (needs a signed binary).
