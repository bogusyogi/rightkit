# rightkit-build-script registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-build-script` exactly. It runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves, offline: the Cargo profile name is read from an OUT_DIR path, a caller's variable prefix is used in the build identity lines, and the Windows and macOS link lines name the Common Controls dependency and the Swift library path.
