# Changelog

## 0.4.1

- `status` answers `device_unlock_ready` where the app says whether its device unlock is set up and can be used.

## 0.4.0

- Breaking for whoever matches on them: `Code` and `UpstreamError` have `NotOffered` and `Conflict`, which reach the browser as `not_offered` and `conflict`. They were `internal` before, so that an extension could not tell a refusal that may pass.
- `UpstreamError::of(code)`: what the browser may be told about an engine refusal.

## 0.3.1

- The `session` of a signed request goes with each call made for it. Needed with `rightkit-vault-engine` 0.8.0.

## 0.3.0

- **Breaking:** only `hello` and `pair` are answered unsigned. Every other request arrives as `signed {key, body, signature}`, which the app's engine checks first (contract C7); a `fill` also carries the token of a `gesture`. New codes: `signature_required`, `unpaired`, `no_gesture`. This closes a same-user program starting the host and asking for a password.

## 0.2.1

- `run_host` requires the parent process to be a browser of the family the command line claims before it reads anything, and otherwise exits 2 with `parent_refused`: a browser's signing identity on macOS, its vendor's Authenticode signature on Windows (also behind the system `cmd.exe` Chromium starts hosts through), a system-owned installed path on Linux.
- On Windows the parent's image is held against writing and renaming while it is checked, and its signed version resource must name the browser too, so another program of the vendor under a browser's file name is refused.
- **Compatibility:** needs a vendor-signed browser (Chrome, Edge, Brave, Arc, Vivaldi, Opera, Firefox). Unsigned or self-built Chromium, Flatpak browsers, portable Linux installs and anything that starts the host from a script or test runner are now refused.

## 0.2.0

- **Breaking:** removed the hardcoded `HOST_NAME`, `BROKER_APP`, `CHROMIUM_MANIFEST_FILE` and `FIREFOX_MANIFEST_FILE` constants; no product name or legacy fallback remains in the crate.
- **Breaking:** `HostProfile` now carries `host_name`; `Host::new`, `Allowlist::from_manifests`, `lockdown_from_manifests`, `load_allowlist`, `load_lockdown`, `register::{install, uninstall, status}`, and `BrowserCommands::{new, for_copy}` take `host_name` from the app.
- Added `identity::{valid_host_name, chromium_manifest_file, firefox_manifest_file}`.

## 0.1.6

- `BrowserCommands::for_copy`: only the installed copy owns the host. Moved from RightPass. Not compiled.
- The crate ships no program: each app builds its own host from the library. The one here carried RightPass's names. Re-exports `LOCKDOWN`. Not compiled.
- New module `register::command_line`: `parse`, `execute` and `run` install, uninstall and report a host from the command line, headless, with explicit extension ids; host name, description and lockdown names come from the caller.
- Fixed: on Linux the Firefox manifest goes to `~/.mozilla/native-messaging-hosts`, the folder Firefox reads; it went to `~/.mozilla/NativeMessagingHosts`.

- New feature `commands`: `browser.status`, `browser.install` and `browser.remove` as a command set for an app's engine. Only the window may change a registration, and only when the app says this copy may. Off by default.

## 0.1.5

- New `run_host` with `HostProfile` and `ManifestFolder`: the whole host program, so an app's binary is a profile. stdout carries frames only; stderr never holds a request or a secret.

## 0.1.4

- New `register` module: `install`, `uninstall` and `status` register the host with each browser per user (macOS, Linux, Windows), from the bundled host manifests with only `path` replaced. `Locations::current_user()` gives the real folders. Another program's entry is left alone and reported, unless the program it names is gone; one browser that fails does not stop the others. Writes are atomic and refuse symbolic link targets; a browser without its profile folder is skipped.
- New `identity::Allowlist::{chromium_ids, firefox_ids}` accessors.
- New `identity::manifest_dir`: where a program finds its host manifests (`Contents/Resources` in a packaged macOS app).
- Windows only: new dependency `windows-registry` 0.6.

## 0.1.3

- New methods `totp`, `generate`, `profiles` and `profile_fill`. Each checks the page as `fill` does, except `generate`, which names no page. Answers are rebuilt field by field.
- `profile_fill` waits for the owner in the app: it answers `approval_pending` until then (ask again), then `denied` or the fields. New `Code` and `UpstreamError` values for these, and the engine's `no_match` and `no_secret` are no longer reported as `internal`.
- Requires `rightkit-password-vault` 0.3.1.

## 0.1.2

- Requires `rightkit-password-vault` 0.3.0.

## 0.1.1

* `lockdown` method (RightPass W4-07): asks the engine whether an agent session is active, on a service, app label and method named by the host manifests (`rightkit_lockdown`; no built-in default), and returns exactly `{locked, agent_sessions, epoch}`. Fails closed: no target, an unreachable or unverified engine, an error or a malformed or inconsistent answer all give `{locked: true, agent_sessions: 0, epoch: 0}`.
* New API: `upstream::{LockdownTarget, LockdownProbe, BrokerLockdown}`, `identity::{lockdown_from_manifests, load_lockdown}`, `protocol::Host::with_lockdown`. `Host::new` is unchanged.
* `fill` sends `url` (the page origin) with `vault.reveal`, so the engine can limit the extension's reveal to a login the page matches.
* Still frame 0 only: a same-origin subframe is not served.

## 0.1.0

* Initial: frame codec, caller allowlist from host manifests, matcher-decided `matches`/`fill`, pending `capture`, broker upstream as `rp-extension`.
