# Changelog

## 0.4.0

- **Breaking:** built on `rightkit-disk-cleanup` 0.3; `Installed::file_id` carries its `FileIdentity`.
- Test: a job asked for while the same job runs is not started a second time.
- Additive: `apps::generation::{Inventory, Snapshot}`, one numbered inventory read shared by the views that only show apps; a read that ends after a newer one, or across an invalidation, is dropped. Tested on Linux.
- Additive, not compiled: `apps_windows::pages::{refresh_shared_inventory, shared_app, shared_leftover_parts, shared_icons_now_and_later}` over that read. Uninstall still reads the system afresh.

## 0.3.0
- Security (not compiled): update-feed URLs, `split_feed` included, are read with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4); an unreadable one is refused.

- Additive, moved from a host, not compiled: `set_privileged_helper_published_state`.

- Additive, moved from a host: `apps_windows::installer_flow::Prompt::acts_unverified`, which buttons are worded as acting on an unverified package. Tests for Cancel and for each refusal of an unasked install. Not compiled or run.
- Additive, moved from a host, not compiled: `apps::startup_items::read_system_startup_items` (this system's own sources) and `apps_windows::pages::leftover_parts`.
- Additive, moved from a host, not compiled: `PermissionCache::attention_changed`.
- Additive, moved from a host: `apps_windows::installer_flow::{Prompt::choices, Prompt::has_buttons, Prompt::mark, Prompt::package_path, Mark}`, what each prompt's card offers. Not compiled.
- Additive, moved from an app, not compiled: `cli::pages::inspect_page`, the `inspect <page>` form, with the pages a host serves outside the router.
- Additive, moved from a host, not compiled: `cli::pages` (the command router over a hub's pages), `cli::dry_run_uninstall` and `cli::UNINSTALL_APPLY_UNIX_ONLY`.
- Additive, moved from a host, written, not compiled: `apps_windows::github_update::GithubUpdate` (the feed request and the verify-then-start of the pinned installer), `apps_windows::signed_parent::signed_sibling_parent`, `self_update::Snapshot::to_json`, `Phase::download_percent` and `Phase::progress`, `permissions::PermissionCache` and `local_network_state`. Adds `rightkit-time`, `rightkit-launcher` and, on Windows, `rightkit-win-ui`.

- Additive, from a host: `apps::jobs` additions, `apps_windows::{pages, update_jobs}`. Written, not compiled.
- Moved from a host, written, not compiled: `cli::apps` (`apps list|updates|detail|uninstall`). **Breaking:** `cli::uninstall::now` takes only the arguments and `UninstallCli` no longer asks the host for `resolve_app` and `resolve_path`.
- Additive, moved from a host: `permissions::open_local_network_settings`. Written, not compiled.
- Additive, moved from a host. `apps_windows::installer_flow::InstallerFlow` (Windows): from a package arriving in a watched folder to its install, replacement, undo or recycle; the host implements `InstallerHost` and words each `Prompt`. Not compiled or run.
- New module `apps::self_update`, from Prana: `SelfUpdater`, the host app's own update checks, offers, install phases, persisted state and restart offer behind the `UpdateHost` trait. Same state file names. Not compiled.
- Additive, moved from a host: `cli::uninstall::now` (uninstall without a saved plan) and `cli::uninstall_windows`. Not
  compiled.
- `apps_windows::find_installed` and `app_manager::path_of_bundle_id` (naming one installed app), taken over from the app. Not compiled.
- New module `apps_windows::native`, from Prana: `WinRegistry` and `read_installed_native`, the inventory read through `winreg`. Not compiled.
- New module `app_pick`, from Prana: the system app chooser and app identity (bundle id, program or shortcut target). The host passes its name and prompt. Not compiled.
- New module `permissions`, from Prana: Full Disk Access state, grants left by removed apps and their reset (macOS), and the Windows notification and startup status. The host passes its home folder, bundle identifier and app path fragment. Not compiled.
- Breaking: `updates::previous_package_verified` is removed.

- An automatic upgrade first runs `winget download` for the installed version into a store the host names, and runs only when that installer is there, hashed, and of a kind Undo can run silently (msi, or an exe with a silent switch). New `apps_windows::rollback` (records, `restore`, `with_undo`). `updates::auto_update` takes the store and returns the upgrades that ran; `previous_package_verified` is gone.
- On Windows, apps with a shared or generic name no longer take last-used times from launches of other apps. Not compiled.
- On Windows, an app with an empty process prefix now gets a configuration error from quit and force-quit instead of a refusal for every process. Not compiled.
- On macOS, a leftover permission for an app inside a folder the account cannot read is no longer listed as stale. Not compiled.
- Permission queries no longer wait for a slow permission read that another query started. Not compiled.

## 0.2.6

- New module `apps_windows::pinned_update`: downloads a release's installer and checks size, SHA-256, the host's publisher check on a write-denying handle and the signed version resource before it may run. Moved from Pulse's `windows/src/update.rs`. Adds the `windows` crate (`Win32_Storage_FileSystem`). Not compiled.

## 0.2.6
- Additive, from Prana. `cli::process`, the `quit` and `force-quit` commands (`ProcessCli`), and on Unix `cli::uninstall`, the `uninstall-plan` and `uninstall-apply` commands (`UninstallCli`). The app passes its command and product names, help text and printing. Needs `rightkit-disk-cleanup` 0.2.6.

## 0.2.5

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.2.4

- Installer and update helpers moved from Pulse's Windows host (bogusyogi/pulse#643).

## 0.2.3

- `set_state_directory_resolver(fn() -> Option<PathBuf>)` (PL-46, additive): the host's state folder asked again on every lookup, for a host whose folder is unknown at startup (an unavailable account home) and would otherwise lose the inventory, icon and update caches for the rest of the run to a folder fixed once. `None` means not available yet. Replaces `set_state_directory` when set. With the account-home resolver, the helper probe and `with_elevator` already here, a host needs no local copy of the Unix inventory and uninstall module. Written, not compiled.
- Export the account-home resolver setter on Windows as well as Unix. Windows keeps its existing home resolution.

## 0.2.2

- New: `set_account_home_resolver(fn)`, the host's own rule for the account home folder, called on every lookup (default unchanged: `HOME` / `USERPROFILE`, then the password database when that is `/`). Pulse resolves a shell `HOME` inside its per-profile folder to the real account home, so the inventory scans the right `~/Applications` and `~/Library`.

## 0.2.1

- Added `set_privileged_helper_probe`: the host supplies a function asked on every helper check, for a helper state that changes while the process runs. Without it `set_privileged_helper_enabled` keeps working as before.
- The two update refusals that said "this app" now name the host app: "The feed is not a Sparkle appcast <display name> can read." and "...no update source <display name> can use." The display name is `HostIdentity::display_name`; unset keeps "this app".

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-disk-cleanup` 0.1 -> 0.2, `rightkit-system-monitor` 0.2 -> 0.3. 0.1.2 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.2 in place (#1572). No source change in this crate since 0.1.2.

## 0.1.2 (unpublished)

- rightkit#1483: sysinfo 0.40 and rightkit-system-monitor 0.2.0. `System::new()` and `process_sampler::with_processes` now return `Result`; where the OS gives no process table: listings are empty, `procs.list` refuses with `unavailable`, an action-time identity check finds nothing to act on, and a process that cannot be shown gone counts as alive.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (`pulse-core`: app_manager, apps, apps_windows, process_control, subprocess).
- The host identity, state folder and helper approval are parameters the host app passes instead of fixed names and reads of its settings.
