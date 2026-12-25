# rightkit-tauri-shell

Shared Tauri shell for desktop applications. It owns hardened webviews (`HardeningScript`, navigation and popup policy), window state, the native menu and tray, single-instance arbitration, deep links, autostart, rich clipboard, notifications, a watchdog, presence, and optional engine sidecar wiring. Its entry point is `Shell::builder(app_id).build().plugin()`, with lower-level modules public.

**Use it** in a Right Suite Tauri app's native host, so every app gets the same shell behavior.

**Do not use it** outside a Tauri 2 application, or as a replacement for an app's own invoke handlers and product logic. Choose one plugin entry point per app.

## Features

macOS applications locked to Tauri 2.11 must enable `tauri/macos-private-api` in their macOS dependency to compile the window transparency builder. Tauri 2.12 exposes this builder without that feature.

| Feature | Default | Pulls in | Effect |
|---|---|---|---|
| `engine` | off | `rightkit-job-queue` (optional; `rightkit-child-process` is an unconditional dependency) | Engine sidecar wiring over `rightkit-job-queue` `EngineClient`. Opt in; it pulls `rightkit-job-queue` (db, time, uuid). |
| `viewer` | on | nothing | The document-viewer surface: `preview`, `stream`, `site`, `print` and `content_webview` with `preview_protocol`, `stream_protocol`, `site_protocol`, the `rk_shell_stream_grant`, `rk_shell_site_*`, `rk_shell_print` and `rightkit_preview_*` commands, `ContentProfile`/`ContentWebviewSpec`, and the preview-document caller refusal. An app with `default-features = false` must add `viewer` to keep them. |
| `wv2-0_38` | off | `windows` 0.61, `webview2-com` 0.38 | Windows types for apps locked to Tauri 2.11. Use `default-features = false, features = ["wv2-0_38"]` & retain other selected features. |
| `wv2-0_39` | on | `windows` 0.62, `webview2-com` 0.39 | Windows types for Tauri 2.12; default since 0.5.0. Enabling both selects 0.39. |
| `content-devtools` | off | `tauri/devtools` | Required by `DevToolsPolicy::ContentOnly`. Only an app on the `right-release` allow-list (as defined by release policy) may ship it; see "DevTools policy". Never a default feature. |
| `host-services` | off | `rightkit-app-settings` 0.3.0 | Shared host services (`src/host/`): settings bridge, write-only API-key slots, legal receipt, and the `HostCallerPolicy` that gates them. Adds the `rightkit_settings_*`, `rightkit_secrets_*`, `rightkit_legal_receipt_*` and `rightkit_preview_*` commands. |
| `app-update` | off | `rightkit-app-update` 0.1.0 | Boot probation after an update and the allowlisted fetch bridge as host commands (`rightkit_boot_status`, `rightkit_boot_stage`, `rightkit_boot_ok`, `rightkit_boot_begin`, `rightkit_app_update_fetch`), behind `ServiceId::APP_UPDATE` (`HostServicesBuilder::app_update`). Implies `host-services`. |
| `logs` | off | `rightkit-logs` 0.3.4 | Renderer log commands `rightkit_logs_write`, `rightkit_logs_collect`, `rightkit_logs_clear`, `rightkit_logs_tail`, `rightkit_logs_clear_named`, `rightkit_logs_reveal` (`src/logs_commands.rs`). `LogsConfig::clear_sources` makes clear cover the app's other logs, and `LogsConfig::settings` fills the bundle's `metadata.settings` (see Logs below). |
| `crash` | off | `rightkit-crash` 0.3.4 (`window-errors`) | `watchdog::crash_capture` and `CrashCaptureOptions`: a stall capture that writes a crash report through `rightkit-crash`. Also `rightkit_crash_window_error`, the renderer error sink (`src/crash_commands.rs`), with or without `host-services` (see Crash below). |
| `models` | off | implies `host-services`; `rightkit-models` 0.5.0 | Native model store commands `rightkit_models_list`, `_install`, `_cancel`, `_remove` (`src/host/models.rs`). IPC accepts only a declared model id. |
| `pdf-host` | off | implies `host-services`; `rightkit-pdf` 0.3.3 (`host`) | Native PDF view: seven `rightkit_pdf_*` commands (`src/pdf_host.rs`). PDFKit on macOS; `unsupported` on other platforms. |
| `license` | off | implies `host-services`; `rightkit-license` 0.2.4 (`update-auth`) | The `rightkit_license_*` commands (status, activate, refresh, deactivate, request_trial, link_request, link_redeem, retry_pending_releases; the last needs `LicenseHostService::with_release_queue`) and, behind `ServiceId::ACCOUNT` (`HostServicesBuilder::account_client`), the nine `rightkit_account_*` commands. The views they return carry no token, key or device id. |
| `update` | off | implies `host-services`; `tauri-plugin-updater` =2.10.1, `reqwest` 0.13.5, `sha2`, `tokio` | Native updater: five `rightkit_update_*` commands (`src/update.rs`). |
| `background-update` | off | `tauri-plugin-updater` >=2.10.1, <3; `tokio` (`macros`, `time`) | Native metadata-check cadence, manual checks & cached status (`background_update`). Independent of `update` & `host-services`. |
| `update-license` | off | implies `update` and `license`; `url` | Binds each update to the licence captured at check (`LicenseAuthority`). |
| `overlay` | off | `rightkit-overlay` 0.2.0 | Always-on-top, no-activate overlay host (`src/overlay_host.rs`). |
| `app-lock` | off | implies `host-services`; `rightkit-credentials` 0.4.0 (`os-auth`) | Native OS-auth app lock: `rightkit_app_lock_*` commands over Windows Hello / macOS LocalAuthentication, caller-gated, fail-closed (`src/app_lock.rs`, `src/host/app_lock.rs`). Local unlock never grants remote approval, PIN or signing authority. |
| `qa-probes` | off | none | Development and QA builds only: QA control-command helpers (`clipboard::qa` private-pasteboard staging, `frameless::button_frames` traffic-light probe). Compiled only with this feature; a release build must not enable it. Never a default feature. It does not enable DevTools inspection. |

Mismatched `wv2` features put two copies of `windows` or `webview2-com` beside Tauri's, and `cast()` then fails. With `default-features = false`, enable exactly the feature that matches the app's Tauri version.

## Host services, updater and licence (0.5.0)

With `host-services` (and `license`, `update`, `logs`, `models`, `pdf-host`, `crash` as needed), the shell registers settings, API-key, legal-receipt, licence, update, log, model, PDF and renderer-error commands. An app lists them through `rightkit_tauri_shell::handler![...]`, and the installed host caller policy decides which windows may call them. Until the app installs the service it needs, its commands answer `permission_denied` or `unsupported`.

`LegalReceiptService::with_fallible_legacy_import` accepts an app-bound reader returning `Result<Option<LegalRecord>, HostError>`. It retries read or native-store failures, imports a well-formed historical record atomically when the native document is missing, and reports it as historical unless version and document hash match the current manifest. The caller verifies the legacy source belongs to the app; an existing native document wins.

The native updater verifies minisign signatures, accepts only https URLs with no redirects, refuses downgrades, and ties each update to the licence binding captured at check. Licence views never carry a token. The shell's own `rk_shell_*` commands are checked against the caller policy only after the app enables `HostServicesBuilder::guard_shell_commands`. Full list and file references: `CHANGELOG.md`, 0.5.0.

## Window presentation & tray state

`hub_window` builds hidden windows through `windows::builder`, then reveals requested visible windows through shell policy. `show_only`, `show_and_focus`, `unminimize` & macOS order/focus helpers take `RevealSource`; forbidden reveals stay hidden & background reveals avoid activation. Hosts supply `WindowBuild`, `SurfaceSize`, `WorkAreaFit`, `macos::TitlebarPolicy`, event sink & callbacks. Rendering hooks, `PillOrigin` & `retire_overlay` cover hidden-window lifecycle. `hub_window::morph` provides bounded frame/timing constructors & host-selected easing; native Windows anchor morphs require `overlay`.

