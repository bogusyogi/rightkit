# Changelog

## 0.4.0

- DemoHost uses the public demo types from rightkit-agent-tools 0.5. Use that line in callers that pass those types.

## 0.3.0

- Breaking: needs `rightkit-tauri-shell` 0.10 and tauri 2.13. No other change. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.2.3

- Requires `rightkit-automation` 0.7.15, the first with `ResultKind::Unconfirmed`, and names the `rightkit-fs` features it uses. Not compiled.
- A test for the systems without the demo: the crate builds and links there. Not compiled.

- **Fixed**: `demo_bundle_reveal` runs its blocking reveal off the async runtime. Not compiled.
- **Fixed**: quit and close chords are refused by key and modifier set (`command+q`, `cmd+shift+q`, `control+w`). Not compiled.
- **Fixed**: a demo enable that fails to save stops the service again, so the service runs only when the flag is on. Not compiled.
- **Fixed**: two overlapping person sessions cannot disarm the first one's kill hotkey. Not compiled.
- **Fixed**: a transient recording status error no longer ends monitoring. Not compiled.
- **Fixed**: a recorded input that a step did not complete is no longer written as a permission denial unless a gate refused it. Not compiled.

## 0.2.2

- `rightkit-tauri-shell` 0.9.0. Not compiled.
- Fix: an unconfirmed automation result did not compile. A receipt shows it as `unconfirmed`, and the
  action answers `act_unconfirmed`, which says not to send it again. Not compiled.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-roots` 0.3.0, where the published 0.2.0 requires 0.2.0; `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-automation` 0.6 -> 0.7, `rightkit-daemon` 0.5 -> 0.8, `rightkit-logs` 0.3 -> 0.4, `rightkit-tauri-shell` 0.7 -> 0.8. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- `AppRoot`, `AppRootError`, `Suite` and `mode::AppRoots` come from `rightkit-roots` (new dependency) instead of the deprecated `rightkit_daemon` paths.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from CutRight's `apps/cutright/src-tauri/src/demo` and `apps/demo-fixture`. The host product identity (name, slug, own app ids, version) is passed to `plugin` as a `DemoIdentity`; the host app is always on the deny list.
