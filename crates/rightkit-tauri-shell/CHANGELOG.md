# Changelog

## 0.10.14

- Fixed (Windows): a test copy of an app that shares the profile of the installed one could end the WebView2 processes of the installed app while it ran. Only processes whose app is gone are ended.

## 0.10.13

- Fixed (Windows): an app opened again while a WebView2 process of its last run still held the profile could not create its window and ended. After the wait of ten seconds the app now ends that process, and only that, and starts.

## 0.10.12

- Add `set_badge_fill([r, g, b])`: the colour behind the unread count on the Windows taskbar button and the tray icon. The default stays red.

## 0.10.11

- New: `window.log` beside the window state says what happened to each window: created, close asked, close refused, hidden, closed, each with the window and the process. An app that builds a window on its own adds `create_failed` with `window_log::note`.
- Fixed (Windows): in a hidden session a press on an element with `data-tauri-drag-region` brought the hidden app to the front too.

## 0.10.10

- `rk_shell_window` answers `is-maximized` with the state of the calling window.
- Fixed (Windows): in a hidden session a press on the title bar started a window drag, which brought the hidden app to the front.

## 0.10.9

- Fixed (Windows): in a hidden session the tooltip of a focused control showed on the screen as a window of its own.

## 0.10.8

- Fixed: the published package lacked `assets/badge-digits.png`, so 0.10.7 did not compile in an app.

## 0.10.7

- Calls that see one engine death restart the engine once, and an engine spawned during shutdown is stopped.
- A named list of capabilities, a window pattern with a character class and a switch written with a slash are checked too.
- An older engine generation no longer replaces a newer one, and the time of a stall callback is not counted as the observer's lateness.

## 0.10.6

- Fixed: `rk_shell_badge` did nothing on Windows. The count is drawn on the taskbar button, and put back when a hidden window is shown again.
- Add `TrayUpdate::count`: text beside the icon in the macOS menu bar, drawn on the tray icon elsewhere; zero removes it.

## 0.10.5

- Share update logic with the updater. Move geometry, restore and reveal policy to `rightkit-tauri-window`.

## 0.10.4

- Fixed: a hidden test session put its icon in the tray or the menu bar of the person at the computer. The icon is made, so its menu can be tested, and not shown.

## 0.10.3

- Additive: `ShellBuilder::window_state_skip(prefix)` keeps the window state module away from windows whose label starts with `prefix`: nothing is restored or saved for them, and entries already in `window-state.json` leave the file at the next save. Name the sign-in popup prefix: popup labels are numbered afresh in each run, so a saved place belongs to an unrelated popup, and restoring it while the webview was still building that popup is the suspected cause of a Windows hang in Stream. 0.10.2 is taken by another open change and is not part of this version.

## 0.10.1

- Requires `rightkit-pdf` 0.5.0.
- Background update checks, the daemon bridge modules and the Agent Room and CLI account commands moved to `rightkit-tauri-updater`, `rightkit-tauri-daemon-bridge` and `rightkit-tauri-domain-bridges`. Every path, macro and feature name is re-exported here; apps change nothing.

## 0.10.0

- Breaking: needs tauri 2.13. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.9.9

- New: `update::github::GitHubUpdates` (feature `update-free`): the update service of a public app released on GitHub. It reads `latest.json` from the repository's newest release and follows GitHub's own redirects, at most two, to `github.com` and `release-assets.githubusercontent.com` only. Signature, key rotation and downgrade checks are the suite's. Every other update client still follows no redirect.

## 0.9.8

- Fixed: on macOS a window in a hidden or background QA session is fully transparent. It was opaque below the other windows, so it showed on a free desktop and while it was maximized. Its page keeps drawing.

## 0.9.7

- Fixed: on Windows an app opened again at once could end with `0x800700AA` (failed to create webview), because the WebView2 processes of its last run still held the profile. A single-instance app now waits for them at start, at most ten seconds, and not at all when the profile is free.
## 0.9.6

- Fixed: on macOS with `quit_through_close`, Dock Quit, a log out and `terminate:` also ask the main window to close. macOS ended the app before the page could save. A log out is stopped while the window closes.

## 0.9.5

- New: `ShellBuilder::quit_through_close`. Quit from the menu or the tray, and on macOS a `SIGTERM`, asks the main window to close as a user does. The page can save or refuse; the app exits once the window is gone. Off by default.

## 0.9.4

- Fixed: on Windows a session that an extension presents as hidden never shows a window. The page's `show` brought it up behind the other windows, and maximizing it brought it to the front.
- Fixed: a window that is kept hidden is no longer maximized, restored, minimized or put in fullscreen, by command or at startup. A visible window and a shown app are unchanged.

## 0.9.3
- Fixed: in a hidden session the hub and splash windows of `HubController` are built with background throttling off, so macOS does not suspend a page that is never shown. A shown session is unchanged. Not yet confirmed in an app.

## 0.9.2

- **Breaking:** `workspace_tools::search_workspace_mentions` and `switch_git_branch` are `async` and run off the main thread; the mention walk stops after 50,000 entries. Not compiled.
- Fixed: `get_git_branches` reports a git failure in a new `error` field instead of an empty branch list; `restoreable_state` with no monitors returns the saved rectangle instead of panicking. Not compiled.
- Fixed: the legacy legal receipt import that failed is tried again on the next read instead of being lost for the run. Not compiled.
- Fixed: a licence device label longer than 256 characters or holding a control character is refused before the licence client is called. Not compiled.
- Fixed: a pro bridge state file that exists but cannot be read stops consumption and is not overwritten with defaults. Not compiled.
- Fixed: a window-state file that cannot be parsed is set aside as `window-state.damaged.json` instead of being overwritten, and one that cannot be read stops the save. Not compiled.
- Fixed: restoring a window on macOS shows the app only when the visibility guard allows it. Not compiled.
- Fixed: a stalled-app capture starts before the stall event is emitted, so a blocked emit cannot stop it. Not compiled.
- Changed: window geometry saves wait on one thread per window instead of one per window event. Not compiled.
- Fixed: a popup's label is removed when its window is destroyed, and a non-ASCII opener label no longer panics. Not compiled.
- Changed: protocol consent prompts run one at a time through a bounded queue; a request beyond the queue is refused. Not compiled.
- Fixed: the device identity is opened again after a failed attempt instead of failing every later licence call until restart. Not compiled.
- Requires `rightkit-pdf` 0.4.0. Not compiled.

## 0.9.1

- Fixed, not compiled: with a second webview in the main window (`rightkit-content-views`, `add_child`), `rk_shell_window`, `rk_shell_force_close`, `rk_shell_set_fullscreen` and `rk_shell_set_theme` were refused, a close to the tray hid nothing, and the tray and a second launch showed nothing; the window's size and place were no longer saved. They now work on the window. New feature `multiwebview` (part of `host-services`): an app without `host-services` selects it.
- Still not working with a second webview: named surfaces (`apply_surface`), the macOS traffic-light offset, and popups or modals parented to that window.
- **Security** (not compiled): the four `supported_pro_bridge_commands!` commands also require the calling page to be the app's own, as the shell's commands do; a window label alone is not enough.

- Additive, not compiled: feature `update-free` with `update::free::{FreeUpdates, PublicAuthority}`: the Right Suite update host of an app that sells nothing (every release for everyone, no key on any request) and the one-time removal of what its licensed builds stored.
- Security (not compiled): the engine's `hello` reached the webview as sent. It is scrubbed like the rest of the lifecycle state, and left out when the build has no scrubber (`logs` off).
- Additive, moved from a host, not compiled: `mini_window::{MiniWindow, MiniSpec, MiniError}`, a small always-on-top window in a corner of its screen that goes back where it was, full screen or maximised again, on a monitor that is there now. Call `set` off the main thread (it answers `MainThread` there): it waits, for up to five seconds, until the window is really out of full screen and maximised, and answers `Busy` while another call is at work. `WindowStateStore::{hold, release}`: its geometry is not saved as the normal one.

