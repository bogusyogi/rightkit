// The security rules of the enrollment worker and the auto-lock controller, offline: a fake core, a stubbed fetch, a fake
// IDBFactory and fake page objects. No cryptography runs here; the core is tested in its own crate.
import { test, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore, type StoreOp } from "./store.js";
import { KDF_RECOMMENDED } from "./types.js";
import { EnrollError, type EnrollCopy } from "./enroll/errors.js";
import { createRevocation } from "./enroll/revocation.js";
import { EnrollStore, type EnrollDatabase } from "./enroll/store.js";
import type { DeviceRecord } from "./enroll/types.js";
import type { EnrollWasm } from "./enroll/wasm.js";
import { startEnrollWorker, type EnrollWorkerScope } from "./enroll/worker.js";

const ORIGIN = "https://sync.example.test";
const INVITATION = `RPI1~acct_1~${"a".repeat(32)}~${"b".repeat(32)}`;

/** An IndexedDB double with only what `EnrollStore` calls. Every change is appended to `log`. */
function fakeDatabase(log: string[]): EnrollDatabase {
  const tables = new Map<string, Map<string, unknown>>();
  const table = (name: string): Map<string, unknown> => {
    const found = tables.get(name) ?? new Map<string, unknown>();
    tables.set(name, found);
    return found;
  };
  const answer = <T>(result: T) => {
    const request: { result: T; onsuccess?: () => void } = { result };
    queueMicrotask(() => request.onsuccess?.());
    return request;
  };
  const db = {
    createObjectStore: (name: string) => { table(name); },
    close: () => {},
    transaction: () => {
      const tx: { oncomplete?: () => void; abort(): void; objectStore(name: string): unknown } = {
        abort: () => {},
        objectStore: (name: string) => ({
          get: (key: string) => answer(structuredClone(table(name).get(key))),
          put: (value: unknown, key: string) => { log.push(`put:${name}`); table(name).set(key, structuredClone(value)); },
          delete: (key: string) => { log.push(`delete:${name}`); table(name).delete(key); },
          clear: () => { log.push(`clear:${name}`); table(name).clear(); },
        }),
      };
      setImmediate(() => tx.oncomplete?.());
      return tx;
    },
  };
  const factory = { open: () => answer(db) } as unknown as IDBFactory;
  return { factory, name: "enroll-test" };
}

class Backend extends MemoryBackend {
  constructor(private readonly log: string[]) { super(); }
  override async write(ops: readonly StoreOp[]): Promise<void> {
    if (ops.some((op) => op.op === "clear")) this.log.push("wipe:vault");
    return super.write(ops);
  }
}

const COPY = { codes: new Proxy({}, { get: (_, code) => String(code) }), storageUnavailable: "u", storageBlocked: "b", workerUnavailable: "w", hasVault: "h", invitationInvalid: "i", noVault: "n" } as unknown as EnrollCopy;

interface Reply { seq: number; ok: boolean; result?: any; code?: string }

function startWorker(wasm: Partial<Record<keyof EnrollWasm, unknown>>) {
  const log: string[] = [];
  const database = fakeDatabase(log);
  const backend = new Backend(log);
  const waiting = new Map<number, (reply: Reply) => void>();
  let listener: ((event: MessageEvent<unknown>) => void) | undefined;
  const scope: EnrollWorkerScope = {
    postMessage: (message) => { const reply = message as Reply; waiting.get(reply.seq)?.(reply); },
    addEventListener: (_type, l) => { listener = l; },
  };
  startEnrollWorker({ scope, wasm: wasm as unknown as EnrollWasm, openVaultBackend: async () => backend, enrollDatabase: database, passkey: { rpName: "Test", userLabel: "Test" }, copy: COPY });
  let seq = 0;
  const call = (command: string, params: unknown = {}): Promise<Reply> =>
    new Promise((resolve) => {
      waiting.set(++seq, resolve);
      listener?.({ data: { seq, command, params } } as MessageEvent<unknown>);
    });
  return { call, log, database, backend };
}

const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const JOINED = {
  meta: { format: "rightkit-vault/1", vaultId: "acct_1", kdf: KDF_RECOMMENDED, saltHex: "00", rootKey: { n: "00", c: "00" }, deviceId: "dev_new" },
  deviceKeys: { n: "01", c: "02" },
  pin: { rootDevice: "dev_0", rosterSeq: 1, rosterHash: "ab".repeat(32), generation: 1 },
};

const DEVICE: DeviceRecord = { account: "acct_1", deviceId: "dev_1", keys: { n: "00", c: "00" }, pin: { rootDevice: "dev_0", rosterSeq: 5, rosterHash: "ab".repeat(32), generation: 2 }, enrolledAt: 1 };

