# rightkit-ingest-protocol 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-ingest-protocol =0.1.0` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That a host can build the whole `IngestHostConfig` from the published crate's public API under a neutral product, that `install` refuses an empty name and a file name with a path separator, and that a complete host is the one `host` returns. It reads no credential and writes no file.

It needs no external tools, network or model assets.
