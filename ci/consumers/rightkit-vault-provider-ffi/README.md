# rightkit-vault-provider-ffi 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-provider-ffi =0.1.0` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves: a host can state its layout with `export_layout_abi!` and link; the ABI version is the one the crate names; a missing vault leaves no handle; a generated password comes in a buffer that `rkvp_buffer_free` empties.

It does not prove a fill, a save or a passkey over a real vault (the crate's own tests cover a fill) or any platform's key store.

State: none. Nothing is written.
