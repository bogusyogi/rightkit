# rightkit-media-library 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-media-library` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: history, watchlist, progress and search on a database in a temp directory, with no
credential store, so no TMDB request is made. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
