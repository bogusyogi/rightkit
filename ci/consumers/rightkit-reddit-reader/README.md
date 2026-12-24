# rightkit-reddit-reader 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-reddit-reader` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

It also pins `rightkit-social-publish` (`=0.2.2`), whose `Scope` and `ChannelLookup` a host names to
implement `ReaderPort`. The host here refuses its endpoint, so nothing is sent.

Proof row: public API of the new crate. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
