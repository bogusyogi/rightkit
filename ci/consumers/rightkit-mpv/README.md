# rightkit-mpv 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-mpv` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: binary lookup, the launch refusals and, on Windows, the null-handle refusals of
`surface`. Not covered: a running mpv and its IPC channel. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
