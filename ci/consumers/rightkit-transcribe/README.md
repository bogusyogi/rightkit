# rightkit-transcribe 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-transcribe` by exact
registry pin (`=0.1.0`). It has no path, Git, workspace or patch dependency and no committed
`Cargo.lock`.

Proof row: public API of the new crate. It writes one file in the system temporary folder and
starts no process, speech service or model. Each check prints an `ok:` line; a failed check prints
`FAIL:` and exits 1.
