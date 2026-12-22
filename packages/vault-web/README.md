# @rightkit/vault-web

Browser vault client for Right Suite apps. It carries the vault logic that used to live in one app's web source: the
typed boundary to the WebAssembly vault core, the crypto worker that owns the unlocked vault, the UI-thread client, and
the ciphertext-only store. It has no copy, theme, screens or UI; an app supplies those.

| Item | Value |
| --- | --- |
| Package | `@rightkit/vault-web` |
| Version | 0.1.0 |
| Module | ESM, `dist/index.js`, types in `dist/index.d.ts` |
| Core | `rightkit-vault-wasm` (wasm-bindgen package), ABI 1, with `VaultCore.acknowledge` |
| Test | `pnpm run test` (compiles `dist-test/`, then `node --test`) |

## What it provides

- **`bindVaultWasm(load)`** (`wasm.ts`): create, open and generate through the core. The app passes a loader that runs
  the generated package's `init()` and returns its namespace. The package never imports the module by path. A module
  whose `abi_version()` differs from `WASM_ABI_VERSION` is refused. Core errors arrive as `CoreError` with a code and
  a fixed message. A heap past `WASM_HEAP_CEILING_BYTES` is a `memory` error. A cost this build cannot allocate is
  refused, never lowered.
- **`startVaultWorker(deps)`** (`worker.ts`): the worker's command set (`status`, `enroll`, `unlock`, `lock`,
  `query_metadata`, `get_item`, `collections`, `save_item`, `delete_item`, `prepare_reveal`, `totp`, `generate`,
  `acknowledge_revision`). The app passes the scope, the bound wasm operations and a store backend. Each write is
  persisted before the caller hears success; a failed write drops the session so memory and storage never diverge.
- **`VaultClient`** (`client.ts`): the UI-thread handle. It takes a factory that creates the worker, so the app's bundler
  decides where the worker script comes from. `lock()` terminates the worker, which discards the wasm heap.
- **`CiphertextStore`** (`store.ts`) over a **`StoreBackend`**: `idb.ts` is the browser backend and `memory-backend.ts`
  is an in-memory double with the same contract (copies in and out, all-or-nothing writes) for tests.
- **Base64 JSON boundary** (`envelope-json.ts`): `encodeForCore` writes every `Uint8Array` as base64. `decodeDelta` and
  `decodePersisted` decode only the known envelope byte fields, the `bytes` of a revision row in `putRevisions` or
  `revisions`. A key called `bytes` anywhere else stays the text the core wrote.

## Offline rule

Storage holds only sealed bytes and public metadata. It never holds a key, a password, a Secret Key, a plaintext title,
user name, origin, field or secret, or a search index. The guards in `types.ts` (`isVaultMeta`, `isStoredCollection`,
`isStoredRevision`, `isPendingOp`, `isSyncCursor`) accept exactly the named fields and refuse any other. `CiphertextStore`
runs them on every write and every read, so a plaintext field is refused in both directions. The search index lives in
the worker's memory and is rebuilt on unlock. It is dropped on lock.

## Queue rule

A revision row stays in storage until the queued operation that names it is acknowledged. The core keeps the set of
queued revisions: `build_delta` never puts a queued revision in a delete list, and `acknowledge(revisionId)` returns the
delta that dequeues the operation and deletes the row only when no head needs it. The store enforces the same rule in
its own write path, so it does not rely on the core. A delete of a queued revision is refused, and so is a queued
operation whose bytes are not stored. Each write is one backend transaction: the rows, the queue change and any row
delete land together. Writes and reads run one after another in the store, so a check sees the queue the previous write
left. `readVault` returns the queue with the rows, and the core rebuilds its queued set from them on open.

## Use

```ts
import { VaultClient, bindVaultWasm, openIndexedDb, startVaultWorker } from "@rightkit/vault-web";

// worker entry (the app's bundler builds it); `rp` is the app's generated wasm-bindgen package
import * as rp from "rp-wasm";
startVaultWorker({
  scope: self,
  wasm: bindVaultWasm(async () => { await rp.default(); return rp; }),
  openBackend: () => openIndexedDb(indexedDB),
});

// UI thread
const client = new VaultClient(() => new Worker(new URL("./vault.worker.ts", import.meta.url), { type: "module" }));
await client.call("unlock", { password });
```

## Not in this package

The enrollment, pairing and recovery flows, the passkey (PRF) unlock and the sync transport stay in the app. They
depend on the app's own enrollment store and transport, which this package does not own. The worker's `unlock_prf`
and `sync_*` commands are not here for that reason, and no stub stands in for them.

## Tests

`pnpm run test` compiles `src/**/*.ts` to `dist-test/` and runs every `*.test.js` with `node:test`. The tests are offline
and use synthetic records. They cover the boundary's encoding and decoding, the guards, the store's queue rule and its
refusals, and the wasm boundary against fake bindings. They do not run the vault core; that is the core crate's test.
