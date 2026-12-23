# rightkit-ingest-engine 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-ingest-engine =0.1.0` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published engine crate builds outside the workspace, takes its sync settings file name from the installed host, and keeps the same device id across a reload with sync off by default. It writes one file in a fresh temporary folder, and starts no engine process and reads no credential.

It needs no external tools, network or model assets.
