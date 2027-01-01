# Upstream

- Name and version: tao 0.38.1 (released crate)
- Repository: https://github.com/tauri-apps/tao
- Commit (`.cargo_vcs_info.json`): 313d3d9fa91af99e9bbf049a28c22e264c5d6a83 (marked `dirty: true` upstream)
- Licence: Apache-2.0 (`LICENSE`, `LICENSE.spdx`, per-file headers kept)
- Update owner: RightKit merger chat

0.38.1 rather than RightKit's locked 0.38.0: CodeRight's app lock
(`apps/coderight-tauri/src-tauri`) resolves tao 0.38.1 with tauri 2.13.1.

## What is used

- wry 0.58.2: tao is a dev-dependency; the `tao::` paths in its sources are `android_binding`, the Unix
  `WindowExtUnix` and `EventLoop`/`WindowBuilder` in examples.
- tauri-runtime-wry 2.14.0 (`default-features = false`, `rwh_06`): `dpi`, `event`, `event_loop`, `monitor`,
  `window` (`Window`, `WindowBuilder`, `WindowId`, `Icon`, `ResizeDirection`, `WindowSizeConstraints`),
  `platform::run_return`, `platform::windows`, `platform::macos` (also the Unix, Android and iOS traits, for the
  platforms removed here). Its `x11` and `dbus` features forward to tao's and are Linux only.
- RightKit crates: no `tao::` path. `rightkit-child-process-core` recognizes the event loop's wake window.
- Own shell (PLAN.md S25): window lifecycle, event loop, focus, scaling, keyboard and input methods, drag. All of
  tao's Windows and macOS code is kept for it.

## Removed

- Linux/BSD (GTK), Android and iOS: `platform_impl/{linux,android,ios}`, `platform/{unix,linux,android,ios}.rs`
  and their `mod` lines. With them `tao-macros` (used only by `platform::android`), so no second crate is needed.
- Features `x11`, `dbus`, `serde`, `rwh_04`, `rwh_05`, with the code under `serde`, `rwh_04` and `rwh_05`.
- Examples and their dev-dependencies. Upstream's unit tests in `src` are kept.

## Changed

- `lib.rs`: the crate is empty unless the target is Windows or macOS; `#![allow(clippy::all)]`.
- `tao::` in doc comments is `rightkit_webhost_window::`.
- Manifest: dependencies are target-specific; `windows` comes from the workspace (0.62) with tao's features added.
- `rustfmt.toml`: two-space indent, as upstream's sources are written.

Inline `cfg` branches for removed systems in shared files are left as upstream wrote them; they are not compiled.

## Not changed, and it matters

Window class names (`Tao Thread Event Target` and the others) and the Objective-C class names declared on macOS are
upstream's. A program that links both this crate and `tao` therefore has two owners of one name. A consumer must
replace every `tao` in its dependency graph, including the one under Tauri's runtime.
