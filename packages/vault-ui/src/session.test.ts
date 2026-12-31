import { test, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { createViewGuard } from "./guard.js";
import { EngineError, errorText } from "./engine.js";
import { createLatest } from "./latest.js";
import { SESSION_POLL_MS, createVaultSession } from "./session.js";
import { createTotp, visibleHotp } from "./totp.js";
import { createUnlock } from "./unlock.js";
import { createGenerator, type GeneratorSettings } from "./generator.js";
import { saveCapturedLogin } from "./capture.js";
import { agentsForItem } from "./agents.js";
import { itemsIn } from "./search.js";
import type { CapturedLogin, ItemSummary, VaultStatus } from "./vault.js";

const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };
const locked = () => new EngineError("locked", "locked: the vault is locked");
const refused = () => new EngineError("engine", "engine: broken");
const OPEN: VaultStatus = { exists: true, unlocked: true };
const SHUT: VaultStatus = { ...OPEN, unlocked: false };
const item = (over: Partial<ItemSummary> = {}): ItemSummary => ({
  id: "i1", collection: "c1", kind: "login", title: "t", username: null, origins: [], fields: {}, secret_fields: [],
  hidden_fields: [], codes: { totp: false, hotp: false, recovery: false }, meta: {}, revision: 1, updated_at: 0, ...over,
});
const capture: CapturedLogin = { id: "cap", origin: "https://a.test", username: "u", password: "test-value", title: "", at: 0 };

test("refusal words drop the code, and the guard sends only a lock to the session", async () => {
  assert.equal(errorText(refused()), "Broken");
  let locks = 0;
  const shown: string[] = [];
  const guard = createViewGuard(() => { locks += 1; });
  assert.equal(await guard(async () => 1, (m) => shown.push(m)), 1);
  assert.equal(await guard(async () => { throw locked(); }, (m) => shown.push(m)), undefined);
  assert.deepEqual([locks, shown], [1, []]);
  assert.equal(await guard(async () => { throw refused(); }, (m) => shown.push(m)), undefined);
  assert.deepEqual([locks, shown], [1, ["Broken"]]);
});

test("only the latest run's answer is accepted", async () => {
  const latest = createLatest();
  const got: string[] = [];
  let release: (v: string) => void = () => undefined;
  latest.run(() => new Promise<string>((r) => { release = r; }), (v) => got.push(v));
  latest.run(async () => "new", (v) => got.push(v));
  release("old");
  await flush();
  assert.deepEqual(got, ["new"]);
});

function engine(t: TestContext) {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const world = { status: OPEN, captures: [capture] as CapturedLogin[], waiting: [1, 2], drops: 0, listGate: Promise.resolve() };
  const session = createVaultSession({
    vault: {
      status: async () => world.status,
      collections: async () => [{ id: "c1", name: "n", items: 1 }],
      list: async () => { await world.listGate; return [item()]; },
      lock: async () => { world.status = SHUT; return SHUT; },
      takeCaptures: async () => world.captures.splice(0),
    },
    approvals: async () => world.waiting,
    syncStatus: async () => ({ configured: false, state: "off", code: "ok", message: "" }),
    onDrop: () => { world.drops += 1; },
    visible: () => true,
  });
  return { world, session };
}

test("an unlocked session holds data, and a lock noticed by the poll drops all of it", async (t) => {
  const { world, session } = engine(t);
  const stop = session.start();
  await flush();
  assert.equal(session.getState().items.length, 1);
  assert.equal(session.getState().captures.length, 1);
  assert.equal(session.getState().pending, 2);
  world.status = SHUT;
  t.mock.timers.tick(SESSION_POLL_MS.status);
  await flush();
  const state = session.getState();
  assert.deepEqual([state.items, state.collections, state.captures, state.pending, state.syncStatus], [[], [], [], 0, undefined]);
  assert.equal(state.status?.unlocked, false);
  assert.ok(world.drops >= 1);
  stop();
});

