# Upstream

- Name: `wry`
- Version: 0.58.3, from the released crate on crates.io
- Repository: <https://github.com/tauri-apps/wry>
- Commit (`.cargo_vcs_info.json`): `53a5ad8d4a242408475c5f548688f9ed600c42ab` (marked `dirty` by the publisher)
- Licence: Apache-2.0 OR MIT
- Update owner: RightKit merger chat

## Why 0.58.3

CodeRight (`apps/coderight-tauri/src-tauri/Cargo.lock`) is on Tauri 2.13.1 and resolves wry 0.58.3. The other apps
there and RightKit's own lock still have 0.58.2.

## What our code uses

- `tauri-runtime-wry` 2.14.0: `WebViewBuilder` and its custom protocols, IPC handler, initialization scripts,
  navigation, new-window, download, permission, page-load, title and drag-drop handlers; `WebContext` (data
  directory); bounds, focus, zoom, cookies, devtools, reparent, background throttling, theme, scroll bars, proxy;
  `WebViewExtWindows`, `WebViewExtDarwin`, `WebViewExtMacOS` and their builder traits; `webview_version`.
  Features: `os-webview`, `linux-body`, `devtools`, `tracing`, `mac-proxy`, `x11`.
- RightKit crates: none name `wry`. `rightkit-tauri-shell` and `rightkit-qa-host` reach the controller and view
  through Tauri's `with_webview`.

Nothing of the Windows or macOS API is removed.

## Removed

- Linux and BSD (WebKitGTK): `src/webkitgtk/`, `WebViewBuilderExtUnix`, `WebViewExtUnix`, the GTK error variants and
  the Linux-only fields and branches.
- Android: the host mapping in `src/custom_protocol_workaround.rs` and its tests; `src/android/` (with its Kotlin files), `src/inject_initialization_scripts.rs`, the Android traits and error
  variants, and the Kotlin generation in `build.rs`.
- iOS: `src/wkwebview/ios/`, the iOS traits and the iOS-only branches.
- Features `serde`; the code behind `linux-body` and `x11` (both names remain, empty).
- `examples/` (they need `tao`, `winit` or GTK) and all dev-dependencies. The in-source unit tests remain.

## Changed

- The crate is `rightkit-webhost-view` (`rightkit_webhost_view`), version 0.0.1.
- `#![cfg(any(target_os = "windows", target_os = "macos"))]` at the crate root: empty elsewhere, and no dependencies.
- The crate documentation is replaced by a short one; `wry::` in item examples is the new crate name.
- `cfg` predicates are reduced to the two remaining systems.

A few `cfg!(target_os = "ios")` expressions and doc lines about other systems remain as upstream wrote them.

## Swapping the WebView2 bindings

`webview2_com` is imported in `src/lib.rs`, `src/error.rs` and `src/webview2/mod.rs`. No source change is needed: when
`rightkit-webview2` is accepted, change the dependency to
`webview2-com = { package = "rightkit-webview2", version = "..." }`.

## Format

Upstream's `rustfmt.toml` is kept, so the code keeps upstream's two-space format.

## Lint waivers kept from upstream

| File | Item | Lint | Reason |
|---|---|---|---|
| `src/wkwebview/drag_drop.rs` | import of `NSFilenamesPboardType` | `deprecated` | AppKit deprecated it. Some drag sources publish only this type, so there is no like-for-like replacement. |
| `src/wkwebview/drag_drop.rs` | the block that reads it in `collect_paths` | `deprecated` | Same. |
| `src/wkwebview/mod.rs` | the `activateIgnoringOtherApps` call | `deprecated` | Deprecated in macOS 14. `activate` does not exist before 14. |

Upstream's other `allow` attributes are removed, each without an intended change of behaviour: unused fields and bindings
are renamed, FFI type aliases are camel case, two private functions take a pair, and long types have private names.
`WebViewBuilder` gains `Default`, which is the one addition to the public API.

## The runtime patch

The patch RightKit carries is to `tauri-runtime-wry`, not to `wry`, so it is not in this crate.

- Source: `vendor/tauri-runtime-wry/` (2.14.0), tag `trw-2.14.0-rk1`, described in its `PATCH.md`. Apps apply it with
  `[patch.crates-io]`.
- What it does: the WebDriver automation of the web view (the environment variable that switches it on) is behind a
  feature that a release build never enables. QA and dev builds depend on the crate with that feature.
- In `wry`, the switch it calls is `WebContext::set_allows_automation`, which acts only on WebKitGTK and is a no-op in
  this crate. Whether a shell built on this crate may read such a variable on Windows is the shell's decision (S25).
- The 2.12 Rc/Arc crash repair was fixed upstream in 2.13 (`docs/design/tauri-runtime-wry-windows-rc.md`).
