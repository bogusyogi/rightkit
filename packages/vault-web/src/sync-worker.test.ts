// The worker's sync and recovery commands on fake wasm classes. Covers the order of a recovery's writes, the new code
// until it is saved, a restart before finish, missing keys, a pass's single write, and a rollback that stops further passes.
import { test } from "node:test";
import assert from "node:assert/strict";
import { type CommandMap, type CommandName, type WorkerReply } from "./protocol.js";
import { MemoryBackend } from "./memory-backend.js";
import { type SyncFetch } from "./sync-fetch.js";
import { CiphertextStore, type StoreOp, StoreError, SYNC_KEYS } from "./store.js";
import { bindVaultWasm, type RecoveryHandle, type VaultCoreHandle, type VaultSyncHandle, type WasmBindings, WASM_ABI_VERSION } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";
import { type Envelope, KDF_RECOMMENDED, type SyncPin, VAULT_FORMAT, type VaultMeta } from "./types.js";

const ORIGIN = "https://sync.example.test";
/** Made up for each run: the fake core takes any. */
const PASSWORD: string = crypto.randomUUID();
const NEW_CODE = "SYNTHETIC-NEW-CODE-0001";
const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "vault_1",
  kdf: KDF_RECOMMENDED,
  saltHex: "0011",
  rootKey: { n: "00", c: "00" },
  deviceId: "dev_9",
};
const KEYS: Envelope = { n: "aa", c: "bb" };
const PIN: SyncPin = { rootDevice: "a".repeat(32), rosterSeq: 3, rosterHash: "cd".repeat(32), generation: 2 };
const PERSISTED = { meta: META, collections: [], revisions: [], queue: [] };
const PREPARED = JSON.stringify({
  entryJson: "SYNTHETIC-ENTRY",
  statementJson: "SYNTHETIC-STATEMENT",
  newRecoveryCode: NEW_CODE,
  newVerifier: "SYNTHETIC-VERIFIER",
  meta: META,
  deviceKeys: KEYS,
  pin: PIN,
  record: "SYNTHETIC-RECORD",
});
const RECOVERY = {
  account: "vault_1",
  code: "SYNTHETIC-CODE",
  bundle: "{}",
  anchor: "a".repeat(32),
  kitGeneration: 1,
  password: PASSWORD,
  kit: "SYNTHETIC-KIT",
};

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
  readonly recoveries: string[];
  passFails: string | undefined;
  /** What a pass reports as its verified roster. */
  roster: unknown;
  /** The HTTP status of each request a pass makes, in order. `null` is no answer. */
  answers: (number | null)[];
  finished: boolean;
  missing: number;
}

function newProbe(): Probe {
  return { opened: [], steps: [], recoveries: [], passFails: undefined, roster: null, answers: [], finished: false, missing: 0 };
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

function fakeCore(): VaultCoreHandle {
  return {
    list: () => "[]",
    get: () => "{}",
    reveal: () => "",
    totp: () => "{}",
    save: () => "{}",
    remove: () => "{}",
    acknowledge: () => "{}",
    collections: () => "[]",
    importRevision: () => "{}",
    exportRevision: () => new Uint8Array(),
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
      open: () => fakeCore(),
    },
    VaultSync: {
      open: (_core, metaJson, keysJson, pinJson, state, origin): VaultSyncHandle => {
        probe.opened.push([metaJson, keysJson, pinJson, state, origin]);
        return {
          pass: (_core2, fetch, nowMs) => {
            probe.steps.push(nowMs);
            for (let i = 0; i < probe.answers.length; i++) fetch(true, "/v2/device/challenge", null, null);
            if (probe.passFails !== undefined) throw new Error(probe.passFails);
            return stepAnswer(`STATE-${probe.steps.length}`, { roster: probe.roster });
          },
          finishRecovery: (_core2, _record, acceptMissing, _fetch, nowMs) => {
            probe.steps.push(nowMs);
            const finished = probe.finished && (probe.missing === 0 || acceptMissing);
            const code = finished ? { newRecoveryCode: NEW_CODE } : {};
            return stepAnswer("STATE-FINISH", { finished, missingKeys: probe.missing, ...code });
          },
          free: () => undefined,
        };
      },
    },
    RecoveryNew: {
      start: (code): RecoveryHandle => {
        probe.recoveries.push(code);
        return { acceptBundle: () => "{}", prepare: () => PREPARED, free: () => undefined };
      },
    },
    vault_open_with_prf: () => fakeCore(),
  };
}

interface Harness {
  call: <C extends CommandName>(command: C, params: CommandMap[C]["params"]) => Promise<WorkerReply>;
}

