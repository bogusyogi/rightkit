# rightkit-vault-provider 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-provider =0.1.0` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves: a layout that would leave its folder is refused; the vault path is built from the host's names; a generated password has the length asked for and comes in the secret envelope; a missing vault and a root key of the wrong size are refusals with a stable code; an app is bound to a site only by a statement that names its certificate.

It does not prove a fill, a save or a passkey over a real vault (the crate's own tests do) or any platform's key store.

State: none. Nothing is written.
