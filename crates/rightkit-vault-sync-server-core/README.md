# rightkit-vault-sync-server-core

Portable protocol core for `rightkit-sync-v2/1`: authentication, Ed25519 and WebAuthn verification, `SyncService` request handling, blobs, the file ledger, migrations and the `SyncStore` trait. It has no HTTP listener and no database.

Depend on `rightkit-vault-sync-server`, which re-exports this crate and adds the SQLite store (`sqlite`) and the self-host server (`selfhost`).
