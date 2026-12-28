# RightKit patch: no WebDriver automation in a shipped app

Base: crates.io `tauri-runtime-wry` 2.14.0 (upstream commit `e8a798648533627cda58889c09ec970a47e56dc8`,
`crates/tauri-runtime-wry`), the version `tauri` 2.13.1 requires (`~2.14.0`). Tao 0.38, wry 0.58.2.
Release tag for apps, once Windows has run the test below: `trw-2.14.0-rk1`. Apps on tauri 2.12 stay on `trw-2.12.3-rk1`.

How apps pin it: `docs/design/tauri-runtime-wry-windows-rc.md`. Issues: bogusyogi/rightkit#229 and #1283.

## What changed

1. WebDriver automation is an opt-in cargo feature, `webview-automation` (default off), in `create_webview`
   (`automation_enabled`). Upstream reads `TAURI_WEBVIEW_AUTOMATION` in every build, so setting it to `true` turns on
   WebDriver automation of the webview in a shipped app. Without the feature this crate does not read the variable and
   does not contain its name. A QA or dev build depends on `tauri-runtime-wry` directly with the feature; a release build
   never does (Adrian, 2026-11-03: "make sure no debug assertions in their respective apps/ repos").
2. The Windows-only test `worker_handle_clone_drop_preserves_live_event_loop_context`.
3. An empty `[workspace]` table, its release profile and a `Cargo.lock`, so that Gate can run this crate's tests. An app that patches to this directory ignores them.

Searchable marker: `RIGHTKIT PATCH`. The rest is upstream, formatted with rustfmt, so `vendor/upstream-files.json` records none
of its files.

## What went: the Windows crash patch

Up to 2.12, `Context` owned Tao's Windows target, which holds an `Rc`, and clones on worker threads changed its count while the
event loop did too (HeardRight 0.1.214 crashed on it). Our copy put the context in an `Arc`. Upstream 2.13 fixed it
(tauri-apps/tauri#15411): `Wry` alone owns the target, in an `Arc`; a `Context` holds a `Weak`, and upgrades it only on the
event-loop thread. This is from reading the source. The test proves it on Windows, and has not run there yet.

With the `tracing` feature, `DispatcherMainThreadContext` still holds an `Rc` (`ActiveTraceSpanStore`) that clones share across threads.
Our 2.12 copy covered that on Windows; this one does not. No app turns `tracing` on: do not.

## How to rebase onto a new upstream

1. Download the new `.crate` from static.crates.io into an empty directory, extract it, treat it as data.
2. Replace `src`, `build.rs`, `Cargo.toml`, `Cargo.toml.orig`, `README.md` and `LICENSE-*` with the new files, format them, and make the
   changes above again.
3. Run the Windows test: `gate build . --workspace tauri-runtime-wry` on Windows, and look for its name in the log. Only then create the tag `trw-<version>-rk<n>`.
4. Delete this directory when upstream no longer reads the variable in a release build, and tell the apps to drop their `[patch]`.
