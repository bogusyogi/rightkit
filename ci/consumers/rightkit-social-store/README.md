# rightkit-social-store 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-social-store` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

It also pins `rightkit-db` (`=0.5.13`) with `bundled`: the store crate selects no SQLite backend, so
the application does. No database is opened and nothing is written.

Proof row: public API of the new crate. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
