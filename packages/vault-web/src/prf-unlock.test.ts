// End-to-end WebAuthn PRF remembered-browser unlock tests: wasm boundary, vault worker `unlock_prf`,
// session `unlockPrf`, page `createPrfUnlock` controller (including honest fallback on unsupported/stale),
// and cross-tab `RevokedGate.recheck()`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { describeVaultError, VaultCallError, type VaultClient } from "./client.js";
import type { EnrollClient } from "./enroll/client.js";
import { EnrollError } from "./enroll/errors.js";
import { createPrfUnlock } from "./enroll/prf-unlock.js";
import { createRevokedGate } from "./enroll/revoked-gate.js";
import { prfContextOf, type PrfRecord } from "./enroll/types.js";
import { MemoryBackend } from "./memory-backend.js";
import type { CommandMap, CommandName, WorkerReply } from "./protocol.js";
import { createVaultSession } from "./session.js";
import { CiphertextStore } from "./store.js";
import { KDF_RECOMMENDED, VAULT_FORMAT, type PersistedVault, type VaultMeta } from "./types.js";
import { bindVaultWasm, CoreError, WASM_ABI_VERSION, type VaultCoreHandle, type WasmBindings } from "./wasm.js";
import { startVaultWorker, type VaultWorkerScope } from "./worker.js";

const settle = (): Promise<void> => new Promise((r) => setImmediate(r));

const META: VaultMeta = {
  format: VAULT_FORMAT,
  vaultId: "vault_prf_1",
  kdf: KDF_RECOMMENDED,
  saltHex: "00112233445566778899aabbccddeeff",
  rootKey: { n: "00".repeat(24), c: "11".repeat(48) },
  deviceId: "dev_prf_1",
};

const PERSISTED: PersistedVault = { meta: META, collections: [], revisions: [], queue: [] };

const PRF_RECORD: PrfRecord = {
  version: 1,
  account: META.vaultId,
  deviceId: META.deviceId,
  credentialId: "cred_prf_1",
  prfSalt: "aa".repeat(32),
  kdfSalt: "bb".repeat(32),
  envelope: { n: "cc".repeat(24), c: "dd".repeat(48) },
  createdAt: 1_800_000_000,
};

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

function makeBindings(onOpenPrf: WasmBindings["vault_open_with_prf"]): WasmBindings {
  const core = fakeCore();
  return {
    abi_version: () => WASM_ABI_VERSION,
    kdf_capacity_kib: () => 64 * 1024,
    generate_password: () => "generated",
    VaultCore: { create: () => ({ core, resultJson: "{}" }), open: () => core },
    VaultSync: { open: () => { throw new Error("unused"); } },
    RecoveryNew: { start: () => { throw new Error("unused"); } },
    vault_open_with_prf: onOpenPrf,
  };
}

