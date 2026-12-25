# rightkit-stremio 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-stremio =0.1.0` exactly. `src/main.rs` exits non-zero on the first failed assertion. It reaches no network service and no credential store.

## What it proves

- Add-on URLs: https `/manifest.json` without user info only, typed or from a collection.
- Streams: private and loopback addresses are neither played nor announced to; a listed view carries no URL; an unknown id is refused.
- Without a credential store, a sign-in lasts the run and says so.
- `Storage` keeps and removes a record.
- A settings page offers one manifest, on its own host; a manifest address that is not https is refused before any request.
