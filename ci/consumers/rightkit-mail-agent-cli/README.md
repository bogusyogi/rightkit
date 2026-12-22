# rightkit-mail-agent-cli 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-mail-agent-cli =0.1.0` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate compiles against its public API only and that `run` returns 0 for `--version` and a dry run and 2 for bad usage, under a neutral product. None of these reads the credential store or needs a running app.

It needs no external tools, network or model assets.
