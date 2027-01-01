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

- `lib.rs`: the crate is empty unless the target is Windows or macOS.
- API difference from tao: the deprecated `modifiers` field is gone from `WindowEvent::{CursorMoved, MouseWheel,
  MouseInput}` (use `WindowEvent::ModifiersChanged`, still emitted as before). wry 0.58.3, tauri-runtime-wry 2.14.0
  and RightKit's crates do not match these variants' fields.
- Lint waivers removed where the cause could be fixed (preflight G30): dead code deleted, names and lifetimes
  tidied. Kept ones are listed below.
- `tao::` in doc comments is `rightkit_webhost_window::`.
- Manifest: dependencies are target-specific; `windows` comes from the workspace (0.62) with tao's features added.
- `rustfmt.toml`: two-space indent, as upstream's sources are written.

Inline `cfg` branches for removed systems in shared files are left as upstream wrote them; they are not compiled.

## Lint waivers kept from upstream

Paths are under `src/`.

Names fixed by the OS (or public API), not renamed:

| Where | Lint | Why the name is fixed |
|---|---|---|
| `event_loop.rs:166` | `non_upper_case_globals` | public `ControlFlow::Poll`, `Wait`, `Exit` |
| `platform_impl/macos/dock.rs:1` | `non_snake_case`, `non_upper_case_globals` | ApplicationServices function, field and constant names |
| `platform_impl/macos/ffi.rs:7` | `non_upper_case_globals` | Apple constant names (`kIO...`, `kUC...`, `kTIS...`) |
| `platform_impl/macos/ffi.rs:50`, `:60` | `non_snake_case` | Carbon `TISGetInputSourceProperty`, `UCKeyTranslate` |
| `platform_impl/windows/util.rs:286` | `non_snake_case` | Win32 `AdjustWindowRectExForDpi` signature (`dwStyle`, `bMenu`) |
| `platform_impl/windows/util.rs:312`, `:318`, `:324`, `:330`, `:337`, `:344`, `:351`, `:358`, `:367`, `:374`, `:381`, `:388`, `:395` | `non_snake_case` | Win32 function and macro names |
| `platform_impl/windows/util.rs:499` | `non_snake_case` | binding named as Win32 `GetSystemMetricsForDpi` |
| `platform_impl/windows/dpi.rs:5` | `non_snake_case` | bindings named as the Win32 DPI functions |
| `platform_impl/windows/dark_mode.rs:4` | `non_snake_case` | Win32 and uxtheme names |
| `platform_impl/windows/event_loop.rs:5` | `non_snake_case` | Win32 names |
| `platform_impl/windows/drop_handler.rs:113` | `non_snake_case` | COM `IDropTarget` methods and parameters |

Kept so the public type stays as it is:

| Where | Lint | Reason |
|---|---|---|
| `platform_impl/windows/icon.rs`, `WinIcon::from_handle` | `clippy::arc_with_non_send_sync` | `WinIcon` is `Send` and not `Sync`. Silencing this in code means `Rc` (unsound with that `Send`) or asserting `Sync`, which changes what the public `Icon` promises |

Deprecated OS calls whose replacement is not a like-for-like change (newer macOS only, or a different signature):

| Where | Call |
|---|---|
| `platform_impl/macos/app_state.rs:294` | `activateIgnoringOtherApps` (`activate` needs macOS 14) |
| `platform_impl/macos/window_delegate.rs:612` | `activateIgnoringOtherApps` |
| `platform_impl/macos/window_delegate.rs:121` | `setWantsBestResolutionOpenGLSurface` |
| `platform_impl/macos/monitor.rs:257` | `CVDisplayLink` |
| `platform_impl/macos/util/cursor.rs:128` | `dictionaryWithContentsOfFile` |

## Not changed, and it matters

Window class names (`Tao Thread Event Target` and the others) and the Objective-C class names declared on macOS are
upstream's. A program that links both this crate and `tao` therefore has two owners of one name. A consumer must
replace every `tao` in its dependency graph, including the one under Tauri's runtime.