test("an unchanged poll does not notify listeners", async (t) => {
  const { world, session } = engine(t);
  const stop = session.start();
  await flush();
  let notified = 0;
  session.subscribe(() => { notified += 1; });
  t.mock.timers.tick(SESSION_POLL_MS.status);
  await flush();
  assert.equal(notified, 0);
  world.waiting = [1, 2, 3];
  t.mock.timers.tick(SESSION_POLL_MS.approvals);
  await flush();
  assert.deepEqual([notified, session.getState().pending], [1, 3]);
  stop();
});

test("a list that answers after a lock is not kept", async (t) => {
  const { world, session } = engine(t);
  let release: () => void = () => undefined;
  world.listGate = new Promise<void>((r) => { release = r; });
  const stop = session.start();
  await flush();
  await session.lock();
  release();
  await flush();
  assert.deepEqual(session.getState().items, []);
  assert.equal(session.getState().status?.unlocked, false);
  stop();
});

test("a failed totp refresh clears the code, and a first failure hides the row", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  let fail = false;
  const read = async () => {
    if (fail) throw refused();
    return { code: "000000", valid_for_seconds: 1, period: 30 };
  };
  const source = createTotp(read, createViewGuard(() => undefined));
  const stop = source.start();
  await flush();
  assert.equal(source.getState().code?.code, "000000");
  fail = true;
  t.mock.timers.tick(1_000);
  await flush();
  assert.deepEqual([source.getState().code, source.getState().loaded, source.getState().failed], [undefined, "ok", true]);
  stop();
  const second = createTotp(read, createViewGuard(() => undefined));
  second.start();
  await flush();
  assert.equal(second.getState().loaded, "none");
});

test("a made hotp code shows only up to the revision that saved it", () => {
  const made = { code: "000000", counter: 1, revision: 4 };
  assert.equal(visibleHotp(made, 4), made);
  assert.equal(visibleHotp(made, 5), undefined);
});

test("unlock drops the typed password whatever the answer, and says why", async () => {
  let answer: () => Promise<VaultStatus> = async () => { throw new EngineError("unlock_failed", "unlock_failed: no"); };
  let unlocked = 0;
  const unlock = createUnlock({
    vault: { create: async () => ({ account: "a" }), unlock: () => answer(), unlockDevice: async () => { throw new EngineError("device_busy", "device_busy: x"); } },
    status: SHUT,
    onUnlocked: () => { unlocked += 1; },
  });
  const submit = async () => {
    unlock.setPassword("test-password");
    await unlock.submit(false);
  };
  await submit();
  assert.deepEqual([unlock.getState().password, unlock.getState().error, unlocked], ["", { reason: "wrong" }, 0]);
  answer = async () => { throw refused(); };
  await submit();
  assert.deepEqual([unlock.getState().password, unlock.getState().error], ["", { reason: "other", message: "Broken" }]);
  await unlock.unlockWithDevice();
  assert.deepEqual(unlock.getState().error, { reason: "device", refusal: "busy" });
  answer = async () => OPEN;
  await submit();
  assert.deepEqual([unlock.getState().password, unlocked], ["", 1]);
});

test("create makes no call on a mismatch and opens the vault it made", async () => {
  let creates = 0;
  let unlocked = 0;
  const unlock = createUnlock({
    vault: { create: async () => { creates += 1; return { account: "a" }; }, unlock: async () => OPEN, unlockDevice: async () => OPEN },
    status: { exists: false, unlocked: false },
    onUnlocked: () => { unlocked += 1; },
  });
  unlock.setPassword("one");
  unlock.setConfirm("two");
  await unlock.submit(true);
  assert.deepEqual([creates, unlock.getState().error], [0, { reason: "mismatch" }]);
  unlock.setConfirm("one");
  await unlock.submit(true);
  assert.deepEqual([creates, unlocked, unlock.getState().password, unlock.getState().confirm], [1, 1, "", ""]);
});

