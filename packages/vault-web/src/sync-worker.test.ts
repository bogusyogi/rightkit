// The worker's sync commands on fake wasm classes: a pass's single write, and a rollback that stops further passes.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { type SyncFetch } from "./sync-fetch.js";
import { CiphertextStore, type StoreOp, StoreError, SYNC_KEYS } from "./store.js";
import { bindVaultWasm, type VaultCoreHandle, type VaultSyncHandle, type WasmBindings, WASM_ABI_VERSION } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { type Envelope, KDF_RECOMMENDED, type SyncPin, VAULT_FORMAT, type VaultMeta } from "./types.js";

const ORIGIN = "https://sync.example.test";
/** Stands for the sealed address: opaque to everything but the core. */
const ADDRESS = "c2VhbGVkLWFkZHJlc3M";
/** Made up for each run: the fake core takes any. */
const PASSWORD: string = crypto.randomUUID();
const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "vault_1",
  kdf: KDF_RECOMMENDED,
  saltHex: "0011",
  suite: 1,
  file: "AAAA",
  deviceId: "dev_9",
};
const KEYS: Envelope = { n: "aa", c: "bb" };
const PIN: SyncPin = { rootDevice: "a".repeat(32), rosterSeq: 3, rosterHash: "cd".repeat(32), generation: 2 };
const PERSISTED = { meta: META, collections: [], revisions: [], queue: [] };

/** A backend that records each write and can be made to fail them. */
class Backend extends MemoryBackend {
  readonly batches: (readonly StoreOp[])[] = [];
  failWrites = false;

  override async write(ops: readonly StoreOp[]): Promise<void> {
    if (this.failWrites) throw new StoreError("unavailable", "The browser storage failed.");
    this.batches.push(ops);
    await super.write(ops);
  }
}

/** What the fake sync core was asked, and how it should answer. */
interface Probe {
  readonly opened: (string | undefined)[][];
  readonly steps: number[];
  passFails: string | undefined;
  /** What a pass reports as its verified roster. */
  roster: unknown;
  problem?: string;
  /** The HTTP status of each request a pass makes, in order. `null` is no answer. */
  answers: (number | null)[];
  /** The actions the core was given. */
  readonly managed: unknown[];
}

function newProbe(): Probe {
  return { opened: [], steps: [], passFails: undefined, roster: null, answers: [], managed: [] };
}

function stepAnswer(state: string, recovery: object = {}): string {
  return JSON.stringify({
    status: { state: "idle" },
    roster: null,
    state,
    persisted: PERSISTED,
    ...recovery,
  });
}

function fakeCore(probe: Probe): VaultCoreHandle {
  return {
    trash: () => JSON.stringify({ retentionDays: 30, rows: [] }),
    manage: (action) => {
      probe.managed.push(JSON.parse(action));
      return JSON.stringify({ items: [], folder: null, kept: 0, delta: null });
    },
    list: () => "[]",
    get: () => "{}",
    reveal: () => "",
    totp: () => "{}",
    save: () => "{}",
    remove: () => "{}",
    collections: () => "[]",
    importRevision: () => "{}",
    exportRevision: () => new Uint8Array(),
    openSyncAddress: () => "https://sync.example.test",
    heapBytes: () => 0,
    free: () => undefined,
  };
}

function bindings(probe: Probe): WasmBindings {
  return {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 64 * 1024,
    generate_password: () => "generated",
    VaultCore: {
      create: () => {
        throw new Error("unused in this test");
      },
      openAt: () => fakeCore(probe),
    },
    VaultSync: {
      open: (_core, metaJson, keysJson, pinJson, state, address): VaultSyncHandle => {
        probe.opened.push([metaJson, keysJson, pinJson, state, address]);
        return {
          origin: () => ORIGIN,
          pass: (_core2, fetch, nowMs) => {
            probe.steps.push(nowMs);
            for (let i = 0; i < probe.answers.length; i++) fetch(true, "/v2/device/challenge", null, null);
            if (probe.passFails !== undefined) throw new Error(probe.passFails);
            return stepAnswer(`STATE-${probe.steps.length}`, { roster: probe.roster, ...(probe.problem === undefined ? {} : { problem_code: probe.problem }) });
          },
          free: () => undefined,
        };
      },
    },
    vault_open_with_prf: () => fakeCore(probe),
  };
}

