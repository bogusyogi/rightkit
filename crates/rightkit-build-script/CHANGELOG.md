# Changelog

## Unreleased

- Additive: `swift::build_offscreen_qa_library`, `build_static_library` with `RIGHTKIT_OFFSCREEN_QA` defined, for an app's dedicated QA binary.
## 0.1.0
- Additive, moved from an app's build script, not compiled: `windows_system32_imports_line` and `link_system32_imports`, the DLL-planting linker flag for a named binary.
- `acl::app_acl`: an app declares the commands its shared packages publish from their build scripts and grants them by group, instead of keeping their names. Moved from an app. Not compiled.
- Feature `windows-icon`: `windows_icon::embed_icon`, an exe icon compiled with the SDK's `rc.exe`, moved from a host. Not compiled or run.
- `link_app`, `link_secondary_bin`, `rerun_if_changed`, `env::is_desktop_target` and `env::feature`, moved from MailRight's build scripts. (bogusyogi/mailright#81)
- New: `identity_lines`, `emit_build_identity` and `profile_name` (build identity variables under a caller-given prefix and release variable), and `windows_app_link_line`, `windows_bin_link_lines` and `macos_swift_rpath_line` (link arguments). The line builders return the same text the app build scripts printed.
- `env` (Cargo environment reads) and `tauri` (`TAURI_CONFIG` patches: cross-target, and `relax_dev_sidecars` for a dev build without its staged sidecar); feature `swift` (SwiftPM static-library build and link) and feature `windows-resources` (Windows manifest and icon embedding). Moved from HeardRight. (bogusyogi/heardright#349)
