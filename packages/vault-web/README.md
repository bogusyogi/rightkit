# @rightkit/vault-web

Browser vault client for Right Suite apps. It carries the vault logic that used to live in one app's web source: the
typed boundary to the WebAssembly vault core, the crypto worker that owns the unlocked vault, the UI-thread client, and
the ciphertext-only store. It has no copy, theme, screens or UI; an app supplies those.

| Item | Value |
| --- | --- |
| Package | `@rightkit/vault-web` |
| Version | 0.5.1 |
| Module | ESM, `dist/index.js`, types in `dist/index.d.ts` |
| Core | `rightkit-vault-wasm` (wasm-bindgen package), ABI 5: `VaultCore`, `VaultSync`, `RecoveryNew` |
| Test | `pnpm run test` (compiles `dist-test/`, then `node --test`) |

## What it provides

- **`bindVaultWasm(load)`** (`wasm.ts`): create, open and generate through the core. The app passes a loader that runs
  the generated package's `init()` and returns its namespace. The package never imports the module by path. A module
  whose `abi_version()` differs from `WASM_ABI_VERSION` is refused. Core errors arrive as `CoreError` with a code and
  a fixed message. A heap past `WASM_HEAP_CEILING_BYTES` is a `memory` error. A cost this build cannot allocate is
  refused, never lowered.
- **`rightkit-vault-wasm-build`** (`bin/build-wasm.mjs`): run in the app's web package, it builds `pkg/rp_wasm.js` and
  `pkg/rp_wasm_bg.wasm` from the exact pins in `wasm/Cargo.toml` and `wasm/Cargo.lock`, with the heap ceiling above, and
  writes `pkg/wasm-build.json` (pins and SHA-256). It needs the pinned `wasm-bindgen` CLI and installs nothing.
- **`startVaultWorker(deps)`** (`worker.ts`): the worker's command set (`status`, `enroll`, `unlock`, `lock`,
  `query_metadata`, `get_item`, `collections`, `save_item`, `delete_item`, `prepare_reveal`, `totp`, `generate`,
  `acknowledge_revision`, `sync.pass`, `recovery.prepare`, `recovery.finish`, `recovery.saved`). The app passes the scope, the bound wasm
  operations and a store backend, and for sync the `syncOrigin` (`https://host`). Each write is persisted before the
  caller hears success; a failed write drops the session so memory and storage never diverge.
- **Sync and recovery** (`worker.ts`, `sync-fetch.ts`): a browser that is a device of an account runs `sync.pass`. Its
  result carries the core's `status`, `serverRefused`, true only when the server answered 401 or 403, and `roster`, the
  signed roster the pass verified or null. The app gives `roster` to `Revocation.reconcilePass`. A
  person who has lost every device restores the vault with the Emergency Kit, the password and a recovery code:
  `recovery.prepare`, then unlock, then `recovery.finish` until it reports `finished`. See "Recovery" below.
- **`createSyncFetch(origin)`** (`sync-fetch.ts`): the synchronous request the sync core waits on, a synchronous
  `XMLHttpRequest` (workers only). It accepts only `/v1/` and `/v2/` paths, refuses an answer from another origin, caps an
  answer at 32 MiB, times out after 10 s where the browser allows it, and answers `null` for any failure. The browser
  follows redirects before that check, so the app's `connect-src` must name the sync origin alone.
- **`VaultClient`** (`client.ts`): the UI-thread handle. It takes a factory that creates the worker, so the app's bundler
  decides where the worker script comes from. `lock()` terminates the worker, which discards the wasm heap.
- **`createTrustedWorker(url, options)`** (`trusted-worker.ts`): creates a dedicated `Worker` under strict Trusted Types
  (`require-trusted-types-for 'script'`), lazily registering and caching the `WORKER_TRUSTED_TYPE_POLICY` (`"rightkit-worker"`)
  policy for same-origin `.js`/`.ts` URLs (`URL | string`) and falling back to a validated `URL` when `trustedTypes` is absent.
  Vite callers must pass a bundled worker URL imported via `import workerUrl from "./worker.ts?worker&url"`, never
  `createTrustedWorker(new URL("./worker.ts", import.meta.url))` (which Vite does not transform as a worker entry).
- **`CiphertextStore`** (`store.ts`) over a **`StoreBackend`**: `idb.ts` is the browser backend and `memory-backend.ts`
  is an in-memory double with the same contract (copies in and out, all-or-nothing writes) for tests. The IndexedDB
  database is version 2: it adds the `sync` store and keeps every version 1 record.
- **Base64 JSON boundary** (`envelope-json.ts`): `encodeForCore` writes every `Uint8Array` as base64. `decodeDelta` and
  `decodePersisted` decode only the known envelope byte fields, the `bytes` of a revision row in `putRevisions` or
  `revisions`. A key called `bytes` anywhere else stays the text the core wrote.
- **`parseHttpsOrigins(text)`** (`origins.ts`): the saved-origin list, one https origin per line. It refuses what the vault
  core refuses for the scheme, the characters, the userinfo and the authority, and a host or port the browser would rewrite.
  A single refused line refuses the list.
- **Enrollment** (`enroll/`): `startEnrollWorker` (pairing, recovery sign-in, roster check, passkey record), `EnrollClient`,
  `bindEnrollWasm` and `createRevocation`. The app passes the database name, relying-party name, sync origin and wording.
