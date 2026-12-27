# rightkit-vault-provider-ffi

The C ABI over `rightkit-vault-provider` for a native host, such as an AutoFill extension that links a static library.

## Use

The host builds its own static library (`crate-type = ["staticlib"]`) that depends on this crate, states the names of its vault file and fields once, and links the result:

```rust,ignore
rightkit_vault_provider_ffi::export_layout_abi!(layout);
```

`layout` is a `fn() -> rightkit_vault_provider_ffi::Layout`. The macro defines `rkvp_vault_open`, `rkvp_save_login` and `rkvp_passkey_create`, the three calls that need those names. The other calls are exported by this crate.

The C header is `include/rightkit_vault_provider_ffi.h`. It lists every call and status code and the rules for buffers, threads and the root key. A caller compares `rkvp_abi_version()` with `RKVP_ABI_VERSION` before any other call.

For Swift, RightKitSwift's `RightKitVaultProviderFFI` product is the caller of this ABI.

## Limits

- The vault opens with a root key the host already unwrapped. Releasing that key, and verifying the person, is the host's job.
- Not reviewed by an outside specialist. Use synthetic data until it is.

ABI 4 adds `rkvp_password_fill_at` over the host layout. A trusted native caller supplies the root
key released by verification for that request; the function opens only a selected read projection
and returns exactly one authorized password or an empty refusal. It does not return a vault handle.
Opt into `record-store` for a record-backed input, using the target's supported SQLite linkage.
These headers and the RightKitSwift adapter must move together.

ABI 5 adds `rkvp_password_candidates_at` for one verified exact web origin.
It requires a matching native record snapshot and encrypted chooser index
from the unlocked owner, plus independently provisioned vault/index keys
released for one native verification. The response contains only safe
password identity metadata for that origin; selected fill authorizes again.
A stale/missing index fails the request instead of opening a full vault.
Without record-store and supported SQLCipher linkage the path is unavailable.
The ABI creates no keys, in-flight verification or provisioning, and is
not enabled automatically in either native provider. Pin matching Swift
and Rust archive versions; do not replace an app's installed ABI 4 artifact.