interface Harness {
  call: <C extends CommandName>(command: C, params: CommandMap[C]["params"]) => Promise<WorkerReply>;
}

/** A worker on a fresh scope. Each call posts a message and resolves on the reply with the same sequence number. */
/** A vault sign-up stored, with its sync address. */
async function joined(backend: Backend, address = true): Promise<void> {
  const store = new CiphertextStore(backend);
  await store.beginJoined(META, KEYS, PIN);
  if (address) await store.setSyncOrigin(ADDRESS);
}

function harness(backend: Backend, probe: Probe): Harness {
  const listeners: ((event: MessageEvent<unknown>) => void)[] = [];
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  const scope: VaultWorkerScope = {
    postMessage: (message: unknown) => {
      const id = (message as { seq?: unknown }).seq;
      if (typeof id === "number") waiting.get(id)?.(message as WorkerReply);
    },
    addEventListener: (_type, listener) => {
      listeners.push(listener);
    },
  };
  startVaultWorker({
    scope,
    wasm: bindVaultWasm(async () => bindings(probe)),
    openBackend: async () => backend,
    nowSeconds: () => 1_800_000_000,
    nowMs: () => 1_800_000_000_000,
    makeSyncFetch: (): SyncFetch => {
      let next = 0;
      return () => {
        const status = probe.answers[next++] ?? null;
        return status === null ? null : { status, body: new Uint8Array() };
      };
    },
  });
  let seq = 0;
  return {
    call: <C extends CommandName>(command: C, params: CommandMap[C]["params"]): Promise<WorkerReply> => {
      const id = ++seq;
      const reply = new Promise<WorkerReply>((resolve) => waiting.set(id, resolve));
      for (const listener of listeners) listener({ data: { seq: id, command, params } } as unknown as MessageEvent<unknown>);
      return reply;
    },
  };
}

async function ok<C extends CommandName>(h: Harness, command: C, params: CommandMap[C]["params"]): Promise<CommandMap[C]["result"]> {
  const reply = await h.call(command, params);
  if (!reply.ok) throw new Error(`${command} was refused: ${reply.code}`);
  return reply.result as CommandMap[C]["result"];
}

async function refusedCode<C extends CommandName>(h: Harness, command: C, params: CommandMap[C]["params"]): Promise<string> {
  const reply = await h.call(command, params);
  if (reply.ok) throw new Error(`${command} should have been refused`);
  return reply.code;
}

/** A vault sign-up stored, then unlocked. */
async function prepared(backend: Backend, probe: Probe): Promise<Harness> {
  await joined(backend);
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  return h;
}

test("the records a join stores let a sync pass open", async () => {
  const backend = new Backend();
  await joined(backend);
  assert.equal(backend.batches.length, 2);
  const probe = newProbe();
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "sync.pass", {});
  assert.deepEqual(probe.opened, [[JSON.stringify(META), JSON.stringify(KEYS), JSON.stringify(PIN), undefined, ADDRESS]]);
});

test("a pass stores its state and the vault in one write, and opens the sync from the stored records", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  const before = backend.batches.length;
  assert.deepEqual(await ok(h, "sync.pass", {}), { status: { state: "idle" }, serverRefused: false, roster: null, problem: null });
  assert.equal(backend.batches.length, before + 1);
  const last = backend.batches[backend.batches.length - 1] ?? [];
  assert.ok(last.some((op) => op.op === "put" && op.store === "sync" && op.key === SYNC_KEYS.state));
  assert.ok(last.some((op) => op.op === "put" && op.store === "meta"));
  assert.equal(await backend.get("sync", SYNC_KEYS.state), "STATE-1");
  assert.equal(probe.opened.length, 1);
  assert.equal(probe.opened[0]?.[3], undefined);
  assert.equal(probe.opened[0]?.[4], ADDRESS);
});

