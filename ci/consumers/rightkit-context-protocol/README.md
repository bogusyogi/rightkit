# rightkit-context-protocol 0.2.2 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-context-protocol =0.2.2` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate embeds every contract shape with its schema and fixture, exposes the operation index, and produces stable canonical JSON and `sha256:` digests. That context packet v1 and v2 interoperate: the v1 fixture round-trips to identical canonical bytes and never carries `recoveryHandle`, v1 lifted to v2 and back is byte-identical, the v2 fixture round-trips with a block `recoveryHandle`, a v1 reader and the v2-to-v1 conversion refuse that block, v1 stays the default unless v2 is negotiated, and an unsupported version is refused with a typed error.
