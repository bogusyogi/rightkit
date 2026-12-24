# rightkit-video-gen 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-video-gen` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: request parsing and engine lookup of the public API. Each check prints an `ok:` line; a failed
check prints `FAIL:` and exits 1. Does not prove: generation, assembly or recovery against an engine.
