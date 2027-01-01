# Upstream

Update owner: RightKit merger chat.

Repository: https://github.com/wravery/webview2-rs (MIT, `LICENSE`, copyright Bill Avery; the released crates carry no
licence file, so it was taken from the repository at the `webview2-com` commit below).

| Upstream crate | Version | `.cargo_vcs_info.json` commit | Here |
| --- | --- | --- | --- |
| `webview2-com` | 0.39.1 | `edc2caf886175ccaebe86078c9cfe1ae2a187328` | `src/{lib,callback,options,pwstr}.rs` |
| `webview2-com-sys` | 0.39.1 | `edc2caf886175ccaebe86078c9cfe1ae2a187328` | `src/{bindings,declared_interfaces}.rs`, `build.rs`, binaries |
| `webview2-com-macros` | 0.8.1 | `dffa41a8a46d3f5565eefbff2de57d38d399f158` | two `macro_rules!` in `src/callback.rs` |

## What our consumers use (1 January 2027)

- `wry` 0.58.2: `use webview2_com::{Microsoft::Web::WebView2::Win32::*, *}` in `src/webview2/mod.rs` (glob over both
  levels), among them `Error`, `wait_with_pump`, `CoreWebView2EnvironmentOptions` and completed handlers.
- `tauri-runtime-wry` 2.14.0: `take_pwstr`, `FocusChangedEventHandler`, `ContainsFullScreenElementChangedEventHandler`,
  `ICoreWebView2Controller`, `ICoreWebView2Environment`, `ICoreWebView2_13`.
- `tauri` 2.12.4: `ICoreWebView2Controller`, `ICoreWebView2Environment`.
- `rightkit-tauri-shell`, `rightkit-content-views`, `rightkit-qa-host`, `rightkit-qa`: interfaces and constants from
  `Microsoft::Web::WebView2::Win32` and the `AcceleratorKeyPressed`, `AddScriptToExecuteOnDocumentCreatedCompleted`,
  `CallDevToolsProtocolMethodCompleted`, `ContainsFullScreenElementChanged`, `ContextMenuRequested`,
  `CustomItemSelected`, `DevToolsProtocolEventReceived`, `NavigationCompleted`, `NavigationStarting`,
  `NewWindowRequested`, `PrintToPdfCompleted`, `ProcessFailed`, `ScriptDialogOpening`, `TrySuspendCompleted` and
  `WindowCloseRequested` handlers.
- `rightkit-control`: nothing.

## Removed

- `examples/sample.rs` and its dev dependencies (`serde`, `serde_json`, extra `windows` features).
- The `webview2-com-macros` proc-macro crate, and with it `proc-macro2`, `quote` and `syn`.
- Upstream changelogs and READMEs.

The generated bindings are whole: `wry` glob-imports them, and no mechanical proof of an interface subset was made.
All 88 handlers are kept.

## Changed

- The three crates are one: `webview2_com_sys` paths are `crate` paths.
- Each handler's `#[implement]` struct is written out in `src/callback.rs`; inside a `macro_rules!` body,
  `windows-implement`'s `'found` label does not resolve.
- `#[completed_callback]` and `#[event_callback]` are `macro_rules!` of the same names; each call spells out the
  `_Impl` and `Closure` names the proc macro derived.
- `declared_interfaces` was public in `webview2-com-sys` (never re-exported by `webview2-com`); it is now private and
  built for tests only.
- `IFixedEnvironmentOptions4`'s methods are `get_custom_scheme_registrations` and `set_custom_scheme_registrations`
  (upstream: `GetCustomSchemeRegistrations`, `SetCustomSchemeRegistrations`). Method order, and so the COM vtable, is
  unchanged. None of `wry`, `tauri-runtime-wry` or the RightKit consumers above names them.
- Lint waivers dropped: `non_snake_case` (three in `callback.rs`, one over `options.rs`), `not_unsafe_ptr_arg_deref` on
  the `IFixedEnvironmentOptions4` impl (its methods are `unsafe`), `crosspointer_transmute` (no transmute there), and
  `dead_code` and `non_upper_case_globals` over the bindings (all items are public and all constants upper case).
- `#![cfg(windows)]`, Windows-only dependencies, and `build.rs` returns early for other targets.
- `build.rs` declares `rerun-if-changed`.

## Lint waivers kept from upstream

| Where | Lint | Reason |
| --- | --- | --- |
| `src/lib.rs:5` | `non_snake_case`, `non_camel_case_types`, `clippy::all` | Generated bindings keep the COM names (`CompareBrowserVersions`, `COREWEBVIEW2_COLOR`) and generator code style. |
| `src/options.rs` lines 362, 423, 442, 536, 554, 572, 594, 615, 724 | `clippy::not_unsafe_ptr_arg_deref` | COM out-parameters: the `_Impl` trait signatures in the generated bindings are safe functions taking raw pointers, and the implementations write through them. |

## Binary files

From the Microsoft WebView2 SDK, NuGet package `Microsoft.Web.WebView2` 1.0.3800.47, `build/native/<arch>/`. All nine
were compared byte for byte with that package on 1 January 2027. Its `LICENSE.txt` and `NOTICE.txt` are
`LICENSE-WEBVIEW2-SDK.txt` and `NOTICE-WEBVIEW2-SDK.txt`.

| File | `x64` bytes | `x86` bytes | `arm64` bytes |
| --- | --- | --- | --- |
| `WebView2Loader.dll` | 160880 | 121448 | 146536 |
| `WebView2Loader.dll.lib` | 2916 | 2998 | 2916 |
| `WebView2LoaderStatic.lib` | 10500472 | 10465074 | 10505262 |

MSVC targets link `WebView2LoaderStatic.lib`; other Windows targets link `WebView2Loader.dll`.
