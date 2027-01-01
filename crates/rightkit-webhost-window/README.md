# rightkit-webhost-window

Early, in development.

Window creation and the event loop for Windows and macOS: RightKit's trimmed copy of
[tao](https://github.com/tauri-apps/tao) 0.38.1. The public API of what remains is tao's, so a consumer switches by
renaming the dependency:

```toml
tao = { package = "rightkit-webhost-window", version = "..." }
```

On every other system the crate is empty.

Do not link this crate and `tao` into one program: both declare window and Objective-C classes of the same names.

Apache-2.0, as upstream (`LICENSE`, `LICENSE.spdx`). What was removed and changed: `UPSTREAM.md`.
