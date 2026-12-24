# rightkit-creator-acquisition 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-creator-acquisition` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

It also pins `rightkit-social-publish` (`=0.2.2`), whose `Scope` names a channel.

Proof row: public API of the new crate. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
