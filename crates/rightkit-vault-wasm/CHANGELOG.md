# Changelog

## 0.1.0

- First release (RightPass W3-06): the WebAssembly binding of the vault core, with the exact surface of `web/src/crypto/pkg.d.ts` ABI 1: `abi_version`, `kdf_capacity_kib`, `generate_password` and the `VaultCore` class (`create`, `open`, `list`, `get`, `reveal`, `totp`, `save`, `remove`, `collections`, `importRevision`, `exportRevision`, `heapBytes`, `free`).
- The vault runs in memory over `rightkit-password-vault` with no default features. The browser holds ciphertext only (header, collection wraps, one revision envelope per head); `open` rebuilds the vault from it and re-verifies every revision.
- Every write returns a `PersistDelta` (new head envelopes, replaced heads, queued sync operations). A failure after the vault changed poisons the instance so memory and storage cannot diverge.
- Secrets cross only as the return value of `reveal`, `totp`, `generate_password` and the one-time `create` result. Inputs that carry secrets are taken by value and zeroed; the same key and plaintext types are zeroed on lock and drop.
- A native build of the same API (`Core`) with `to_bytes` and `from_bytes` for the vault's own ciphertext file form.
- Builds on `rightkit-password-vault` 0.2.1 (sync support and the in-memory vault). Proven natively by the registry consumer recipe; the wasm32 exports are built by the web app, not by the recipe.