function workerHarness(opts: {
  backend: MemoryBackend;
  bindings: WasmBindings;
  readPrf?: () => Promise<PrfRecord | undefined>;
}) {
  const listeners: ((event: MessageEvent<unknown>) => void)[] = [];
  const waiting = new Map<number, (reply: WorkerReply) => void>();
  const scope: VaultWorkerScope = {
    postMessage: (message: unknown) => {
      const id = (message as { seq?: unknown }).seq;
      if (typeof id === "number") waiting.get(id)?.(message as WorkerReply);
    },
    addEventListener: (_type, listener) => { listeners.push(listener); },
  };
  startVaultWorker({
    scope,
    wasm: bindVaultWasm(async () => opts.bindings),
    openBackend: async () => opts.backend,
    ...(opts.readPrf ? { readPrf: opts.readPrf } : {}),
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

test("bindVaultWasm.openVaultWithPrf passes bound context, maps stale_prf, and zeroes output on every path", async () => {
  const seen: string[] = [];
  const wasm = bindVaultWasm(async () =>
    makeBindings((_persisted, output, contextJson, kdfSaltHex, envelopeJson) => {
      seen.push(contextJson, kdfSaltHex, envelopeJson);
      assert.equal(output.length, 32);
      assert.equal(output[0], 0x5a);
      return fakeCore();
    }),
  );
  const out = new Uint8Array(32).fill(0x5a);
  const ctx = prfContextOf(META.vaultId, META.deviceId, PRF_RECORD.credentialId, "vault");
  const adapter = await wasm.openVaultWithPrf(PERSISTED, out, ctx, PRF_RECORD.kdfSalt, PRF_RECORD.envelope);
  adapter.dispose();
  assert.equal(out.every((b) => b === 0), true);
  assert.deepEqual(seen, [ctx, PRF_RECORD.kdfSalt, JSON.stringify(PRF_RECORD.envelope)]);

  const short = new Uint8Array(16).fill(0x77);
  await assert.rejects(
    wasm.openVaultWithPrf(PERSISTED, short, ctx, PRF_RECORD.kdfSalt, PRF_RECORD.envelope),
    (e: unknown) => e instanceof CoreError && e.code === "invalid",
  );
  assert.equal(short.every((b) => b === 0), true);

  const staleWasm = bindVaultWasm(async () =>
    makeBindings(() => { throw new Error("stale_prf: The passkey record is out of date."); }),
  );
  const out2 = new Uint8Array(32).fill(0x99);
  await assert.rejects(
    staleWasm.openVaultWithPrf(PERSISTED, out2, ctx, PRF_RECORD.kdfSalt, PRF_RECORD.envelope),
    (e: unknown) => e instanceof CoreError && e.code === "stale_prf",
  );
  assert.equal(out2.every((b) => b === 0), true);
});

test("startVaultWorker unlock_prf opens the vault with stored PRF record, refuses stale/unconfigured, and zeroes output", async () => {
  const backend = new MemoryBackend();
  const store = new CiphertextStore(backend);
  await store.apply({ meta: META, putCollections: [], putRevisions: [], deleteRevisionIds: [], enqueue: [], dequeue: [] });

  // Unconfigured worker refuses with `unsupported` and zeroes output.
  const unconfigured = workerHarness({ backend, bindings: makeBindings(() => fakeCore()) });
  const unconfOut = new Uint8Array(32).fill(0x22);
  const unconfReply = await unconfigured.call("unlock_prf", { output: unconfOut });
  assert.equal(unconfReply.ok, false);
  if (!unconfReply.ok) assert.equal(unconfReply.code, "unsupported");
  assert.equal(unconfOut.every((b) => b === 0), true);

  // Mismatched account/device record refuses with `stale_prf`.
  const mismatched = workerHarness({
    backend,
    bindings: makeBindings(() => fakeCore()),
    readPrf: async () => ({ ...PRF_RECORD, account: "other_vault" }),
  });
  const misOut = new Uint8Array(32).fill(0x33);
  const misReply = await mismatched.call("unlock_prf", { output: misOut });
  assert.equal(misReply.ok, false);
  if (!misReply.ok) assert.equal(misReply.code, "stale_prf");
  assert.equal(misOut.every((b) => b === 0), true);

  // Happy path unlocks the vault and zeroes output.
  let gotContext = "";
  const wired = workerHarness({
    backend,
    bindings: makeBindings((_persisted, _out, ctx) => {
      gotContext = ctx;
      return fakeCore();
    }),
    readPrf: async () => PRF_RECORD,
  });
  const okOut = new Uint8Array(32).fill(0x44);
  const okReply = await wired.call("unlock_prf", { output: okOut });
  assert.equal(okReply.ok, true);
  if (okReply.ok) assert.deepEqual(okReply.result, { hasVault: true, unlocked: true, account: META.vaultId });
  assert.equal(okOut.every((b) => b === 0), true);
  assert.equal(gotContext, prfContextOf(META.vaultId, META.deviceId, PRF_RECORD.credentialId, "vault"));
});

test("createVaultSession unlockPrf unlocks or holds pending recovery and zeroes output", async () => {
  for (const pending of [false, true]) {
    const calls: string[] = [];
    const client = {
      call: async (cmd: string) => {
        calls.push(cmd);
        return { hasVault: true, unlocked: true, account: "acct_1" };
      },
      lock: () => { calls.push("lock"); },
    } as unknown as Pick<VaultClient, "call" | "lock">;
    const session = createVaultSession({
      client,
      channel: "test-prf-lock",
      idleReason: "idle",
      recovery: { pending: async () => ({ pending }), end: () => { calls.push("end"); } },
      supported: () => true,
      autoLock: () => ({ touch: () => undefined, lockEverywhere: () => undefined, dispose: () => undefined }),
    });
    const out = new Uint8Array(32).fill(0x66);
    await session.unlockPrf(out);
    assert.equal(out.every((b) => b === 0), true);
    assert.deepEqual(calls, ["unlock_prf"]);
    if (pending) {
      assert.deepEqual(session.getState().resume, { account: "acct_1" });
    } else {
      assert.equal(session.getState().phase, "unlocked");
      assert.equal(session.getState().account, "acct_1");
    }
  }
});

test("createPrfUnlock offers passkey unlock only when wired + present, handles stale/unsupported honestly, and zeroes output", async () => {
  let prfStatus = {
    revoked: false,
    hasVault: true,
    enrolled: true,
    pair: { step: "idle" as const },
    recover: { step: "idle" as const },
    prf: { present: true, credentialId: "cred_1", prfSalt: "aa".repeat(32) },
  };
  const client = { call: async () => prfStatus } as unknown as Pick<EnrollClient, "call">;

  // Unwired: never offers passkey unlock and never calls status.
  let statusCalls = 0;
  const unwired = createPrfUnlock({
    client: { call: async () => { statusCalls++; return prfStatus; } } as unknown as Pick<EnrollClient, "call">,
    session: { unlockPrf: async () => undefined },
    wired: false,
    describe: String,
    unsupportedMessage: "no prf",
    staleMessage: "stale",
    webauthn: () => true,
  });
  unwired.watch()();
  await settle();
  assert.equal(statusCalls, 0);
  assert.equal(unwired.getState().available, false);

  // Wired + present -> unlocks cleanly.
  let received: Uint8Array | undefined;
  const good = createPrfUnlock({
    client,
    session: { unlockPrf: async (out) => { received = out.slice(); out.fill(0); } },
    wired: true,
    describe: String,
    unsupportedMessage: "no prf",
    staleMessage: "stale",
    webauthn: () => true,
    assert: async () => new Uint8Array(32).fill(0x7a),
  });
  const stopGood = good.watch();
  await settle();
  assert.equal(good.getState().available, true);
  await good.unlock();
  assert.equal(received?.length, 32);
  assert.equal(received?.[0], 0x7a);
  assert.equal(good.getState().error, "");
  stopGood();

  // Unsupported authenticator -> honest unsupported message.
  const unsup = createPrfUnlock({
    client,
    session: { unlockPrf: async () => undefined },
    wired: true,
    describe: String,
    unsupportedMessage: "no prf",
    staleMessage: "stale",
    webauthn: () => true,
    assert: async () => { throw new EnrollError("unsupported"); },
  });
  const stopUnsup = unsup.watch();
  await settle();
  await unsup.unlock();
  assert.equal(unsup.getState().error, "no prf");
  stopUnsup();

  // Stale passkey record -> disables passkey button, shows stale message, and zeroes output.
  let capturedRef: Uint8Array | undefined;
  const stale = createPrfUnlock({
    client,
    session: { unlockPrf: async () => { throw new VaultCallError("stale_prf", "out of date"); } },
    wired: true,
    describe: String,
    unsupportedMessage: "no prf",
    staleMessage: "stale",
    webauthn: () => true,
    assert: async () => {
      capturedRef = new Uint8Array(32).fill(0x8b);
      return capturedRef;
    },
  });
  const stopStale = stale.watch();
  await settle();
  assert.equal(stale.getState().available, true);
  await stale.unlock();
  assert.equal(stale.getState().available, false);
  assert.equal(stale.getState().error, "stale");
  assert.equal(capturedRef?.every((b) => b === 0), true);
  stopStale();

  // describeVaultError maps stale_prf when stalePrf copy is provided.
  const describe = describeVaultError({
    generic: "g",
    wrong: "w",
    stalePrf: "passkey stale",
    kdfUnsupported: "k",
    memory: "m",
    storageBlocked: "s",
    locked: "l",
  });
  assert.equal(describe(new VaultCallError("stale_prf", "raw")), "passkey stale");

  // RevokedGate.recheck() flips an already-watching tab to revoked when another tab writes the marker.
  let isRevoked = false;
  const gate = createRevokedGate({
    client: { call: async () => ({ revoked: isRevoked }), stop: () => undefined } as unknown as Pick<EnrollClient, "call" | "stop">,
    revocation: { onRevoked: () => () => undefined },
    reload: () => undefined,
  });
  const stopGate = gate.watch();
  await settle();
  assert.equal(gate.getState().revoked, false);
  isRevoked = true;
  gate.recheck();
  await settle();
  assert.equal(gate.getState().revoked, true);
  stopGate();
});
