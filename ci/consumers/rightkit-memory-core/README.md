# rightkit-memory-core 0.2.2 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-memory-core =0.2.2` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published core estimates tokens, embeds deterministically with the hash embedder, and exposes the memory tier types with their wire names (`as_str`, `parse`). That the planner packet stays v1 by default, never serializes `recoveryHandle` in v1, lifts to v2 with `schemaVersion` 2, carries `recoveryHandle` only in v2, and refuses to convert a v2 block with a handle back to v1.
