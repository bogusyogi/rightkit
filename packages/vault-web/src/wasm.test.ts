// The boundary against fake bindings: no cryptography runs here. Proves the ABI check, the coded errors, the memory
// ceiling and the byte decoding of a delta, and that a refused shape is refused.
import { test } from "node:test";
import assert from "node:assert/strict";
import { bindVaultWasm, CoreError, WASM_ABI_VERSION, WASM_HEAP_CEILING_BYTES, type VaultCoreHandle, type WasmBindings } from "./wasm.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type PersistedVault } from "./types.js";

function fakeCore(overrides: Partial<VaultCoreHandle> = {}): VaultCoreHandle {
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
    ...overrides,
  };
}

function fakeBindings(core: VaultCoreHandle, abi = WASM_ABI_VERSION): WasmBindings {
  return {
    abi_version: () => abi,
    kdf_capacity_kib: () => 64 * 1024,
    generate_password: () => "generated",
    VaultCore: {
      create: () => ({ core, resultJson: "{}" }),
      open: () => core,
    },
    VaultSync: {
      open: () => {
        throw new Error("unused in this test");
      },
    },
    RecoveryNew: {
      start: () => {
        throw new Error("unused in this test");
      },
    },
    vault_open_with_prf: () => core,
  };
}

const persisted: PersistedVault = {
  meta: {
    format: VAULT_FORMAT,
    vaultId: "vault_1",
    kdf: KDF_RECOMMENDED,
    saltHex: "0011",
    rootKey: { n: "00", c: "00" },
    deviceId: "dev_1",
  },
  collections: [],
  revisions: [],
  queue: [],
};

async function expectCode(promise: Promise<unknown>, code: string): Promise<void> {
  await assert.rejects(promise, (e: unknown) => e instanceof CoreError && e.code === code);
}

test("a module whose ABI differs from this build is refused before any call", async () => {
  const wasm = bindVaultWasm(async () => fakeBindings(fakeCore(), WASM_ABI_VERSION + 1));
  await expectCode(wasm.generatePassword({}), "abi");
});

test("a core error arrives as its code, with the core's message after the colon", async () => {
  const bindings = fakeBindings(fakeCore());
  bindings.VaultCore.open = () => {
    throw new Error("unlock_failed: The password did not open this vault.");
  };
  const wasm = bindVaultWasm(async () => bindings);
  await assert.rejects(wasm.openVault(persisted, "pw", undefined), (e: unknown) =>
    e instanceof CoreError && e.code === "unlock_failed" && e.message === "The password did not open this vault.");
});

test("an unrecognised core error is internal and carries no core text", async () => {
  const bindings = fakeBindings(fakeCore());
  bindings.VaultCore.open = () => {
    throw new Error("panicked at secret/path");
  };
  const wasm = bindVaultWasm(async () => bindings);
  await assert.rejects(wasm.openVault(persisted, "pw", undefined), (e: unknown) =>
    e instanceof CoreError && e.code === "internal" && !e.message.includes("secret"));
});

test("a vault in an unknown format is refused before the core is asked", async () => {
  let asked = false;
  const bindings = fakeBindings(fakeCore());
  bindings.VaultCore.open = () => {
    asked = true;
    return fakeCore();
  };
  const wasm = bindVaultWasm(async () => bindings);
  await expectCode(wasm.openVault({ ...persisted, meta: { ...persisted.meta, format: "other/9" } }, "pw", undefined), "format");
  assert.equal(asked, false);
});

test("a key derivation cost this build cannot allocate is refused, never lowered", async () => {
  const wasm = bindVaultWasm(async () => fakeBindings(fakeCore()));
  await expectCode(wasm.createVault("pw", { ...KDF_RECOMMENDED, memoryKib: 512 * 1024 }, "dev_1", 1), "kdf_unsupported");
  await expectCode(wasm.createVault("pw", { ...KDF_RECOMMENDED, iterations: 1 }, "dev_1", 1), "kdf_out_of_range");
});

test("a heap past the ceiling after a call is a memory error", async () => {
  const core = fakeCore({ list: () => "[]", heapBytes: () => WASM_HEAP_CEILING_BYTES + 1 });
  const wasm = bindVaultWasm(async () => fakeBindings(core));
  const adapter = await wasm.openVault(persisted, "pw", undefined);
  assert.throws(() => adapter.list(), (e: unknown) => e instanceof CoreError && e.code === "memory");
});

test("an acknowledgement returns its delta, with the dequeued operation", async () => {
  const core = fakeCore({
    acknowledge: (revisionId) => JSON.stringify({
      putCollections: [],
      putRevisions: [],
      deleteRevisionIds: [revisionId],
      enqueue: [],
      dequeue: ["op_1"],
    }),
  });
  const wasm = bindVaultWasm(async () => fakeBindings(core));
  const adapter = await wasm.openVault(persisted, "pw", undefined);
  const delta = adapter.acknowledge("rev_1");
  assert.deepEqual(delta.dequeue, ["op_1"]);
  assert.deepEqual(delta.deleteRevisionIds, ["rev_1"]);
});

test("a save decodes the revision bytes of its delta, and nothing else", async () => {
  const core = fakeCore({
    save: () => JSON.stringify({
      item: { id: "item_1" },
      delta: {
        putCollections: [],
        putRevisions: [{ revisionId: "rev_1", bytes: "AAEC" }],
        deleteRevisionIds: [],
        enqueue: [{ opId: "op_1", revisionId: "rev_1", attempts: 0, createdAt: 1 }],
        dequeue: [],
      },
    }),
  });
  const wasm = bindVaultWasm(async () => fakeBindings(core));
  const adapter = await wasm.openVault(persisted, "pw", undefined);
  const saved = adapter.save({ collection: "Personal", kind: "login", title: "t", origins: [], fields: {}, secrets: {} }, 1);
  assert.deepEqual([...(saved.delta.putRevisions[0]?.bytes ?? [])], [0, 1, 2]);
  assert.equal(saved.delta.enqueue[0]?.opId, "op_1");
});

test("a core answer that is not JSON is internal", async () => {
  const core = fakeCore({ list: () => "{not json" });
  const wasm = bindVaultWasm(async () => fakeBindings(core));
  const adapter = await wasm.openVault(persisted, "pw", undefined);
  assert.throws(() => adapter.list(), (e: unknown) => e instanceof CoreError && e.code === "internal");
});

test("a save hands the names of the kept secrets to the core, which reads them itself", async () => {
  let sent = "";
  const core = fakeCore({
    reveal: () => assert.fail("a kept secret is not revealed"),
    save: (draftJson) => {
      sent = draftJson;
      return JSON.stringify({ item: { id: "item_1" }, delta: { putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] } });
    },
  });
  const wasm = bindVaultWasm(async () => fakeBindings(core));
  const adapter = await wasm.openVault(persisted, "pw", undefined);
  adapter.save({ id: "item_1", collection: "c", kind: "login", title: "t", origins: [], fields: {}, secrets: {}, keepSecrets: ["totp_seed"] }, 1);
  assert.deepEqual((JSON.parse(sent) as { keepSecrets: unknown }).keepSecrets, ["totp_seed"]);
});
