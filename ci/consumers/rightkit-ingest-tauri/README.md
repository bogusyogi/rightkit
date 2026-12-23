# rightkit-ingest-tauri 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-ingest-tauri =0.1.0` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate compiles against its public API only, that a host can build the whole `ShellConfig` under a neutral product, that `install` refuses an empty instance id and an engine name with a path separator, and that the installed config also installs the host names both processes share. No window is opened, no engine is started and no credential is read.

It needs no external tools, network or model assets.
