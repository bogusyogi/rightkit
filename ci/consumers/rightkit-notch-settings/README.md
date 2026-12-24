# rightkit-notch-settings 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-notch-settings` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

The settings rules that need no file and no desktop: the cadence clamp, the stored words, display ids and the
ask target. The crate is empty off Windows, so elsewhere the example only reports that. Each check prints an
`ok:` line; a failed check prints `FAIL:` and exits 1. Written 24 December 2026; not compiled or run.
