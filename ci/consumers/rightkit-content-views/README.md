# rightkit-content-views 0.1.0 registry consumer

Standalone package outside the RightKit workspace. It depends on `rightkit-content-views` by exact registry pin
(`=0.1.0`) with default features. It has no path, Git, workspace or patch dependency and no
committed `Cargo.lock`.

Proof row: the public API against a `tauri::test` mock app with no window, so no web view is
created and no page is loaded. `build.rs` embeds the Common Controls v6 manifest on Windows.
Not covered: a live child web view, its popups, profiles and origin rule. Each check prints an `ok:` line; a failed check prints `FAIL:` and exits 1.
