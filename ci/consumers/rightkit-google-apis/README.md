# rightkit-google-apis 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-google-apis =0.1.0` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate exposes the Workspace scope set and round-trips a Gmail raw message through its base64url encoding, and that after `google::hold_writes` a POST, PUT, PATCH, DELETE, upload, send and sign-in are each refused at once, a send not as uncertain. No network or credentials are used.

It needs no external tools, network or model assets.