`tray_state::IconSet` selects host-named state icons from bundle resources or beside executable. Reads use one no-follow handle with a 1 MiB cap; PNG/ICO dimensions are limited to 256 pixels per side & 65,536 pixels before those bytes decode. `TrayAlert` changes tooltips; `listen_clicks` pairs with `tray::LeftClick::Emit` & returns an event id for host cleanup. Feature defaults stay unchanged.

## Relaunch & launch origin

`relaunch::Protocol::new("--myapp-update-relaunch-helper")` defines reserved helper arguments. Call `relaunch::dispatch(&protocol)` before Tauri or single-instance setup; exit with its returned code when present. Native hosts call `relaunch::relaunch_self(&app, &protocol, reason, marker)` to spawn this executable's helper, release single-instance claims & request Tauri shutdown; the helper is spawned first & must say that it runs, so one that cannot start or ends at once is an error & the app stays open; with the quit drain on, the claims are released only when the app leaves, after the drain, & a cancelled quit stops the helper. `spawn(&protocol)` only spawns that helper. Requesting process & helper must use identical prefixes. The helper continues when the old process exits; its default wait limit is 180 seconds, above the longest quit drain, & a shorter one is raised to it; `parent_wait(Duration)` & `event_sink(fn(&str, &str))` customize it. When the app does not open again the helper retries, then shows a message, tries again when it is closed & last names the path to open by hand; `failure_text(fn(&ReopenFailure) -> String)`, set on the protocol given to `dispatch`, supplies the app's words.

Windows waits on a retained process handle; macOS polls parent PID. After timeout, replacement launches anyway. macOS `.app` bundles use `/usr/bin/open -a`; other executables launch directly through `rightkit-child-process`. Other platforms return `Unsupported`. No caller-selected launch target or forwarded argv is accepted.

`launch_origin::StartupGate::new(login_arg)` defers heavy work for macOS login launches. Call `wait(skip_before_marker, skip_after_marker)` from a background thread. Public policy fields select boot window, polling interval, normalized load threshold, hard ceiling, slow-event threshold, optional restart marker & event sink. Defaults are 60 seconds, 2 seconds, 1.5, 20 seconds & 15 seconds respectively. Both skip callbacks precede load polling; restart marker consumption falls between them. Elsewhere, `wait` returns immediately.

`is_login_launch(args, uptime, login_arg, boot_window)` & `consume_marker(path)` are available everywhere; `seconds_since_boot()` & `normalized_load_average()` are macOS-only. Markers are best-effort startup hints, never authorization. Pass only an app-owned marker path from trusted native code; successful deletion consumes it once. Helper arguments never supply marker paths.

## Start-up order

`boot::begin(options, before_claim, claim)` runs the DevTools process-start guard, applies `BootOptions::webview_profile` (Windows only), runs `before_claim`, then runs `claim`. Call it before the database, any webview and any thread that reads the environment; run a private worker before it. A refused guard returns an error and runs nothing else.

`claim` is the app's own claim call (`instance::arbitrate`, `single_instance_host::claim_or_exit_with` or another), so its service name and failure policy are the app's. `claim_instance: false` (an automation build) skips only the claim. `Boot::claim` holds what the claim returned; keep it for the whole run. `Boot::webview_profile` reports whether the profile was applied, and the app decides if a failure matters.

`begin` does not read launch arguments. The shell plugin delivers the first launch's arguments, so an app using the plugin must not also call `open_url::capture_launch_args`.

The plugin also makes its own instance claim by default. An app that claims through `begin` must set `.single_instance(false)` on the shell builder in every build. Otherwise the second claim can find this process's own claim and exit the app. `claim_instance: false` does not turn the plugin's claim off.

`single_instance_host::claim_or_exit_with` gives its callback the second launch's arguments and folder. They are untrusted input. The callback runs on a service thread, possibly before the claim returns, and the second launch waits for it, so only queue the message. Several launches can arrive during start-up: append each to a bounded app-owned queue and drain it in order once setup has the `AppHandle`. `ForwardedLaunch` keeps only the latest payload. URLs can go straight to `open_url::deliver_second_instance`.

While an older plugin-based copy is running, two new copies started at once can lose one launch's arguments.

## Platform support

- macOS: native notifications and presence through `objc2` and related crates; `cfg(target_os = "macos")` in `src/` (for example `notify.rs`, `presence.rs`, `frameless.rs`).
- Windows: WebView2 types through the `wv2` features; native toasts through `rightkit-notifications`; `cfg(windows)` in `src/`.
- Linux: this README does not describe Linux-specific behavior. Open-URL delivery on Linux depends on the `.desktop` MIME entry (see Standalone open-URL hook).

Published version: see `INDEX.md` at the repository root. See `CHANGELOG.md`; the version sections below record additions by version.

## Example

Illustrative; not compiled as a doctest. The compiled references are `tests/policy.rs` (policy decisions) and the `example-app/` Tauri project in this crate.

## Windows

- Generation: `src/lib.rs` re-exports one `windows` and `webview2-com` pair as `crate::winapi`. `wv2-0_38` selects windows 0.61 and webview2-com 0.38. `wv2-0_39` selects 0.62 and 0.39 (default since 0.5.0). Enabling both picks 0.39. With neither, the crate fails with `compile_error!`. Apps locked to Tauri 2.11 use `default-features = false, features = ["wv2-0_38"]` & retain other selected features (such as `"engine"` for the sidecar).
- The Cargo.toml comment ties 0.38 to Tauri 2.11 and 0.39 to Tauri 2.12. The Tauri lock versions are not checked here: the example app's `Cargo.lock` is stale and records rightkit-tauri-shell 0.2.0 (`example-app/Cargo.lock:2692`; the crate is 0.3.0).
- WebView2 hardening (`src/harden.rs`, `windows_impl`): sets status bar, zoom control, pinch zoom, swipe navigation and browser accelerator keys (F5, Ctrl+R, Alt+Left, F12). It registers `ContextMenuRequested` through `ICoreWebView2_11`. That handler suppresses the menu unless the target is editable and `allow_editable_menu` is set.
- Idle (`src/idle.rs`): `ICoreWebView2_3::TrySuspend` and `SetIsVisible` on the controller.
- Clipboard (`src/clipboard.rs`): `OpenClipboard` with 10 retries at 20 ms. Reads `CF_UNICODETEXT`, `HTML Format`, `PNG`, `CF_HDROP` (file lists through `DragQueryFileW`) and `CF_DIB`. A write owns the clipboard through a message-only window, because `SetClipboardData` fails after `EmptyClipboard` with a NULL owner. `ClipboardOptions::image_preference` chooses `PNG` first (default) or `CF_DIB` first for the typed image.
- Notifications: delivery by `rightkit-notifications` (WinRT toasts on Windows), as described below.
- Registry and shell: autostart reads and writes `HKCU\...\CurrentVersion\Run` through `reg.exe`. Scheme registration writes under `HKCU\Software\Classes` through `reg.exe`. Both use `CREATE_NO_WINDOW`. `opener` launches `rundll32.exe url.dll,FileProtocolHandler`.
- Single instance uses the rightkit-daemon named pipe (`src/instance.rs`). Broker entropy comes from `SystemFunction036` in advapi32 (`src/broker.rs`).
- Dependencies: `windows_061`/`windows_062` and `webview2_com_038`/`webview2_com_039` are optional. They enable Win32 features `Win32_Foundation`, `Win32_System_Com`, `Win32_System_DataExchange`, `Win32_System_Memory`, `Win32_System_Ole`, `Win32_UI_Shell` and `Win32_UI_WindowsAndMessaging`. Consumers select only a `wv2-*` feature.
- Caveat: `harden.rs`, `clipboard.rs` and `idle.rs` are `cfg(windows)` code and are not compiled or exercised on the macOS host (`src/idle.rs:9`). The clipboard backend has not been run against a live Windows clipboard, so verify copy and paste on a Windows machine before relying on it.

## DevTools policy

