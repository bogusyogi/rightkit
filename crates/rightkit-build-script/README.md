# rightkit-build-script
Build-script helpers for Right Suite apps, with no dependencies and no product names. Each line builder returns the exact `cargo:` line; `emit_build_identity` prints the identity lines for a build script.
**Use it** in an app's `build.rs` for its build identity (`identity_lines`, `emit_build_identity`, with the app's own variable prefix and release variable), the Cargo profile name (`profile_name`), and the Windows and macOS link arguments (`windows_app_link_line`, `windows_bin_link_lines`, `macos_swift_rpath_line`).
**Do not use it** at run time. It is build-time only and prints to Cargo; it reads no git state and no clock.
