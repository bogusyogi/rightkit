// Turning passkey unlock on from the open vault: the vault client, the vault worker and the typed wasm boundary, over a
// fake core. Whether the password is recent enough is the core's to say, and is tested in its own crate.
import { test } from "node:test";
import assert from "node:assert/strict";
import { VaultCallError, VaultClient } from "./client.js";
import type { EnrollClient } from "./enroll/client.js";
import { enrollPrf, enrollPrfUnlocked } from "./enroll/prf.js";
import { EnrollStore, type EnrollDatabase } from "./enroll/store.js";
import { bindEnrollWasm, type EnrollWasmBindings } from "./enroll/wasm.js";
import { MemoryBackend } from "./memory-backend.js";
import { CiphertextStore } from "./store.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type VaultMeta } from "./types.js";
import { bindVaultWasm, WASM_ABI_VERSION, type VaultCoreHandle } from "./wasm.js";
import { startVaultWorker } from "./worker.js";

const NOW_MS = 1_800_000_000_500;
const META: VaultMeta = { format: VAULT_FORMAT, vaultId: "vault_1", kdf: KDF_RECOMMENDED, saltHex: "00", suite: 1, file: "AAAA", deviceId: "dev_1" };
const RECORD = { version: 1, account: "vault_1", deviceId: "dev_1", credentialId: "cred", prfSalt: "ab".repeat(32), kdfSalt: "cd".repeat(32), envelope: { n: "00", c: "00" }, createdAt: 1 };
const OPTIONS = { rpName: "Test", userId: "u", userName: "n", challenge: "c", prfSalt: "ab" };

function fakeDatabase(opening: () => Promise<void> | undefined): EnrollDatabase {
  const rows = new Map<string, unknown>();
  const answer = <T>(result: T) => {
    const request: { result: T; onsuccess?: () => void } = { result };
    queueMicrotask(() => request.onsuccess?.());
    return request;
  };
  const db = {
    createObjectStore: () => {},
    close: () => {},
    transaction: () => {
      const tx: { oncomplete?: () => void; abort(): void; objectStore(name: string): unknown } = {
        abort: () => {},
        objectStore: (name) => ({
          get: (key: string) => answer(structuredClone(rows.get(`${name}/${key}`))),
          put: (value: unknown, key: string) => { rows.set(`${name}/${key}`, structuredClone(value)); },
        }),
      };
      setImmediate(() => tx.oncomplete?.());
      return tx;
    },
  };
  const open = () => {
    const request: { result: typeof db; onsuccess?: () => void } = { result: db };
    queueMicrotask(async () => { await opening(); request.onsuccess?.(); });
    return request;
  };
  return { factory: { open } as unknown as IDBFactory, name: "enroll-test" };
}

async function harness(refuse?: string, answer: unknown = OPTIONS) {
  const openedAt: number[] = [];
  const began: { core: unknown; nowMs: number }[] = [];
  const posted: { command: string; params: Record<string, unknown> }[] = [];
  let resets = 0;
  let machines = 0;
  let onOpen: (() => Promise<void>) | undefined;
  const core = { list: () => "[]", heapBytes: () => 0, firstDownloadDone: () => false, free: () => {} } as unknown as VaultCoreHandle;
  class Machine {
    constructor() { machines += 1; }
    beginUnlocked(handle: unknown, _persisted: string, _device: unknown, _keys: unknown, _names: string, nowMs: number): string {
      if (refuse !== undefined) throw new Error(refuse);
      began.push({ core: handle, nowMs });
      return JSON.stringify(answer);
    }
    register(): string { return JSON.stringify({ verifyChallenge: "v" }); }
    verify(): string { return JSON.stringify(RECORD); }
    remainingMs(): number { return 2_000; }
    reset(): void { resets += 1; }
    free(): void {}
  }
  const bindings = {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 64 * 1024,
    VaultCore: { openAt: (_persisted: string, _password: string, nowSeconds: number) => { openedAt.push(nowSeconds); return core; } },
    PrfEnrollmentMachine: Machine,
  } as unknown as EnrollWasmBindings;
  const backend = new MemoryBackend();
  await new CiphertextStore(backend).apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });
  const database = fakeDatabase(() => { const run = onOpen; onOpen = undefined; return run?.(); });
  let workers = 0;
  const client = new VaultClient(() => {
    workers += 1;
    const toPage = new Set<(event: MessageEvent<unknown>) => void>();
    let toWorker: ((event: MessageEvent<unknown>) => void) | undefined;
    startVaultWorker({
      scope: {
        postMessage: (data) => queueMicrotask(() => { for (const listener of toPage) listener({ data } as MessageEvent<unknown>); }),
        addEventListener: (_type, listener) => { toWorker = listener; },
      },
      wasm: bindVaultWasm(async () => bindings),
      openBackend: async () => backend,
      enrollDatabase: database,
      passkeyEnrolment: { wasm: bindEnrollWasm(async () => bindings), rpName: "Test", userLabel: "Test" },
      nowMs: () => NOW_MS,
    });
    return {
      addEventListener: (type: string, listener: (event: MessageEvent<unknown>) => void) => { if (type === "message") toPage.add(listener); },
      removeEventListener: (_type: string, listener: (event: MessageEvent<unknown>) => void) => { toPage.delete(listener); },
      postMessage: (message: { command: string; params: Record<string, unknown> }, transfer: ArrayBuffer[] = []) => {
        posted.push({ command: message.command, params: { ...message.params, ...(message.params["output"] ? { output: "output" } : {}) } });
        const data = structuredClone(message, { transfer });
        queueMicrotask(() => toWorker?.({ data } as MessageEvent<unknown>));
      },
      terminate: () => { toPage.clear(); toWorker = undefined; },
    } as unknown as Worker;
  });
  const stored = async () => (await EnrollStore.open(database)).readPrf();
  await client.call("unlock", { password: "made up password" });
  posted.length = 0;
  /** Runs `work` while the enrollment database is next being opened. */
  const whileOpening = (work: () => Promise<void>) => { onOpen = work; };
  return { client, core, openedAt, began, posted, stored, whileOpening, resets: () => resets, machines: () => machines, workers: () => workers };
}