App UI & shell DevTools are denied in every build. Only hosts authorized by release policy may inspect explicitly registered, IPC-isolated opened content. Product authorization & original owner wording live in release policy documentation outside this crate.

API summary: `src/devtools.rs` (`OWNER_DECISION`). Its text is a general policy summary; authorization remains in the release allow-list. Written, unverified: nothing here was compiled or run; the macOS and Windows calls are the uncertain part.

### API

- `DevToolsPolicy::Denied` (the default) and `DevToolsPolicy::ContentOnly` (exactly two values). `Shell::builder(id).devtools_policy(..)`.
- `ContentWebview::new(label, window_label).capability(json)...app_acl_manifest(true)` and `Shell::builder(id).content_webview(..)` register a webview that renders opened content. Registration is refused (typed `DevToolsError`, startup fails, loud stderr line) when: the policy is `Denied`; the `content-devtools` feature is not compiled; the label is the main webview (never allowed); a supplied capability document applies to the content webview by webview label or by the label of its parent window and grants permissions; a capability document cannot be parsed; the app did not attest an application ACL manifest.
- `devtools::guard_process_start()` runs when the plugin is built and may be called first in `main`. `devtools::open_content_devtools(app, label)` is the only path to an open inspector and refuses anything but a registered content webview. `devtools::ContentInspector` (feature `viewer`) shows one registered preview document at a time in such a window and opens its inspector.
- The old `Devtools` enum and `Hardening::devtools` are removed: there is no "on" and no "debug builds" any more.
- The policy is not a `Module`: opting out of `Module::JsHardening` does not opt out of it.

### What each layer blocks

| Layer | macOS (WKWebView) | Windows (WebView2) |
|---|---|---|
| Per webview, native | `isInspectable = false` (macOS 13.3+, guarded by `respondsToSelector`) and the private `developerExtrasEnabled` preference set to false explicitly, on every webview the shell sees, including debug builds. This removes Safari Develop attach, "Inspect Element" and WebKit's Cmd+Opt+I handler. `close_devtools` runs first where Tauri has one. | `AreDevToolsEnabled = false`, read back; when it cannot be set or still reads on, the webview is closed and `DevToolsError::NativePolicyNotApplied` is reported (`apply_native` returns it when Tauri ran the native step at once; a caller off the main thread gets it as "not run yet" and a later failure is printed). One `AcceleratorKeyPressed` handler per webview stops exactly the keys the active rules name: F12, Ctrl+Shift+I/J/C and Ctrl+U in a denied webview; F5, Ctrl+R and Ctrl+Shift+R only with the hardening's `block_reload`; Alt+Left/Right and the back/forward keys only with `block_history_nav`; Ctrl with plus, minus or zero only with `block_zoom`. Browser keys are never turned off as a whole, so Ctrl+P and Ctrl+F always pass. A `ContextMenuRequested` handler removes every menu item whose name contains "inspect" from every menu, including the editable-field menu the hardening keeps. Each webview has one handler of each kind, however often it becomes ready. |
| Page script | F12, Ctrl+Shift+I/J/C, Cmd+Opt+I/J/C/U, Ctrl+Alt+I/J/C/U cancelled in every frame of every non-content webview (matched by `KeyboardEvent.code`, so Option-letter dead keys do not slip through). | Same. |
| Process start | Refuses a launch argument that enables remote debugging. | Same, plus: removes the WebView2 additional-browser-arguments and script-debugger-pipe environment variables from the process; refuses to start when the `AdditionalBrowserArguments` machine or user policy (HKLM in the 64-bit and the 32-bit registry view, HKCU) injects a debugging switch, or when one of those keys exists and cannot be read. The keys are read through the registry API; no program is started for it. Only a key that does not exist counts as "no policy". |
| After creation | none | A fresh `DevToolsActivePort` file in the app's local or roaming data folder (or its `EBWebView`) means a debugging port is open: the process logs and exits 1. The folders looked in are the app's local and roaming data, the folder a `UserDataFolder` policy names for this program, the folder the WebView2 user-data environment variable names, and any folder the app registered with `devtools::register_user_data_dir` (needed when a webview is given its own `data_directory`). Checked when a webview becomes ready and once more when the first page has finished loading. |

### What cannot be blocked

- **Windows machine policy.** WebView2 appends policy and environment arguments to whatever the app passes (Microsoft's WebView2 documentation; not fetched or checked in this repository), so an explicit argument string cannot override them. The environment variable is process-local and is removed. The registry policy is not ours: the shell detects it at startup and refuses to run. An administrator can still write the key after the check; the port-file tripwire is the second line. Elevated host apps ignore the environment variable (Microsoft's WebView2 documentation; not fetched or checked in this repository), so this matters most for non-elevated apps.
- **A debugger attached to the process** (lldb/Visual Studio, `get-task-allow`, Time Travel Debugging) and **UI automation / accessibility** are outside "DevTools" and outside this crate. The hardened runtime and signing checks in `right-release` are the control for the macOS entitlement.
- **macOS before 13.3** has no `isInspectable`; only the `developerExtrasEnabled` preference and the absence of `get-task-allow` apply.
- **The user's own `WebKitDeveloperExtras` default** is overridden by the explicit per-webview preference; this ordering is unverified.
- Linux is not covered by native settings (Tauri on Linux is not a supported Right target).

### ContentOnly

`ContentOnly` makes only registered content webviews inspectable: `isInspectable = true` + `developerExtrasEnabled = true` (macOS); `AreDevToolsEnabled = true` with a context menu trimmed to the Inspect item, accelerator keys still off, so the inspector is opened from that item or from `open_content_devtools` (Windows). The shell's DOM, Console and Sources are never reachable because the shell is a different WKWebView / CoreWebView2 whose own setting stays off.

Iframes: inspection of an iframe alone cannot be granted. On both platforms the inspector attaches to a whole webview, so a page whose content is an iframe in the app UI webview would make the UI inspectable. Content must live in its own webview.

### Adoption

- Every app: nothing to call. Do not enable Tauri's `devtools` feature, do not use `Devtools::*` (removed), do not create webviews with `.devtools(true)`.
- An app that created webviews itself: they pass through `on_webview_ready` like any other and are denied.
- Release-authorized hosts only: enable `content-devtools`, `devtools_policy(ContentOnly)`, register each content webview, declare an application ACL manifest in `build.rs`, scope its capabilities with `webviews` (not `windows`) and set `"devtools": "content-only"` in its `right-release` config.
- `right-release` refuses `devtools` in a release or update build for any app that is not allow-listed (`packages/release/devtools-policy.json`).

### Development builds

There is no development-build hole and no `dev-inspect` cargo feature: it was removed, `DEV_INSPECT_COMPILED` is always `false`, and `build_gate_with` ignores its historical `dev_inspect` argument (`src/devtools.rs:23-27,60-62`). `Denied` / `ContentOnly` apply exactly as above in every build profile. `DEV_INSPECT_MARKER` text stays only so release scanning can still refuse binaries built from older sources. `qa-probes` does not enable inspection.

