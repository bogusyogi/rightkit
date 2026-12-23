# rightkit-elevated-service 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-elevated-service` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: public API of the new crate. It only reaches refusals: a configuration that fails validation, then an unknown
command on Windows, and the Windows-only refusal elsewhere. It installs no service, opens no pipe, writes no file and
runs nothing. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
