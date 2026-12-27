// The security rules of the enrollment worker and the auto-lock controller, offline: a fake core, a stubbed fetch, a fake
// IDBFactory and fake page objects. No cryptography runs here; the core is tested in its own crate.
import { test, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { startAutoLock } from "./auto-lock.js";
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
  startEnrollWorker({ scope, wasm: wasm as unknown as EnrollWasm, openVaultBackend: async () => backend, enrollDatabase: database, syncOrigin: ORIGIN, passkey: { rpName: "Test", userLabel: "Test" }, copy: COPY });
  let seq = 0;
  const call = (command: string, params: unknown = {}): Promise<Reply> =>
    new Promise((resolve) => {
      waiting.set(++seq, resolve);
      listener?.({ data: { seq, command, params } } as MessageEvent<unknown>);
    });
  return { call, log, database, backend };
}

const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

/** Relay posts are accepted; each read answers with the next page of approver messages. */
function relay(t: TestContext, ...pages: { n: number; kind: string; body?: string }[][]): void {
  t.mock.method(globalThis, "fetch", async (_url: unknown, init?: RequestInit) =>
    init?.method === "POST"
      ? json(201, {})
      : json(200, { expiresAt: 1, messages: (pages.shift() ?? []).map((m) => ({ body: "{}", ...m, from: "approver" })) }));
}

const pairing = {
  startPairing: async () => ({
    requestJson: "{}",
    deviceId: () => "dev_new",
    receiveOffer: () => ({ revealJson: "{}", code: "123456" }),
    confirmCode: () => {},
    countersign: () => { throw new Error("must not sign"); },
    acceptEnrollment: () => { throw new Error("must not accept"); },
    finishJoin: () => { throw new Error("must not join"); },
    dispose: () => {},
  }),
};

test("a pairing message for the wrong step fails the session", async (t) => {
  relay(t, [{ n: 1, kind: "bundle" }]);
  const { call } = startWorker(pairing);
  assert.equal((await call("pair_start", { invitation: INVITATION })).ok, true);
  assert.equal((await call("pair_poll")).code, "pair_order");
  assert.equal((await call("status")).result.pair.step, "failed");
});

test("a replayed message number is refused", async (t) => {
  relay(t, [{ n: 1, kind: "offer" }], [{ n: 1, kind: "offer" }]);
  const { call } = startWorker(pairing);
  await call("pair_start", { invitation: INVITATION });
  assert.equal((await call("pair_poll")).result.pair.step, "compare");
  assert.equal((await call("pair_poll")).code, "relay");
  assert.equal((await call("status")).result.pair.step, "failed");
});

async function finishing(t: TestContext, code: "bundle_invalid" | "roster_invalid" | "pair_order" | "unlock_failed") {
  relay(t, [{ n: 1, kind: "offer" }], [{ n: 2, kind: "draft" }], [{ n: 3, kind: "bundle", body: JSON.stringify({ roster: [{}], sealed: "00" }) }]);
  const made = await pairing.startPairing();
  const { call } = startWorker({
    startPairing: async () => ({
      ...made,
      countersign: () => new Uint8Array(1),
      acceptEnrollment: () => ({}),
      finishJoin: () => { throw new EnrollError(code); },
    }),
  });
  await call("pair_start", { invitation: INVITATION });
  await call("pair_poll");
  await call("pair_confirm", { typed: "123456" });
  await call("pair_poll");
  assert.equal((await call("pair_poll")).result.pair.step, "ready");
  assert.equal((await call("pair_finish", { password: "pw", secretKey: "kit" })).code, code);
  return (await call("status")).result.pair.step;
}

test("a bundle that fails at the finish step ends the pairing session", async (t) => {
  assert.equal(await finishing(t, "bundle_invalid"), "failed");
});

test("a roster that fails at the finish step ends the pairing session", async (t) => {
  assert.equal(await finishing(t, "roster_invalid"), "failed");
});

test("an out of order finish step ends the pairing session", async (t) => {
  assert.equal(await finishing(t, "pair_order"), "failed");
});

test("a wrong password at the finish step leaves the session ready", async (t) => {
  assert.equal(await finishing(t, "unlock_failed"), "ready");
});

