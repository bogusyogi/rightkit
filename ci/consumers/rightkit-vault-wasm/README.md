# rightkit-vault-wasm 0.5.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-wasm =0.5.0` exactly; it runs `src/main.rs` over the
published crate. It prints `ok:` or `FAIL:` for each check and exits non-zero on any failure.

It runs the native build of the crate: the same `Core` and key ceremony the wasm-bindgen layer wraps. All data is
synthetic. No file, no network, no clock: times are passed in.

It checks that a weak master password is refused, that sign-up makes a format 3 vault, that the stored record holds no
plaintext and reopens with the master password, and that the recovery code sets a new password.
