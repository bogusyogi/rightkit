# rightkit-mail-engine 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-mail-engine =0.1.0` exactly. It runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That a host can build the whole `MailHostConfig` from the published crate's public API under a neutral product, that `install` refuses a database name that does not match the app id and an empty revocation list, and that the installed event names are the ones `events::wire_message` reports. It starts no engine process, opens no database and reads no credential.

It needs no external tools, network or model assets.
