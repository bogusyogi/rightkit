# rightkit-stream-server 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-stream-server` by exact registry pin
(`=0.1.0`). It has no path, Git, workspace or patch dependency and no committed `Cargo.lock`.

Proof row: the supervisor's refusals. No sidecar is started and no network is used. Not covered: a live lease. Each
check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