test("the generator asks nothing with no character class and copies a user name plainly", async () => {
  const calls: string[] = [];
  const initial: GeneratorSettings = {
    mode: "password", length: 24, lower: true, upper: false, digits: false, symbols: false,
    words: 6, separator: "-", capitalize: false, addDigit: false, style: "words",
  };
  const generator = createGenerator(
    {
      vault: { generate: async () => { calls.push("password"); return "test-value"; } },
      generators: { passphrase: async () => ({ value: "test-phrase", entropy_bits: 1 }), username: async () => "test-user" },
      kept: { list: async () => [], keep: async () => "k", reveal: async () => "v", forget: async () => ({ forgotten: true }), clear: async () => ({ cleared: true }) },
      guard: createViewGuard(() => undefined),
      copyText: async () => { calls.push("text"); },
      copySecret: async () => { calls.push("secret"); },
      initial,
    },
    { hideValue: () => undefined, showKept: () => undefined, hideKept: () => undefined },
  );
  await generator.generate();
  generator.copy();
  await flush();
  assert.deepEqual(calls, ["password", "secret"]);
  generator.change({ lower: false });
  await flush();
  assert.deepEqual([generator.getState().noClass, generator.getState().generated, calls.length], [true, undefined, 2]);
  generator.change({ mode: "username" });
  await flush();
  generator.copy();
  await flush();
  assert.deepEqual(calls.slice(2), ["text"]);
});

test("a confirmed capture updates its match, else creates, and sends nothing without a collection", async () => {
  const sent: string[] = [];
  const writer = (collection: string | undefined) => ({
    update: async () => { sent.push("update"); return item(); },
    save: async () => { sent.push("save"); return item(); },
    newItemCollection: async () => collection,
  });
  assert.deepEqual(await saveCapturedLogin({ ...capture, item_id: "i1" }, [item()], [], writer(undefined)), { op: "update" });
  assert.deepEqual(await saveCapturedLogin(capture, [], [], writer("c1")), { op: "create" });
  assert.deepEqual(await saveCapturedLogin(capture, [], [], writer(undefined)), { error: "no_collection" });
  assert.deepEqual(sent, ["update", "save"]);
});

test("agents for an item are the active ones that hold it; a destination filters by its scope", () => {
  const agents = [
    { status: "active", item_ids: ["i1"] },
    { status: "revoked", item_ids: ["i1"] },
    { status: "active", item_ids: ["i2"] },
  ];
  assert.deepEqual(agentsForItem(agents, "i1"), [agents[0]]);
  const items = [item(), item({ id: "i2", collection: "c2", kind: "note" })];
  assert.deepEqual(itemsIn(items, "vault:c2").map((i) => i.id), ["i2"]);
  assert.deepEqual(itemsIn(items, "kind:login").map((i) => i.id), ["i1"]);
  assert.equal(itemsIn(items, "all").length, 2);
});

test("a sync status that cannot be read is marked and keeps the last sync time", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  let fail = false;
  const session = createVaultSession({
    vault: {
      status: async () => OPEN,
      collections: async () => [],
      list: async () => [],
      lock: async () => SHUT,
      takeCaptures: async () => [],
    },
    approvals: async () => [],
    syncStatus: async () => {
      if (fail) throw new Error("no answer");
      return { configured: true, state: "idle", code: "ok", message: "", last_sync_at: 100 };
    },
    onDrop: () => undefined,
    visible: () => true,
  });
  const stop = session.start();
  await flush();
  assert.deepEqual([session.getState().syncCheck, session.getState().lastSyncedAt], ["checked", 100]);
  fail = true;
  t.mock.timers.tick(SESSION_POLL_MS.sync);
  await flush();
  assert.deepEqual([session.getState().syncCheck, session.getState().lastSyncedAt], ["failed", 100]);
  stop();
});
