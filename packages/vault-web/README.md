# @rightkit/vault-web

Browser vault client for Right Suite apps. It carries the vault logic that used to live in one app's web source: the
typed boundary to the WebAssembly vault core, the crypto worker that owns the unlocked vault, the UI-thread client, and
the ciphertext-only store. It has no copy, theme, screens or UI; an app supplies those.

| Item | Value |
| --- | --- |
| Package | `@rightkit/vault-web` |
| Version | 0.9.0 |
| Module | ESM, `dist/index.js`, types in `dist/index.d.ts` |
| Core | `rightkit-vault-wasm` (wasm-bindgen package), ABI 11: `VaultCore`, `VaultSync`, `SignUpMachine`, `SignInMachine`, `LockGuard`, `SyncTimer` |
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
- **`startVaultWorker(deps)`** (`worker.ts`): the worker's command set (`protocol.ts`): the vault (`status`, `enroll`,
  `unlock`, `unlock_prf`, `lock`, `browse`, `query_metadata`, `get_item`, `collections`, `save_item`, `delete_item`,
  `import_file`, `prepare_reveal`, `totp`, `generate`), sign-up (`signup`, `recovery_sheet`), sign-in (`sign_in_session`,
  `sign_in`, `sign_in_prove`), moving a vault to the signed-in person (`recover_bind_session`) and `sync.pass`, `sync.set_origin`, `sync.get_origin`. Each write is persisted before the caller
  hears success; a failed write drops the session so memory and storage never diverge.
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
- **Enrollment** (`enroll/`): `startEnrollWorker` (roster revocation check, passkey record), `EnrollClient`,
  `bindEnrollWasm` and `createRevocation`. The app passes the database name, relying-party name and wording.
- **`syncRefusal({ status, serverRefused })`** (`types.ts`): `self_revoked`, `server_contradicts_roster`, or the
  unverified `auth` when the server refused.
- **`createVaultSession(options)`** (`session.ts`): the page's phases, the lock order and the unlock. The app calls
  `start()` and runs the function it returns. It passes `guard` (the wasm `LockGuard`), `beforeLock`, which ends the
  exposure of anything shown or copied, the channel name, `idleReason` and, if it has one, the enroll client.
- **`runSyncPass({ pass, revocation, lock })`** (`sync-pass.ts`): one `sync.pass`, with the roster checked before the rest
  of the answer is read. Resolves with a `SyncOutcome`; the app words it. `createSyncPass` takes the session's `call` in
  place of `pass`.
- **`buildItemDraft(input)`** (`draft.ts`): what a save sends. Every secret not replaced is named in `keepSecrets`, and a
  refused origin line gives `ok: false`.
- **`enrollPrf(steps)`** (`enroll/prf.ts`): turns passkey unlock on. Nothing is stored unless a second fresh output opens
  what the first sealed, and any failure aborts the passkey session. The app drops its password copies in `accepted`.
- **`enrollPrfUnlocked({ client: session })`**: the same from the open vault, without the password; on `password_required`
  call `enrollPrf`. One unlock with the password allows one start. The vault worker needs `enrollDatabase` and `passkeyEnrolment`.
## Offline rule

Storage holds only sealed bytes and public metadata. The header record (`VaultMeta`) is the whole vault: `file` is the
sealed format 3 file with its manifest and integrity value. It never holds a key, a password, a plaintext title, user
name, origin, field or secret, or a search index. The guards in `types.ts` accept exactly the named fields and refuse any
other. The search index lives in the worker's memory and is dropped on lock. Every write replaces the header record, so
`CiphertextStore` refuses it as `stale` if another tab wrote since this one read.

## Sync records

The `sync` store holds `syncState` (the core's sync state), `deviceKeys` (sealed under the root key), `pin`, `syncOrigin`
and `generation` (a random mark every write of the vault renews). A `sync.pass` writes the state and the vault in one
storage write. A new device reads the device list on its first pass and pushes on the next.

## Tabs

Every tab has its own worker with its own open vault on the same storage. One tab at a time reads the vault, writes it or
runs a sync step; a save in another tab waits for the step to end. A sync step replaces the stored vault, so it is refused
as `stale`, before it sends anything, when another tab wrote since this one read. The page then locks, and the next unlock
reads what the other tab saved.

A pass that fails with `rollback` latches: later passes refuse with `rollback` until the vault is locked and unlocked.
A second pass while one runs refuses with `busy`.

## Signing in on a new browser

`sign_in`, then `sign_in_prove` with the master password: the browser proves it, reads the vault's header, enrolls
itself and syncs the items. A vault that has not synced since set-up has nothing stored to sign in with.

## Not yet available

A forgotten master password can be reset from the recovery code in the core (`VaultCore.recover`), with no screen or
command yet. Changing the master password has none either.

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

## Tests

`pnpm run test` compiles `src/**/*.ts` to `dist-test/` and runs every `*.test.js` with `node:test`. The tests are offline
and use synthetic records. They cover the boundary's encoding and decoding, the guards, the store's refusals, the wasm boundary against fake
bindings, the sync records (one write per step), a rollback that latches, and the sync fetch's refusals. They do not run the vault core; that is the core crate's test.