/** A worker on a fresh scope. Each call posts a message and resolves on the reply with the same sequence number. */
function harness(backend: Backend, probe: Probe, configured = true): Harness {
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
    syncOrigin: configured ? ORIGIN : undefined,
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

/** A recovery prepared on a browser with no vault, then unlocked, as the person does before finishing. */
async function prepared(backend: Backend, probe: Probe): Promise<Harness> {
  const h = harness(backend, probe);
  await ok(h, "recovery.prepare", RECOVERY);
  await ok(h, "unlock", { password: PASSWORD });
  return h;
}

test("a recovery stores its records before it returns the entry, and the entry carries no new code", async () => {
  const backend = new Backend();
  const h = harness(backend, newProbe());
  const result = await ok(h, "recovery.prepare", RECOVERY);
  assert.deepEqual(result, { entryJson: "SYNTHETIC-ENTRY", statementJson: "SYNTHETIC-STATEMENT", newVerifier: "SYNTHETIC-VERIFIER" });
  assert.equal(await backend.get("sync", SYNC_KEYS.recovery), "SYNTHETIC-RECORD");
  assert.deepEqual(await backend.get("sync", SYNC_KEYS.deviceKeys), KEYS);
  assert.deepEqual(await backend.get("sync", SYNC_KEYS.pin), PIN);
  assert.deepEqual(await backend.get("meta", "vault"), META);
  assert.equal(backend.batches.length, 1);
  const stored = JSON.stringify(await backend.getAll("sync")) + JSON.stringify(await backend.getAll("meta"));
  assert.equal(stored.includes(NEW_CODE), false);
});

test("the records a join stores let a sync pass open", async () => {
  const backend = new Backend();
  await new CiphertextStore(backend).beginJoined(META, KEYS, PIN);
  assert.equal(backend.batches.length, 1);
  const probe = newProbe();
  const h = harness(backend, probe);
  await ok(h, "unlock", { password: PASSWORD });
  await ok(h, "sync.pass", {});
  assert.deepEqual(probe.opened, [[JSON.stringify(META), JSON.stringify(KEYS), JSON.stringify(PIN), undefined, ORIGIN]]);
});

test("a storage failure refuses the recovery: no header is written and no entry comes back", async () => {
  const backend = new Backend();
  backend.failWrites = true;
  const h = harness(backend, newProbe());
  assert.equal(await refusedCode(h, "recovery.prepare", RECOVERY), "unavailable");
  assert.equal(await backend.get("meta", "vault"), undefined);
});

test("the new code is returned by every finished answer until the person has saved it", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  probe.finished = true;
  const done = { finished: true, missingKeys: 0, newCode: NEW_CODE };
  assert.deepEqual(await ok(h, "recovery.finish", {}), done);
  assert.deepEqual(await ok(h, "recovery.finish", {}), done);
  assert.deepEqual(await ok(h, "recovery.saved", {}), { ended: true });
  assert.equal(await backend.get("sync", SYNC_KEYS.recovery), undefined);
  assert.equal(await refusedCode(h, "recovery.finish", {}), "invalid");
  assert.equal(JSON.stringify(await backend.getAll("sync")).includes(NEW_CODE), false);
});

test("an unfinished recovery keeps its record and gives no code", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  assert.deepEqual(await ok(h, "recovery.finish", {}), { finished: false, missingKeys: 0, newCode: null });
  assert.equal(await backend.get("sync", SYNC_KEYS.recovery) !== undefined, true);
  probe.finished = true;
  assert.deepEqual(await ok(h, "recovery.finish", {}), { finished: true, missingKeys: 0, newCode: NEW_CODE });
});

test("missing keys stop a recovery until the person goes on without them", async () => {
  const probe = newProbe();
  const h = await prepared(new Backend(), probe);
  probe.finished = true;
  probe.missing = 2;
  assert.deepEqual(await ok(h, "recovery.finish", {}), { finished: false, missingKeys: 2, newCode: null });
  const accepted = await ok(h, "recovery.finish", { acceptMissing: true });
  assert.deepEqual(accepted, { finished: true, missingKeys: 2, newCode: NEW_CODE });
});

test("a restart before finish keeps the record, and finish still returns the code", async () => {
  const backend = new Backend();
  const probe = newProbe();
  await prepared(backend, probe);
  // A new worker has none of the first one's memory: the code comes from the record.
  const restarted = harness(backend, probe);
  await ok(restarted, "unlock", { password: PASSWORD });
  probe.finished = true;
  assert.deepEqual(await ok(restarted, "recovery.finish", {}), { finished: true, missingKeys: 0, newCode: NEW_CODE });
  assert.equal(await backend.get("sync", SYNC_KEYS.recovery), "SYNTHETIC-RECORD");
});

test("a pass stores its state and the vault in one write, and opens the sync from the stored records", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = await prepared(backend, probe);
  const before = backend.batches.length;
  assert.deepEqual(await ok(h, "sync.pass", {}), { status: { state: "idle" }, serverRefused: false, roster: null });
  assert.equal(backend.batches.length, before + 1);
  const last = backend.batches[backend.batches.length - 1] ?? [];
  assert.ok(last.some((op) => op.op === "put" && op.store === "sync" && op.key === SYNC_KEYS.state));
  assert.ok(last.some((op) => op.op === "put" && op.store === "meta"));
  assert.equal(await backend.get("sync", SYNC_KEYS.state), "STATE-1");
  assert.equal(probe.opened.length, 1);
  assert.equal(probe.opened[0]?.[3], undefined);
  assert.equal(probe.opened[0]?.[4], ORIGIN);
});

test("a pass hands on the core's roster, and a failed pass hands on none", async () => {
  const probe = newProbe();
  const h = await prepared(new Backend(), probe);
  assert.equal((await ok(h, "sync.pass", {})).roster, null);
  probe.roster = "[{}]";
  assert.equal((await ok(h, "sync.pass", {})).roster, "[{}]");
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

test("sync refuses when this build has no sync origin", async () => {
  const backend = new Backend();
  const probe = newProbe();
  const h = harness(backend, probe, false);
  await ok(h, "recovery.prepare", RECOVERY);
  await ok(h, "unlock", { password: PASSWORD });
  assert.equal(await refusedCode(h, "sync.pass", {}), "invalid");
  assert.equal(probe.steps.length, 0);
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