const JOINED = {
  meta: { format: "rightkit-vault/1", vaultId: "acct_1", kdf: KDF_RECOMMENDED, saltHex: "00", rootKey: { n: "00", c: "00" }, deviceId: "dev_new" },
  deviceKeys: { n: "01", c: "02" },
  pin: { rootDevice: "dev_0", rosterSeq: 1, rosterHash: "ab".repeat(32), generation: 1 },
};

test("a joined browser holds the records a sync pass opens from", async (t) => {
  relay(t, [{ n: 1, kind: "offer" }], [{ n: 2, kind: "draft" }], [{ n: 3, kind: "bundle", body: JSON.stringify({ roster: [{}], sealed: "00" }) }]);
  const made = await pairing.startPairing();
  const { call, backend } = startWorker({
    startPairing: async () => ({ ...made, countersign: () => new Uint8Array(1), acceptEnrollment: () => ({}), finishJoin: () => JOINED }),
  });
  await call("pair_start", { invitation: INVITATION });
  await call("pair_poll");
  await call("pair_confirm", { typed: "123456" });
  await call("pair_poll");
  await call("pair_poll");
  assert.equal((await call("pair_finish", { password: "pw", secretKey: "kit" })).ok, true);
  const vault = new CiphertextStore(backend);
  assert.deepEqual(await vault.readMeta(), JOINED.meta);
  assert.deepEqual(await vault.readSync(), { syncState: undefined, deviceKeys: JOINED.deviceKeys, pin: JOINED.pin, recoveryRecord: undefined });
});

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

test("a verified revocation marks and wipes a browser that joined by recovery", async () => {
  const { worker, asked } = await recovered("revoked");
  let locks = 0;
  const revocation = createRevocation(async (entriesJson) => (await worker.call("reconcile_roster", { entriesJson })).result);
  assert.equal(await revocation.reconcilePass("[]", () => { locks++; }), "revoked");
  assert.deepEqual(asked, [[DEVICE.pin, "[]", "dev_9"]]);
  assert.deepEqual(worker.log, ["put:state", "clear:device", "clear:prf", "wipe:vault"]);
  assert.equal(locks, 1);
  assert.equal((await worker.call("status")).result.revoked, true);
});

test("a roster that lists a recovered browser as active changes nothing", async () => {
  const { worker } = await recovered("active");
  assert.equal((await worker.call("reconcile_roster", { entriesJson: "[]" })).result.state, "active");
  assert.deepEqual(worker.log, []);
});

test("a record left beside a recovered vault does not stand for this browser", async () => {
  const { worker, asked } = await recovered("active");
  const store = await EnrollStore.open(worker.database);
  const stale = { ...DEVICE, pin: { ...DEVICE.pin, rosterSeq: 2 } };
  await store.putDevice(stale);
  worker.log.length = 0;
  assert.equal((await worker.call("reconcile_roster", { entriesJson: "[]" })).result.state, "active");
  assert.deepEqual(asked, [[DEVICE.pin, "[]", "dev_9"]]);
  assert.deepEqual(await store.readDevice(), stale);
  assert.deepEqual(worker.log, []);
});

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

test("a challenge for another audience gets no signature", async (t) => {
  t.mock.method(globalThis, "fetch", async () => json(200, { challenge: "a".repeat(64), audience: "https://other.example.test", expiresAt: 1 }));
  let signed = 0;
  const { call } = startWorker({ deriveRecoveryProof: async () => ({ lookupId: () => "c".repeat(64), sign: () => { signed++; return new Uint8Array(64); }, dispose: () => {} }) });
  assert.equal((await call("recover_code", { account: "acct_1", code: "code" })).code, "relay");
  assert.equal(signed, 0);
});

