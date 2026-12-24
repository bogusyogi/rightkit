# rightkit-stream-server 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-stream-server` by exact registry pin
(`=0.1.0`) with the `server` feature. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: the sidecar entry `server::main` answering `--version` and the supervisor's refusals.
No torrent session is opened and no network is used. Not covered: a live lease or HTTP range read. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