test("a pass hands on the core's roster, and a failed pass hands on none", async () => {
  const probe = newProbe();
  const h = await prepared(new Backend(), probe);
  assert.equal((await ok(h, "sync.pass", {})).roster, null);
  probe.roster = "[{}]";
  assert.equal((await ok(h, "sync.pass", {})).roster, "[{}]");
  probe.problem = "storage_withdrawn";
  assert.equal((await ok(h, "sync.pass", {})).problem, "storage_withdrawn");
  probe.passFails = "sync: Sync could not do that now.";
  assert.equal(await refusedCode(h, "sync.pass", {}), "sync");
  probe.passFails = undefined;
  probe.roster = 7;
  assert.equal(await refusedCode(h, "sync.pass", {}), "internal");
});

test("no answer, a throttle or a server fault is not the server refusing this device", async () => {
  const probe = newProbe();
  const h = await prepared(new Backend(), probe);
  for (const answers of [[null], [429], [503], [200, null]]) {
    probe.answers = answers;
    assert.equal((await ok(h, "sync.pass", {})).serverRefused, false, String(answers));
  }
});

test("an answer of 401 or 403 is the server refusing, for that pass only", async () => {
  const probe = newProbe();
  const h = await prepared(new Backend(), probe);
  for (const answers of [[401], [403], [200, 401]]) {
    probe.answers = answers;
    assert.equal((await ok(h, "sync.pass", {})).serverRefused, true, String(answers));
  }
  probe.answers = [null];
  assert.equal((await ok(h, "sync.pass", {})).serverRefused, false);
});

test("a rollback stops further passes until the vault is locked and unlocked", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  probe.passFails = "rollback: The device list is older than one already seen.";
  assert.equal(await refusedCode(h, "sync.pass", {}), "rollback");
  probe.passFails = undefined;
  assert.equal(await refusedCode(h, "sync.pass", {}), "rollback");
  assert.equal(probe.steps.length, 1);
  await ok(h, "lock", {});
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "sync.pass", {});
  assert.equal(probe.steps.length, 2);
});

test("a pass after another tab saved an item sends nothing, keeps the item and closes the vault until it is unlocked", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  const other = new CiphertextStore(backend);
  await other.readVault();
  await other.apply({
    putCollections: [],
    putRevisions: [{ revisionId: "rev_1", itemId: "item_1", collectionId: "col_1", epoch: 1, tombstone: false, parents: [], bytes: Uint8Array.from([1]) }],
    deleteRevisionIds: [],
    enqueue: [{ opId: "op_1", revisionId: "rev_1", attempts: 0, createdAt: 1 }],
    dequeue: [],
  });
  assert.equal(await refusedCode(h, "sync.pass", {}), "stale");
  assert.equal(probe.steps.length, 0);
  assert.deepEqual([backend.count("pending"), backend.count("revisions")], [1, 1]);
  assert.equal(await refusedCode(h, "query_metadata", { query: "" }), "locked");
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "sync.pass", {});
  assert.equal(probe.steps.length, 1);
});

test("sync refuses when no sync address is stored", async () => {
  const backend = new Backend();
  await joined(backend, false);
  const probe = newProbe();
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  assert.equal(await refusedCode(h, "sync.pass", {}), "invalid");
  assert.equal(probe.steps.length, 0);
});

test("the core is asked after each sync, and told of the server, whether the trash may be cleared", async () => {
  const backend = new Backend();
  await joined(backend);
  const probe = newProbe();
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "sync.pass", {});
  await ok(h, "trash", {});
  assert.deepEqual(probe.managed, [{ do: "purge_due", server: true }, { do: "purge_due", server: true }]);
});

test("a vault without a server says so when its trash is opened", async () => {
  const backend = new Backend();
  await joined(backend, false);
  const probe = newProbe();
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "trash", {});
  assert.deepEqual(probe.managed, [{ do: "purge_due", server: false }]);
  await ok(h, "manage", { action: { do: "empty_trash" } });
  assert.deepEqual(probe.managed.at(-1), { do: "empty_trash" });
});