test("a pin may not go backwards", async () => {
  const store = await EnrollStore.open(fakeDatabase([]));
  await store.putDevice(DEVICE);
  await assert.rejects(store.putDevice({ ...DEVICE, pin: { ...DEVICE.pin, rosterSeq: 4 } }), /backwards/);
  await assert.rejects(store.putDevice({ ...DEVICE, pin: { ...DEVICE.pin, generation: 1 } }), /backwards/);
  assert.deepEqual(await store.readDevice(), DEVICE);
});

async function reconciled(state: "revoked" | "absent") {
  const worker = startWorker({ verifyRoster: async () => ({ state, rosterSeq: 6, rosterHash: "cd".repeat(32), generation: 2 }) });
  const store = await EnrollStore.open(worker.database);
  await store.putDevice(DEVICE);
  worker.log.length = 0;
  return { reply: await worker.call("reconcile_roster", { entriesJson: "[]" }), log: worker.log };
}

test("a roster that omits this device never wipes", async () => {
  const { reply, log } = await reconciled("absent");
  assert.equal(reply.code, "roster_invalid");
  assert.deepEqual(log, []);
});

test("a verified revocation writes the marker before it erases anything", async () => {
  const { reply, log } = await reconciled("revoked");
  assert.equal(reply.result.state, "revoked");
  assert.deepEqual(log, ["put:state", "clear:device", "clear:prf", "wipe:vault"]);
});

/** A browser that joined by recovery: a vault header and a sync pin, and no device record. */
async function recovered(state: "revoked" | "active") {
  const asked: unknown[][] = [];
  const worker = startWorker({
    verifyRoster: async (pin: unknown, entries: unknown, device: unknown) => {
      asked.push([pin, entries, device]);
      return { state, rosterSeq: 6, rosterHash: "cd".repeat(32), generation: 2 };
    },
  });
  const meta = { format: "f", vaultId: "acct_1", kdf: { memoryKib: 65536, iterations: 3, lanes: 1 }, saltHex: "00", rootKey: { n: "00", c: "00" }, deviceId: "dev_9" };
  await worker.backend.write([{ op: "put", store: "meta", key: "vault", value: meta }, { op: "put", store: "sync", key: "pin", value: DEVICE.pin }]);
  worker.log.length = 0;
  return { worker, asked };
}

test("a pass without a verified roster checks, locks and wipes nothing", async () => {
  let asked = 0;
  const revocation = createRevocation(async () => { asked++; return { state: "revoked" }; });
  assert.equal(await revocation.reconcilePass(null, () => assert.fail("locked")), "unchecked");
  assert.equal(asked, 0);
});

test("a roster this browser cannot check locks and wipes nothing", async () => {
  const revocation = createRevocation(async () => { throw new EnrollError("roster_invalid"); });
  assert.equal(await revocation.reconcilePass("[]", () => assert.fail("locked")), "unverified");
});

test("a passkey record is stored only when the core's verify returns one", async () => {
  let opens = false;
  let resets = 0;
  const record = { version: 1, account: "acct_1", deviceId: "dev_1", credentialId: "cred", prfSalt: "ab".repeat(32), kdfSalt: "cd".repeat(32), envelope: { n: "00", c: "00" }, createdAt: 1 };
  const { call, log, backend } = startWorker({
    prfEnrollment: async () => ({
      begin: () => ({ rpName: "Test", userId: "u", userName: "n", challenge: "c", prfSalt: "ab" }),
      register: () => ({ verifyChallenge: "v" }),
      verify: () => {
        if (!opens) throw new EnrollError("unsupported");
        return record;
      },
      remainingMs: () => 60_000,
      reset: () => { resets++; },
    }),
  });
  const meta = { format: "f", vaultId: "acct_1", kdf: { memoryKib: 65536, iterations: 3, lanes: 1 }, saltHex: "00", suite: 1, file: "AAAA", deviceId: "dev_1" };
  await backend.write([{ op: "put", store: "meta", key: "vault", value: meta }]);
  const prove = async () => {
    await call("prf_begin", { password: "p" });
    await call("prf_register", { credentialId: "cred", output: new Uint8Array(32) });
    assert.deepEqual(log, []);
    return call("prf_verify", { output: new Uint8Array(32) });
  };
  assert.equal((await prove()).code, "unsupported");
  assert.deepEqual(log, []);
  opens = true;
  assert.equal((await prove()).ok, true);
  assert.deepEqual(log, ["put:prf"]);
  // The core is told to drop what it holds after every verify, and on an abort.
  const before = resets;
  await call("prf_abort");
  assert.equal(resets, before + 1);
});

test("a server's claim of revocation locks, and stays unverified when the roster cannot be read", async () => {
  let locks = 0;
  let told = 0;
  const revocation = createRevocation(async () => { throw new Error("must not reconcile"); });
  revocation.onRevoked(() => { told++; });
  assert.equal(await revocation.serverSaysRevoked(async () => { throw new Error("offline"); }, () => { locks++; }), "unverified");
  assert.equal(locks, 1);
  assert.equal(told, 0);
});