const create = async () => ({ credentialId: "cred" });
const assertOutput = async () => new Uint8Array(32).fill(7);

test("the open core starts the enrolment: seconds at unlock, milliseconds at begin, no password or key from the page", async () => {
  const h = await harness();
  await enrollPrfUnlocked({ client: h.client, create, assert: assertOutput });
  assert.deepEqual(h.openedAt, [NOW_MS / 1000]);
  assert.equal(h.began.length, 1);
  assert.equal(h.began[0]?.core, h.core);
  assert.equal(h.began[0]?.nowMs, NOW_MS);
  const run = h.posted[1]?.params["run"];
  assert.equal(typeof run, "string");
  assert.deepEqual(h.posted, [
    { command: "prf_begin", params: {} },
    { command: "prf_register", params: { run, credentialId: "cred", output: "output" } },
    { command: "prf_verify", params: { run, output: "output" } },
  ]);
  assert.deepEqual(await h.stored(), RECORD);
});

test("password_required reaches the caller before any passkey is made, and the password path is the same call as before", async () => {
  const h = await harness("password_required: Enter the master password.");
  await assert.rejects(
    enrollPrfUnlocked({ client: h.client, create: () => assert.fail("a passkey was made"), assert: assertOutput }),
    (e: unknown) => e instanceof VaultCallError && e.code === "password_required",
  );
  assert.equal(await h.stored(), undefined);
  const sent: [string, unknown][] = [];
  const enroll = {
    call: async (command: string, params: unknown) => { sent.push([command, params]); return OPTIONS; },
  } as unknown as Pick<EnrollClient, "call">;
  await enrollPrf({ client: enroll, password: "made up password", create, assert: assertOutput });
  assert.deepEqual(sent.map(([command]) => command), ["prf_begin", "prf_register", "prf_verify"]);
  assert.deepEqual(sent[0]?.[1], { password: "made up password" });
});

for (const [name, lock] of [
  ["a lock command", async (client: VaultClient) => { await client.call("lock", {}); }],
  ["a terminated worker", async (client: VaultClient) => { client.lock(); }],
] as const) {
  test(`${name} in the middle ends the enrolment and stores nothing`, async () => {
    const h = await harness();
    let asked = 0;
    await assert.rejects(
      enrollPrfUnlocked({
        client: h.client,
        create,
        assert: async () => {
          if (++asked === 2) await lock(h.client);
          return assertOutput();
        },
      }),
      (e: unknown) => e instanceof VaultCallError && e.code === "locked",
    );
    assert.equal(await h.stored(), undefined);
    assert.equal(h.workers(), 1);
    if (name === "a lock command") assert.ok(h.resets() > 0);
  });
}

const refused = (code: string) => (e: unknown) => e instanceof VaultCallError && e.code === code;
const prfOutput = () => new Uint8Array(32).fill(7);

test("a step of another start is refused and changes nothing", async () => {
  const h = await harness();
  const first = await h.client.call("prf_begin", {});
  const second = await h.client.call("prf_begin", {});
  assert.notEqual(first.run, second.run);
  const resets = h.resets();
  await assert.rejects(h.client.call("prf_register", { run: first.run, credentialId: "cred", output: prfOutput() }), refused("expired"));
  await h.client.call("prf_register", { run: second.run, credentialId: "cred", output: prfOutput() });
  await assert.rejects(h.client.call("prf_verify", { run: first.run, output: prfOutput() }), refused("expired"));
  await h.client.call("prf_abort", { run: first.run });
  assert.equal(h.resets(), resets);
  assert.equal(await h.stored(), undefined);
  await h.client.call("prf_verify", { run: second.run, output: prfOutput() });
  assert.deepEqual(await h.stored(), RECORD);
});

test("two first begins at once make one machine, and a lock resets it", async () => {
  const h = await harness();
  const [first, second] = await Promise.allSettled([h.client.call("prf_begin", {}), h.client.call("prf_begin", {})]);
  assert.equal(first.status, "rejected");
  assert.equal(second.status, "fulfilled");
  assert.equal(h.machines(), 1);
  const resets = h.resets();
  await h.client.call("lock", {});
  assert.equal(h.resets(), resets + 1);
});

test("nothing is stored when the open vault is no longer the one the start was made from", async () => {
  const h = await harness();
  const { run } = await h.client.call("prf_begin", {});
  await h.client.call("prf_register", { run, credentialId: "cred", output: prfOutput() });
  h.whileOpening(async () => {
    await h.client.call("lock", {});
    await h.client.call("unlock", { password: "made up password" });
  });
  await assert.rejects(h.client.call("prf_verify", { run, output: prfOutput() }), refused("locked"));
  assert.equal(await h.stored(), undefined);
});

test("a start whose answer cannot be read leaves nothing waiting", async () => {
  const h = await harness(undefined, {});
  const before = h.resets();
  await assert.rejects(h.client.call("prf_begin", {}));
  assert.equal(h.began.length, 1);
  assert.equal(h.resets(), before + 1);
});