test("a passkey record is stored only after the second proof opens both", async () => {
  let opens = false;
  const { call, log, backend } = startWorker({
    openCoreForPrf: async () => ({ free: () => {} }),
    sealVaultForPrf: () => ({ n: "00", c: "00" }),
    sealCanary: () => ({ n: "00", c: "00" }),
    openCanary: () => true,
    trialOpenWithPrf: async () => opens,
  });
  const meta = { format: "f", vaultId: "acct_1", kdf: { memoryKib: 65536, iterations: 3, lanes: 1 }, saltHex: "00", rootKey: { n: "00", c: "00" }, deviceId: "dev_1" };
  await backend.write([{ op: "put", store: "meta", key: "vault", value: meta }]);
  const prove = async () => {
    await call("prf_begin", { password: "p", secretKey: "s" });
    await call("prf_register", { credentialId: "cred", output: new Uint8Array(32) });
    assert.deepEqual(log, []);
    return call("prf_verify", { output: new Uint8Array(32) });
  };
  assert.equal((await prove()).code, "unsupported");
  assert.deepEqual(log, []);
  opens = true;
  assert.equal((await prove()).ok, true);
  assert.deepEqual(log, ["put:prf"]);
});

test("passkey enrollment on a recovered browser seals device keys from the vault sync store", async () => {
  let sealedKeys: unknown;
  const { call, backend, database } = startWorker({
    openCoreForPrf: async () => ({ free: () => {} }),
    sealVaultForPrf: (_core: unknown, _out: unknown, _ctx: unknown, _salt: unknown, keys: unknown) => {
      sealedKeys = keys;
      return { n: "00", c: "00" };
    },
    sealCanary: () => ({ n: "00", c: "00" }),
    openCanary: () => true,
    trialOpenWithPrf: async () => true,
  });
  const recoveredMeta = { format: "f", vaultId: "acct_1", kdf: { memoryKib: 65536, iterations: 3, lanes: 1 }, saltHex: "00", rootKey: { n: "00", c: "00" }, deviceId: "dev_9" };
  const recoveredKeys = { n: "11", c: "22" };
  await new CiphertextStore(backend).beginRecovery(recoveredMeta, recoveredKeys, DEVICE.pin, "RECORD");
  // Even if a stale device record for an earlier device sits in the enroll store, the recovered vault's keys win.
  const store = await EnrollStore.open(database);
  await store.putDevice(DEVICE);
  assert.equal((await call("prf_begin", { password: "p", secretKey: "s" })).ok, true);
  assert.equal((await call("prf_register", { credentialId: "cred", output: new Uint8Array(32) })).ok, true);
  assert.equal((await call("prf_verify", { output: new Uint8Array(32) })).ok, true);
  assert.deepEqual(sealedKeys, recoveredKeys);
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

test("auto-lock: idle, page hide, and the channel", (t) => {
  const channels: { name: string; posted: unknown[]; onmessage?: (m: { data: unknown }) => void }[] = [];
  class Channel {
    posted: unknown[] = [];
    onmessage?: (m: { data: unknown }) => void;
    constructor(readonly name: string) { channels.push(this); }
    postMessage(message: unknown): void { this.posted.push(message); }
    close(): void {}
  }
  let tick = (): void => {};
  const page = Object.assign(new EventTarget(), { setInterval: (run: () => void) => { tick = run; return 1; }, clearInterval: () => {} });
  const names = ["window", "document", "BroadcastChannel"] as const;
  const before = names.map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const);
  [page, Object.assign(new EventTarget(), { hidden: false }), Channel].forEach((value, i) => Object.defineProperty(globalThis, names[i]!, { configurable: true, writable: true, value }));
  t.after(() => {
    for (const [name, descriptor] of before) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else Reflect.deleteProperty(globalThis, name);
    }
  });
  let now = 0;
  t.mock.method(Date, "now", () => now);
  const locks: string[] = [];
  const auto = startAutoLock({ idleMs: 100, channel: "test-lock", isUnlocked: () => true, lockHere: (reason) => { locks.push(reason); }, idleReason: "idle" });
  const [channel] = channels;
  assert.equal(channel?.name, "test-lock");
  now = 100;
  tick();
  assert.deepEqual(locks, []);
  now = 101;
  tick();
  assert.deepEqual(locks, ["idle"]);
  assert.deepEqual(channel?.posted, ["lock"]);
  page.dispatchEvent(new Event("pagehide"));
  channel?.onmessage?.({ data: "lock" });
  assert.deepEqual(locks, ["idle", "", ""]);
  assert.deepEqual(channel?.posted, ["lock"]);
  auto.dispose();
  page.dispatchEvent(new Event("pagehide"));
  assert.equal(locks.length, 3);
});
