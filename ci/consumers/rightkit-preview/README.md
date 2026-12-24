# rightkit-preview 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-preview` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: public API of the new crate that needs no media or device. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
