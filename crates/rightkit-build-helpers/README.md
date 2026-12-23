# rightkit-build-helpers

Helpers for an app's `build.rs`. Add it to `[build-dependencies]` only.

- `env`: the Cargo, `TAURI_CONFIG` and `SWIFT_EXEC` reads a build script needs.
- `tauri::relax_foreign_target_bundle`: drops sidecars and resources from the bundle when the target OS is not the host's.
- `windows`: `read_manifest` for `tauri_build`, `embed_manifest_in_bins` through the MSVC linker, and `embed_identity_and_icon` (Windows hosts) for a resource holding both.
- `swift`: `generate` runs a code generator, `build_static_library` builds a SwiftPM package and prints the link instructions.

Every path, binary name, library name and framework is a parameter. Manifests, icons and generator scripts stay in the app.