- **`syncRefusal({ status, serverRefused })`** (`types.ts`): `self_revoked`, `server_contradicts_roster`, or the
  unverified `auth` when the server refused.
- **`createVaultSession(options)`** (`session.ts`): the page's five phases, the lock order and the unlock. The app calls
  `start()` and runs the function it returns. It passes `beforeLock`, which ends the exposure of anything shown or copied,
  `recovery`, which holds the vault back while a recovery is unfinished, the idle time, the channel name and `idleReason`.
  `needsSecretKey(error)` is true when the unlock was refused only because this browser holds no Secret Key. An app with
  an enroll client passes it as `enroll` instead of wiring `onLock` and `recovery`.
- **`runSyncPass({ pass, revocation, lock })`** (`sync-pass.ts`): one `sync.pass`, with the roster checked before the rest
  of the answer is read. Resolves with a `SyncOutcome`; the app words it. `createSyncPass` takes the session's `call` in
  place of `pass`.
- **`buildItemDraft(input)`** (`draft.ts`): what a save sends. Every secret not replaced is named in `keepSecrets`, and a
  refused origin line gives `ok: false`.
- **`enrollPrf(steps)`** (`enroll/prf.ts`): turns passkey unlock on. Nothing is stored unless a second fresh output opens
  what the first sealed, and any failure aborts the passkey session. The app drops its password copies in `accepted`.
- **`createPairing(options)`** (`enroll/pairing.ts`): the joining flow. The app calls `watch()` while its screen is shown
  and runs the function it returns, and passes `describe` to word a failure.
- **`createRecovery(options)`** and **`createRecoveryFinishing(options)`** (`enroll/recovery-flow.ts`): the two recovery
  stage machines. The app calls `finished()` to open the vault, `start()` to begin the finishing run, and `saved()` only
  when the person says the new code is kept. It passes `describe`, `exhaustedMessage` and `onSaved`.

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

## Sync records

The `sync` store holds these records under explicit keys: `syncState` (the core's sync state, as text), `deviceKeys`
(this browser's device keys, sealed under the root key), `pin` (the roster position verified at join) and
`recoveryRecord` (the old and new codes' devices, sealed under the root key), and `generation` (a random mark that every
write of the vault renews). None is a plaintext secret. A sync
step (`sync.pass`, or a `recovery.finish` step) writes the state and the whole vault in one storage write, so a
state never lands without the vault it describes.

## Tabs

Every tab has its own worker with its own open vault on the same storage. One tab at a time reads the vault, writes it or
runs a sync step; a save in another tab waits for the step to end. A sync step replaces the stored vault, so it is refused
as `stale`, before it sends anything, when another tab wrote since this one read. The page then locks, and the next unlock
reads what the other tab saved.

## Recovery

`recovery.prepare` takes the account, the recovery code, the server's bundle, the root device from the Emergency Kit,
the kit's generation, the password and the kit. It writes the vault header, the device keys, the pin and the recovery
record in one write, and only then returns the entry and statement to send. It does not return the new recovery code.

The app then sends the entry to the server, unlocks with the password and the kit, and calls `recovery.finish` until
`finished` is true. The new code comes with every finished answer, after a restart too, because the record holds it sealed
under the root key. Show it, and call `recovery.saved` only once the person says they have kept it: that drops the record.

`missingKeys` above zero means some collections were last given to the old code by a device that has since been removed.
Any other device of the account mends that by syncing. A person who has none passes `acceptMissing: true`; what those keys
open stays unreadable.

A pass that fails with `rollback` latches: later passes refuse with `rollback` until the vault is locked and unlocked.
A second pass while one runs refuses with `busy`. A lock clears the sync session, so the next unlock opens it again from
storage.

## Use

```ts
import { VaultClient, bindVaultWasm, openIndexedDb, startVaultWorker } from "@rightkit/vault-web";

// worker entry (the app's bundler builds it); `rp` is the app's generated wasm-bindgen package
import * as rp from "rp-wasm";
startVaultWorker({
  scope: self,
  wasm: bindVaultWasm(async () => { await rp.default(); return rp; }),
  // The app's own database name, kept for good, and the sentence it shows when another tab blocks the open.
  openBackend: () => openIndexedDb(indexedDB, { name: "<app database name>", blocked: "<app blocked sentence>" }),
});

// UI thread
const client = new VaultClient(() => new Worker(new URL("./vault.worker.ts", import.meta.url), { type: "module" }));
await client.call("unlock", { password });
```

## Not in this package

The vault worker's `unlock_prf` command is not here, and no stub stands in for it. Pairing, recovery sign-in, the passkey
record and the enrollment store are in `src/enroll`.

## Tests

`pnpm run test` compiles `src/**/*.ts` to `dist-test/` and runs every `*.test.js` with `node:test`. The tests are offline
and use synthetic records. They cover the boundary's encoding and decoding, the guards, the store's queue rule and its
refusals, the wasm boundary against fake bindings, the sync and recovery records (one write per step), the worker's
recovery order, the new code until it is saved, a restart before finish, missing keys, a rollback that latches, and the sync fetch's refusals
(path, origin, size). They do not run the vault core; that is the core crate's test.
