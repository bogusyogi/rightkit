# rightkit-mail-tauri 0.1.1 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-mail-tauri =0.1.1` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate compiles against its public API only, that the invoke handler builds, and that `command_names()` lists every command once. No window is opened and no command is called.

It needs no external tools, network or model assets.
