# rightkit-webview2

Early, in development. RightKit's copy of `webview2-com` 0.39.1 and `webview2-com-sys` 0.39.1: Rust bindings for the
[WebView2](https://aka.ms/webview2) COM APIs on `windows` 0.62. Windows only; the crate is empty on other systems.

The public API is `webview2-com` 0.39.1's. To switch, rename the dependency:

```toml
webview2-com = { package = "rightkit-webview2", version = "0.0.1" }
```

Its types are distinct from the upstream crates' types, so every crate that passes WebView2 values to another (the
application, `wry`, the Tauri runtime) has to use the same one.

Sources, changes, binaries and licences: `UPSTREAM.md`.
