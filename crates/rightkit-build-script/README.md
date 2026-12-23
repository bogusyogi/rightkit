# rightkit-build-script
Build-script helpers for Right Suite apps, with no dependencies by default and no product names. Each line builder returns the exact `cargo:` line; `emit_build_identity` prints the identity lines for a build script.
**Use it** in an app's `build.rs` for its build identity (`identity_lines`, `emit_build_identity`, with the app's own variable prefix and release variable), the Cargo profile name (`profile_name`), and the Windows and macOS link arguments (`windows_app_link_line`, `windows_bin_link_lines`, `macos_swift_rpath_line`).
**Do not use it** at run time. It is build-time only and prints to Cargo; it reads no git state and no clock.

- `link_app` and `link_secondary_bin` print those link arguments for the target; `rerun_if_changed` prints the rebuild triggers.
- `env`: the Cargo, `TAURI_CONFIG` and `SWIFT_EXEC` reads a build script needs.
- `tauri::relax_foreign_target_bundle`: drops sidecars and resources from the bundle when the target OS is not the host's.
- Feature `windows-resources`, `windows`: `read_manifest` for `tauri_build`, `embed_manifest_in_bins` through the MSVC linker, and `embed_identity_and_icon` (Windows hosts) for a resource holding both.
- Feature `swift`, `swift`: `generate` runs a code generator, `build_static_library` builds a SwiftPM package and prints the link instructions.

Every path, binary name, library name and framework is a parameter. Manifests, icons and generator scripts stay in the app.
