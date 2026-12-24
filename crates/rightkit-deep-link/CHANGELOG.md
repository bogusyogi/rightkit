# Changelog

## Unreleased

- Additive, moved from a host, not compiled: `deep_link::register_required_scheme`. (bogusyogi/coderight#567)

## 0.1.3

- Add `Route`, `check_route`, `is_uuid_or_hex_id` and `is_slug`: validation of `<scheme>://<kind>/<id>` links against the host's list of kinds, moved from an app.

## 0.1.2

- Add `scheme_owner` (read-only) and `unregister_scheme`, which removes only the calling executable's own registration.

## 0.1.1

- Publishes the source changes made since 0.1.0 was published under the same version number (src/deep_link.rs).

## 0.1.0 (unreleased)

- First release (rightkit#956): split out of `rightkit-tauri-shell` 0.7.3 with no behaviour change. The code is the shell's `deep_link` module moved unchanged, so apps without Tauri (an egui host, a C-ABI companion, a menu-bar helper, an overlay app) can use it. `rightkit-tauri-shell` depends on this crate and re-exports it at the old path. Source-level move only: not compiled in this pass.
