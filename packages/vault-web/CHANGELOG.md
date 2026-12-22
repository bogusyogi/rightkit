# Changelog

## 0.1.0 (unpublished)

- First release. The vault client moved out of `web/src` of the RightPass app, behaviour kept: `crypto/{client,protocol,types,wasm,worker}.ts` and `storage/store.ts`, with no copy, theme or UI.
- `bindVaultWasm(load)`: the wasm operations bound to an app-supplied loader. The package does not import the module. An ABI mismatch is refused.
- `startVaultWorker(deps)`: the worker's command set, with `acknowledge_revision`. The enrollment, pairing, recovery, passkey unlock and sync transport commands stay in the app.
- `VaultClient`: the UI-thread handle; the app supplies the worker factory.
- `CiphertextStore` over a `StoreBackend`: IndexedDB (`openIndexedDb`) in a browser, `MemoryBackend` for tests. Every write is one transaction. A queued revision keeps its row until its operation is acknowledged, and the store refuses a delete of a queued revision.
- `encodeForCore`, `decodeDelta`, `decodePersisted`: the base64 JSON boundary. Only the known envelope byte fields are decoded.
- Shape guards in `types.ts` refuse any field a storage record does not name. Offline rule: storage holds sealed bytes and public metadata only.
- Tests (`pnpm run test`): boundary encoding, guards, store queue rules and refusals, wasm boundary against fake bindings. Not built or run by the author; verification is the integration owner's.
