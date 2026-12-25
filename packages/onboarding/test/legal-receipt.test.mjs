import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { LEGAL_RECEIPT_COMMANDS, createNativeLegalReceiptPort, legalReceiptPortThen, reopenLegalAcceptance, resetLegalAcceptance } from "../dist/legal-receipt.js";
import { onboardingStateKey } from "../dist/Onboarding.js";

const KEY = onboardingStateKey();
const NATIVE_TIME = "2026-10-20T08:30:00.000Z";
const rec = (version, documentsHash = "h", acceptedAt = "2026-01-01T00:00:00.000Z") => ({ version, documentsHash, acceptedAt, eligibilityBasis: "individual" });
const request = { version: "v1", documentsHash: "sha256:x", documents: [{ id: "eula", sha256: "b".repeat(64) }], eligibilityBasis: "individual", surface: "first_run" };

// A settings double that records every patch, so a test can see the order of writes.
function memorySettings(initial = {}) {
  const values = { ...initial };
  const patches = [];
  const backend = {
    load: async () => ({ values: { ...values }, revision: 1 }),
    patch: async (next, revision) => {
      patches.push({ next, revision });
      Object.assign(values, next);
      return { values: { ...values }, revision: 2 };
    },
  };
  return { backend, values, patches };
}

const accepted = () => ({
  [KEY]: { version: 1, currentStep: 2, completed: ["legal", "a"], skipped: false, legalAccepted: true, legalAcceptance: rec("v1", "h") },
});

test("the create call sends only the declared fields, and the native time is the one stored", async () => {
  const calls = [];
  const invoke = async (command, args) => {
    calls.push([command, args]);
    return command === LEGAL_RECEIPT_COMMANDS.create ? rec("v1", "sha256:x", NATIVE_TIME) : null;
  };
  const port = createNativeLegalReceiptPort({ invoke });

  assert.equal(await port.read(), null);
  assert.deepEqual(calls.at(-1), ["rightkit_legal_receipt_read", undefined]);

  const created = await port.create({ ...request, acceptedAt: "2000-01-01T00:00:00.000Z" });
  assert.equal(created.acceptedAt, NATIVE_TIME);
  assert.deepEqual(calls.at(-1), ["rightkit_legal_receipt_create", { request }]);

  await port.reset();
  assert.deepEqual(calls.at(-1), ["rightkit_legal_receipt_reset", undefined]);
  assert.equal(port.write, undefined);
});

test("an unreadable stored value reads as no receipt, a malformed created record is refused, and host errors become Errors", async () => {
  const stored = [{ version: "1" }, rec("v1")];
  const port = createNativeLegalReceiptPort({
    invoke: async (command) => (command === LEGAL_RECEIPT_COMMANDS.read ? stored.shift() : { acceptedAt: "now" }),
  });
  assert.equal(await port.read(), null);
  assert.deepEqual(await port.read(), rec("v1"));
  await assert.rejects(port.create(request), /invalid record/);

  const refusing = createNativeLegalReceiptPort({
    invoke: async () => { throw { code: "permission_denied", message: "forbidden: content webview" }; },
  });
  await assert.rejects(refusing.create(request), { message: "forbidden: content webview" });

  const opaque = createNativeLegalReceiptPort({ invoke: async () => { throw "boom"; } });
  await assert.rejects(opaque.read(), { message: "boom" });
});

test("the registered command names replace the defaults one by one", async () => {
  const calls = [];
  const port = createNativeLegalReceiptPort({
    invoke: async (command, args) => { calls.push([command, args]); return null; },
    commands: { read: "app_legal_read" },
  });
  await port.read();
  assert.deepEqual(calls, [["app_legal_read", undefined]]);
});

test("reopen keeps progress and the old record, and flags the agreement for a fresh acceptance", async () => {
  const s = memorySettings(accepted());
  await reopenLegalAcceptance({ settings: s.backend });
  assert.equal(s.patches.length, 1);
  assert.equal(s.patches[0].revision, 1);
  const saved = s.values[KEY];
  assert.equal(saved.legalReopened, true);
  assert.deepEqual(saved.completed, ["legal", "a"]);
  assert.equal(saved.currentStep, 2);
  assert.deepEqual(saved.legalAcceptance, rec("v1", "h"));
});

test("reset clears the receipt first, then the settings copy, and keeps the other steps' progress", async () => {
  const s = memorySettings(accepted());
  const order = [];
  const receipt = { read: async () => rec("v1", "h"), reset: async () => { order.push("receipt"); } };
  const settings = {
    load: s.backend.load,
    patch: async (next, revision) => { order.push("settings"); return s.backend.patch(next, revision); },
  };
  await resetLegalAcceptance({ settings, legalReceipt: receipt });
  assert.deepEqual(order, ["receipt", "settings"]);
  const saved = s.values[KEY];
  assert.equal(saved.legalAccepted, false);
  assert.equal(saved.legalAcceptance, undefined);
  assert.deepEqual(saved.completed, ["a"]);
  assert.equal(saved.currentStep, 2);
});

test("reset fails before the settings are touched when the receipt cannot be reset or its reset throws", async () => {
  const s = memorySettings(accepted());
  await assert.rejects(
    resetLegalAcceptance({ settings: s.backend, legalReceipt: { read: async () => rec("v1") } }),
    /cannot be reset/,
  );
  assert.equal(s.patches.length, 0);

  const failing = { read: async () => rec("v1"), reset: async () => { throw new Error("locked"); } };
  await assert.rejects(resetLegalAcceptance({ settings: s.backend, legalReceipt: failing }), { message: "locked" });
  assert.equal(s.patches.length, 0);
});

test("reset without a receipt port only clears the settings copy", async () => {
  const s = memorySettings(accepted());
  await resetLegalAcceptance({ settings: s.backend });
  assert.equal(s.values[KEY].legalAccepted, false);
  assert.equal(s.values[KEY].legalAcceptance, undefined);
});

// The package stays free of Tauri, so it has its own copy of these names.
test("the receipt commands are the ones the desktop shell names and serves", () => {
  const read = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
  const shell = read("packages/tauri-shell/src/index.ts").match(/LEGAL_RECEIPT_COMMANDS = Object\.freeze\(\{([^}]*)\}/);
  const named = Object.fromEntries([...shell[1].matchAll(/(\w+): '([^']+)'/g)].map(([, key, name]) => [key, name]));
  assert.deepEqual({ ...LEGAL_RECEIPT_COMMANDS }, named);
  const host = read("crates/rightkit-tauri-shell/src/host/legal.rs");
  for (const name of Object.values(named)) assert.match(host, new RegExp(`pub async fn ${name}\\(`));
});

test("a port with a follow-up creates the receipt, then awaits the follow-up, then resolves", async () => {
  const order = [];
  const record = rec("v1");
  const port = {
    read: () => null,
    async create() {
      order.push("create");
      return record;
    },
  };
  const wrapped = legalReceiptPortThen(port, async () => {
    await new Promise((resolve) => setImmediate(resolve));
    order.push("after");
    throw new Error("ignored");
  });
  assert.equal(await wrapped.create(request), record);
  order.push("resolved");
  assert.deepEqual(order, ["create", "after", "resolved"]);
  assert.equal(wrapped.read, port.read);

  const refused = legalReceiptPortThen({ read: () => null, create: async () => { throw new Error("no receipt"); } }, async () => order.push("never"));
  await assert.rejects(refused.create(request), /no receipt/);
  assert.equal(order.includes("never"), false);

  const writeOnly = { read: () => null, write: () => {} };
  assert.equal(legalReceiptPortThen(writeOnly, async () => {}), writeOnly);
});