- **The pipe form of remote debugging leaves no port file.** Started with the remote-debugging *pipe* switch, a browser takes its debugger over inherited handles: it opens no port and writes no `DevToolsActivePort`, so the tripwire above cannot see it. The switch is refused where it can be seen (the process's own arguments, the `AdditionalBrowserArguments` policy, the scrubbed environment variables). A parent process that starts the browser itself with that switch is outside what this crate can detect.
- **`BrowserExecutableFolder` policy (Windows).** A machine or user policy that makes WebView2 start a browser from another folder for this program is refused at start (`DevToolsError::BrowserRuntimeRedirected`): that browser may be built to do anything. Matched value names: `*` and this program's executable file name, compared without regard to case; every other name belongs to another program and is ignored. The environment variable of the same purpose, `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER`, is refused the same way when it is set in the process environment at start.
- **WebView2 environment variables (Windows).** Inspected at start: the additional-browser-arguments variable and the script-debugger-pipe variable (both removed from the process), `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` (refused when set), `WEBVIEW2_USER_DATA_FOLDER` (left in place; the folder it names is watched by the port-file tripwire). Knowingly not inspected: `WEBVIEW2_RELEASE_CHANNEL_PREFERENCE` and the other channel-selection variables, which choose among Microsoft's own runtimes.
- **No build stands the guards down:** `guard_process_start` scrubbing, debugging-argument and registry-policy refusal, and the `DevToolsActivePort` tripwire run in development, QA and release builds alike. An app feature that names `rightkit-tauri-shell/dev-inspect` no longer resolves, because the feature does not exist (`tests/devtools_policy.rs` asserts this).

## Hidden hosts: never_show, reopen opt-out, idle options

- `Shell::builder(..).never_show(true)` and `.never_show_env("RIGHTKIT_QA_NATIVE_REAL")`: the shell shows,
  unminimises and focuses nothing under any event, and macOS runs Prohibited from plugin setup. Every
  reveal path goes through `lifecycle::reveal_mode`; the host's own direct window calls are outside it.
- `.reveal_on_reopen(false)` (or `ShellPlugin::builder().without(Module::RevealOnReopen)`): Dock reopen and
  opened URLs no longer reveal; links still deliver.
- `never_show_env(name)` counts only `1`, `true`, `yes`, `on` (case-insensitive, exact); other values are off.
  `never_show_env_value(name, "token")` matches that exact value only.
- Idle ordering (Windows): suspend = `SetIsVisible(false)` then `TrySuspend`, skipped if the hide failed;
  resume = `Resume` then `SetIsVisible(true)`, skipped if the resume failed; failures reach
  `webview_idle_on_error` and are retried on the next resume; resume does nothing if this shell did not hide
  or suspend. `webview_idle_on_transition(|t| ..)` logs real suspends and resumes with elapsed time;
  `idle::note_minimized_after` takes a per-minimise delay.
- `.webview_idle_options(IdleOptions { start_on_minimize: true, controller_hide: ControllerHide::OnTimer,
  events: IdleEvents::NativeSuspendOnly, ..Default::default() })`. Defaults match `webview_idle(30 s)`.
- `IdleOptions::default().suspend_after_with(|| Some(read_delay()))` reads the suspend delay at each hide (`None` or a panic uses the fixed `suspend_after`).
- `IdleOptions::default().on_minimise(true)` (`IdleTrigger::Minimised`): idle only when the window is minimised (Windows: `SetIsVisible(false)` then `TrySuspend`, restore is `Resume` then `SetIsVisible(true)`); a tray hide does not start it. For a single-web-view app; macOS and Linux get the event only.
- `lifecycle_only` leaves `ShowOnReady` and the cache repair off unless the host calls `show_on_ready(true)` /
  `repair_cache(true)`.

## Also (0.3.0, host-decided lifecycle)

- Quit drain: `quit_drain(true)` / `quit_drain_bound(d)`; the renderer (`@rightkit/tauri-shell` 0.1.1) answers
  `rightkit-shell://quit-requested` and calls `rk_shell_finish_quit`. Default bound 15 s, max 120 s; off by default.
- `close_behavior(CloseBehavior::HideToBackground)`, `on_visibility`, `qa_instance_exempt`,
  `second_instance_reveal`, `show_on_ready` (explicit beats `RIGHTKIT_QA_HIDDEN`), `internal_scheme`.
- `Shell::lifecycle_plugin()`: the lifecycle without hardening, navigation policy, presence, watchdog or window state.
  For an app that owns its windows, prefer `Shell::host_windows_plugin()`, which keeps hardening and the navigation policy (see Profiles below).
- `WindowStateStore` standalone with `restore_with`; `AutostartOptions::{startup_wm_class, config_home, macos_unsupported}`.
- macOS login item through `SMAppService.mainApp` (macOS 13+): `AutostartOptions::macos_backend(MacosBackend::ServiceManagement)` (default `LaunchAgent`, unchanged). `rk_shell_autostart` then returns `loginItem` (`notRegistered | enabled | requiresApproval | notFound`); on `requiresApproval` (`enabled` is false) call `rk_shell_open_login_items_settings` / `login_item::open_login_items_settings()` to send the user to System Settings > Login Items. Needs a signed `.app` bundle; carries no launch arguments (detect the login launch yourself) and no `LowPriorityIO` (use `login_item::set_background_io`). An existing LaunchAgent plist is removed and replaced at startup; macOS 12 and older, an unbundled executable and a redirected `RIGHTKIT_SHELL_HOME` / `config_home` keep the LaunchAgent. Mac-only behaviour is verified on a Mac.
- `NotificationRequest.bypassDoNotDisturb`; `rk_shell_capabilities`.
- `on_close_requested` and `rk_shell_force_close`: an approval belongs to the window that asked, is used once, and is dropped when the close fails or the window is destroyed.

## Also (0.3.0)

### Modular install and the broker as a library type

```rust,ignore
use rightkit_tauri_shell::{Module, Shell, ShellPlugin};

// Everything except presence and the watchdog:
let plugin = ShellPlugin::builder()
    .shell(Shell::builder("example-app").build())
    .without(Module::Presence)
    .without(Module::Watchdog)
    .build();

// Only broker, stream, recovery, frameless and clipboard state:
let plugin = ShellPlugin::builder()
    .shell(Shell::builder("example-app").build())
    .install_state_only();
```

An app that embeds third-party pages in its own child views calls
`ShellBuilder::webview_policy_main_only()`: the hardening script, the native hardening and the
navigation policy then reach the main webview only. The DevTools policy still applies to every webview.

An opted-out command family answers `unsupported`. `PathBroker` needs no plugin: create one
in your own state and call its grant and `require_*` methods from your own commands.

### Profiles

Each profile replaces the module set. `on` / `off` says whether the module is installed.

| Profile | `JsHardening` | `NavigationPolicy` | `WindowState` | `ShowOnReady` | `RevealOnReopen` | `Watchdog` | `Presence` | `Broker` | `Stream` | `Recovery` | `Frameless` | `Clipboard` |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `Shell::plugin()`, `ShellPlugin::builder().build()` | on | on | on | on | on | on | on | on | on | on | on | on |
| `.host_windows()`, `Shell::host_windows_plugin()` | on | on | off | off | on | off | off | on | on | on | on | on |
| `.lifecycle_only()`, `Shell::lifecycle_plugin()` (legacy) | off | off | off | off | on | off | off | on | on | on | on | on |
| `.install_state_only()` | off | off | off | off | on | off | off | on | on | on | on | on |

- `.without(m)`: the first row minus `m`; every other column stays as in that row.
- `.host_windows()`: the app owns its windows and keeps the webview policy. Use it for an app that
  creates its own windows.
- `.lifecycle_only()`: prefer `.host_windows()`. `lifecycle_only` also removes JS hardening and the
  navigation policy. An app that chose it only to own its windows loses both without meaning to.
- `.host_windows()` and `.lifecycle_only()` both leave `ShowOnReady` and the cache repair off by
  default. `show_on_ready(true)` and `repair_cache(true)` turn them back on. `with(Module::ShowOnReady)`
  turns `ShowOnReady` on under any profile. `install_state_only()` keeps the cache repair on by default.
- Composition: `without(m)` removes one module and `with(m)` adds it back, both on the current set.
  A profile drops the `with` and `without` calls made before it, and adjusts only the calls made after
  it. For example, `ShellPlugin::builder().shell(..).host_windows().with(Module::WindowState).build()`
  keeps the webview policy and restores window state.

### External links

`rk_shell_open_external` takes `http`, `https` and `mailto` only, at most 4096 bytes, with no space
(write `%20`) and no control character. To decide which of those leave the app, set a policy:

```rust
use rightkit_tauri_shell::{ExternalRefusal, Shell};

let shell = Shell::builder("myapp").external_open_policy(|url| {
    if url.starts_with("https://help.example.test/") {
        Ok(())
    } else {
        Err(ExternalRefusal("this link is not allowed".into()))
    }
});
```

The shell asks it before every link hand-off: the command, navigation and `window.open` sent to the
system browser (content webviews and the PDF view included) and protocol-consent links. A refusal
opens nothing. `ShellState::opener` applies the same policy, and `PolicyOpener` puts it around an
opener of your own. Without a policy every admitted link is opened.

The policy is not asked for what no page or message text chooses: the fixed OS settings pages
(`rk_shell_open_default_apps`, `rk_shell_open_login_items_settings`, `os_settings::open_pane`),
revealing a file in Finder or Explorer (`rk_shell_reveal`, `rightkit_logs_reveal`), relaunching the
app, and what your own code opens with `SystemOpener`, `AllowlistOpener::open_url` or
`external_link::open_allowed`. An `on_new_window` hook that returns `true` handles the link itself.
The webview engine's own handling (for example a WebView2 external-protocol prompt from a frame)
does not pass through the shell.

### Logs

`logs_commands::install(app, LogsConfig::new(..))` registers the runtime behind `rightkit_logs_write`,
`rightkit_logs_collect` and `rightkit_logs_clear`; `handler![..]` lists the log commands.

- **Named logs.** `LogsConfig::new(..).with_named_logs([NamedLog::new("diagnostics", path)])` lets the window call `rightkit_logs_tail` (`name`, `maxBytes`), `rightkit_logs_clear_named` (`name`) and `rightkit_logs_reveal` (`name`). Names are resolved natively and no path comes from the window. A tail reads only the end of the file, at most 1 MiB, returns the text as written with a cut character dropped, and is empty for a missing file. A named clear removes the file and its `.1` generation. `rightkit_logs_clear` does not include named logs: add a `ClearSource` for each one it should cover. `createNamedLogs` in `@rightkit/logs` is the client.

- **Clear covers every log the app owns.** `LogsRuntime::clear()` clears the renderer log (`renderer`)
  and then each `LogsConfig::clear_sources` entry in order, and never stops at a failure. It returns a
  `ClearReport { cleared, failed: [{ source, error }] }`; the error text is scrubbed (user names and URL secrets removed).
  `rightkit_logs_clear` answers the report when every source cleared and rejects with
  `clear failed for: <source> (<error>), ...` when any did not, so the `@rightkit/logs` client never
  mistakes a partial clear for a full one.
- `ClearSource::jsonl("engine", path)` removes a JSONL log and its rotated generation.
  `ClearSource::new("shell", move || guard.clear())` clears a `tracing` family through the app's
  `Arc<rightkit_logs::TracingGuard>`; the shell does not enable the `tracing` feature of `rightkit-logs`.
- **Own queue (#1027).** `LogsConfig::sink = Some(Arc<dyn rightkit_logs::LogSink>)` (a `ValueWriter`) carries writes, the pre-collect flush and `clear()` (which removes every file the sink owns); `record_filter` rewrites or drops a record before key redaction; `primary_source_name` renames `renderer` in the bundle and the clear report.
- **Settings in the bundle.** `LogsConfig::settings = Some(SettingsSnapshot::new(|| json!({..})))` is
  called on each collect and its value goes to `metadata.settings`, key-redacted with
  `LogsConfig::redaction` and scrubbed. A closure that panics yields
  `{"error":"settings snapshot unavailable"}`. Without one the field stays `{}`.

```rust
let guard = Arc::new(rightkit_logs::install_tracing(TracingFileConfig::new(dir, "shell"))?);
let mut config = LogsConfig::new("MyApp", env!("CARGO_PKG_VERSION"), app_data.join("logs/events.jsonl"));
config.clear_sources = vec![
    ClearSource::jsonl("engine", app_data.join("logs/engine.jsonl")),
    ClearSource::new("shell", { let guard = Arc::clone(&guard); move || guard.clear() }),
];
config.settings = Some(SettingsSnapshot::new(move || json!({ "theme": "dark" })));
logs_commands::install(app.handle(), config)?;
```

### Crash

Feature `crash` registers `rightkit_crash_window_error`, the sink for `installWindowCrashCapture`
errors, without `host-services`: call `crash_commands::install(app.handle(), CrashConfig::new(..),
WindowErrorGate::default())` in setup and list nothing, `handler![..]` does. The caller must be an app
webview (`caller_gate::require_app_caller`); `rightkit-crash` bounds, scrubs and rate-limits the report,
and nothing is returned to the page. With no sink and no host service the command answers
`unsupported` ("renderer crash capture is not configured").

When `host-services` is on and a `CrashHostService` is registered (`HostServicesBuilder::crash`), that
service still takes the report behind the central caller policy; it wins over a sink
(`crash_commands::crash_route`).

### Site-root scheme

`ShellBuilder::site_protocol("example-site", SitePolicy::default())` serves allowlisted
subresources beneath a site root. The app grants it for a document it already holds with
`rk_shell_site_grant` (which returns `{token, root, baseUrl}`) and ends it with
`rk_shell_site_revoke`. Denied names and the MIME allowlist are part of `SitePolicy`.

For an app's own commands: `site::authorize_relative_document` checks a document's grant and picks the
directory a relative reference must stay inside, `resolve_relative_in_root` folds `..` below that
directory, `resolve_link_in_root` also follows a folder to its index, `is_safe_document_link` refuses
protected names, and `validate_site_root_for_document` checks a folder the person picked.

### Typed clipboard, recovery, idle and single instance

- `rk_shell_clipboard_item` returns `{"kind": "files" | "image" | "text" | "none", ...}`. Images are
  written to a granted temp file that is purged after `clipboard_purge_after` (default one hour).
- `RecoverySpec::documents().at_path(p)` pins the snapshot file. `RecoveryStore::migrate_legacy`
  does a one-time, validated migration from an older path.
- `webview_idle_on_error(|failure| ..)` reports failed main-webview suspend or resume calls.
- `SingleInstance::claim(id, on_message)` returns `ClaimOutcome::{Primary, Forwarded, Failed}`.
  Treat `Forwarded` and `Failed` as exit paths. `Failed` never becomes a second primary.
- `startup_cache::ensure_http_cache_dir(identifier)` repairs the user cache directory for the app.
  `ensure_http_cache_dir_with(identifier, || dirs::cache_dir())` does the same under the root your
  Tauri resolves (`dirs::cache_dir`, or the path resolver once an `AppHandle` exists).
- Private clipboard for tests: `clipboard::take_item_from_with(&Board, broker, temp_dir, policy, &options)` is
  `take_item_with` for an explicit board (`take_item_with` is its `Board::General` wrapper). With
  `Board::Named(name)` on macOS it reads only that private pasteboard and never touches the general clipboard. The
  AppleScript fallbacks (a file URL without a path, a PNG coerced from a TIFF) read the general clipboard, so they are
  off for a named board and nothing falls back to it: a missing type or an empty board gives `ClipboardItem::None`, never
  the user's clipboard. Stage content with `clipboard::write(&Board::Named(name), ..)`. Use a unique name (for example
  `<app>-test-<pid>-<n>`); the `Apple CFPasteboard ...` names are the system boards (general, find, font, ruler, drag) and
  are refused by `read`, `write`, `formats` and `take_item_from_with`, as is an empty name. Windows has one clipboard
  and no private one: a named board is rejected there (`read`, `write`, `formats` and `take_item_from_with` return
  an error), so a test that needs a private board is macOS-only. Other platforms reject it too.
- QA controls (non-default feature `qa-probes`, development/QA builds only): `clipboard::qa::paste_from_board(&broker, app_id, raw)`
  reads a private named pasteboard as typed JSON, and `clipboard::qa::stage_board(raw, prefix)` stages a file URL and/or a
  generated PNG on a board whose name starts with the app's QA prefix; both refuse `Apple CFPasteboard ...` names
  (`clipboard::named_board_refusal`) before touching a pasteboard. Register them as `rightkit-qa` control commands; see
  `example-app/src/main.rs` and `example-app/scenarios/`.
- `frameless::button_frames(&window)` is a read-only macOS probe of the close, minimise and zoom buttons (frame, hidden
  flag, window visibility), read on the main thread; it returns `ShellError::Unsupported` on other platforms. It is a
  QA probe: compiled only with the non-default `qa-probes` feature with the feature on; a release build must not enable it.
- Clipboard reads: `clipboard::read` no longer copies bytes of unrecognised pasteboard types. Opt in with
  `ClipboardOptions { custom_max_bytes: Some(n), .. }` through `clipboard::read_with` or
  `ShellBuilder::clipboard_options`. On macOS text also falls back to the other plain-text types
  (`NSPasteboardTypeString` coercion, `NSStringPboardType`, UTF-16 and generic plain text), as `pbpaste` does.
  `ClipboardItem::None` still serialises as `"none"`; an app whose front end expects `"empty"` maps it.
- `StreamPolicy::default().observer(|event| ..)` receives `StreamEvent { mime, kind }` with
  `StreamEventKind::{Resolved, Head, RangeServed, FullServed, RangeRejected, BytesRead}`. Unset costs one
  branch per request; a panicking observer is caught and never reaches the response.
- `frameless::TrafficLights` is a plain value (`Default`, `Clone`). An app without the shell plugin can
  `app.manage(TrafficLights::default())`, call `set_offset` (relative to the macOS default) or `set_inset` (absolute:
  the close button's top-left corner `x` points from the left and `y` points from the top) from its own command and
  forward window events to `handle_window_event`; no `ShellState`, lifecycle hook or single-instance claim is needed.
  The shell's own app-menu quit item (macOS "Quit <app>", Windows/Linux "Exit <app>") routes to the ordered quit, so
  close-to-tray no longer swallows Cmd+Q. `LeftClick::Show` reveals the window on a tray left click and never hides it.
- Navigation: `OAUTH_POPUP_ORIGINS` now includes the Atlassian and Salesforce sign-in origins. `NavPolicy::decide_window_open_pinned`
  admits a popup only from a given pinned opener origin; `decide_window_open` answers `ProtocolConsent` for a
  non-web scheme that an app with a consent surface may confirm (`NavPolicy::protocol_consent_scheme` names it) and `Deny`
  for the schemes the shell serves or refuses outright.
  The shell's own windows pass the opening window's URL to the popup decision. `nav::strip_coop_headers` and
  `nav::popup_origins_from_json` are pure helpers for the popup response hook and an app's popup-origin setting.

### Relaunch for update, and the legacy plugins' names

`SingleInstance::destroy()` releases every claim this process holds through the shell (the
standalone claim and the plugin's primary), then runs each release registered with
`SingleInstance::on_destroy`, once. It is idempotent. It never touches a `tauri-plugin-single-instance`
claim by itself: `ClaimOptions::legacy_identifier` only probes for a legacy holder, and the plugin's
mutex, window, socket or D-Bus name belongs to the plugin's own state in the app. An app that still
registers the plugin makes one call release both:

```rust,ignore
let handle = app.clone();
SingleInstance::on_destroy(move || tauri_plugin_single_instance::destroy(&handle));
// relaunch-for-update, after spawning the helper:
SingleInstance::destroy();
app.exit(0);
```

Without the hook, call `tauri_plugin_single_instance::destroy(&app)` and `SingleInstance::destroy()`,
both, before exiting. On Windows the plugin closes its mutex (which frees the name) but its
`DestroyWindow` only works on the thread that created the window, so the hidden window can outlive
the call until exit; the relaunch is not blocked, since arbitration is the mutex.

Exact legacy names (`LegacySingleInstanceNames`, `LegacyAutostartNames`), read from
`tauri-plugin-single-instance` 2.4.2 and 2.4.3, `tauri-plugin-autostart` 2.5.1, `auto-launch` 0.5.0.
host (`identifier` `app.example.next`, `productName` `host`):

| Item | Derivation | host |
|---|---|---|
| Windows mutex / window class / title | `<identifier>-sim` / `-sic` / `-siw` | `app.example.next-sim` / `-sic` / `-siw` |
| macOS socket | `/tmp/<identifier with . and - as _>_si.sock` | `/tmp/app_example_next_si.sock` |
| Linux D-Bus name (not probed) | `<identifier>.SingleInstance` | `app.example.next.SingleInstance` |
| Windows Run value | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `<entry name>` | `host` |
| macOS LaunchAgent | label `<entry name>`, `~/Library/LaunchAgents/<entry name>.plist` | `host`, `~/Library/LaunchAgents/host.plist` |
| Linux autostart | `~/.config/autostart/<entry name>.desktop` | `host.desktop` |

The entry name is the plugin builder's `app_name`, else `PackageInfo::name`, which is `productName`
when set and the Cargo package name otherwise. The names assume the plugins' `semver` feature is off
(host does not enable it). The plugin also writes a same-named value under
`...\Explorer\StartupApproved\Run`; the migration leaves it. host's lockfile pins
`tauri-plugin-single-instance` 2.4.5, whose source was not available to read; 2.4.2 to 2.4.3 changed
only the macOS listener (tokio), not the names.

## Also (0.1.3)

### Single-instance arbitration only

```rust,ignore
tauri::Builder::default()
    .plugin(rightkit_tauri_shell::Shell::builder("example-app")
        .build()
        .single_instance_plugin(|app, argv, cwd| {
            // Handle forwarded files & focus using your app's own policy.
        }));
```

Add this plugin first. It uses only `app_id` from the builder & always enables
arbitration. It retains the primary service guard until exit, forwards argv/cwd
to the primary callback & exits a successful secondary launch. Unavailable
arbitration fails startup (the plugin setup returns an error): the app never runs as a second
primary. `instance::arbitrate` returns `Arbitration::Unavailable` for OS-level failures and
`Arbitration::InvalidAppId` for an unusable id; the caller must treat neither as "single instance off". The callback owns all second-launch behavior, including URL delivery & focus.

This entry point installs no hardening script, native hardening, navigation
policy, window-state restoration, presence loop or `ShellState`. Use your own
invoke handler; `rightkit_tauri_shell::handler!` requires the full plugin. Choose one
plugin entry point per app. The lower-level `instance::arbitrate` remains public.

### Single-instance naming

The single-instance service is named `<id>-shell` (`instance::arbitrate`, the plugins) or
`<id>-instance` (`SingleInstance::claim`), after the id is normalised: ASCII-lowercased, then every
character outside `[a-z0-9-]` becomes `-`, one for one, nothing collapsed or trimmed. A dotted bundle
identifier works: `app.example` becomes `app-example`, `Example_App` becomes `example-app`. An id that
is already `[a-z0-9-]` is unchanged, so running instances are still found across an upgrade. Distinct
ids can normalise to one name (`a.b` and `a-b`), which makes them the same app for this purpose.
`rightkit-daemon` allows 1 to 48 bytes of `[a-z0-9-]`, so an empty id, or one longer than 42 bytes
(`-shell`) or 39 bytes (`-instance`), is refused with `Arbitration::InvalidAppId(InvalidAppId)` or
`ClaimFailure::InvalidId`, never with `Unavailable` or `Host`. `instance::try_service_name(id)` returns the
name or the typed error. `ShellBuilder::build` still panics on any id outside `[a-z0-9-]` and 40 bytes.

### Full-plugin script scope

```rust,ignore
use rightkit_tauri_shell::{HardeningScript, Shell};

let plugin = Shell::builder("example-app")
    .hardening_script(HardeningScript::TopFrameOnly)
    .build()
    .plugin();
```

`ShellBuilder::hardening_script` accepts `AllFrames` (unchanged default),
`TopFrameOnly` or `Off`. Top-frame mode requests native main-frame injection &
guards the script body with `window.top !== window.self`, so document iframes
remain untouched even on WebView2, which injects scripts into subframes.
`Off` registers no DOM hardening script. Native webview hardening, navigation
policy & remaining full-shell behavior still apply in both modes.

Tests inspect generated plugin scripts for all three scopes & the isolated
plugin, plus real service arbitration from a separate secondary process,
argv/cwd forwarding & guard release.

## Remote-origin content windows (#963)

`windows::WindowSpec` opens app-relative pages only. `ContentWebviewSpec` opens a window onto a remote `https` origin for sign-in windows and content readers:

```rust
let spec = ContentWebviewSpec::new("remote-content", "https://content.example.com/")
    .allow_origin("https://content.example.com")
    .allow_origin("https://account.example.com")
    .popup_origin("https://signin.example.net")
    .profile(ContentProfile::new("remote-content", profiles_root)?)
    .app_acl_manifest(true)
    .capability(include_str!("../capabilities/default.json"));
rightkit_tauri_shell::content_webview::open(&app, &spec)?;
```

Navigation stays on `allowed_origins`; a sized `window.open` to a `popup_origins` origin is an in-app popup; other web links open in the system browser. The profile slot keeps cookies and storage per slot (`data_directory` on Windows and Linux, a stable `data_store_identifier` on macOS 14+); with no profile the window is incognito. The webview takes no IPC: `validate` refuses a spec whose capabilities grant it permissions. DevTools follow the shell gate: non-inspectable under `Denied`; under `ContentOnly` pass `spec.registration()` to the builder's content webviews. Closing destroys the webview.

## Camera, microphone and other devices

A content window and a popup the shell allows are refused every device permission. An app window the shell builds is refused camera, microphone and display capture unless the host allowed that one, and then only the app's own pages get it:

```rust
Shell::builder("app").allow_capture(tauri::webview::PermissionKind::Microphone)
```

A window declared in `tauri.conf.json` is built by Tauri, so the shell cannot set its handler. Those show the app's own pages; if one loads a remote page, open it as a content window instead. A host that wants the same refusal there sets Tauri's app-wide handler, which the shell's own answers override:

```rust
use tauri::webview::{PermissionKind, PermissionResponse};

tauri::Builder::default().on_permission_request(|_, kind| match kind {
    PermissionKind::Camera | PermissionKind::Microphone | PermissionKind::DisplayCapture => {
        PermissionResponse::Deny
    }
    _ => PermissionResponse::Default,
})
```

## Also (0.1.1)

### Windows notifications

`notify` now posts native toasts on Windows (`notify::platform::SUPPORTED` is true), through `rightkit-notifications` (WinRT `ToastNotificationManager`). The public API (`notify::post`, `status`, `NotificationRequest`, sound throttling, Do-Not-Disturb suppression) is unchanged, so callers are cross-platform.

- Toasts are attributed to an AppUserModelID. An installed app owns one through its Start-menu shortcut; Tauri's NSIS and MSI installers set it to the bundle `identifier`, and the shell uses `tauri.conf.json`'s `identifier` by default. Call `notify::set_app_id("com.example.app")` before the first notification to override it. The installer or shortcut must register that same AUMID, or Windows drops the toast.
- An unpackaged dev build has no AUMID, so toasts fall back to PowerShell's (`notify::FALLBACK_APP_ID`) and show its name and icon.
- `sound_name` accepts `Default`, `IM`, `Mail`, `Reminder`, `SMS`; any other name (for example the macOS `Glass`) plays the default toast sound.
- Windows has no per-app permission prompt and this backend cannot read delivered toasts: `authorization` reports `authorized`, `delivered` is empty, and `clear_delivered` is a no-op.

### Standalone open-URL hook

`open_url` delivers URLs the OS opens in the app, without the Shell plugin:

```rust,ignore
rightkit_tauri_shell::open_url::on_open_url(|urls| { /* mailto:, myapp://... */ });
let cold = rightkit_tauri_shell::open_url::current_urls(); // arrived before any handler existed
```

- macOS: call `open_url::handle_run_event(&event)` from `app.run(|_, event| ...)` (Apple Event URLs, `RunEvent::Opened`).
- Windows/Linux: `open_url::init_single_instance(app_id, version)` runs `instance::arbitrate`, captures this launch's command-line URLs and delivers a second launch's argv to the first instance (exit on `Arbitration::Secondary`). Without single instance, call `open_url::capture_launch_args()` once at startup.
- `on_open_url` handlers receive URLs that arrive after registration, in registration order; `current_urls()` keeps the cold-start ones. The same URL within `DEDUP_WINDOW` (2 s) is delivered once. Only `scheme:rest` entries with a scheme of two or more characters count, so flags and `C:\` paths are ignored.
- The full Shell plugin feeds the same hub.
- Scheme registration (`mailto:`, custom schemes) stays with the app's installer or bundle: `CFBundleURLTypes` on macOS, a protocol entry (NSIS/MSI or `deep_link::register_scheme`) on Windows, a `.desktop` MIME entry on Linux.

### Second-instance callback, dependency ranges

`Shell::builder(..).on_second_instance(|app, argv, cwd| ..)` replaces the default second-launch behaviour (event plus reveal of the main window); the callback owns focus. Arbitration is unchanged, and URLs on the forwarded argv still reach `open_url` handlers and `current_urls()` before the callback runs. Without a callback nothing changes.

`windows`/`webview2-com` are feature-selected so they match the app's Tauri: `wv2-0_38` (0.61/0.38, Tauri 2.11) or `wv2-0_39` (0.62/0.39, Tauri 2.12, **default since 0.5.0**, `CHANGELOG.md`). A mismatch puts two copies beside Tauri's and `cast()` fails (E0599, found by host). Apps locked to Tauri 2.11 must set `default-features = false, features = ["wv2-0_38"]` & retain other selected features; enabling 0.38 while leaving defaults enabled still selects 0.39.

## Runtime budget

Generated from `runtime-budget.json`; edit that file, then run `node packages/release/runtime-budgets.mjs sync <crate-dir>`.

- Resident memory ceiling: 119.0 MiB.
- CPU ceiling (idle, steady state): 1%.
- Wake-ups ceiling (whole process; installed and real measurements): 10.2 per second.
- Wake-ups gate (synthetic bench): at most 4 per second over a bare runtime loop measured in the same bench run.
- Disk operations ceiling: 1 operations per second.
- Required scale: 1 watchdogs or more.
- Required hosts: macOS only (Adrian 2026-10-14 local-build grant (.rightkit-local-build.json); Windows covered by the next CI run).
- Status exposure: `status()` in `src/watchdog.rs`; exposes resident memory, idle CPU, wake-ups, disk operations.
- Measured: win32/x64 (13th Gen Intel(R) Core(TM) i9-13900H), rightkit-tauri-shell 0.3.2 at d35c5785333d, 1 watchdogs (synthetic bench at the declared requiredScale (crates/rightkit-tauri-shell/benches/budget.rs): 30 s idle, Windows 11 dev profile), synthetic, `rustright cargo test -p rightkit-tauri-shell --profile dev --bench budget --jobs 20 -- 30`, 2026-10-18, evidence 61ea5d13ca34: resident memory 12.3 MiB, idle CPU 0.052%, wake-ups 6.862 per second, disk operations 0 operations per second.
- Measured: darwin/arm64 (Mac18,5), rightkit-tauri-shell 0.3.2 at 8d96d8ca29df, 1 watchdogs (default hang watchdog on an idle Wry Tauri event loop with no windows; 5 s warm-up, 30 s idle), synthetic, `rustright cargo test -p rightkit-tauri-shell --profile release-iterate --bench budget -- 30`, 2026-10-18, evidence ea35573730c3: resident memory 64.6 MiB, idle CPU 0.053%, wake-ups 5.121 per second, disk operations n/a (not measurable on this host).
- Measured: darwin/arm64 (Mac18,5), rightkit-tauri-shell 0.3.3 at 15b3ce83bcc1, 1 watchdogs (default hang watchdog on an idle Wry Tauri event loop with no windows; 5 s warm-up, 30 s idle), synthetic, `rustright cargo test -p rightkit-tauri-shell --profile release-iterate --bench budget -- 30`, 2026-10-18, evidence d44a1e2cb505: resident memory 64.6 MiB, idle CPU 0.022%, wake-ups 4.523 per second, disk operations n/a (not measurable on this host).
- Measured: darwin/arm64 (Mac18,5), rightkit-tauri-shell 0.4.0 at db7de41ee2db, 1 watchdogs (3 interleaved pairs of a bare Wry loop and the default hang watchdog, 35 s each, median pair (#789)), synthetic, `rustright cargo test -p rightkit-tauri-shell --profile release-iterate --bench budget -- 30`, 2026-10-18, evidence df44e6df9b7f: resident memory 64.5 MiB, idle CPU 0.103%, wake-ups 10.481 per second, disk operations n/a (not measurable on this host); bare baseline wake-ups 9.489 per second, delta 0.992 per second.

## Engine policy & independent trays (G15–G18)

Enable Cargo feature `engine`, then opt into native policy:

```rust,ignore
use std::time::Duration;
use rightkit_tauri_shell::engine::{EnginePolicy, EngineSpec, RestartPolicy};
let spec = EngineSpec::new(|| {
    let mut command = rightkit_child_process::OwnedCommand::new("my-engine");
    command.command_mut().arg("serve");
    command
});
let policy = EnginePolicy::default()
    .allow_methods(["doctor", "project.show", "render"])
    .method_timeout("render", Duration::from_secs(6 * 60 * 60))
    .restart_policy(RestartPolicy::default())
    .supervisor_config(|config| config.require_contract_version("1"));
let shell = rightkit_tauri_shell::Shell::builder("myapp")
    .engine_with_policy(spec, policy).build();
```

`None` allowlist permits every method; an empty allowlist denies every method.
Names match exactly, before any client acquisition or spawn. Missing deadline entries use
`EngineSpec::call_timeout`. Without supervision, `None` means no call deadline. Opting into
`restart_policy` or `supervisor_config` uses `rightkit-job-queue::EngineSupervisor`; with
`call_timeout: None`, its configured RPC timeout applies (120 seconds by default).
`supervisor_config` runs after shell defaults & can set contract checks, readiness waits,
stderr/protocol sinks, initial-failure behavior & frame limits.
`EnginePolicy::keep_alive_on_timeout = true` abandons only caller wait; default supervised
timeout kills wedged engine. Automatic, on-demand & disabled restarts share job-queue's bounded
generation/budget rules. Failed in-flight calls are returned without replay. Engine wiring
always takes a policy (`engine_with_policy`): a default `EnginePolicy` denies every method, so
list them with `allow_methods` or opt in explicitly with `allow_any_method()`.

The engine policy example used by the composition test:

```rust,ignore
fn readme_example(spec: EngineSpec) -> Result<(), rightkit_job_queue::JobError> {
    let policy = EnginePolicy::default()
        .allow_methods(["echo", "seen"])
        .snapshot(SnapshotSlot::new("init", "set_init").required())
        .snapshot(SnapshotSlot::new("settings", "set_settings"))
        .presence(PresencePolicy::idle_exit(Duration::from_secs(300)))
        .shutdown_drain(Duration::from_secs(2));
    let host = Arc::new(EngineHost::with_policy(spec, policy));
    host.start_idle_monitor();
    host.set_snapshot("init", json!({"project": "demo"}))?;
    let hold = host.hold("main-window")?;
    host.call_tagged("echo", json!({"hello": 1}), None, Arc::new(|_| {}))?;
    drop(hold);
    let report = host.shutdown_ordered();
    assert!(report.first && report.drained);
    Ok(())
}
```

Register commands through `rightkit_tauri_shell::handler![]` or add only
`commands::rk_shell_engine_call_tagged` & `commands::rk_shell_engine_status` to an existing
`tauri::generate_handler!`. Legacy `rk_shell_engine_call` keeps its signature & string errors;
it applies configured allowlist/deadlines too. Tagged command adds optional `tag` & returns
structured `{code, message, origin}` errors. Native callers use
`EngineHost::call_tagged(method, params, tag, Arc<dyn Fn(EngineEvent) + Send + Sync>)`.

`EVENT_ENGINE` / renderer `EVENTS.engine` carry `{call, id, tag, event}` for progress.
Request ids originate in job-queue; caller tags are preserved independently for concurrent
calls. `$unsolicited` frames have null `id`/`tag`. `$lifecycle` frames carry current lifecycle
snapshot in `event` & raw transition diagnostics in `supervisor`; they have no request id.
`rk_shell_engine_status` replays current state as `{state, hello, restarts, last_error}` in
supervised mode (or null without an engine); legacy startup snapshots retain their old shape.
States: `starting`, `ready`, `restarting`, `failed`, `stopped`; legacy startup failures use
`error`. `rk_shell_ready` also replays state. Event forwarders stop during ordered shutdown.

Additional trays use independently owned handles; shell's primary tray stays available:

```rust,ignore
use std::sync::Arc;
use rightkit_tauri_shell::{MenuEntry, TraySpec};
use rightkit_tauri_shell::tray::{install_with_options, TrayOptions, TrayUpdate};
let demo = install_with_options(app, &TraySpec {
    tooltip: "Demo".into(),
    items: vec![MenuEntry::item("stop", "Stop demo")],
    ..Default::default()
}, "main", TrayOptions::custom_only("demo"), Some(Arc::new(|app, id| {
    // Invoke application action here; id is logical "stop".
})))?;
demo.update(app, &TrayUpdate { tooltip: Some("Recording".into()), ..Default::default() })?;
// Retain demo in application state for updates; demo.icon() exposes native title/icon APIs.
```

Call during setup/on main thread. `custom_only` uses exactly provided rows, including empty
menus; `TrayOptions::default()` retains Show/custom/Quit order. Duplicate tray ids, empty or
duplicate item ids & standard-action id collisions are rejected. Logical ids may repeat across
trays: native ids are namespaced & handlers filter those exact ids, including after menu rebuilds.
Custom-only menus may use shell Show/Quit logical ids as ordinary custom actions. Renderer tray
events add `trayId`; native callback receives logical id. `TrayHandle::update` addresses only its
own tray. Existing `tray::install`, `tray::update`, `TraySpec` & `TrayUpdate` remain unchanged.

Verification: `cargo test -p rightkit-tauri-shell --features engine --tests` builds the child program
`shell_engine_fixture` and exercises real-child engine policy/integration tests; `tests/tray_options.rs` tests menu
planning without native windows. Native multi-tray rendering/clicks require desktop smoke test.

Tagged errors identify `origin` as `engine` or `supervisor`. Retry readiness codes only for
`supervisor` errors: an engine reply using `down` or `not_ready` may follow completed work.

## Background update checks

Enable `background-update`, register Tauri's updater plugin, then call `background_update::start(app, host)` once from native setup. `Host` supplies `Schedule` (initial, regular & not-ready delays), accepted manifest tiers, readiness, async request headers, tier eligibility, status publication & diagnostics. Endpoints & signing keys stay in native updater configuration; renderer event names, routing & copy stay with host. Headers are refreshed for each check & must be scoped by host to its configured updater endpoints.

`check_now(app, host)` performs one check regardless of readiness. Both paths validate manifest tier presence & membership before calculating eligibility, then cache & publish `BackgroundUpdateStatus`. `status()` returns process-wide cached status, initially `Idle`; its tagged JSON matches `@rightkit/app-update`'s background session. Reasons remain `auto_install_off` & `pro_required` for wire compatibility. These are metadata checks; download, install & install authorization remain separate.

The detached loop lives until async runtime shutdown & has no cancellation/restart API. Use nonzero regular/retry delays & bounded header lookups. Manual checks can overlap; completed checks replace cached status in completion order. Host command wrappers must enforce their caller policy before exposing status or requesting checks. Existing `os_settings::open_pane(SettingsPane::Microphone)` covers native microphone settings without another launcher.

`hub_window::controller` coordinates the hub, splash and legal handoff. `startup` selects which surface to show, manages renderer readiness and runs ordered setup. Hosts supply routes, copy, appearance, window labels and native callbacks.
