# rightkit-mail-store registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-mail-store` by exact registry pin
with default features. It has no path, Git, workspace or patch dependency and no committed `Cargo.lock`.

Proof rows: safety vocabulary and schema; encrypted open (one key minted for an absent file), rekey with the
previous key retained, the three interrupted-rotation states, refusal without a key, and the held-work API. The
key store is in memory; the database is in a temp directory removed on exit. `guard` and `clear_account` are not called.

Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1. No network, no OS keychain, no real
user data.