## 0.9.0
- **Breaking: a host whose own pages use the camera or microphone (dictation) must call `ShellBuilder::allow_capture` for each, or the page is refused.**
- **Breaking: Tauri 2.11 is no longer supported and the `wv2-0_38` feature is gone.** That release has no permission hook.
- **Security (macOS): a page got the camera and the microphone with no question from the app.** No webview set a permission handler, and wry then grants a capture request (the system's own privacy prompt still applies to the app). Affected: content windows in every version that has `content_webview` (0.7.3 to 0.8.24), and app windows built by the shell in every earlier version.
- Now a content window, and a popup the shell allows, is refused every device permission (media keys, autoplay and pointer lock stay with the platform). An app window is refused camera, microphone and display capture unless the host allowed that kind, which grants it to the app's own pages only. Popups are built by the shell; a content window's popup stays within its origins and popup origins.
- Not covered: a window declared in `tauri.conf.json` (see the README); a permission a user once allowed and WebView2 saved; a frame inside an app page, which is judged by the page's address; and display capture on macOS and Windows, where wry passes no request to a handler.
- Requires Tauri 2.12.4.

## 0.8.24
- Additive, moved from a host, not compiled: `ResidentAttach::route_ticketed`, `route` for local work that takes a ticket before it is queued (feature `resident-attach`).
- Additive, moved from a host, not compiled: `first_run::published_done`.
- Additive, moved from a host, not compiled: `companion_tie::program_beside`, `liveness::LivenessOptions::standard` and `liveness::beat_unless`.
- Additive, moved from a host, not compiled: `resident_attach::{STANDARD_QUICK, STANDARD_CODED, HANDOVER_RETRY, ENGINE_EXPECTED_ARG, engine_expectation, engine_promised}`, `ResidentAttach::{require_resident, remote_only, hand_over_secret}`, `open_main::MainWindow` (feature `resident-attach`) and `hub_notices::HubNotices` (feature `companion`). **Behaviour:** `ResidentOptions::quick` and `coded` now add to the standard lists.
- Additive, moved from a host, not compiled: `lifecycle::{SessionKind, LaunchRights, launch_rights}`, what a person's, an owner and a hidden launch may claim, activate and start, and whether a window process standing in for the engine yields when hidden.
- Additive, moved from a host, not compiled: `LaunchRoute::asked`, the page a launch asks a running copy to show, none for a background launch.
- Fix: `lifecycle::qa_hidden` and `qa_background` answered false when a host never called `set_owner_reveal`, so the hidden-session guards opened. Without that call, a shell installed with `ShellBuilder::owner_session(true)` (also through `single_instance_plugin`), a `session_launch::launch` of an owner or test session, or a hidden `startup_extension` presentation now counts as hidden. A person's session is unchanged. Not compiled.
- Additive, moved from a host, not compiled: what a tester's or a hidden session changes. `session_launch::launch` (the main window at launch), `ShellBuilder::owner_session`, `CarryOn::focus_unless_hidden`, `FirstRun::skip_when`, `OwnedView::{only_when_hidden, owned_or_live}`, `owned_view::live_window_unless_hidden`, `NativeWindowOptions::awake_in_hidden_session`, `macos_dock::show_in_dock_with_icon`, `Notices::on_while_window_visible`, `lifecycle::{activation_in_session, takes_notices}`.
- Additive, moved from a host, not compiled: `start_refusal::{Refusal, admit}` (feature `start-refusal`, which leaves `rk_shell_pick_file` and `rk_shell_pick_folder` unsupported) and `HostServicesBuilder::license_client_or_free` (feature `license`).
- Test (macOS): `LaunchHandoff::splash_closed` with a stale token. Not run.
- Additive, moved from a host, not compiled: `startup::{ParkMode::for_platform, hidden_run_needs_hub, exit_after_helper, exit_unless_started}`, `run_support::report_surface_ready_in`, `close_policy::DESKTOP_MAIN_HIDES_TO_TRAY`, `ForwardedLaunch::page_load_ready`, `Presentation::owner_reveal`, `LaunchHandoff::splash_closed` (macOS) and `HostServicesBuilder::update_or_log`.
- Additive, moved from a host, not compiled: `blocking_task::{run, run_value}`, a command's work on the blocking pool with the join error named.

- Additive (feature `engine`), not compiled: `engine::EngineSpec::stdio(program, args)`, the spec of a sidecar that serves on `--stdio`. Moved from RightPass.
- Additive (feature `engine`), moved from a host, not compiled: `engine::EnginePolicy::timeout_class` gives each method of a list one deadline; a later class wins.
- Security (feature `engine`): a failed `rk_shell_engine_call` or `rk_shell_engine_call_tagged` sent the engine's message to the webview unscrubbed. It is now scrubbed, and left out without feature `logs`. `details`, engine event frames and `hello` are unchanged. Not compiled or run.
- Security (feature `engine`): the engine lifecycle event sent the raw stderr tail, and unscrubbed exit reasons and failure messages, to the webview. The events sent at startup and on lifecycle changes, `rk_shell_ready` and `rk_shell_engine_status` now scrub them with `rightkit_logs::scrub_text`, and leave them out in a build without feature `logs`. Not compiled or run.
- Additive, moved from an app, not compiled: `host::registered_license_client_unless_guarded` (feature `license`) leaves licensing disabled while the credential guard is active, and `engine_log::remove_retired_log` (feature `logs`) deletes the engine log file an app wrote itself before the shell runtime took its events.
- Additive, moved from a host, not compiled: `startup_steps::StartupSteps`, `Dock::leave_when_onboarded`, `macos_settings::{open_pane, open_url}` (`Ok` off macOS), `background_update_session::start_outside_owner_session` and `LicenseAccess::require_pro`.
- Additive, not compiled: `windows::reveal_unshown_after`, a timed `MainReveal` for a host whose page shows its own window, so a page that never loads still leaves one.
- The suite log redaction keys include `html`, so a collected bundle never carries a document body field. Moved from a host. Not compiled.
- Additive: the package has a `links` key and publishes the commands `handler!` registers, by feature, to a dependent's build script (`rightkit_build_script::acl`).
- Additive, moved from a host, not compiled: `dictation_commands` (feature `dictation`, the five `voice_*` commands), `supported_pro_bridge_commands!`, `device_link_commands!`, `competing_results_command!`, `daemon_commands!` (`start_daemon`, `restart_daemon`), `stream_transport_connect_command!` (`stream_transport_connect`) and the `get_username` command; `MainReveal::shell_ready`, `FirstWindow::reveal_after_setup` and `SetupFinish::log_entry`. (bogusyogi/coderight#567)
- Additive (feature `logs`), moved from a host, not compiled: `FirstWindowEvent::log_entry` gives the log level, event name and fields for each first-window outcome.
- Fix: require `rightkit-license` 0.3.7; this crate calls what 0.3.6 does not have, so a kept lock could not compile.
- Additive, not compiled: `bundled_program::bundled_program_path` (feature `engine`) finds a bundled `externalBin` program beside the executable, else in the resource folder, and `host::SettingsHostService::open_keyed` opens a settings document that allows only the listed keys. Moved from RightPass. Requires `rightkit-daemon` 0.9.10.
- Additive, moved from an app, written, not compiled: `ShellBuilder::prepare_setup_on_second_instance` with `lifecycle::{PREPARE_SETUP_ARG, EVENT_PREPARE_SETUP, wants_prepare_setup}`; `startup_extension::{begin_session, apply_hidden_session}`; the document-preview preset `preview::{document_preview_store, interactive_csp, MDX_CSP, KIND_MDX, KIND_INTERACTIVE}`; `webview2_menu::{install_preview_menu, PreviewMenu, classify_preview_frame}`; and `pdf_host::claim_document_keys` (feature `pdf-host`).
- Fix (feature `logs`), not compiled: `engine_log::remove_retired_log` refuses a name that is not a plain file name, so it cannot delete outside the log folder.

- Additive (features `license` and `update-license`), moved from a host, not compiled: `host::license_suite::SuiteLicense` builds a suite app's licence client (interactive stores, anti-rollback clock, owner-only licence directory) and update host from its product values and registers both.
- Fix (feature `license`): `registered_license_client` opens the device identity on first use. A credential store that cannot be opened now fails the licence calls, not the client's construction, so it no longer stops a host's start. Not compiled.
- Additive, moved from an app, not compiled: `engine_log::EngineLog` (feature `logs`) records an engine sidecar's stderr lines and protocol errors, redacted, in the shell's log runtime; `LicenseRegistration::from_build_values` (feature `license`) registers an app from compile-time values; `host::crash::install_window_crash_capture` (features `host-services`, `crash`) installs the window crash hook under a stored on/off choice.
- Additive, moved from a host, not compiled: `command_capabilities!`, `CommandTable::require` and `command_policy::FORBIDDEN`, `DaemonRpc::refusal`, `daemon_env::apply_agent_environment`, `DaemonLaunch::command`, `DaemonHost::restart`, `host::setup_flag::setup_pending`, `host::pro_bridge::config_state_path` and `host::licensed_start` (the services a licensed app starts with and which failures stop it). (bogusyogi/coderight#567)
## 0.8.23
- Fix (feature `license`): `registered_license_client` opens the device identity on first use. A credential store that cannot be opened now fails the licence calls, not the client's construction, so it no longer stops a host's start. Not compiled.
- Additive, moved from an app, not compiled: `engine_log::EngineLog` (feature `logs`) records an engine sidecar's stderr lines and protocol errors, redacted, in the shell's log runtime; `LicenseRegistration::from_build_values` (feature `license`) registers an app from compile-time values; `host::crash::install_window_crash_capture` (features `host-services`, `crash`) installs the window crash hook under a stored on/off choice.
- Additive (feature `resident-attach`), moved from an app (bogusyogi/prana#774): `LocalChild::start_if_owner`, `ResidentAttach::restart_child`, `may_fall_back` and `exit_when_hidden_if_owner`. Not compiled.
- Fix: saving a protocol consent grant failed when its fixed temp name was taken or a scanner held the file. It is now written through `rightkit-fs`, flushed to disk under a unique temp name, with a short Windows retry. Not compiled.
- Fix: on macOS, memory could build up on long-lived threads that read or set file associations or published menu bar helper state. Those calls now drain their own autorelease pool. Not compiled.
- Test (feature `update`): no test showed the shipped updater accepting a TLS connection, only refusing one. `update_transport_tls` now completes the manifest check and the release-status read against a certificate made for the run, trusted through `SSL_CERT_FILE` in the test process (Linux only; no production change). Not compiled.
- Security (feature `workspace-tools`): listing branches and checking for changes could start a program the project's git config names. Reads now start none, and `switch_git_branch` runs in the sandbox: repository hooks no longer run, a filter has no network, and a repository whose data lies elsewhere (a submodule) is refused. Not compiled.
- Fix: `right_suite_licensed_host` checked releases with one updater key only, so a release signed by a rotated key would not verify. It now accepts every key the suite contract lists. Not compiled.
- Additive: `update::client_policy`, the updater's https-only, no-redirect client policy, for a host that drives the updater plugin itself. Not compiled.
- Settings bridge moved to `rightkit-app-settings` (feature `bridge`); `host::settings` re-exports the same names and keeps `SettingsHostService`, the `rightkit_settings_*` commands and `EVENT_SETTINGS_CHANGED`, with unchanged behaviour. Written, not compiled.
- Additive, not compiled: `ShellBuilder::webview_policy_main_only` keeps the hardening script, the native hardening and the navigation policy to the main webview, for an app that embeds third-party pages in its own child views and popups.
- Fix, not compiled: with `webview_policy_main_only`, frames under a remote page with an opaque origin (`CSP: sandbox`) were taken for local and hardened, `window.open` included.

## 0.8.23
- Fix (macOS, iOS): a Dock reopen or an opened file or link no longer hangs a `DestroyOnHide` or `DestroyAndRecreate` app with no main window: the window is brought back after the run event, not inside it. A reveal the show policy forbids no longer builds that window. Not compiled.
- Fix: a second launch or deep link arriving while the app was still starting crashed the handler and the link was lost. It now waits and is handled once the app's windows exist. Not compiled.

- Additive, moved from an app, written, not compiled: `carry_on::CarryOn`, `first_run::FirstRun`, `windows_notices` (feature `companion`), `host::license_stored_setup`, `LegalReceiptService::from_declaration`, `b64::field`, `companion_tie::{application_of, open_application}`, `single_instance_host::{LaunchRoute, OnceArgument}`, and in `resident_attach` `blocking`, `Reply`, `LocalChild`, `exit_when_hidden` and `ResidentAttach::{begin_unless_claimed, hand_over, remote, route}`. Written, not compiled.
- Additive, moved from a host, not compiled: `DaemonHost::handle_run_event` with `DaemonRunHost` (save the window, hold the exit back, stop the daemon, then exit), `MainReveal::open_first`, `reveal_restored` and `setup_closing` with `FirstWindow`, `instance_claim::{claim_for_app, release, OpenedLinks}`, `SetupFlag::finish`, `CommandTable::gate` and `unsupported_pro_bridge_commands!`. `MainReveal::request` takes any closure. (bogusyogi/coderight#567)
- Additive (feature `crash`), not compiled: `CrashSink::with_on_record` calls the host after each renderer error report, also one the rate limit refused. (bogusyogi/coderight#567)
- Security: `b64::decode` accepts canonical standard base64 only. Whitespace, missing or extra padding, data after padding and non-zero pad bits are refused; before, it stopped at the first `=` and took what came before it. It reads the page's clipboard data, the engine's licence acknowledgement and the wallpaper; all three are written by a standard encoder.
- Fix: after a login start, a restart for an update opens the window again when it was open. It repeated `--background` and stayed hidden. A window that was hidden stays hidden. (bogusyogi/mailright#81)
- Fix: at start, an own login entry without arguments gets `--background` (`rightkit-autostart` 0.1.2), so a login start stays hidden. Not under `lifecycle_only`: such a host owns its entry. (bogusyogi/mailright#81)
- Security: files a page itself put on the clipboard (`rk_shell_clipboard_write`) come back from `rk_shell_clipboard_item` only when they are open already. Before, a page could open any file, also one on another computer, by copying its name. Files the person copied work as before.
- Security: a stored path (recent file, recovered file) on which a link now leads to another computer is refused, not followed. Additive: `broker::refuse_new_network_link`.
- Security: a link in a folder that leads to another computer is read, not followed, unless that place is open. `PathBroker` refuses it for files, write targets, streams and site assets, `site` refuses it for assets, links and index files, and such a link does not mark a site root. On Windows, following it contacts that server and can send it the user's login. Requires `rightkit-fs` 0.5.6.
- Fix (feature `update-license`): `right_suite_licensed_host` builds its policy with `UpdatePolicy::right_suite`, so the release-status read is no longer always `unsupported`. Before, `UpdatePolicy::new` left the status URL unset.
- Fix (feature `license`): `host::license_client_setup` makes the licence folder owner-only, and hardens an existing one, through `rightkit_fs::private::ensure_private_dir`. Before, `create_dir_all` left an existing folder's mode unchanged.
- Fix: `rightkit_update_relaunch` runs the quit drain to its end or its bound before the restart, and a restart exit saves window geometry instead of starting a drain Tauri cannot hold.
- Fix: the relaunch helper's default wait is 180 s, above the longest quit drain, instead of 10 s; `Protocol::parent_wait` raises a shorter one to it. The helper goes on as soon as the old process has exited.
- Fix: after the main page reloads or its window is destroyed, deep links and open-file paths wait for the next ready call. Only the main webview's `rk_shell_ready` and `rk_shell_open_paths_ready` count; another webview still gets the launch facts, and an empty path list. Paths and links that cannot be emitted stay queued. A ready call the old page sent that is handled after the new page started loading still counts, and an emitted event is not acknowledged.
- Fix: with the quit drain on, `relaunch::relaunch_self` and `rightkit_relaunch_for_update` keep the single-instance claim through the drain and release it when the app leaves. The helper is started before the drain: when it cannot start the call is an error and the app stays open, as without the drain. A cancelled quit stops the helper. Success means the helper is running and the quit has begun.
- Fix: an app that closed to restart and did not open again is no longer silent. The app waits until the helper runs before it quits: one that ends at once is an error and the app stays open. The helper checks that the system opened the app, tries three times, shows a message, tries again and names the path to open by hand. `Protocol::failure_text` supplies the words.
- Security (Windows): `devtools::apply_native` returns `NativePolicyNotApplied` ("the native step has not run yet") to a caller off the main thread for a denied webview, instead of `Ok`; this replaces the "still returns `Ok`" note below. A failed close of a refused webview is printed.
- Security: `b64::decode` accepts canonical standard base64 only; whitespace, missing or extra padding, data after padding and non-zero pad bits are refused.
- Fix: `random_hex` above 256 bytes is no longer cut short.
- Additive, moved from a host, not compiled: `daemon_rpc` (device registry, device link and competing results over a host's transport), `instance_claim`, and small helpers beside the state they read in `daemon_host`, `host`, `logs_commands`, `main_reveal`, `os_settings`, `platform_init`, `url_queue`, `window_state`, `windows` and `workspace_tools`. (bogusyogi/coderight#567)
- Additive, moved from a host, not compiled: `command_policy` (default-deny command table checked against the calling window), `daemon_license`, `host::license_client_setup`, `host::setup_flag`, `main_reveal`, `startup_log` and `url_queue`.
- Additive. `launch_handoff::SplashTokens::{show, dismiss}`: the reserve-and-settle protocol around a native splash call, moved from an app. Not compiled.
- Security: `search_workspace_mentions`, `get_git_branches` and `switch_git_branch` refuse a page's folder on another computer by its text, before the disk and git, unless it is, or lies below, a folder the user opened. Local folders work as before (bogusyogi/coderight#567).
- Fix: with DOM hardening on, the platform global (`window.__RIGHTKIT_PLATFORM__`) and the macOS title-bar double-click script reach the page, and the macOS lifecycle profile keeps its platform global. Tauri keeps one script per plugin, so each one set replaced the one before. The scripts are joined now: the hardening first, each with an error guard of its own. Windows: with hardening off or in the lifecycle profile, the platform global is set in the top frame only.
- Fix (macOS): while the app keeps running after an update was installed, the status is the new `UpdateState::Installed` with its version, and a check, a download or an install is refused with the new `UpdateMessage::RestartRequired`. Before, a new check could offer and install the same update again. Both enums gain a variant: a `match` over them needs an arm. Take `@rightkit/app-update` 0.4.12 with it: an older one shows the refusal as an unexplained error.
- Fix: an update operation that panics ends as `failed` and a new check can start. Before, every later one answered `busy` until the app ended.
- Security (Windows): a denied webview whose native DevTools step Tauri drops without running it is refused. Before, `devtools::apply_native` read a dropped step as success and the shell went on setting the webview up. Dropped at once, the call now returns `DevToolsError::NativePolicyNotApplied`; dropped later, the error is printed. In both cases a close of the webview is asked for; it reaches the webview only once Tauri can find it again. A step that is only waiting for the main thread still returns `Ok`, as before, so a caller off the main thread is still told `Ok` early. Not compiled and not run on Windows.
- Additive: `PathBroker::granted_at_or_above_by_text`, whether a path is an opened file or a folder at or above one, by its text alone.
- Security: `require_file`, `require_write_target`, `regrant_saved_target` and `grant_stream`, and `site::authorize_relative_document` for its document and its root, refuse a network or device path that matches no granted or just written file, before the disk is asked. On Windows, looking at such a path contacts that server.
- Security: `\\?\::{GUID}` is judged as a device path, not as a drive.
- Security: `RecoveryStore::save` judges a network path in the page's snapshot by its text, before the disk is asked, and the file and folder pickers ignore a network starting folder that holds nothing opened.
- Fix (feature `pro-bridge`): a state file that holds both flags but no `migrated` keeps its own `pro_resolution_enabled`. Before, the first read replaced it with `keychain_sync_enabled`.
- Compatible number kept on purpose: `PickOptions` gains the field `keep_shortcuts`. It arrives as JSON from the page, so no caller builds it as a literal; 0.9.0 would move every app for one optional field.
- Additive. Feature `companion` (off by default), moved from an app: `companion_tie` (a window that lives only beside its companion program), `owned_view::OwnedView` (the companion run hidden as a view child), `liveness::watch`, `darwin_notices::watch` and `macos_dock::set_policy_with_icon`. Not compiled.
- Additive. `resident_attach::{webview_event, wait_until_hidden}` and `PendingRoute::open`, moved from an app.
- Fix: `pdf_host` is behind `pdf-host` again and `pending_route` is in every build. Before, the gate sat on the wrong module, so a build without `pdf-host` compiled `pdf_host` without `rightkit-pdf`.
- Additive. Feature `cli-accounts` (off by default): `cli_accounts`, the `list_cli_account_profiles` and `login_cli_provider` Tauri commands, moved from an app.
- Additive. `script_actions`: the `execute_script_action` command; the host manages `ScriptActionAllowlist` with its action names.
- Requires `rightkit-deep-link` 0.1.3.
- Additive. Feature `daemon-host`: `daemon_env::{apply_login_environment, merge_path, key_env_names}`, the login-shell `PATH` and key variables for a daemon launched from the desktop. The host gives the variable names and its parsed configuration.
- Additive. Feature `daemon-host`: `daemon_host::{DaemonHost, DaemonHostSpec, DaemonConnection}`, the supervisor for a detached loopback daemon. The host gives the daemon discovery, the command and the presence names.
- Additive. Feature `resident-attach` (off by default): `resident_attach`, the attach, hold, event relay and local fallback of a window beside a resident engine, moved from an app; the host implements `ResidentHost` and supplies `ResidentOptions`. Not compiled here.
- `pending_route::PendingRoute`: the section a window was asked to show before its page was ready.
- `site`: containment of relative paths and links in a site root (`resolve_relative_in_root`, `resolve_link_in_root`, `is_safe_document_link`, `authorize_relative_document`). An `index.html` link that leaves the root is refused, and so are links to `.env.*` and `.netrc`.
- `devtools::ContentInspector`: inspector state and navigation gate for a content webview.
- `MenuBridge`, `scoped_updates` and `set_scoped_state`.
- `DropPolicy` and `ShellBuilder::file_drop`: the app decides which dropped files are granted, and each is granted once. Without a policy, drops behave as before.
- `open_print_preview`, `create_or_unsupported`, `require_pdf_target` and `save_webview_pdf_to_granted`.
- `StartupErrorOptions::give_up_after`, `startup_extension::{try_set_presentation, hidden}`, `single_instance_host::hold_with_options`, `import_legacy_settings`, `SettingsBridge::with_legacy_import`, `DefaultOnSetting`, `LegacyReceiptKeys` and `logs_commands::NativeLog`.
- Additive. `handler!` carries `clipboard_copy_secret` and `clipboard_clear_secret` (concealed copy; clear only what is still ours), and the shell clears that copy at exit before it stops the engine.
- Additive. Feature `quick-fill`: `quick_fill::plugin`, the Windows global-hotkey fill over the engine sidecar; the app gives the chord, the item cap and the words. The shell releases the hotkey at exit before it stops the engine.
- Additive. Feature `license`: `host::{LicenseRegistration, registered_license_client, registered_http_client}`. The feature now brings in `rightkit-device` and `rightkit-http`.
- Requires `rightkit-clipboard` 0.1.1.
- Additive. Feature `agent-room` (off by default): `agent_room`, the `agent_room_*` Tauri commands, moved from an app; the host manages `AgentRoomConfig` to set its user agent and request id prefix. Not compiled here.
- Additive. Feature `workspace-tools` (off by default): `workspace_tools`, the `get_git_branches`, `switch_git_branch` and `search_workspace_mentions` Tauri commands, moved from an app. Not compiled here.
- `HubController::animate_to_pill`, `background_update::patch_is_free` and `startup_extension::effective_presentation`: the guarded hand-back to the pill, the free-patch rule and the owner-session presentation fallback. Moved from HeardRight. Additive. (bogusyogi/heardright#349)
- A repeated `rk_shell_force_close` queues one close, so the close hook is not asked again (#1685).
- Tests: `tests/close_approval.rs` (real windows, a close approval stays with its window; bogusyogi/rightkit#1685) and `tests/update_busy.rs` (feature `update`, install deferred while busy; bogusyogi/rightkit#1019).
- Additive. Feature `daemon-stream` (off by default): `daemon_stream`, the `stream_transport_*` Tauri commands over `rightkit_daemon::loopback::session_stream`, moved from CodeRight; the host passes event and thread names. Needs the `rightkit-daemon` release with feature `app-client`. Not compiled or run.
- Requires `rightkit-daemon` 0.9.9.

## 0.8.22

- macOS: a double-click on the title bar zooms the window also when the pointer moves a little between the clicks, and on unmarked gaps inside a drag region. Needs `core:window:allow-internal-toggle-maximize` (part of `core:window:default`). (bogusyogi/mailright#59)

## 0.8.21

- `PickOptions` takes `keepShortcuts`: on Windows `rk_shell_pick_file` then answers a picked `.lnk` itself instead of its target (#414). Needs the `windows` feature `Win32_UI_Shell_Common`.

## 0.8.20

- Fix: a Windows app that uses `webview2_env` or `boot` was refused by `right-release` for "remote-debugging enablement baked into the binary". `webview2_env` spelled the name of the WebView2 browser-arguments variable, which it only removes or sets after validation. The name is now put together at run time, like the ones in `devtools`. The constant `ENV_ADDITIONAL_BROWSER_ARGUMENTS` is replaced by the function `env_additional_browser_arguments()`. (rightkit#2472)

## 0.8.19

- `image_pixels` (feature `image-pixels`), `AnchorMorph`, `HubController::park_idle`, `webview_data_directory_if_creatable`, `SinkCaller::AnyWebview`. Moved from HeardRight. (bogusyogi/heardright#349)
- `startup_extension`, `run_support`, `single_instance_host::hold`, `host::license_access`, `host::legal_fields` and `host::pro_bridge_wiring`: startup sequencing, licence access, the settings-field legal receipt and the Pro bridge. Moved from HeardRight. (bogusyogi/heardright#349)

## 0.8.18

- `hub_window` hands the launch to the host's native splash on Windows too; it was limited to macOS. A host without a native splash is unchanged (heardright#349). Additive.

## 0.8.17

- Added `save_pdf::save_webview_pdf`: writes the window's print layout to a PDF file without a dialog, through AppKit on macOS and WebView2 on Windows. The file is written beside its destination and moved into place only when it is complete.

## 0.8.16

- `window_state::restoreable_state` clamps a restored window's size and position against the monitor's work area, not the whole monitor, and `restore` leaves room for the window frame. `windows::fit_to_work_area` takes the window frame off before it sets the size, so a fitted window with a title bar no longer grows, and it sets the size only when that changes (rightkit#1022).
- `webview2_env::apply` removes inherited WebView2 loader variables first, so they are gone also when it returns an error (rightkit#938).
- A close approval from `rk_shell_force_close` now belongs to the window that asked for it: it is used once, a repeated request does not add a second one, and it is dropped when the close fails or the window is destroyed, so a later window with the same label asks the close hook again (bogusyogi/rightkit#1685).
- Add named logs (feature `logs`): `logs_commands::NamedLog`, `LogsConfig::with_named_logs` (new field `named_logs`), `LogsRuntime::{tail_named, clear_named, reveal_named}` and the commands `rightkit_logs_tail`, `rightkit_logs_clear_named` and `rightkit_logs_reveal`, which `handler!` registers. The window sends a name, never a path. A tail reads at most `MAX_TAIL_BYTES` (1 MiB) from the end of the file. A host that restricts the `logs` service with `ServiceTrust::with_actions` enables them with `tail`, `clear` and `reveal`.
- Add `boot::begin(BootOptions, before_claim, claim)`: the DevTools process-start guard, the WebView2 profile (Windows), the app's pre-claim step and the app's own instance claim, in that order; `claim_instance: false` skips only the claim. The profile's user data folder is given to the debug-port check.
- Add `single_instance_host::claim_or_exit_with`: `claim_or_exit` whose callback receives the second launch's arguments and folder. `claim_or_exit` is unchanged.
- Add `ShellBuilder::external_open_policy` with `ExternalRefusal` and `PolicyOpener`: the host can refuse any link the shell would open outside the app. Without a policy every admitted link is opened.
- `rk_shell_open_external` and `commands::external_url_shape_allowed` now refuse a URL that holds a space or other whitespace; a clicked link has its spaces encoded first.

## 0.8.15

- F12 (audit R2 W2-05, bogusyogi/rightkit#2099): opening an external link from navigation, restoring a window's saved placement and showing the main window on ready no longer discard their errors; each failure is written to stderr with the window label. Behaviour is otherwise unchanged.

## 0.8.14

- Remove the launch-time read of the Apple sync consent marker (`adopt_account_sync_consent_if_unset`): it always resolved to `false` and only reported a read failure. `run_launch` no longer reads the marker or logs `apple_sync_consent_adopt_failed`. `ProBridgeHost::has_local_sync_choice` is no longer called and is kept only so existing hosts compile (HeardRight #97).
- Split `install_location::migrate_launch_at_login_entry` into `migrate_legacy_launch_at_login_entry` (carry-over of the `tauri-plugin-autostart` entry, which a host stops calling when no supported install can hold one) and `repair_launch_at_login_entry` (rewrite of an enabled entry to the installed path, which stays). `migrate_launch_at_login_entry` calls both, so existing hosts are unchanged (HeardRight #490). Additive.

## 0.8.13

- Add `lifecycle::set_owner_reveal(f)`: an app installs `fn() -> (hidden, background)` once (from `rightkit_control::owner_session()`), and `lifecycle::qa_hidden()` / `qa_background()` answer from it. Both answers are no longer gated on `qa-probes` (the feature is gone from product builds), so a hidden QA run reveals in the background again instead of stealing focus (bogusyogi/rightkit#1822). Without an installed function both answer `false`; the `RIGHTKIT_QA_HIDDEN` and `RIGHTKIT_QA_BACKGROUND` variables are no longer read.

## 0.8.12

- Add `launch_handoff::SplashTokens` (`reserve`, `settle`, `snapshot_accepted`, `consume_close`): the splash token machine for a host with several native show paths, so a close of a replaced splash never retires a newer one. Additive only.

## 0.8.11

- Fixed: a window whose reveal is a background one (`RevealMode::Background`: a hidden QA run with `qa-probes` and `RIGHTKIT_QA_BACKGROUND=1`) is built unfocused, like a never-show host's. Built focused, WebView2 took keyboard focus as it was created and activated the window, so the QA runner's background proof failed although the reveal used `SW_SHOWNOACTIVATE` (Pulse `app.launch` and `journey.hub-sections` on Windows, bogusyogi/rightkit#1822).

## 0.8.10

- Add `relaunch::install`, `RelaunchService` and the command `rightkit_relaunch_for_update`: a JS-callable PID-ordered relaunch after an update, over the existing `relaunch_self`. The command answers `unsupported` until the host calls `install`; with `ShellState` managed it applies the app-caller gate.
- Additive only: no existing item changes.

## 0.8.9

- Add generic app-shell building blocks lifted from a host app; all additive, no existing item changes. `platform_init::{native_platform_name, script, plugin}` (the platform global init script, usable by a builder that does not install the shell); `external_link::{AllowlistOpener, open_allowed}` (an `ExternalOpener` that applies the host's destination predicate before the hand-off); `key_slot::{ensure, ensure_blocking}` (check-only or create-or-read of a local key slot over the host's credential operations); `self_test::{scan_args, has_flag, write_report, run}` (flag scan and atomic JSON report for a release self-test); `entitlement_backend::{BackendRestartTracker, needs_restart, spawn_check}` (restart decision when an entitlement change alters the engine backend); `shortcut_routing::{IntentHost, route_intent, dispatch_on_main, remove_legacy_files}` (verified menu-action and Shortcuts-intent routing, onboarding gate, legacy queue cleanup); `patch_keys::{summary, touches, touches_any}`; `tray_state::{TrayAlertSignal, TrayAlert::apply}`; `close_policy::{CloseHandlers, handle_close_requested}`; feature `crash`: `crash_hang::{MainThreadHang, install_main_thread}`; feature `license`: `host::license_runtime::{LicenseRuntime, EntitlementSpec, LegacyImportSpec}` (client, account, legacy import, observed entitlements and release queue assembled once, with `require_pro` retrying a pending legacy import first, and `license_service`).

## 0.8.8

- Add `hub_window::NativeWindowOptions` (decorations, macOS title bar style, hidden title, background-throttling policy) and `build_window_with_native_options`: native options set before the webview exists, with the same validation, hidden construction and guarded reveal as `build_window`, which now delegates to it with defaults. A route is also refused when it has an authority (`//`) or any control character (it was: a scheme, a backslash or NUL).
- `single_instance_host::ForwardedLaunch<T>` carries a payload (default `()`, so existing hosts compile unchanged): `ForwardedLaunch::new_payload()`, `forward_payload(payload, deliver)` and `bind_payload_app(app, deliver)` keep only the latest forwarded payload until setup binds the app handle and deliver it once through the host function, which owns dispatch to the UI thread; delivery is serialised.

## 0.8.7

- Package docs & examples use neutral host identities. `devtools::OWNER_DECISION` keeps its public `&str` API with a general policy summary; original wording is preserved in release policy documentation. Runtime authorization, markers & compatibility names are unchanged.

- Add a hub controller for show, routing, launch splash & legal handoff. Windows keeps a static hub.
- Add startup planning, reveal, legal latch, renderer park & ordered setup over host callbacks.

## 0.8.6

- Share wallpaper reads, install-location/login-entry policy, forwarded-launch startup coordination, watchdog event logs, close decisions & startup renderer parking. Serialize forwarded opens with app binding & startup readiness; retain failed main-thread scheduling for retry.

- Share Dock activation coordination, window motion & launch handoff. Wait for the host's native macOS close callback or Tauri's destruction event before revealing after retirement.

## 0.8.5

- Added opt-in `background-update`: native metadata-check cadence, one-shot manual checks & cached status. Host supplies timing, readiness, auth headers, tier policy, status routing & diagnostics; existing tray, hub & menu-helper behavior stays unchanged.

## 0.8.4

- Added opt-in macOS `menubar-helper`: supervised nested helper launch, state notifications & authenticated menu/Shortcuts action transport. Exact host-configured Developer ID identities use `rightkit-daemon` 0.9.1 exclusively; role-specific actions, per-connection nonces, sequence checks, bounded replay history & connection/frame limits reject untrusted or repeated requests. Requires bundled-app helpers from `rightkit-child-process` 0.5.14.

- Added `hub_window` for guarded window creation, reveal, rendering suspension, surface sizing, work-area fitting, title-bar configuration & overlay retirement. Window appearance, geometry, reveal source & callbacks remain host inputs. Native Windows anchor morphs require `overlay`; timing & frame constructors enforce bounds.
- Added `tray_state::{IconSet, TrayAlert, set_state_icon, listen_clicks}` for state icons, tooltip overrides & host-handled tray clicks. Icons use one no-follow handle, a 1 MiB read cap & PNG/ICO dimension checks before decoding those bytes.

## 0.8.3

- Added `relaunch::{Protocol, spawn, dispatch, relaunch_self}` for PID-ordered self-restarts on macOS & Windows, plus `launch_origin::{is_login_launch, consume_marker, StartupGate}` for bounded macOS login-start deferral. Helper arguments select only this executable & parent PID; optional restart markers remain native-host supplied. Configurable waits preserve finite timeouts & cap each polling sleep at remaining time.
- Request native update relaunch through Tauri's exit loop so app shutdown callbacks can run on the main-thread path. The trusted-caller and completed-install checks and registered instance-release hooks still apply.
- Added a fallible, retryable legacy legal receipt importer that retains well-formed historical receipts without treating them as current acceptance.
- #1138: `LegalManifest::from_browser_manifest_json` reads the bundled acceptance version and six required browser declaration fields, preserving order and the native material digest. Optional display metadata stays outside the declaration. Existing `from_json` behavior is unchanged.

## 0.8.2

- New: `windows::route_new_windows_with(window, handler)`, the per-window form of `route_new_windows` for an app that sets no app-wide `on_new_window` hook because its windows route differently (host: the main window opens `target=_blank` links as tabs, the HTML inspector leaves them to the system browser). Additive.

- **New: `startup_error::show_with(title, message, &StartupErrorOptions)`** (`show` is unchanged and equals the default options): choose the macOS dialog (`MacosDialog::AlertCritical` default, or `DialogStop`: `display dialog` with an `OK` button and the stop icon), add `MB_SETFOREGROUND` on Windows, set a stderr line prefix, and report a failed `osascript` start as `could not show the start-up error: <error>`. macOS now discards `osascript`'s stdout for the dialog it shows (it printed the clicked button).
- **New: `startup_error::set_window_icon_native::<R>(&WebviewWindow<R>, &Image)`**: `set_window_icon` for any runtime from a decoded image; on Windows it also sends `WM_SETICON` (small, small2, big) so the taskbar does not keep a cached icon.

## 0.8.1

- **New: `ShellBuilder::broker_only_navigation()` and `NavPolicy::decide_broker(&Url) -> Option<NavDecision>`** (default off, nothing changes). With it the navigation policy handles only the `NavPolicy::broker_host` hop (`https://<host>/?target=<url>`: an allowed target opens externally, anything else is refused) and leaves every other top-level navigation to Tauri untouched. `NavPolicy::decide` now calls `decide_broker` first; its result is the same.
- **New: `rightkit_tauri_shell::disable_browser_accelerators(&WebviewWindow)`** turns WebView2's browser accelerator keys off for one window without the shell's webview hardening (the setting `Hardening::disable_browser_accelerators` applies). A no-op off Windows.
- **New: `windows::route_new_windows(&WebviewWindow<Wry>)`** gives a window the shell did not build (for example one from `tauri.conf.json`) the `ShellBuilder::on_new_window` hook: on WebView2 it answers `NewWindowRequested` with the hook (`true` = handled, `false` = WebView2 proceeds). Windows only: Tauri accepts a new-window hook only at window build time, so on macOS and Linux it is a no-op and the window has to be made with `windows::builder`.
- **New (feature `logs`): `logs_commands::early`**, a process-global appender for records written before any `AppHandle` exists (panic hook, startup errors): `early::configure(path, max_file_bytes)`, `early::set_recording(bool)` (default off), `early::append(&EventRecord)`. It appends synchronously to the same file as the runtime; `logs_commands::install` adopts the recording switch when the app set one.

## 0.8.0

- Fixed: `handler!` compiles with `viewer` on and `host-services` off (the default features): the preview document commands, which exist only with `host-services`, are listed only then (#1572).

- **New (feature `pro-bridge`): the host words the helper status text.** `ProBridgeHost::describe_helper_condition(&HelperCondition) -> String` (default method, returns `HelperCondition::default_text()`, which reproduces today's strings exactly, so existing hosts are unchanged). `HelperCondition` (`#[non_exhaustive]`): `NotBundled { helper_name, reason }`, `Spawn { helper_name, detail }`, `TimedOut { helper_name, secs }`, `Helper { detail }`, `Other { message }`. The not-bundled refusals and the status row's `keychainDetail` go through it. A host that wants shorter wording returns it, for example `"<name> helper not bundled — Apple device continuity unavailable"` (ignoring `reason`), `"spawn <name>: <detail>"` and `"<name> timed out"`.

- **Changed (feature `pro-bridge`, unpublished `HelperCondition`): the helper conditions carry the raw facts so a host can word them.** `Spawn { helper_name, detail, kind }` (`detail` is the full OS error text, `kind` the `io::ErrorKind` text the default wording shows), new `NoOutput { helper_name, stderr }`, new `Unparseable { helper_name, error, line }`, `TimedOut { helper_name, secs, stderr }`, `Helper { detail, reported }` (`reported` is the helper's `error`, else its `detail` field). They come from `rightkit_credentials::apple_helper::AppleHelper::last_failure()`; `HelperCondition::default_text` is unchanged for every case. `stderr`, `line` and `reported` are helper output: show them in the app's own Settings, do not send them to a remote service or shared log. Only the status row's `keychainDetail` goes through the host; the log lines of the setters keep the credential layer's text.
- **Documented (feature `pro-bridge`):** the pro-bridge commands apply the `ServiceTrust` the app registers with `HostServicesBuilder::pro_bridge` (no default label; the app names the window, content webviews are always refused), and with `helper_team_id = None` no `codesign` probe is run.
- **New: `ProBridgeConfig::with_unbundled_sibling(bool)`** (default off): the unpackaged development fallback to a bare helper file beside the running executable, through `rightkit_child_process::LoginItemOptions::allow_unbundled_sibling`. Documented: `helper_team_id = None` (default) builds the helper with `AppleHelper::new` and enforces no code signature; `Some` verifies the signature before every spawn. Compiled on Linux and Windows only; the macOS-only lookup change was not compiled.
- **New (feature `license`): `LicenseHostService::with_before_status(Arc<dyn Fn() + Send + Sync>)`.** The hook runs before every status read: the `rightkit_license_status` command and the fresh read behind each `rightkit://license-changed` event (set it before `on_change`, which captures it). It has no result and cannot refuse the read, so an app can retry a failed in-place licence import before the view is read without its own `LicenseOps`. Nothing else changes; default none. For an app moving from its own `LicenseOps` to the default service (`LicenseHostService::new`): set `with_lease_activation(true)`, `with_host_trial_platform(true)` (and the trial options) on the `LicenseClientConfig`, lend the queue with `with_release_queue`, and add this hook. Two things then become live that a custom `LicenseOps` left `unsupported`: `rightkit_license_link_request` / `_link_redeem` (the client's real link calls) and, once a queue is lent, `rightkit_license_retry_pending_releases` (drains the same queue as the app's own command; the two can coexist). They are enabled by the service trust's actions: an app that does not want them lists the actions it uses in `ServiceTrust::with_actions([...])`, and the others then answer `forbidden`.

- **New (feature `pro-bridge`): the five `pro_bridge_*` commands** (`pro_bridge_status`, `pro_bridge_set_keychain_sync_enabled`, `pro_bridge_set_pro_resolution_enabled`, `pro_bridge_set_sync_enabled`, `pro_bridge_suppress_consumption`), listed by `handler!`, with the names, arguments and JSON shapes the apps' own wrappers had. They sit behind `ServiceId::PRO_BRIDGE` and the host caller policy: register a `ProBridge` with `HostServicesBuilder::pro_bridge(trust, Arc<ProBridge>)` (trust actions: the command names without the prefix) and keep your own `Arc` to call `ProBridge::run_launch`. `ProBridge`, `ProBridgeConfig`, `ProBridgeHost` and `ProBridgeHostService` are re-exported from `host`.

- New feature `viewer` (on by default) gates the document-viewer surface: modules `preview`, `stream`, `site`, `print`, `content_webview`, their re-exports, `ShellBuilder::{preview_protocol, stream_protocol, site_protocol}`, the `ShellState` stream/site fields, the `rk_shell_stream_grant`, `rk_shell_site_grant`, `rk_shell_site_revoke`, `rk_shell_print` and `rightkit_preview_*` commands (and their entries in `handler!`), `Denial::PreviewDocument`, `refuse_preview_document` and `host::policy::PREVIEW`. An app that uses none of them opts out with `default-features = false`; an app that already uses `default-features = false` and one of them must now add `viewer`. `rk_shell_status` omits `streamScheme`, `streamSchemes` and `siteScheme` without it.
- `random_hex` and the OS entropy reader moved to an internal module shared by the path broker, previews and the updater (the broker's duplicate reader is gone); behaviour unchanged.

- **New: `OverlayService::set_full_screen_policy(id, policy)`** changes an overlay's `FullScreenPolicy` while it lives, for an app whose rule depends on its own state (an active overlay stays above a full-screen program, a resting one hides). It acts at once on the last verdict: a shown overlay hides when the policy becomes `Hide` and a program already fills its monitor, and returns on `StayAbove`. Also on `OverlayHost`, `Overlay` and `OverlayCore`.
- **New: `OverlayService::watch_full_screen(app, FullScreenWatch)`** (feature `overlay`) keeps every overlay's per-monitor full-screen verdict current. On Windows a worker re-evaluates on foreground, minimise and resize events (`rightkit_overlay::windows::run_foreground_event_pump`), coalesced (focus burst 40 ms, one settle pass 500 ms later, resize 150 ms), plus a periodic pass every `FullScreenWatch::fallback_interval` (at least 500 ms; the app chooses, for example 30 s when it trusts the events). `FullScreenWatch::probe` takes a `FullScreenProbe`, so `require_borderless` is available. One watcher per process; dropping the `FullScreenWatcher` stops it. Off Windows it starts nothing (the app supplies the verdict through `refresh_full_screen_with`). Nothing changes for an app that does not call it.
- **New: the settings bridge accepts a flat `Document`** (`Document::open_flat_path`), so an app with a flat `settings.json` that a sidecar also reads can use `rightkit_settings_*` instead of its own commands. A flat file's revision is a content hash: it is sent as `revisionText` (16 hex digits) with no numeric `revision`.
- **Additive wire: `revisionText`** (string) next to `revision` in `get`/`patch`/`reset`/`describe` answers and the `rightkit://settings-changed` payload (the decimal of the number for a versioned document), and in `revision_conflict` details (`expectedText`, `actualText`). `expectedRevision` is a number or a string (`SettingsBridge::patch_expecting` / `reset_expecting`, `ExpectedRevision`). `rightkit_settings_subscribe` answers the number as before, or the `revisionText` string for a flat file.
- **Fixed: a write that is stored but failed a later step no longer reports a guessed revision** (`before + 1`): the bridge re-reads it, and when that fails too the snapshot has no revision (`revision`/`revisionText` absent) with the `warning`.
- **Changed (Rust shapes):** `SettingsSnapshot::revision`, `SettingsDescription::revision` and `SettingsChange::revision` are `Option<u64>` (`None` for a flat file); each gains `revision_text`; `SettingsError::Conflict` gains `opaque: bool`. JSON for a versioned document is unchanged except for the added fields.
- **Fixed: licence removal uses the lent release queue.** `LicenseHostService::deactivate` calls the new `LicenseOps::deactivate_with_queue` (default: plain `deactivate`) when a queue was given with `with_release_queue`, so an offline removal no longer leaks the seat. Pair it with `rightkit_license::CredentialReleaseQueue`.
- **Changed: the default `LicenseOps` for `LicenseClient` follows the client config** (`with_lease_activation`, `with_host_trial_platform`) instead of always using the typed-key activation and the platform-less trial request. Defaults unchanged.
- **Fixed: the legal receipt read command returns a receipt of an earlier version** as `{ record, current: false }` (what `@rightkit/onboarding` expects) instead of `null`, which treated a user in the middle of setup as first-run. New `LegalReceiptService::read_state` and `LegalRead`; `read` is unchanged.
- **New: `LicenseAuthority::with_refresh_before_private(true)`** re-validates the licence, best effort, before a private binding is captured (a failed refresh keeps the stored entitlement). Off by default: a binding is captured on every update check, so it costs one licence request per check and, offline, that request's timeout. An app that wants a fresh entitlement only at install calls `UpdateAuthProvider::refresh_best_effort` there.

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4, `rightkit-crash` 0.3 -> 0.4, `rightkit-daemon` 0.5 -> 0.8, `rightkit-instance` 0.1 -> 0.2, `rightkit-job-queue` 0.5 -> 0.6, `rightkit-logs` 0.3 -> 0.4, `rightkit-models` 0.5 -> 0.7. 0.7.3 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.8.0 instead of changing 0.7.3 in place (#1572).
- `host::models` module doc names the suite layout (one revision per model) that `rightkit-models` 0.7 uses; no code change.

## Unreleased

- New feature `pro-bridge` (implies `license`; adds `rightkit-credentials`, `rightkit-fs`): `host::pro_bridge` with `ProBridge`, `ProBridgeConfig` (helper name, optional signing team, consent marker, state file) and `ProBridgeHost` (licence client, `has_pro`, log sink). It is the one Pro continuity across Apple devices: the iCloud-Keychain helper over `rightkit_credentials::apple_helper`, the device-only state file (`pro-bridge-state.json` format of the live host, read in place, legacy `sync_enabled` migrated once), the launch algorithm over `LicenseClient::{bridge_publish, bridge_exchange}`, and `status`, `set_keychain_sync_enabled`, `set_pro_resolution_enabled`, `set_sync_enabled`, `suppress_consumption`. Compiles on every OS; the helper is found only on macOS. The Tauri commands stay a one-line wrapper in the app.
- `ShellBuilder::webview_data_directory(path)` (`ShellState::webview_data_directory`): `windows::builder` and `windows::open` set it as the WebView2 user data folder on each window builder (Windows only), so an app no longer has to export an environment variable. Unset, behaviour is unchanged.
- Renderer log bridge: `prepare_batch_filtered` keeps a record that fails to parse as a Warn carrying its event name (`unknown` when it has none) instead of counting it invalid. Non-objects and bad names stay invalid.
- `ShellPlugin` injects `window.__RIGHTKIT_PLATFORM__ = "macos" | "ios" | "windows" | "linux"` (the value `platformInitializationScript` returns) in every profile, `lifecycle_only` included; apps no longer hand-write it. Nothing is injected on other targets.
- `LeftClick::Emit`: a left click opens no menu and touches no window, it only emits the `click` tray event, for an app that handles the click itself.
- `tauri` feature `image-ico` is on, so `TraySpec::icon_png` also accepts `.ico` bytes.
- Docs: the `qa-probes` comments no longer promise a debug-assertions gate or a `compile_error!` (neither exists since the debug-assertion switches went); the feature is only a dev/QA feature a release build must not enable.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.7.3 (unpublished)

Issues bogusyogi/rightkit #414, #498, #638, #746, #869, #938, #1019 (Rust side), #1021, #1022, #1050, #1051, #1052, #1053, #1054, #1069, #1101, #1105, #1130 (Rust side), #1132, #1138, #1150. Source-level only: not compiled in this pass; the integration owner runs the gate.

- #1027: `LogsConfig::sink: Option<Arc<dyn rightkit_logs::LogSink>>` (writes, the flush before a collect and the clear go through the app's own queue, so the shell builds no second writer over its files; `clear()` removes every file the sink owns in queue order), `LogsConfig::record_filter: Option<RecordFilter>` (`Fn(Value) -> Option<Value>` before key redaction; dropped records count in the new `WriteReport::filtered`; `prepare_batch_filtered`), `LogsConfig::primary_source_name` (default `renderer`; names the primary source in the bundle and the clear report). `LogsConfig::settings` already covered the settings provider. `LogsConfig` implements `Debug` by hand because the sink is not `Debug`. Requires `rightkit-logs` 0.3.9 (`LogSink`).
- #1032: `host::account` (feature `license`): `ServiceId::ACCOUNT`, `AccountHostService`, `HostServicesBuilder::account_client(trust, AccountSessionClient)` and the nine commands `rightkit_account_status`, `_refresh`, `_request_sign_in { email }`, `_complete_sign_in { code }`, `_sign_out`, `_list_devices`, `_rename_device { device, label }`, `_remove_device { device }`, `_delete { confirmed }` (only `true` makes the delete confirmation). Rejections are the client's `{ code, reason? }` or a `{ code, message }` host error (`forbidden`, `unsupported`). Carried by `handler!`.
- #1036: `rightkit_license_retry_pending_releases` (answers `{ attempted, settled, kept, acknowledgeFailed }`) over `LicenseOps::drain_pending_releases`; the app lends its durable queue with `LicenseHostService::with_release_queue`, else the command answers `unsupported`.
- Command names reconciled with the TS packages (Rust names kept): `@rightkit/tauri` `createNativeFetch` now calls `rightkit_app_update_fetch`, and `@rightkit/app-update` boot probation calls `rightkit_boot_status`, `_stage`, `_ok`, `_begin`.
- #963: `content_webview` module: `ContentWebviewSpec` opens a window onto a remote `https` origin (`content_webview::open`). Top-level navigation is limited to `allowed_origins` (the shell's own navigation hook stands aside for a registered content window); a sized `window.open` to a `popup_origins` origin from an allowed page becomes an in-app popup, any other web link opens in the system browser, other schemes are refused. `ContentProfile::new(slot, root)` gives a persistent profile slot (`data_directory` on Windows and Linux, registered with the DevTools tripwire before the webview exists; a `data_store_identifier` derived from the slot on macOS 14+); no profile means incognito. `validate` refuses a spec whose attested capabilities grant the window IPC, or without the ACL manifest attestation. `registration()` returns the `ContentWebview` to hand to the builder under `DevToolsPolicy::ContentOnly`; under `Denied` the window is non-inspectable. Closing destroys the webview and forgets its registration. Windows only (no child webview). Consumer adoption is tracked outside this package.
- #970 (updater): `update::managed_install::{detect, classify, ManagedInstall}` recognise an install a package manager or store owns (Mac App Store receipt, Homebrew, MacPorts, Nix, MSIX or Microsoft Store, Scoop, Chocolatey, WinGet portable, Snap, Flatpak, a distribution package under `/usr`). `UpdateHost::check` refuses it with `unsupported` unless `UpdatePolicy::allow_managed_install(true)`; no wire vocabulary changed.
- #1069: `UpdatePolicy::right_suite` appends `platform=<darwin|windows>` (the OS part of `update::current_platform`) to the release-status URL, so the status read is filtered per platform.
- #1105: `WindowSpec` gains `maximizable`, `minimizable`, `transparent` and `background_color: Option<[u8; 4]>` (RGBA). Unset fields keep the builder defaults.
- #1052 / #938: `webview2_env::ProfileEnv` gains `default_background_color(Option<[u8; 4]>)` (sets `WEBVIEW2_DEFAULT_BACKGROUND_COLOR`) and `keep_existing_user_data_folder(bool)`; `apply` creates the user data folder before the first webview. On Windows `apply` removes an inherited `WEBVIEW2_USER_DATA_FOLDER`, `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` or `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` the profile does not set; `keep_existing_user_data_folder(true)` keeps a launcher-chosen folder.
- #638: `WindowOpenDecision::ProtocolConsent { scheme }` for a non-web scheme that needs consent (the shell refuses it, as before). `NavPolicy::pinned_origin(..)` is consulted by the shell's window-open hook, so a popup opens only from the pinned origin. `NavPolicy` gains the `pinned_origin` field (Default: none).
- #1054: `windows::activate_app(app)` (macOS: `NSApplication activateIgnoringOtherApps:`; no-op elsewhere), called by the foreground Full reveal on macOS after `app.show()`.
- #1051: `rk_shell_reveal(path)` reveals a broker-granted existing file in the OS file manager through `rightkit_child_process::reveal`; an ungranted path is refused with `broker_denied`. Needs `Module::Broker`.
- #746 (part): `rk_shell_set_fullscreen(on: bool)` sets an explicit fullscreen state. Items still open on #746: named-surface sizing, file dialog, webview drag-drop, snapshot event channel.
- #1150: `ShellBuilder::on_close_requested(|app, label| CloseDecision)` with `Allow`, `Prevent` and `Defer`, run first in `CloseRequested` (before the window-state save and close-to-tray). `rk_shell_force_close` closes the calling window once past the hook. `CloseDecision` is re-exported at the crate root. Not yet covered: app quit (`ExitRequested`) does not consult the hook.
- #1053 (part): `ShellPluginBuilder::lifecycle_host()` keeps the builder open after the lifecycle-only profile, so `.with(Module::NavigationPolicy)` can opt webview-policy modules back in. `ShellBuilder::on_new_window(|url| bool)` hands a page's `window.open` request to the app first (`true` = handled, refused to the shell). Browser accelerator keys: `with(Module::JsHardening)` plus `hardening(Hardening { disable_browser_accelerators: true, .. })`.
- #746 (rest): `dialog` feature (optional `tauri-plugin-dialog` 2.7, the app registers `tauri_plugin_dialog::init()`): `rk_shell_pick_file` and `rk_shell_pick_folder` (async; the picked path is canonicalised and granted to the broker). Drops on a window emit `EVENT_DROP` (`rightkit-shell://drop`, `{ paths, x, y }`, paths granted, position logical). `emit_snapshot` emits `EVENT_SNAPSHOT` (`{ seq, snapshot }`, process-wide sequence). Named surfaces (sizing) were already in `surface.rs` (`SurfaceSpec`, `rk_shell_set_surface`).
- #1022: `MonitorSnapshot` carries the work area (`work_x`, `work_y`, `work_width`, `work_height`, `#[serde(default)]`); `correct_offscreen` clamps against it; `windows::fit_to_work_area(app, label, WorkAreaFit) -> FitOutcome` (shrink, clamp, re-centre a window docked within `recenter_within_px` of the bar, skip maximised).
- #869: `ShellBuilder::start_accessory(true)` starts under the macOS Accessory policy; the tracker starts Accessory. Windows background reveal shows without activation (`ShowWindow(SW_SHOWNOACTIVATE)`).
- #1050: `WindowSpec::modal` (parent disabled; re-enabled and refocused on the child's `Destroyed`) and `WindowSpec::payload` (one-shot; `rk_shell_take_payload` returns it once).
- #1101: `SettingsBridge::with_apply(|candidate| -> Result<Undo, String>)` runs between validation and commit; `Undo` runs when the commit fails (conflict or storage error). Revision stays a `u64`: the bridge's revision is the store's counter; an app with a string revision keeps its counter in the document.
- #1132: `TauriUpdateConfig::check_timeout` (manifest check) separate from `timeout` (download); `suite_timeouts(app_key, check, download)`. A check refused `tierIneligible` on the private route retries on the public route. `rightkit_update_relaunch` restarts after a completed install (single-instance claims released first), refused otherwise.
- #1019 (Rust side): `UpdateHost::set_busy(bool)` and `rightkit_update_set_busy`; an install while busy is refused `deferred` (`InstallReason::Deferred`, `UpdateMessage::Deferred`), keeping the handle. The app's `deferred` text is for `@rightkit/app-update`.
- #1021: `OverlayService::refresh_full_screen_with(app, verdict)` and `refresh_full_screen_per_monitor(app)`, per-overlay on the overlay's own monitor (`rightkit-overlay` 0.2.2 `foreground_fullscreen_on`).
- #1130 (Rust side): `rightkit_license_link_request` and `rightkit_license_link_redeem`; `LicenseOps` gains defaulted `link_request` and `link_redeem` (unsupported by default).
- #1138: `LegalManifest::from_json(version, json)` computes the material digest (SHA-256 of `role|id|version|sha256` lines, sorted by role, newline-joined, as `@rightkit/legal` `materialDigestInput`). `host-services` now enables `dep:sha2`. Roles are sorted by byte order; `localeCompare` agrees for the ASCII role names in use.
- #414: `CloseBehavior::DestroyAndRecreate`: closing the main window destroys it and the process keeps running; a reveal, a tray click or a second launch recreates the main window from its `tauri.conf.json` entry with the shell's policy. Single-instance is plain Rust already (`single_instance.rs`).
- #498: `startup_error::show(title, message)` (`MessageBoxW`; `osascript display alert` with argv, not spliced text) and `startup_error::set_window_icon(window, png)`. The WebView2 user-data part is #1052.
- Removed: the `dev-overrides` feature (Adrian's rules: no test-mode code, no debug assertions, QA runs against the real installed build, never localhost or a dev server). `NavPolicy::default()` has `allow_loopback: false` in every build (the field stays for an app that sets it in its own code), and `webview2_env::apply` always scrubs the inherited WebView2 loader variables on Windows. An app that enabled `rightkit-tauri-shell/dev-overrides` must drop it from its features (the host hub `src-tauri` manifest does). `qa-probes` is unchanged.
- #1049: `MenuSpec` gains `order: Vec<MenuSlot>` (top-level menu order: App, File, Edit, View, Window, Help or `Group(label)`; listed slots first, the rest in default order, App always first on macOS), `omit_menus: Vec<BuiltinMenu>` (do not build a built-in menu; the App menu cannot be omitted, File cannot while settings or a Quit / Close Window override would live in it) and `placements: Vec<MenuPlacement>` (per built-in menu: `start` and `end` entries, including checks and nested submenus, and `omit: Vec<BuiltinItem>` for About, Services, Hide, Fullscreen, Minimize, Maximize, Close Window). `MenuGroup` gains `platforms: Vec<MenuPlatform>` (empty = every OS) with `MenuGroup::new(label, entries)` and `.only_on(..)`; struct-literal users add `platforms: vec![]`. View is built on Windows and Linux only when a placement gives it entries. Every item built from the spec, wherever placed, is driven by `rk_shell_set_menu_state` and `rk_shell_set_menu_item_checked`. Decision: an additive spec with a pure ordering function (`menu::resolve_order`) rather than a second menu builder, so host can delete `native_menu.rs` and keep the shell's ordered quit.
- #640: `consent` module: `consent::ask(&ConsentPrompt)` shows the native three-choice dialog (Deny, Allow once, Always allow) with the app's own button labels: `TaskDialogIndirect` on Windows (Common Controls v6, already required by the Tauri window stack; `build.rs` embeds it for tests and benches; `windows` feature `Win32_UI_Controls`), `display alert` through `osascript` (argv, not spliced) on macOS, `unsupported` elsewhere. `GrantStore` (with `FileGrantStore`) remembers Always allow by scheme, `consent_surface(pinned, current)` lets only a page of the pinned origin prompt, and `ShellBuilder::protocol_consent(ProtocolConsent)` wires `WindowOpenDecision::ProtocolConsent` to the dialog and the system opener. Esc and the close box are Deny; Deny is the default button. The Dell run of the dialog is still to do.
- #956 (and #519): the runtime-neutral modules are now crates the shell depends on and re-exports at their old paths: `rightkit-autostart` (`autostart`, `login_item`), `rightkit-instance` (`instance`, `single_instance`, the legacy handoff), `rightkit-clipboard` (the raw clipboard; the shell keeps `take_item` and `ClipboardItem` because they grant files through the path broker), `rightkit-presence` (`presence`), `rightkit-deep-link` (`deep_link`). No behaviour change for current consumers. `single_instance::hold`, `release` and `release_all` are now `pub`. The Tauri-bound modules (tray, menu, window state, idle, watchdog, frameless, hardening, notify policy, OS settings panes) stay. Names follow the `rightkit-<capability>` rule of the sibling crates (`rightkit-app-lock`, `rightkit-clipboard-history`, `rightkit-hotkeys`) and the plan's own list (autostart, instance, clipboard, presence, deep-link).
- #867: `rightkit-signal` 0.1.0 is re-exported as `rightkit_tauri_shell::signal`: `post(name)`, `Watcher` (observe names; Darwin notifications on macOS, `Local\` named events on Windows), `Lease` (repeating post while a probe is true) and `LeaseMonitor` (live while the last post is younger than a ttl).
- #958: `notify` delegates delivery to `rightkit-notifications` (macOS UserNotifications, Windows WinRT toasts, Linux freedesktop); the duplicate platform code and the `tauri-winrt-notification` dependency are gone. The shell keeps its policy (sound cooldown, Do-Not-Disturb, QA-quiet) and the macOS delivered-notification read-back until the neutral crate has one. `notify::windows_sound`, `toast_payload` and `ToastPayload` are removed (the neutral crate maps sound names). `notify::status` reports `supported` on Linux. Background QA posts silently; the macOS Passive interruption level is not carried over.
- #448: feature `app-update` (`rightkit-app-update` 0.1.0): `host::AppUpdateHostService` (`ServiceId::APP_UPDATE`, `HostServicesBuilder::app_update(trust, service)`), commands `rightkit_boot_status`, `rightkit_boot_stage`, `rightkit_boot_ok`, `rightkit_boot_begin` and `rightkit_app_update_fetch`. `HostServices::install` evaluates the boot sentinel once with the running version; `rightkit_boot_status` answers `{ kind: "none" | "probation" | "reinstallRequired" | "stale" | "unknown" }`. The fetch command runs under the app's native `FetchPolicy` and rejects with the closed `{ code, message }` of `FetchError`. Reinstall guidance only; no rollback.
- #955: `ShellBuilder::webview_lifecycle(WebviewLifecycle::DestroyOnHide)`: hiding the main window (a hiding close, the tray toggle, `rk_shell_window` `hide`) destroys it so the webview and its WebView2 processes can end, and the next reveal recreates it (it implies the keep-running rule of `CloseBehavior::DestroyAndRecreate`). Geometry is saved before the destroy; the idle controller is skipped for a destroyed window. Whether the WebView2 tree exits is a Dell measurement.
- Tests: the example app's end-to-end journey (`example-app/tests/e2e.rs`) runs under a verified snapshot of the app's real data (`rightkit_qa::snapshot::arm`, restored when each test ends; `[snapshot]` in `rightkit-qa.toml`), as rightkit-qa 0.10.3 requires (#1437).
- Lock: the new path dependencies (`rightkit-autostart`, `-clipboard`, `-deep-link`, `-instance`, `-presence`, `-signal`, `-notifications`, optional `-app-update`) and the removed `tauri-winrt-notification` change the lockfile, as do `tauri-plugin-dialog` (optional) and the `host-services` `sha2` edge change `Cargo.lock`; the integrator regenerates it through the gate.
- Source-level only: not compiled in this pass; the integration owner runs the gate.

## 0.7.2

- Tests: the app-lock tests take `ScriptedAuthenticator` from `rightkit-credentials` through a dev-dependency with `memory-backend` (credentials 0.4.4 has no `debug_assertions` switch). No source change.

## 0.7.1 (GATE-CONTRACT GC-A07)

- Changed: no `debug_assertions` switches. The dev build is the release profile plus `qa-native`, so `qa-probes` (frameless, clipboard, `lifecycle::qa_hidden` / `qa_background`) now compile under the feature alone, the `compile_error!` that refused `qa-probes` without debug assertions is removed (the release scan forbids the feature in a release), and the inspector close in `devtools` is gated on `content-devtools` only.

## 0.7.0 (unpublished)

BREAKING (source), so the next version is 0.7.0 (the registry records 0.6.0): `LogsRuntime::clear` changes its return type, and `rightkit_crash_window_error` moves from `host::crash` to `crash_commands`.

- Dependency: `sha2` 0.10 -> 0.11 (updater feature). Its digest output no longer formats with `{:x}`; the download hash is written through a local lower-hex helper. (rightkit#1284)
- **New: `ShellPluginBuilder::host_windows()`, `Shell::host_windows_plugin()` and `ModuleSet::host_windows()`.** The profile for an app that owns its windows: it turns off `WindowState`, `ShowOnReady`, `Presence` and `Watchdog` (`Module::HOST_WINDOWS_OFF`) and keeps `JsHardening`, `NavigationPolicy`, `RevealOnReopen` and the state modules. Like `lifecycle_only`, it leaves `ShowOnReady` and the cache repair off by default, but it keeps the webview policy that `lifecycle_only` removes.
- **New: `ShellPluginBuilder::with(Module)` and `ShellPluginBuilder::modules()`.** `with` re-enables one module after a profile or `without`; `modules()` returns the set `build()` would install.
- **Docs: `lifecycle_only`, `Shell::lifecycle_plugin` and `ModuleSet::lifecycle_only` now say to prefer `host_windows`,** because `lifecycle_only` also removes JS hardening and the navigation policy. Behaviour is unchanged.
- **BREAKING (source): `LogsRuntime::clear` now returns `ClearReport` instead of `io::Result<()>`.** A Rust caller that wrote `runtime.clear()?` must read the report (`is_complete()`, `cleared`, `failed`). The command `rightkit_logs_clear` answers the report when complete.
- **Fixed: `rightkit_logs_clear` cleared only the renderer log.** It now also clears every `LogsConfig::clear_sources` entry (`ClearSource::new`, `ClearSource::jsonl`, a `tracing` family through its guard), attempts all of them even after a failure, and rejects with `clear failed for: <source> (<error>), ...` when any failed, so the client never reads a partial clear as success. Error text goes through `scrub_text` and `redact_url_text`.
- **New: `LogsConfig::settings` (`SettingsSnapshot`).** Called on each collect; its value fills the bundle's `metadata.settings` after key redaction and scrubbing. A panicking closure yields `{"error":"settings snapshot unavailable"}`. Unset keeps `{}`.
- **BREAKING (source), new: `crash_commands` (feature `crash`).** `rightkit_crash_window_error` no longer needs `host-services`: `crash_commands::install(app, CrashConfig, WindowErrorGate)` manages a `CrashSink`, and `handler!` lists the command whenever `crash` is on. The caller must be an app webview. With `host-services` and a registered `CrashHostService` the host path (central caller policy, then the owner's gate) is taken unchanged and wins over a sink. With neither, the command answers `unsupported`. `host::crash::CrashHostService` keeps its public items, but the command moved from `host::crash` to `crash_commands` and now rejects with `ShellError` (same `{ code, message }` wire shape). An app that enables `crash` without `host-services`, uses `handler!` and also lists its own `rightkit_crash_window_error` now has two commands of that name; drop its own and call `crash_commands::install`, or the shell's answers `unsupported` and renderer crash capture is lost.

- **New (`update-license`): updater key rotation (C3-14).** `TauriUpdateConfig::suite(app, timeout)` takes the feed and the key from the Right Suite contract, `TauriUpdateTransport::suite(app_handle, app, timeout)` and `with_suite_keys()` accept every key the contract lists: a release signed by another accepted key that has not ended is checked with that key (a second manifest request, authorized separately); an unlisted, ended or unreadable-signature release is refused before any download, and a server that changes its answer between the two requests is refused. A transport built with `new` accepts only its config's key, as before.
- **Deprecated (`update-license`):** `TauriUpdateConfig::right_suite(app, public_key, timeout)`; the key is the contract's, not the app's.

## 0.6.0 (2026-10-23)

- **BREAKING (source): `UpdatePolicy` gains the public field `release_status_url: Option<Url>`.** Apps building it with `UpdatePolicy::new(hosts)` (all current apps) are unaffected; a full struct literal must add the field.
- **New (`update-license`): `UpdateHostPolicy::right_suite(app)`, `UpdatePolicy::right_suite(app)`, `TauriUpdateConfig::right_suite(app, public_key, timeout)`** build hosts, the updater endpoint and the release-status URL from `rightkit_license::suite_api` (rightkit#940); apps drop their own host literals and the `plugins.updater.endpoints` copy in `tauri.conf.json`.
- **New: native release status.** `UpdateHost::release_status()` and the command `rightkit_update_release_status` (authorization action `release_status`): https only, no redirect, 200 only, 16 KiB body cap, strict `{schema: 1, appKey, platform, patchVersion, updateVersion}` shape. `UpdateTransport::release_status` has a default, so custom transports keep compiling. `rustls` (ring) becomes an optional dependency of `update`.

## 0.5.1 (unpublished staging)

- **Fixed: features `update` and `update-license` were unusable in a Tauri 2.12 app.** `tauri-plugin-updater` was pinned `=2.10.1`, while Tauri 2.12 apps resolve 2.14, so Cargo could not select both (host, 2026-10-23: blocks its native licence cutover). The requirement is now `>=2.10.1, <3`. Checked with a consumer-shaped crate: tauri 2.12.5 + tauri-plugin-updater 2.14.0 + features `update,update-license`, `cargo check` green on macOS through the broker. The RightKit workspace lock stays on 2.10.1 until the Tauri 2.12 move; runtime behaviour on 2.14 is the app's qualification.

## 0.5.0 — 2026-10-23

Status: nothing in this section has been compiled, tested or run, and CI has not run on it. The entries are read from source (`crates/rightkit-tauri-shell/src/**`, `tests/**`, `Cargo.toml`); none is verified by a build. Qualification still owed: `rustfmt --check` on the changed Rust files, `cargo test` and `cargo check` with the `wv2-0_38` and `wv2-0_39` feature sets, and a signed-fixture updater test on macOS (cancel, signature, install).

**Windows binding default.** `default` now selects `wv2-0_39` for fresh Tauri 2.12 registry consumers. Apps locked to Tauri 2.11 must use `default-features = false, features = ["wv2-0_38"]` & retain any other selected shell features. Explicit 0.38 support remains; enabling both generations still selects 0.39. Workspace gate rows select 0.38 explicitly against their existing 2.11 lock, while PK08 keeps bare defaults to qualify fresh registry resolution.

**Feature flags.** All new service flags are off in `default`, and each new service dependency is optional (`Cargo.toml`).

- `host-services`: adds `rightkit-app-settings` 0.3.0 (default features off) and the `host` module (`src/host/`): settings bridge, write-only API-key slots, legal receipt, and the caller policy `HostCallerPolicy`.
- `logs`: adds `rightkit-logs` 0.3.4 and `src/logs_commands.rs`.
- `crash`: adds `rightkit-crash` 0.3.4 with its `window-errors` feature (renderer error capture, enabled by the shell's dependency line in `Cargo.toml`), and `watchdog::crash_capture` with `CrashCaptureOptions` (`src/watchdog.rs:1085-1104`). With `host-services` it also registers `rightkit_crash_window_error`, the renderer error sink (`src/host/crash.rs:35`; `HostServicesBuilder::crash`, `src/host/mod.rs:314-316`).
- `models`: implies `host-services`; adds `rightkit-models` 0.5.0 (default features off) and the native model store commands in `src/host/models.rs` (`HostServicesBuilder::models`, `src/host/mod.rs:302-304`).
- `license`: implies `host-services`; adds `rightkit-license` 0.2.4 with feature `update-auth`.
- `update`: implies `host-services`; adds `tauri-plugin-updater` =2.10.1, `reqwest` 0.13.5 (`rustls-no-provider`), `sha2` 0.10 and `tokio` 1 (`macros`, `time`).
- Workspace lock: dev-dependency `tauri-utils >=2.9.3, <2.10` keeps the shared `Cargo.lock` on tauri-utils 2.9.x so tauri 2.11 `test` builds (tauri-plugin 2.7+ pulled tauri-utils 2.10.2 into the lock, E0063 `app_directories_override`). Dev-only: published requirements are unchanged and apps on Tauri 2.12 are unaffected.
- `update-license`: implies `update` and `license`; adds `url` 2 and the licence authority `LicenseAuthority` (`src/update.rs:1317`).
- `overlay`: adds `rightkit-overlay` 0.2.0 and `src/overlay_host.rs`.
- Documentation: README feature table now lists `qa-probes` and `app-lock`; the stale `dev-inspect` feature text is removed (the feature does not exist in `Cargo.toml`; `DEV_INSPECT_COMPILED` is always `false`, `src/devtools.rs:60-62`).
- `pdf-host`: implies `host-services`; adds `rightkit-pdf` 0.3.3 with its `host` feature (`Cargo.toml`) and `src/pdf_host.rs` (`src/lib.rs:51`). PDFKit drives the view on macOS; every other platform answers `unsupported` (`src/pdf_host.rs:41`).

**New modules.** Compiled on every feature set: `associations`, `caller_gate`, `open_paths`, `os_settings`, `preview`, `print`, `surface`, `webview2_env`, `webview2_menu` (`src/lib.rs`). Behind features: `host` (`host-services`), `logs_commands` (`logs`), `overlay_host` (`overlay`), `update` (`update`), `pdf_host` (`pdf-host`).

**Commands.** Registered by `handler!` in `src/lib.rs` (`__rk_handler_*` macros for the feature-gated families):

- `rightkit_settings_describe|get|patch|reset|subscribe|unsubscribe`, `rightkit_secrets_presence|set|clear`, `rightkit_legal_receipt_read|create|reset`, `rightkit_preview_register|revoke|revoke_all` (`host-services`). `patch` takes `expectedRevision` (compare-and-set; `src/host/settings.rs`). No secrets command returns a secret (`src/host/secrets.rs`). The legal service records what the renderer declares it showed (`src/host/legal.rs`).
- `rightkit_license_status|activate|refresh|deactivate|request_trial` (`license`). The views `LicenseView`, `RefreshView` and `TrialView` carry no token, key or device id (`src/host/license.rs:16-18`).
- `rightkit_update_check|status|download|install|cancel` (`update`; `src/update.rs:1425-1471`).
- `rightkit_logs_write|collect|clear` (`logs`).
- `rk_shell_associations_status|set`, `rk_shell_open_default_apps` (`src/associations.rs`); `rk_shell_open_paths_ready` (`src/open_paths.rs`); `rk_shell_set_surface` (`src/surface.rs`); `rk_shell_print` (`src/print.rs`); `rk_shell_set_menu_item_checked`, `rk_shell_set_menu_state` (`src/commands.rs`).
- `rightkit_pdf_open|update|state|find|print|suspend|close` (`pdf-host`): registered in `src/lib.rs:1564-1581`. Each command authorizes the caller through the installed `PdfHostService` under `PDF_SERVICE`, registered by `PdfServiceExt::pdf` (`src/pdf_host.rs:521-528`).
- `rightkit_models_list|install|cancel|remove` (`models`): registered in `src/lib.rs:1523-1531`. `install`, `cancel` and `remove` take a declared model id only (`src/host/models.rs:296-329`).
- `rightkit_crash_window_error` (`host-services` + `crash`): registered in `src/lib.rs:1545-1553`.
- Caller guard: every `rk_shell_*` command takes the invoking `Webview` and calls `guard_command` first (`src/commands.rs:30-41`). With `host-services` the call is checked against the host caller policy, but only once the app enables `HostServicesBuilder::guard_shell_commands`. Without `host-services` nothing is checked and the call is allowed. This is not a default deny.

**Native updater (`update`).**

- Signature: the plugin's minisign verification runs before the bytes are returned (`src/update/tauri_transport.rs:208-209`).
- HTTPS only: the transport client sets `https_only(true)` (`tauri_transport.rs:74`). `UpdateHostPolicy` allows only https, no userinfo and exact hosts, and checks that before the authority is asked (`src/update.rs:524-527`).
- No redirects: `redirect::Policy::none()` (`tauri_transport.rs:81-82`); every redirect hop fails closed.
- Downgrade refusal: the plugin's `version_comparator` accepts only `release.version > current` (`tauri_transport.rs:143`).
- Authorization: the licence authority supplies headers for each request, redirect hops included (`src/update.rs:541-554`). Headers are removed from the cached native update object (`tauri_transport.rs:4-5`).
- Licence-bound install: the binding is captured once at check (`src/update.rs:35-38`), rechecked when the download completes (`:1127`), and rechecked at install admission (`:1194`). A licence change since the check refuses the update.
- Staging: the SHA-256 and length of the staged bytes are recorded (`tauri_transport.rs:87`) and checked again at install (`src/update.rs:42`).
- Progress and cancel: event `rightkit://update-progress` (`src/update.rs:74`); `rightkit_update_cancel` returns `{ cancelled }` (`:368-371`); at most 4 handles, each with a 1-hour TTL (`:78-80`).

**Associations, open paths, OS settings.**

- `associations`: `AssociationSpec` carries the app's bundle id and type list. `rk_shell_associations_set` asks macOS, which may show a consent sheet; on Windows it opens Default apps and reports `userActionRequired`. The timeout is clamped to 1 to 120 s (`src/associations.rs`).
- `open_paths`: paths from launch arguments, a second launch and macOS `RunEvent::Opened` are queued until the renderer calls `rk_shell_open_paths_ready`. Only existing regular files survive (`src/open_paths.rs:87-89`), each is granted through `PathBroker`, and the renderer never receives a raw path. They are delivered as `rightkit-shell://open-paths` to the main webview (`:39`).
- `os_settings`: `SettingsPane` is a closed enum mapped to fixed URIs per OS (`src/os_settings.rs`). It is a Rust API only; there is no command.

**Watchdog and engine.**

- `WatchdogConfig` gains `observer_gap` (default 1 s: a late wake suppresses the stall test until a fresh beat), `capture`, `on_event` and `shutdown_bound` (default 2 s) (`src/watchdog.rs:182-232`). One heartbeat ping is outstanding at a time (`:185`). New public items: `status()`, `shutdown()` returning `StopReport`, `WatchdogStatus`, `ShellRuntimeStatus`, `CaptureOutcome`, `WatchdogEvent`, and `DEFAULT_CAPTURE_COOLDOWN` (60 s, `:78`).
- `engine` (feature): `EnginePolicy` gains `presence` (`PresencePolicy`, with `idle_exit`), `snapshots` (`SnapshotSlot`: `key`, `method`, `required`) and `shutdown_drain` (`src/engine.rs:133-153`). `EngineHost` holds presence through `EngineHold` with a refcount, and latches the engine generation: a reply from an earlier generation is not delivered (`src/engine.rs:22-24`). `EngineHost::shutdown_ordered()` returns `EngineShutdownReport` (`first`, `drained`, `abandoned_calls`, `holders_left`, `engine`; `:481`).

**Menu, hardening, WebView2, print, preview, surface.**

- Menu: `MenuEntry` gains `Check` and `Submenu` (nested up to `MAX_SUBMENU_DEPTH` = 4), built with `MenuEntry::check` and `MenuEntry::submenu` (`src/menu.rs:34-47`). `MenuOverride`, `OverrideRole` and `MenuItemState` let an app override built-in roles and set item state (`src/menu.rs`).
- Hardening: `Hardening::disable_browser_accelerators` turns WebView2's accelerator keys off for that webview, all or nothing (`src/harden.rs:55-63`).
- `webview2_env`: the WebView2 user-data folder and browser arguments; applied at startup, before the first window (`src/webview2_env.rs`). `webview2_menu`: one native context-menu handler that composes the DevTools, hardening and app stages in a fixed order (`src/webview2_menu.rs`).
- `print`: WebView2's in-app print preview on Windows, the system print operation on macOS, `Unsupported` elsewhere (`src/print.rs`).
- `preview`: in-memory documents served from their own custom scheme with their own CSP; `ShellBuilder::preview_protocol` (`src/preview.rs`, `src/lib.rs`).
- `surface`: named window shapes through `SurfaceSpec`, `ShellBuilder::surface` and `surface_fallback` (`src/surface.rs`, `src/lib.rs`).
- `overlay_host`: the native host for an always-on-top, no-activate panel, around `rightkit-overlay` (`src/overlay_host.rs`).

**BREAKING.**

- `MenuEntry` is `#[non_exhaustive]` (`src/menu.rs:22`). Matches outside the crate need a `_` arm. Build rows with the constructors `MenuEntry::item`, `check` or `submenu`.
- `Hardening` gains `disable_browser_accelerators` (`src/harden.rs:63`, default `false`). Struct literals must end with `..Hardening::default()`.
- `WatchdogConfig` gains `observer_gap`, `capture`, `on_event` and `shutdown_bound` (`src/watchdog.rs:204-215`). Struct literals must end with `..WatchdogConfig::default()`.
- `EnginePolicy` gains `presence`, `snapshots` and `shutdown_drain` (`src/engine.rs:133`). Struct literals must end with `..EnginePolicy::default()`.
- Rust callers of these `rk_shell_*` functions must pass the invoking `Webview<Wry>` as the first argument: `rk_shell_open_external`, `rk_shell_open_window`, `rk_shell_open_login_items_settings`, `rk_shell_finish_quit`, `rk_shell_presence`, `rk_shell_capabilities` (`src/commands.rs`). `rk_shell_finish_quit`, `rk_shell_presence` and `rk_shell_capabilities` now return `Result<_, ShellError>`. JavaScript `invoke` arguments are unchanged, because Tauri injects `Webview`.

- `app-lock` feature (off by default; `host-services` + `rightkit-credentials` 0.4.0 `os-auth`): `NativeAppLock` (`src/app_lock.rs`) takes an `Arc<dyn EngineLock>` and an explicit lifecycle policy chosen natively (`InvalidateOnly` or `Lock`; the webview cannot change it). The `rightkit_app_lock_*` commands (`src/host/app_lock.rs`) take no arguments beyond the caller webview and go through the caller gate; unlock runs the OS prompt (Windows Hello / macOS LocalAuthentication) outside every lock, and a document generation check refuses a stale authorization after navigation or invalidation. Fails closed: any auth, credential or state error leaves the app locked. Navigation, window destruction and resume invalidate; there is no background or idle-timeout relock in this version. Local unlock never grants remote approval, PIN or signing authority.

## 0.4.0 (published 2026-10-19)

- Runtime budget: the wake-up gate is the watchdog's cost over a bare Wry loop measured in the same bench run (`ceilingBasis` delta-over-bare, 4/s), not the whole-process rate, which host and WindowServer activity move by 2x within a day (#789). The bench runs bare and watchdog in separate, interleaved child processes and reports the median pair; the whole-process figure stays as recorded evidence.
- Engine errors are structured, window-state saves preserve generation order, and QA controls stay excluded from release builds.
- BREAKING: `EnginePolicy::default()` now denies every engine method (it allowed all). List methods with `allow_methods`, or opt in with `allow_any_method()`. `ShellBuilder::engine(spec)` is removed; use `engine_with_policy(spec, policy)`.

All notable changes to `rightkit-shell`. Versions follow Cargo semver; while the
version is `0.x`, a minor bump may carry breaking changes.

## 0.3.3 (2026-10-18)

- Fixed: `build.rs` emitted `cargo:rustc-link-arg-benches` on windows-msvc, but the published package ships no `benches/`, so Cargo refused to build the crate for every Windows consumer (#774). Each link-arg kind is now emitted only when its directory exists.

## 0.3.2 (2026-10-17)

- Changed: `frameless::button_frames`, `ButtonFrame` and `ButtonFrames` are compiled only with the `qa-probes` feature and `clipboard::qa` are compiled only with `qa-probes` in a debug-assertions build (QA probe, never in a release build): the gate is `all(feature = "qa-probes", debug_assertions)` and a release build that enables `qa-probes` fails with `compile_error!`. The 0.3.2 note already said so; the code did not.
- Added: `frameless::TrafficLights::set_inset(&window, x, y)` places the buttons at an absolute inset (macOS).
- Added: `tray::LeftClick::Show` (left click reveals the window and never hides it).
- Changed: the app-menu quit item (macOS "Quit <app>", Windows/Linux "Exit <app>") is a shell item that routes to the ordered quit, not the predefined quit, so close-to-tray no longer swallows Cmd+Q.
- Added: `OAUTH_POPUP_ORIGINS` gains `mcp.atlassian.com`, `auth.atlassian.com`, `login.salesforce.com`, `test.salesforce.com`. `nav::strip_coop_headers`, `nav::popup_origins_from_json`, `NavPolicy::decide_window_open_pinned` (opener must equal a pinned origin) and `NavPolicy::protocol_consent_scheme` (the scheme of a non-web `window.open` target an app may confirm; `decide_window_open` still returns `Deny` for it). `NavPolicy` and `WindowOpenDecision` keep their previous public shape.
- Changed: the shell's `on_new_window` hook passes the opening window's current URL (`WebviewWindow::url`) to the popup decision, so an opener not served in place is external. Partial for #638: the shell does not yet carry a pinned server origin (no `ShellConfig` setting), so pinned-origin popups need the app to call `decide_window_open_pinned`; the hook uses the unpinned rule.
- Note (unchanged, pre-existing policy): DevTools `AllowDev` (dev-inspect) and `AllowContent` (ContentOnly) decisions remain.
- Added: engine policy and tray options from the host gap patch G15-G18 (see `engine::EnginePolicy`, `tray::TrayOptions`). Not built or run locally.

- Added (Orthic-Labs/rightkit#309; not built or run locally):
  - `PathBroker::revoke_path` matches display paths case-insensitively on macOS as well as Windows (those volumes are case-insensitive), so a differently-cased path for a deleted file is revoked. Other Unix stays exact.
  - `PathBroker::with_app_name(&str)`: denial text reads "through {app} first" instead of "through the app first". The shell builds its broker from `ShellConfig::app_name`; `PathBroker::new()` and `default()` keep "the app".
  - `site::validate_chosen_site_root(&Path) -> Result<PathBuf, ShellError>` is public: the folder must exist, be a directory and not be a filesystem root or the home directory.
  - `site::infer_site_root_report` returns `InferredSiteRoot { root, marker_found }` so an app can tell a marker hit from the document-folder fallback; `infer_site_root` is unchanged.
  - Release note: 0.3.2 carries `clipboard::qa` and `frameless::button_frames` behind `qa-probes` (entries below), so apps can delete their local QA probe copies.

- Added (Orthic-Labs/rightkit#247; additive and opt-in, not built or run locally): macOS 13+ launch at login through `SMAppService.mainApp`, so the app is a named item in System Settings > General > Login Items instead of a legacy LaunchAgent.
  - `AutostartOptions::macos_backend: MacosBackend { LaunchAgent (default, unchanged), ServiceManagement }`. With `ServiceManagement`, `autostart::set_enabled` registers or unregisters `SMAppService.mainApp` and removes the shell's old LaunchAgent plist; `autostart::migrate_launch_agent` (run at startup by the shell when the backend is on) registers and removes an existing plist; `migrate_plugin_entry` registers instead of writing a plist. It falls back to the LaunchAgent on macOS 12 and older, for an executable outside a `.app` bundle, and whenever `RIGHTKIT_SHELL_HOME` or `config_home` redirects the entry (so a sandboxed run never registers the real user's login item).
  - New `login_item` module: `LoginItemStatus { NotRegistered, Enabled, RequiresApproval, NotFound, Unknown(i64) }` with `login_item_status_from_raw`, `is_enabled`, `needs_approval`; `register`, `unregister`, `status`, `available`; `open_login_items_settings` (`SMAppService.openSystemSettingsLoginItems`); `set_background_io(bool)` (`setiopolicy_np` `IOPOL_THROTTLE`, the process-level equivalent of the plist's `LowPriorityIO`). `AutostartStatus` gains `login_item: Option<LoginItemStatus>` (omitted from JSON unless the backend is in use; `enabled` is true only for `Enabled`). New command `rk_shell_open_login_items_settings`, and `@rightkit/tauri-shell` types `LoginItemStatus` and `AutostartStatus.loginItem`.
  - Behaviour differences the app must handle: `SMAppService` carries no launch arguments, so `AutostartOptions::args` (`--background`) and `low_priority_io` are ignored and the app detects a login launch itself; a signed `.app` bundle is required; `requiresApproval` means registered but not yet allowed by the user. No new dependency or Cargo feature: the `SMAppService` calls use the existing `objc2` runtime and link the ServiceManagement framework, so `Cargo.lock` is unchanged.
  - Tests: status mapping, unknown raw values, serialisation, bundle detection, backend selection, register and unregister outcome rules (`login_item::tests`), and the sandbox fallback (`tests/autostart.rs`). The `SMAppService` calls need a signed app on a Mac (`mainApp` register, `requiresApproval`, unregister, Settings deep link).

- Security (behaviour change; Orthic-Labs/rightkit#109): dev-control no longer follows `cfg(debug_assertions)`, which is on in the dev profile used by installed dev builds. `NavPolicy::default().allow_loopback` is now `false` unless the new non-default `dev-overrides` feature is on. The `devtoolsOpen` readback in the QA state command (`commands.rs`) is compiled only with `content-devtools` or `dev-inspect`; otherwise it reports `false`. The inspector-closing call in `devtools::apply_native` keeps `debug_assertions` in its cfg because it only closes an inspector on a denied webview. App migration: an app that relied on loopback navigation in dev builds enables `rightkit-tauri-shell/dev-overrides` from its QA/dev feature (apps may also set `allow_loopback: true` explicitly in `NavPolicy`); an app that relied on the devtools readback in dev builds enables `dev-inspect`. Not built or run locally.

- Added (Orthic-Labs/rightkit#232; additive, moved from host so it can delete its copies; not built or run locally):
  - `frameless::button_frames(&WebviewWindow) -> Result<ButtonFrames, ShellError>`: read-only macOS probe of the close, minimise and zoom buttons (`standardWindowButton` frame, hidden flag, plus `window_visible`), run on the main thread (through the shell's dispatch when the plugin is installed, otherwise inline or queued with a 5 s wait). Typed `ButtonFrame { x, y, width, height, hidden }` and `ButtonFrames { close, miniaturize, zoom, window_visible }`, with `ButtonFrames::to_json()` in host's control-command shape. Returns `ShellError::Unsupported` off macOS. It never moves a button, orders the window in or activates the app.
  - `clipboard::named_board_refusal(name)` is now public and available on every platform (it was private, macOS and test only): the pure guard that refuses empty names and the `Apple CFPasteboard ...` system board names.
  - New non-default feature `qa-probes` (development/QA builds only) compiles `clipboard::qa`: `paste_from_board(&PathBroker, app_id, raw)` (typed read of a private named pasteboard, as JSON; refuses system names before touching a pasteboard), `stage_board(raw, prefix)` / `plan_stage` (put a file URL and/or a generated 1x1 PNG on a board whose name starts with the app's QA prefix), `control_args` and `test_png`. Apps register them as `rightkit-qa` control commands. The paste result uses the shell's `kind` of `none` where host's own type said `empty`.
  - Example app: control commands `traffic_lights`, `stage_board`, `paste_from_board`, `refuse_system_boards`, a `rightkit-qa.toml`, and the macOS-only scenarios `scenarios/clipboard-named-board-mac.scenario.toml` and `scenarios/traffic-lights-mac.scenario.toml`.
  - Tests: system-name refusal (existing `clipboard` tests plus `clipboard::qa` tests that the refusal runs before any pasteboard or temp directory is touched), staging prefix rules, test PNG shape, `ButtonFrame` mapping and the JSON shape. The macOS pasteboard read and the AppKit button read need a Mac run.
- Added (Orthic-Labs/rightkit#230; additive, not built or run locally): minimise-only idle for an app with a single web view (host's hub, `main`).
  - `IdleTrigger { HiddenOrMinimised (default), Minimised }`, `IdleOptions::trigger(..)` and `IdleOptions::on_minimise(true)` (shorthand for `Minimised`), `IdleOptions::minimise_enabled()`, plus the pure `source_starts_idle(trigger, IdleSource)`. With `Minimised` a window minimise always feeds the idle machine (no `start_on_minimize` needed) and a tray hide, close-to-tray or `note_hidden` does not. Whole-app: it acts on the webview of the window that was minimised (the main window); no per-label idle.
  - Windows: minimise is `SetIsVisible(false)` at once (or on the timer with `ControllerHide::OnTimer`) then `TrySuspend` after `suspend_after`; nothing is closed. Restore is `Resume` when suspended, then `SetIsVisible(true)`; a restore before the timer only shows. macOS and Linux: the machine and the `rightkit-shell://idle` event run, nothing is suspended (documented no-op; the app pauses its own timers).
  - Tests: trigger gating and the minimise, restore, double minimise and restore-while-not-suspended sequences, on the pure state machine and a fake controller (`tests/idle_options.rs`, `idle::tests`). The WebView2 calls need a real Windows app.

## 0.3.1

- **`dev-inspect` now enables `tauri/unstable`** (Orthic-Labs/rightkit#103). `devtools.rs` calls `AppHandle::get_webview`,
  which Tauri 2 exposes only with `unstable`, so apps no longer add it to their own dev-only feature. No source change;
  default features unchanged.

## 0.3.0

Renamed from rightkit-shell; 0.2.0 remains published under the old name.

- **`WindowSpec` per-window options (owner gap M1-G1), all additive and optional.** New fields `minWidth` / `minHeight`
  (default stays 320 x 240; invalid values fall back; the initial size is raised to the minimum), `decorations`
  (override after the frameless policy), `center` (wins over `x` / `y`), `fullscreen`, `skipTaskbar`, and `x` / `y`
  (initial logical position, corrected onto a visible monitor when it would be off-screen). New pure helpers
  `windows::spec_min_size` and `windows::correct_offscreen`. Without the new fields `windows::open` builds the same window as
  before. Tests: `tests/window_spec.rs`.

- **Window state: `WindowStateStore::import_legacy` migrates an app's own geometry store once (owner gap M1-G5).**
  Reads a legacy flat `label -> state` JSON file (host `window_state/mod.rs:92,110-118` shape; `version` 0 means
  physical pixels), runs the same v0 -> v1 migration the store applies on load, maps labels with `(legacy, owner)` pairs
  (empty map keeps all), never overwrites an existing owner entry, and writes a `window-state.imported-<source_id>`
  marker so later calls return `LegacyImport::AlreadyImported`. A missing file is not marked. Additive; the store file
  format is unchanged. Tests: `tests/window_state_store.rs`.

- Tests: the two Windows tests that write under `HKEY_CURRENT_USER` (`devtools_policy.rs` real key, all of
  `autostart_registry_windows.rs`) run only on CI (`GITHUB_ACTIONS=true`) or with `RIGHTKIT_TEST_REAL_USER_STORES=1`, and otherwise print why and pass;
  each asserts its key starts with its test prefix, and the DevTools key is removed however the test ends. The HTTP
  cache directory test uses a temporary root instead of creating a folder under the user's cache root. Shared helper:
  `tests/common/mod.rs`. No product change.
- **Clipboard: `take_item_from_with(&Board, ..)` reads a private pasteboard without touching the user's clipboard.**
  New `clipboard::take_item_from_with(board, broker, temp_dir, policy, options)`; `take_item_with` is now its
  `Board::General` wrapper and behaves as before. For `Board::Named` on macOS the whole read stays on that pasteboard:
  the two AppleScript fallbacks (`public.file-url` without a path, PNG coerced from TIFF or an image type) read the
  general clipboard, so they are skipped for a named board (decided by the pure `fallback_allowed`,
  `needs_file_fallback`, `needs_png_fallback`, and each osascript helper now takes the board and does nothing for a
  named one). `platform_snapshot` takes the board; it no longer reads `Board::General` unconditionally. Windows and other
  platforms: `Board::Named` returns the reader's "named boards are macOS-only" error; `Board::General` is unchanged.
  Also: a `Board::Named` whose name is empty or in the `Apple CFPasteboard ...` family (the system boards, including
  the general pasteboard, which `pasteboardWithName` would otherwise return) is now refused by `read`, `write` and
  `formats` on macOS, and Windows `formats(Named)` now returns the same error as `read` instead of listing the user's
  clipboard formats. Tests: pure fallback-decision tests on every platform, and macOS tests on uniquely named
  pasteboards (`rightkit-shell-test-<pid>-<n>`) that are released afterwards.
- **Windows: a policy that substitutes the browser runtime is refused, and the port-file tripwire looks where the browser
  really writes (ledger 180, findings 7 and 8).** `guard_process_start` now refuses the WebView2 `BrowserExecutableFolder`
  policy when a value applies to this program (`DevToolsError::BrowserRuntimeRedirected { source, folder }`, code
  `browser_runtime_redirected`); only `*` and this program's executable file name match, without regard to case. The
  environment variable of the same purpose is refused the same way when set at start. The folders a `UserDataFolder`
  policy and the WebView2 user-data environment variable name are added to the tripwire's folders, and an app that gives
  a webview its own `data_directory` registers it with the new `devtools::register_user_data_dir`. The tripwire runs once
  more when the first page has finished loading (`verify_after_first_navigation`), because the browser can write its port
  file after the webview is ready. An unreadable policy key refuses the start, as before. New: `policy_value_applies`,
  `runtime_folder_violations`, `runtime_folder_env_violation`, `runtime_folder_env_name`, `policy_user_data_dirs`,
  `expand_env_refs`. README: the pipe form of remote debugging leaves no port file, and which WebView2 environment
  variables the guard inspects.
- **Windows: a denied webview whose DevTools cannot be disabled is refused (ledger 180, findings 3 to 6).**
  `apply_native` ignored the result of `SetAreDevToolsEnabled(false)`. It now sets the value, reads it back, and when the
  webview has no settings object, the call fails or the value is still on, it closes the webview and reports the new
  `DevToolsError::NativePolicyNotApplied { label, detail }` (code `native_policy_not_applied`); the shell sets nothing
  else up for that webview. **API change:** `devtools::apply_native` returns `Result<(), DevToolsError>` (always `Ok`
  off Windows). When Tauri runs the native step later instead of at once, the function has already returned `Ok` and
  the refusal is the printed error and the closed webview. A webview that may be inspected is never refused.
  New: `DevToolsSwitch`, `enforce_switch`, `is_blocked_accelerator`.
- **Windows: browser keys are stopped one by one, never all at once (ledger 180; host lost Ctrl+P and keyboard zoom).**
  The DevTools layer turned every WebView2 browser accelerator key off in a denied webview, and the hardening did the
  same for `block_reload` or `block_history_nav`. Neither calls `SetAreBrowserAcceleratorKeysEnabled(false)` any more.
  Each webview has one `AcceleratorKeyPressed` handler that stops exactly the keys its active rules name: F12,
  Ctrl+Shift+I / J / C and Ctrl+U in a denied webview; F5, Ctrl+R, Ctrl+Shift+R and the refresh key only with
  `block_reload`; Alt+Left / Right and the back and forward keys only with `block_history_nav`; Ctrl with plus, minus
  or zero only with `block_zoom` (Ctrl+wheel stays with `IsZoomControlEnabled`). Ctrl+P, Ctrl+F and every other key
  pass. **Behaviour change:** a denied webview without `block_reload` now reloads on F5, and without
  `block_history_nav` goes back on Alt+Left. New: `KeyRules`, `KeyModifiers`.
- Windows: the context-menu item name is freed after it is read, and a webview that becomes ready again has its previous
  context-menu and key handlers removed before new ones are added. The hardening layer's own context-menu handler is
  unchanged.
- **Windows: the WebView2 policy check no longer fails open (ledger 180, findings 1, 2, 8).** The guard read the
  `AdditionalBrowserArguments` policy keys by running `reg.exe query` and treated exit code 1 as "no policy". `reg.exe`
  exits 1 for a missing key and for a key it could not read alike, and a program started by name is looked up in the
  application's directory and the working directory before the system's. The keys are now read through the registry API
  (`RegOpenKeyExW` with `KEY_READ` and an explicit 64-bit or 32-bit view, `RegEnumValueW`): `ERROR_FILE_NOT_FOUND` is the
  only status that means no policy, and any other failure to open or read a key is `DevToolsError::RegistryUnreadable`,
  so the guard refuses to start. No process is started. `REG_SZ`, `REG_EXPAND_SZ` and every string of a `REG_MULTI_SZ`
  are checked. API: `parse_reg_query` is removed; new `decode_reg_text`, `PolicyKeyOpen`.
- **`dev-inspect` feature (development builds only).** Off by default, never a default feature, independent of
  `content-devtools`. Only when compiled in: every webview is inspectable (`WebviewDecision::AllowDev`,
  `DevToolsGate::is_dev_inspect`, new `build_gate_with`), the process guard no longer refuses debugging
  arguments or a registry policy and no longer scrubs the WebView2 override variables, the `DevToolsActivePort`
  tripwire is off (a remote-debugging port, e.g. the wdio driver, works), the marker
  `RIGHTKIT-SHELL-DEV-INSPECT-COMPILED` (`DEV_INSPECT_MARKER`, `#[used]` and read from startup code) is
  embedded, and one stderr line announces that developer inspection is active. Without the feature the policy is
  unchanged. `right-release` refuses the feature and the marker in release and update builds and `rightkit-qa`
  rejects it in default features. Written, unverified: nothing was compiled or run.
- **DevTools policy (owner's fixed design).** Every app denies shell inspection; only release-authorized hosts may
  inspect the HTML content it opens, never its own UI or shell. New `devtools` module: `DevToolsPolicy`
  (`Denied` default, `ContentOnly`), `ContentWebview`, `DevToolsGate`, `DevToolsError`, `guard_process_start`,
  `open_content_devtools`, plus `ShellBuilder::devtools_policy` / `content_webview`. Every webview is made
  non-inspectable (macOS `isInspectable` and `developerExtrasEnabled` false; Windows `AreDevToolsEnabled`
  false, accelerator keys off, Inspect removed from context menus) whatever modules are installed; the process
  refuses a remote-debugging launch argument, removes the WebView2 override environment variables and refuses a
  debugging `AdditionalBrowserArguments` policy. The hardening script now also cancels Ctrl+Shift+J/C,
  Cmd+Opt+C/J/U (by key code). **Breaking:** the `Devtools` enum and `Hardening::devtools` are removed (no
  "on", no "debug builds"); the `devtools` cargo feature is now `content-devtools`. Written, unverified (not
  compiled, tests not run; Objective-C and WebView2 calls are the uncertain part).
- **Per-hide idle delay provider.** `IdleOptions::default().suspend_after_with(|| Some(d))` (or on a
  literal, chained) reads the suspend delay at each hide transition instead of fixing it at build time.
  The provider runs once per hide (a window hide, or the start of a minimise with `start_on_minimize`),
  on both platforms (the timer code is shared). `None` uses the fixed `suspend_after`; a panic in the
  provider is caught and also uses it; an explicit per-hide delay (`note_hidden_after`, `note_minimized_after`,
  `rk_shell_idle_note`) still wins. Values are clamped to `MAX_SUSPEND_AFTER`.
  **Breaking for struct literals and copies:** `IdleOptions` is no longer `Copy` (it may hold the provider),
  and its new private field means a literal outside the crate needs `..IdleOptions::default()`. The one
  literal in this repository is `lib.rs`, updated to set `suspend_after` on the options. `IdleStatus.suspend_after_ms`
  still reports the fixed value.

Single-instance naming defect (found by host): `instance::arbitrate("app.example", ..)` returned
`Unavailable("invalid service name ..")` because `rightkit-daemon` names allow only `[a-z0-9-]`, so a
dotted bundle identifier ran with single-instance protection off.

- **Service names are derived from the app id by a documented normalisation**: ASCII lowercase, every
  character outside `[a-z0-9-]` becomes `-` (`app.example` -> `app-example-shell`). An already valid id
  gives exactly the same name as before. The caller identity used for the allowlist and the connect is the
  same normalised id, so differently spelled equivalents agree.
- **New `Arbitration::InvalidAppId(InvalidAppId)`** for an id that cannot be named (empty, or a name over
  48 bytes). `Arbitration` is not `#[non_exhaustive]`, so an exhaustive `match` in an app now fails to
  compile: that is intended, handle it by refusing to start. `arbitrate` also prints a line to stderr. New
  `instance::{try_service_name, InvalidAppId, InvalidAppIdReason}`; `instance::service_name` now normalises.
- **`ClaimFailure::InvalidId(String)`** for `SingleInstance::claim*` (name `<id>-instance`, so ids over 39
  bytes are refused). Same normalisation; it was previously a generic `ClaimFailure::Host`.
- The plugin entry points (`single_instance_plugin`, the full plugin) fail startup with a message naming
  the id on `InvalidAppId`; OS-level `Unavailable` behaves as before.

Consumer-reported gaps closed additively:

- **`TrafficLights` works without `ShellState`.** `set_offset` and `reapply` now fall back, when the shell
  plugin is not installed, to running inline on the macOS main thread (`pthread_main_np`) or queueing to it
  (fire and forget). New: `Clone`, `Debug`, `new()` and `handle_window_event(window, event)` (re-applies on
  resize, focus gain and scale change). With the plugin installed the old dispatch is unchanged.
- **`StreamPolicy::observer(|event| ..)`.** Typed `StreamEvent { mime, kind: StreamEventKind }`: `Resolved`
  (size), `Head`, `RangeServed`, `FullServed`, `RangeRejected`, `BytesRead { bytes, ranged }`. Zero cost
  when unset; an observer panic is caught and dropped. `StreamPolicy` gains the public field `observer`
  (full struct literals add `observer: None`, or use `..Default::default()`).
- **`startup_cache::ensure_http_cache_dir_with(identifier, root_resolver)`**: repair under a caller-supplied
  cache root (for example `dirs::cache_dir`). `ensure_http_cache_dir` is unchanged and delegates with
  `user_cache_root`.
- **Clipboard.**
  - macOS text read falls back to `NSStringPboardType`, `public.utf16-external-plain-text`,
    `public.plain-text` and `public.text`, asking the board first (AppKit coercion, as `pbpaste -Prefer txt`).
  - **Behaviour change:** `clipboard::read` (and `rk_shell_clipboard_read`) no longer copies bytes of
    unrecognised pasteboard types into `custom`. Opt in with `ClipboardOptions::custom_max_bytes`
    (per-type cap) through `clipboard::read_with` or `ShellBuilder::clipboard_options`. Windows never read
    unknown formats.
  - `ClipboardOptions { image_preference: ImagePreference::{PngFirst, DibFirst}, custom_max_bytes }`,
    `read_with`, `take_item_with`, `ShellBuilder::clipboard_options`, `ShellState::clipboard_options`.
    `DibFirst` (Windows) takes `CF_DIB` as BMP and falls back to `PNG`.
  - Windows review: a write now owns the clipboard through a message-only window (a NULL owner makes
    `SetClipboardData` fail after `EmptyClipboard`); new Cargo feature `Win32_UI_WindowsAndMessaging` on the
    `windows` crates. Not run against a live Windows clipboard.
  - `dib_to_bmp`: `BI_BITFIELDS`/`BI_ALPHABITFIELDS` masks are separate only after a 40-byte header; V4/V5
    headers carry them inside, so the pixel offset was too large and such DIBs were refused.
  - `ClipboardItem::None` still serialises as `"none"` (unchanged). host's own type said `"empty"`; map it
    in the app, because serde cannot alias a serialised name.

- **Webview idle matches host's WebView2 ordering.** Suspend is one operation on the WebView2
  thread, `SetIsVisible(false)` then `TrySuspend`; a failed hide means no suspend, the webview stays
  visible and running, the failure goes to `webview_idle_on_error`, and the next hide starts a fresh timer.
  Resume is one operation, `Resume` then `SetIsVisible(true)`; a failed resume means no show, and a failed
  show is no longer swallowed: either is reported and retried by the next resume request. Resume makes no
  controller call unless this shell hid or suspended the webview. The idle timer is decided on the
  WebView2 thread, so a show that races it wins. Counters now count successful transitions.
- **`ShellBuilder::webview_idle_on_transition(|t| ..)`**: `IdleTransition { kind: Suspended | Resumed,
  window, elapsed }`, once per real transition (Suspended: time hidden; Resumed: time suspended). Unset: no
  change.
- **`idle::note_minimized_after(app, minimized, Option<Duration>)`** (and `minimize_action`): the minimise
  trigger takes the per-hide delay `note_hidden_after` takes. `note_minimized` is unchanged (`None`).
- **Behaviour change, `never_show_env`.** Only `1`, `true`, `yes`, `on` (ASCII case-insensitive, exact, no
  trimming) mean never-show; every other value, including `native` or padded text, is now off (previously
  any value but empty/`0`/`false`/`no`/`off`). New `ShellBuilder::never_show_env_value(name, expected)`
  matches only that exact value. Empty names panic at startup as before.

Additive otherwise. The one behaviour change is `lifecycle_only` only, and is called out below.

- **Placement announced.** When a webview becomes ready the shell emits the app event `rk-shell:placement` `{label, phase:"begin"}`, runs window-state restore, then emits `{label, phase:"done"}` queued on the main thread behind the restore's size and position calls (`windows::with_placement_announced`, `windows::EVENT_PLACEMENT`). `rightkit-control` holds `set_viewport` until `done`, which fixes the first viewport request after a hidden launch being overridden by the late restore (1440x900 requested, 1440x789 settled). Announcing never shows, orders or focuses a window and runs under never-show too.
- **One visibility guard.** Every path that shows, unminimises or focuses a window asks
  `lifecycle::reveal_mode(app, RevealSource)` (decision: `ShowPolicy::mode`): Dock reopen, opened URL,
  second instance, show-on-ready, tray Show and toggle, the `rk_shell_window` `show` command,
  `windows::open`, `windows::reveal` and `WindowStateStore::restore_with`. Answers: `Forbidden` (no
  window call at all), `Background` (`RIGHTKIT_QA_BACKGROUND`: native order-back only) or `Foreground`.
  `windows::apply_reveal` + `RevealTarget` is the seam the tests record through.
- **`ShellBuilder::never_show(bool)` and `never_show_env(name)`.** Absolute host-declared never-show: no
  show, unminimise or focus under any event, windows built through `windows::builder` are unfocused, hide
  and reveal never change the macOS activation policy, and on macOS the policy is set to Prohibited at
  plugin setup (and again when each webview is ready). `never_show_env` registers extra environment
  variables that mean never-show when set to anything but empty, `0`, `false`, `no` or `off`, read at each
  reveal (host: `RIGHTKIT_QA_NATIVE_REAL`). The `show` command answers `Ok` and does nothing.
- **`ShellBuilder::reveal_on_reopen(bool)` and `Module::RevealOnReopen`.** Default on. Off, a Dock reopen
  and an OS-delivered URL or file deliver their links and reveal nothing. `Module::ALL` is now 12;
  `state_only` keeps the module (its behaviour is unchanged). `show_on_ready_decision` is unchanged.
- **Webview idle.** `ShellBuilder::webview_idle_options(IdleOptions { suspend_after, start_on_minimize,
  controller_hide, events })`. `start_on_minimize` starts the timer when the main window is minimised
  (and a restore or focus ends it). `ControllerHide::Immediate` (default, the donor behaviour: the
  WebView2 controller is hidden as the window hides) or `OnTimer` (hidden when the timer fires, then
  suspended). `IdleEvents::NativeSuspendOnly` stops `rightkit-shell://idle` events where nothing is
  suspended (macOS, Linux); default `Always`. `suspend_after` defaults to 30 s
  (`DEFAULT_SUSPEND_AFTER`); `webview_idle(d)` still works. Per-hide override: `idle::note_hidden_after`
  and `rk_shell_idle_note({hidden, suspendAfterMs})` (optional). Delays clamp to 24 h.
- **Behaviour change, `lifecycle_only` only.** `ModuleSet::lifecycle_only()` / `Shell::lifecycle_plugin()`
  now also leave `ShowOnReady` off, and the startup cache repair defaults to off. The host turns them on
  with `show_on_ready(true)` and `repair_cache(true)`. `Shell::plugin()`, `ShellPlugin::builder()` sets and
  `install_state_only` are unchanged.
- **Legacy macOS socket: a listener nobody serves is no longer taken for a live holder.** `connect`
  succeeding to `/tmp/<id>_si.sock` only proves that some process still has the listening descriptor open;
  a legacy holder's descriptor can leak into a sidecar it spawned and keep the socket accepting after the
  app exited, so a new launch "forwarded" its arguments to nobody and exited (the user double-clicks the
  app and nothing opens). This is also what made the stale-socket test flaky on macOS CI: `socket()` cannot
  set close-on-exec atomically there, so a fork+exec on another test thread inherited the listener of a
  dropped `UnixListener`. The plugin never replies (`tauri-plugin-single-instance` 2.4.2 and 2.4.3,
  `macos.rs`: the holder reads to end-of-stream, runs the callback, drops the connection), so the forward
  now shuts its write side and waits up to 2 s for the holder to close (one kernel receive timeout, no
  sleep loop), and reads the socket's owner with `getsockopt(SOL_LOCAL, LOCAL_PEERPID)`: an owner pid that
  no longer runs is stale and nothing is written to it; an owner that runs a different program (not this
  executable, not this `.app` bundle) and stays silent is stale; a close confirms the launch. A silent
  socket owned by this app's own process, or by an owner that could not be identified, keeps today's
  behaviour (`ClaimOutcome::Forwarded` / `Arbitration::Secondary`) but is logged on stderr as "forwarded
  but NOT confirmed". A torn-down connection to a possibly live holder fails closed
  (`ClaimFailure::Legacy`). A stale verdict removes nothing; the existing stale-file removal in the legacy
  hold is unchanged. Worst-case `claim` time on macOS with a legacy holder grows by 2 s (documented on
  `ClaimFailure`). No public type changed. Windows and Linux unchanged. Written, unverified: nothing was
  compiled or run; the `LOCAL_PEERPID` answer for a connection the listener has not accepted yet is the
  uncertain part.

Additive except where marked **Breaking**. Each item has a test in `tests/`.

- **Quit drain (opt-in).** `ShellBuilder::quit_drain(true)` / `quit_drain_bound(Duration)`. A quit request
  (tray Quit, `ExitRequested` from Cmd+Q or the last window) then emits `rightkit-shell://quit-requested`
  (`{source, boundMs}`) and prevents the exit; `rk_shell_finish_quit` sets `exiting`, then exits, and the
  resulting `ExitRequested` does not prompt again. The host exits on its own after the bound: 15 s by
  default (`quit::DEFAULT_QUIT_DRAIN_BOUND`, above the npm package's 10 s handler budget), clamped to 120 s.
  With no webview window left there is nobody to drain and the quit is immediate. `rk_shell_quit` stays
  immediate. Off by default: Quit is unchanged. New commands `rk_shell_finish_quit` and
  `rk_shell_capabilities` (`{quitDrain, notifyBypassDnd}`) are in `handler!`. `quit::QuitGate` is the whole
  decision, tested without an event loop.
- **Notification DND bypass.** `NotificationRequest::bypass_do_not_disturb` (`bypassDoNotDisturb`, serde
  default `false`) skips only the Do-Not-Disturb check; `notify::suppression` is the pure decision.
- **Close behaviour and visibility hooks.** `ShellBuilder::close_behavior(CloseBehavior)`; `HideToBackground`
  hides on close like `close_to_tray` and, on macOS, sets Accessory when the main window hides (and no other
  window is visible) and Regular before it is revealed. `ShellBuilder::on_visibility(Fn(&AppHandle, Visibility))`
  runs after each main-window hide or reveal for a host that drives its own policy. Decision logic
  (`lifecycle::activation_for`, `ActivationTracker`) is tested on every host; the `set_activation_policy`
  call is not exercised against a real NSApplication.
- **Single instance, host-decided.** `qa_instance_exempt(true)`: a `RIGHTKIT_QA_HIDDEN=1` launch neither
  claims the primary nor forwards (`lifecycle::instance_mode`); `second_instance_reveal(Fn -> bool)` keeps the
  default event and deep links but lets the host decide whether to reveal and focus. `show_on_ready(..)` is now
  an explicit visibility decision that `RIGHTKIT_QA_HIDDEN` no longer overrides (`--background` still does);
  when never called the behaviour is unchanged. `single_instance(false)` and `on_second_instance` already existed.
- **Lifecycle-only entry.** `Shell::lifecycle_plugin()` / `ShellPluginBuilder::lifecycle_only()` /
  `ModuleSet::lifecycle_only()`: the full plugin minus `JsHardening`, `NavigationPolicy`, `Presence`,
  `Watchdog` and `WindowState`. `Shell::plugin()` is unchanged.
- **Extra internal schemes.** `NavPolicy::internal_schemes`, `NavPolicy::with_internal_scheme`,
  `ShellBuilder::internal_scheme`: a host's own custom protocol loads in place. Web, script and `file`
  schemes are refused. The built-in set is unchanged.
- **Window state, standalone.** `WindowStateStore` works without the builder (explicit directory, nothing
  restored unless called): new `saved`, `save_state`, `restore_with(RestoreOptions { unminimize, show, focus,
  restore_minimized })`, and the `RestoreTarget` seam. Minimised windows are saved (`WindowState::minimized`,
  last normal geometry kept; old files load). `restore` is unchanged.
- **Autostart options.** `AutostartOptions::startup_wm_class` (Linux `StartupWMClass`),
  `config_home` (injected config home, no environment), `macos_unsupported` (report unsupported, write no
  LaunchAgent); `linux_desktop_entry_for`, `reports_unsupported`. Defaults write the same files as before.
- **Breaking (struct literals only).** `NavPolicy`, `WindowState`, `AutostartOptions` and
  `NotificationRequest` each gain fields; build them with `..Default::default()` (`NotificationRequest` from
  JSON). `ShellState` gains fields.
- **Reverse upgrade order: hold the legacy claim.** `ClaimOptions::with_legacy(id).holding_legacy()` makes
  the primary also hold and service `tauri-plugin-single-instance`'s claim (Windows: mutex
  `<id>-sim` plus a hidden `<id>-sic`/`<id>-siw` window on a dedicated message thread taking
  `WM_COPYDATA` 1542; macOS: the `/tmp/<id>_si.sock` listener, mode 0600; Linux: no-op, the D-Bus
  name is not implemented). An old build launched later forwards its cwd and argv to `on_message` and
  exits. The primary endpoint is hosted first and only its winner takes the legacy claim; a live old
  holder instead receives this launch. Payloads are bounded (64 KiB, 4096 args) and parsed
  defensively. `destroy()` and guard drop stop and join the thread and free the names. Legacy
  forwards no longer block on a hung holder (Windows `SendMessageTimeoutW`, abort-if-hung, 5 s; macOS
  write timeout 5 s), claim hosting waits at most 5 s, and `ClaimFailure` documents the bounds and
  what an app should do per variant.
- **Watchdog.** A failed `rightkit-shell://stall` emit no longer ends the loop: it is counted
  (`WatchdogStatus::emit_failures`) and the watchdog keeps re-arming. `WatchdogConfig::emit_event = false`
  is a callback-only mode in which the poll thread is never given an `AppHandle`.
- **Watchdog idle wake-ups (runtime budget).** The watchdog no longer polls. It used to wake every
  `poll_interval` (250 ms) and sleep a fixed heartbeat period on a second thread, 9 to 13 wake-ups a
  second measured on an idle event loop. Now the heartbeat thread sleeps one `heartbeat_interval` on a
  condition variable and pings, and the watchdog thread sleeps until the last beat plus the threshold
  (about every 4 to 5 s with the defaults), looks at the beat then, and sleeps to the next such moment:
  about 1.2 wake-ups a second from the two threads. After a report the watchdog thread waits for the
  next beat, which wakes it, or for the stop, which also does; a healthy watchdog is never woken by a
  beat. Hang detection is not later: a stall is reported at the last beat plus the threshold (one
  millisecond past it), and never more than `poll_interval` after that. `WatchdogConfig::poll_interval`
  keeps its field, default and 10 ms floor, now meaning that lateness bound instead of a polling
  period; `heartbeat_interval` gains the same 10 ms floor (zero used to spin). A beat newer than the
  one a stall was reported against now re-arms the detector even if it has already gone stale
  again (the 250 ms poll could miss that). The two threads stay separate: the heartbeat thread holds
  the `AppHandle`, the watchdog thread still never does in callback-only mode. Public API unchanged
  (`install`, `status`, `WatchdogConfig`, `StallDetector`, `should_fire`, `DEFAULT_POLL_INTERVAL`).
  Tests in `src/watchdog.rs`: stop ends both threads out of hour-long waits, a beat wakes a stalled
  watchdog and does not wake a healthy one, a silent beat is reported within the threshold plus the
  poll period, a failed emit still re-arms, and at most three wake-ups in a quiet two seconds.
  Not yet re-measured: the recorded budget evidence predates this change.
- **Autostart migration carries `StartupApproved`.** On Windows the plugin's Task Manager flag is read; a
  disabled flag is copied to the shell's value name (the user stays off), and the legacy flag is removed
  with the legacy command. `autostart::migrate_plugin_entry_in(&RegistryKeys, ..)` runs it against
  scratch keys; `startup_approved_is_disabled` is `auto-launch`'s rule.
- **Test binaries load on Windows.** A `build.rs` embeds the Common Controls v6 manifest dependency in
  test binaries (`STATUS_ENTRYPOINT_NOT_FOUND` before `main` otherwise).
- The legacy names were confirmed by host against its locked `tauri-plugin-single-instance` 2.4.5.
- **Relaunch for update.** `SingleInstance::destroy()` is documented and tested as idempotent, and
  now also runs releases registered with `SingleInstance::on_destroy` (once each, a panicking one
  does not stop the rest), so an app that still registers `tauri-plugin-single-instance` releases
  both claims with one call. `ClaimOptions::legacy_identifier` only probes; this type never owns a
  legacy claim.
- **Legacy names as data.** `LegacySingleInstanceNames` (mutex, window class and title, socket,
  D-Bus name) and `LegacyAutostartNames` (Run value, LaunchAgent label and plist, desktop entry), pinned
  with host's values in `tests/legacy_names.rs`. The Linux legacy autostart entry is now found
  under `~/.config/autostart` as the plugin writes it, even when `XDG_CONFIG_HOME` differs.

- **Site-root scheme** (`site` module, `ShellBuilder::site_protocol`). A second custom scheme,
  `<app>-site://`, serves allowlisted subresources beneath a site root granted for a document the app
  already holds (`rk_shell_site_grant`; ended with `rk_shell_site_revoke`). Root inference looks for
  project markers, never a filesystem root or the home directory, and falls back to the document's
  folder. Denied names default to the dotenv family and the npm and netrc credential files; a
  `SitePolicy` can add more (exact name, or `prefix*`). Only the MIME allowlist (`site_mime`) is
  served, with percent-decoding, containment checked after canonicalization, and `nosniff`.
- **Multiple stream schemes.** `stream_protocol` may be called repeatedly; each call adds a scheme,
  and a repeated scheme replaces its earlier entry. `rk_shell_stream_grant` takes an optional
  `scheme`. `ShellState` gains `stream_schemes`.
- **Per-type stream caps.** `StreamPolicy::max_bytes_by_kind` (keys: an extension, a full MIME type,
  or a MIME family such as `video`), with `StreamPolicy::with_kind_cap` and `max_bytes_for`. Lookup
  is extension, then full MIME, then family, then `max_bytes`. `.ico` maps to `image/x-icon`.
- **Modular install** (`modules` module). `ShellPlugin::builder().shell(..).without(Module::X).build()`
  opts out of `JsHardening`, `NavigationPolicy`, `WindowState`, `ShowOnReady`, `Watchdog`, `Presence`,
  `Broker`, `Stream` (which also covers the site scheme), `Recovery`, `Frameless` and `Clipboard`. An
  opted-out command family answers `unsupported`. `install_state_only()` keeps the broker, stream,
  recovery, frameless and clipboard state and drops the rest. `Shell::plugin()` is unchanged.
  `PathBroker` is a plain library type that needs no plugin.
- **Recovery.** `RecoverySpec::at_path` pins the snapshot file. `RecoveryStore::migrate_legacy` does a
  one-time, validated copy from a caller-supplied legacy path and returns a `MigrationOutcome`.
  Cache-directory repair moved to `startup_cache`; `recovery` re-exports it.
- **Typed clipboard.** `take_item` and `item_from_snapshot` return `ClipboardItem` (`files`, `image`,
  `text`, `none`), exposed as `rk_shell_clipboard_item`. Priority is files, then a bitmap, then text.
  A bitmap goes to a granted temp file: PNG when the clipboard offered it, otherwise Windows `CF_DIB`
  converted to BMP. macOS calls AppleScript only where AppKit cannot supply the data (a file URL it
  cannot turn into a path, or a TIFF coerced to PNG). Temp files are purged after
  `ShellBuilder::clipboard_purge_after` (default one hour). `dib_to_bmp` is public.
- **Startup cache.** `startup_cache::ensure_http_cache_dir(identifier)` repairs
  `<user cache root>/<identifier>` without a Tauri handle. The identifier must be one path component.
- **Idle failures.** `ShellBuilder::webview_idle_on_error` receives a typed `IdleFailure`
  (`phase`: suspend or resume, `window`, `error`) for each platform suspend or resume that fails.
  Windows previously dropped these silently.
- **Standalone single instance** (`single_instance` module). `SingleInstance::claim` and `claim_with`
  return `ClaimOutcome::{Primary, Forwarded, Failed(ClaimFailure)}`. A second launch forwards an
  `InstanceMessage` (argv, cwd, optional action, JSON argument map). Undecidable claims fail closed.
  Only the connect step is retried, so the callback never runs twice for one launch. Malformed
  payloads are refused.
- **Breaking (struct literals only).** `StreamPolicy`, `RecoverySpec` and `IdleHost` each gain a
  field (`max_bytes_by_kind`, `exact_path`, `on_error`). Code that builds them with full struct
  literals must add the field, or use `..Default::default()` (`StreamPolicy`) or the builder methods
  (`RecoverySpec::at_path`, `IdleHost::with_on_error`). `ShellState` gains fields; read it, do not
  construct it.
- Authority tests ported from host (`tests/authority.rs`): known-token exchange,
  canonicalization, stream-token revocation not revived by reopen, site-root tokens and revocation,
  site-root grant is not a file grant, independent per-tab tokens, symlink escape, and revoked-root
  serving. `tests/site_scheme.rs` covers denied names, symlink escape, percent-decoding, the MIME
  allowlist and root inference. `tests/transport.rs` covers state and transport.
  `tests/single_instance.rs` runs the two-process single-instance tests.

## 0.2.0

- Breaking: the `engine` feature (engine sidecar wiring over `rightkit-jobs` and
  `rightkit-process`) is no longer a default feature. It pulled `rightkit-jobs`
  and, through it, `db`, `time`, and `uuid` into every consumer. Apps that use
  `Shell::builder(..).engine(..)`, `shell::engine`, or `Shell::engine` now enable
  it: `features = ["engine"]`. `default` is now `["wv2-0_38"]`.
- The example app opts in to `engine` explicitly, and drops its unused
  `rightkit-daemon` dev-dependency and duplicate `rightkit-control` dev entry.
