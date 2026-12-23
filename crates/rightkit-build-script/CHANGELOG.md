# Changelog
## 0.1.0
- New: `identity_lines`, `emit_build_identity` and `profile_name` (build identity variables under a caller-given prefix and release variable), and `windows_app_link_line`, `windows_bin_link_lines` and `macos_swift_rpath_line` (link arguments). The line builders return the same text the app build scripts printed.
- `env` (Cargo environment reads) and `tauri` (cross-target `TAURI_CONFIG` patch); feature `swift` (SwiftPM static-library build and link) and feature `windows-resources` (Windows manifest and icon embedding). Moved from HeardRight. (bogusyogi/heardright#349)
