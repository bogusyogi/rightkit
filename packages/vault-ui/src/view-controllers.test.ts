import { test } from "node:test";
import assert from "node:assert/strict";
import { createBrowsers, isBrowserConnected } from "./browserConnect.js";
import { createCaptureConfirm } from "./captureConfirm.js";
import { createDoctor, createDoctorClient } from "./engineCheck.js";
import { EngineError, createEngineCall } from "./engine.js";
import { isSecretMode, MAX_SEPARATOR_CHARS, usableValue, type GeneratorSettings } from "./generator.js";
import { createViewGuard } from "./guard.js";
import { createHotp } from "./hotp.js";
import { createItemForm, type ItemFormSources } from "./itemFormController.js";
import { createItemAttachments, createItemVersions, loadItemAgents, type ItemAgents } from "./itemRecords.js";
import { createOwnerEvents, eventLabel } from "./ownerEvents.js";
import { keepRanked, quickAccessCommands } from "./quickAccess.js";
import { createCopyAction } from "./secretField.js";
import { activeCapture, createVaultSession, vaultPhase } from "./session.js";
import { formatTotpCode, totpExpiring } from "./totpFormat.js";
import { createTrash } from "./trashController.js";
import { unlockEligibility } from "./unlock.js";
import { createVaultList, vaultListView } from "./vaultList.js";
import type { CapturedLogin, ItemSummary, VaultStatus } from "./vault.js";

const refusals = { conflict: "conflict", alreadyExists: "exists", attachmentMissing: "missing" };
const formWords = {
  secretNameMissing: "name-missing",
  conflict: "conflict",
  edit: { name_missing: "no-name", duplicate_name: "duplicate", reserved_name: "reserved" },
};
const itemSummary = (over: Partial<ItemSummary> = {}): ItemSummary => ({
  id: "i1", collection: "c1", kind: "login", title: "t", username: null, origins: [], fields: {}, secret_fields: [],
  hidden_fields: [], codes: { totp: false, hotp: false, recovery: false }, meta: {}, revision: 1, updated_at: 0, ...over,
});
const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };
const locked = () => new EngineError("locked", "locked: the vault is locked");
const refused = () => new EngineError("engine", "engine: broken");
const never = () => assert.fail("the vault must not lock");
const guard = createViewGuard(never);
const OPEN: VaultStatus = { exists: true, unlocked: true };
const capture: CapturedLogin = { id: "cap", origin: "https://a.test", username: "u", password: "test-value", title: "", at: 0 };

test("the health check holds the engine's reply as text", async () => {
  const sent: string[] = [];
  const doctor = createDoctor(createDoctorClient(createEngineCall<"doctor">(async (cmd) => { sent.push(cmd); return { ok: true }; })));
  assert.equal(doctor.getState().reply, "");
  await doctor.run();
  assert.deepEqual([sent, doctor.getState().reply], [["doctor"], '{"ok":true}']);
});

test("the window's phase puts an error first, and asks about a capture only while unlocked", () => {
  assert.equal(vaultPhase({ status: undefined, error: "" }), "loading");
  assert.equal(vaultPhase({ status: OPEN, error: "Broken" }), "error");
  assert.equal(vaultPhase({ status: { ...OPEN, unlocked: false }, error: "" }), "locked");
  assert.equal(vaultPhase({ status: OPEN, error: "" }), "open");
  assert.equal(activeCapture({ status: OPEN, captures: [capture] }), capture);
  assert.equal(activeCapture({ status: { ...OPEN, unlocked: false }, captures: [capture] }), undefined);
});

test("every drop clears the secret the window copied, before the host's own drop", async () => {
  const order: string[] = [];
  const session = createVaultSession({
    vault: {
      status: async () => ({ ...OPEN, unlocked: false }),
      collections: async () => [],
      list: async () => [],
      lock: async () => ({ ...OPEN, unlocked: false }),
      takeCaptures: async () => [],
    },
    approvals: async () => [],
    syncStatus: async () => { throw refused(); },
    onDrop: () => order.push("drop"),
    clipboard: { clearIfOurs: async () => { order.push("clear"); return "cleared"; } },
    visible: () => false,
  });
  session.locked();
  assert.deepEqual(order, ["clear", "drop"]);
  await flush();
});

test("a copy says it stayed or why not, and a lock goes to the session", async () => {
  let locks = 0;
  const action = createCopyAction(createViewGuard(() => { locks += 1; }));
  await action.run(async () => {});
  assert.deepEqual(action.getState(), { copied: true, problem: "" });
  await action.run(async () => { throw refused(); });
  assert.deepEqual(action.getState(), { copied: false, problem: "Broken" });
  await action.run(async () => { throw locked(); });
  assert.deepEqual([action.getState(), locks], [{ copied: false, problem: "" }, 1]);
});

test("a HOTP code is made at the item's revision, then copied", async () => {
  const copied: string[] = [];
  let changes = 0;
  const hotp = createHotp({
    records: { hotp: async (_id, revision) => ({ code: "123456", counter: 1, revision: revision + 1 }) },
    guard,
    copySecret: async (value) => { copied.push(value); },
    onChanged: () => { changes += 1; },
    words: { copied: "copied", refusals },
  });
  hotp.next("i1", 1);
  await flush();
  assert.deepEqual([hotp.getState().made?.revision, changes], [2, 1]);
  hotp.copy("123456");
  await flush();
  assert.deepEqual([copied, hotp.getState().note], [["123456"], "copied"]);
});

test("a save onto an existing file waits for the person, then writes over it", async () => {
  const saved: boolean[] = [];
  const files = createItemAttachments({
    attachments: {
      list: async () => [],
      add: async () => assert.fail("nothing was picked"),
      remove: async () => itemSummary(),
      save: async (_id, _file, _path, replace) => {
        saved.push(replace);
        if (!replace) throw new EngineError("already_exists", "already_exists: there");
        return { saved: true };
      },
    },
    guard,
    id: "i1",
    pickFile: async () => undefined,
    pickSave: async () => "/tmp/file",
    onChanged: () => {},
    words: { added: "added", saved: "saved", removed: "removed", refusals },
  });
  files.add(1);
  files.save({ id: "f1" });
  await flush();
  assert.deepEqual([files.getState().note, files.getState().pending], [refusals.alreadyExists, { attachment: "f1", path: "/tmp/file" }]);
  files.replace();
  await flush();
  assert.deepEqual([saved, files.getState().note, files.getState().pending], [[false, true], "saved", undefined]);
});

test("a list that cannot be read is failed, a cancelled read changes nothing, and clearing asks first", async () => {
  let cleared = 0;
  const history = createItemVersions({
    versions: {
      list: async () => { throw refused(); },
      restore: async () => itemSummary(),
      clear: async () => { cleared += 1; return itemSummary(); },
    },
    guard,
    id: "i1",
    onChanged: () => {},
    words: { restored: "restored", cleared: "cleared", refusals },
  });
  history.load()();
  await flush();
  assert.equal(history.getState().list, undefined);
  history.load();
  await flush();
  assert.equal(history.getState().list, "failed");
  history.askClear();
  assert.deepEqual([history.getState().confirmClear, cleared], [true, 0]);
  history.clear();
  await flush();
  assert.deepEqual([history.getState().confirmClear, cleared, history.getState().note], [false, 1, "cleared"]);
});

test("agent use claims nothing until the engine answers", async () => {
  const seen: ItemAgents[] = [];
  loadItemAgents(async () => { throw refused(); }, "i1", (a) => seen.push(a));
  await flush();
  assert.deepEqual(seen, [{ state: "loading" }, { state: "failed" }]);
});

test("the trash reads again after a restore, and reports what a purge removed", async () => {
  let reads = 0;
  let changes = 0;
  const bin = createTrash({
    trash: { list: async () => { reads += 1; return []; }, restore: async () => itemSummary(), purgeExpired: async () => ({ purged: 0 }) },
    guard,
    onChanged: () => { changes += 1; },
  });
  await bin.restore("i1");
  await flush();
  assert.deepEqual([bin.getState().notice, reads, changes, bin.getState().busy], [{ kind: "restored" }, 1, 1, false]);
  bin.askPurge();
  await bin.purge();
  await flush();
  assert.deepEqual([bin.getState().purgeAsk, bin.getState().notice, reads, changes], [false, { kind: "purged", count: 0 }, 2, 1]);
});

test("a refused event read keeps the rows, and an unknown kind has a fallback", async () => {
  let fail = false;
  const log = createOwnerEvents({ list: async () => { if (fail) throw refused(); return [{ kind: "locked", at: 1, ok: true }]; } }, guard);
  await log.load();
  fail = true;
  await log.load();
  assert.deepEqual([log.getState().rows?.length, log.getState().failed, log.getState().problem], [1, true, "Broken"]);
  assert.equal(eventLabel("new_kind", { locked: "Locked" }, "Other"), "Other");
});

test("browsers are connected when one holds the entry, and a refusal is shown", async () => {
  const browsers = createBrowsers({
    status: async () => [{ browser: "a", state: "absent" }],
    install: async () => [{ browser: "a", state: "written" }],
    remove: async () => { throw refused(); },
  });
  await browsers.status();
  assert.equal(isBrowserConnected(browsers.getState().list), false);
  await browsers.install();
  assert.equal(isBrowserConnected(browsers.getState().list), true);
  await browsers.remove();
  assert.deepEqual([browsers.getState().problem, browsers.getState().busy, browsers.getState().list.length], ["Broken", false, 1]);
});

test("palette rows reveal the primary secret only when run", async () => {
  const done: string[] = [];
  const rows = quickAccessCommands(
    [itemSummary({ username: "u", origins: ["https://a.test/x"], secret_fields: ["pin", "password"] })],
    { secretGroup: "secret", usernameGroup: "user", kindNames: { login: "Logins" } },
    {
      guard,
      reveal: async (id, field) => { done.push(`reveal ${id} ${field}`); return "test-value"; },
      copySecret: async (read) => { done.push(`secret ${await read()}`); },
      copyText: async (value) => { done.push(`text ${value}`); },
      copied: (what) => done.push(what),
      failed: () => done.push("failed"),
    },
  );
  assert.deepEqual(rows.map((r) => [r.id, r.group, r.sublabel, r.kind]), [["qa-secret:i1", "secret", "u", "Logins"], ["qa-user:i1", "user", "u", "Logins"]]);
  assert.deepEqual([rows[0]?.keywords, done], [["u", "a.test"], []]);
  rows[0]?.run();
  await flush();
  rows[1]?.run();
  await flush();
  assert.deepEqual(done, ["reveal i1 password", "secret test-value", "secret", "text u", "text"]);
  assert.deepEqual(keepRanked([1, 2, 3], "x", 2), [1, 2]);
});

test("one-time codes are grouped and warn at five seconds", () => {
  assert.deepEqual(["123456", "12345678", "1234567"].map(formatTotpCode), ["123 456", "1234 5678", "1234567"]);
  assert.deepEqual([totpExpiring(6), totpExpiring(5)], [false, true]);
});

test("a user name is shown and never handed to a form, and the separator is capped", () => {
  const settings = { mode: "username" } as GeneratorSettings;
  assert.deepEqual([isSecretMode("username"), isSecretMode("passphrase"), MAX_SEPARATOR_CHARS], [false, true, 4]);
  assert.equal(usableValue({ settings, generated: { value: "v" } }), undefined);
  assert.equal(usableValue({ settings: { ...settings, mode: "password" }, generated: { value: "v" } }), "v");
});

test("device unlock is offered only for an enrolled vault, and submit needs a password", () => {
  const typed = { password: "", busy: false, deviceBusy: false };
  const enrolled: VaultStatus = { ...OPEN, unlocked: false, device_unlock: { state: "enrolled", mechanism: " Key " } };
  assert.deepEqual(unlockEligibility(enrolled, typed), { creating: false, deviceOffered: true, mechanism: "Key", canSubmit: false });
  assert.deepEqual(unlockEligibility({ ...enrolled, exists: false }, { ...typed, password: "test-value" }), { creating: true, deviceOffered: false, mechanism: "Key", canSubmit: true });
});
test("a host that gives no status, such as the web vault, gets a plain unlock", () => {
  const typed = { password: "test-value", busy: false, deviceBusy: false };
  assert.deepEqual(unlockEligibility(undefined, typed), { creating: false, deviceOffered: false, mechanism: "", canSubmit: true });
});

test("a captured login with no collection is not saved and says why", async () => {
  const confirm = createCaptureConfirm(
    { update: async () => assert.fail("no update"), save: async () => assert.fail("no save"), newItemCollection: async () => undefined },
    () => assert.fail("not saved"),
  );
  await confirm.confirm(capture, [], []);
  assert.deepEqual(confirm.getState(), { busy: false, error: { reason: "no_collection" } });
});

test("a saved login leaves the controller free for the next one", async () => {
  const saved: string[] = [];
  const confirm = createCaptureConfirm(
    { update: async () => assert.fail("no update"), save: async () => itemSummary(), newItemCollection: async () => "c1" },
    () => { saved.push(confirm.getState().busy ? "while busy" : "free"); },
  );
  await confirm.confirm(capture, [], []);
  assert.deepEqual([saved, confirm.getState()], [["while busy"], { busy: false, error: undefined }]);
  await confirm.confirm(capture, [], []);
  assert.equal(saved.length, 2);
});

test("the list controller selects what was saved and reports a refused new vault", async () => {
  let changes = 0;
  const list = createVaultList({ addCollection: async () => { throw refused(); }, guard, onChanged: () => { changes += 1; } });
  list.newItem();
  list.saved(itemSummary());
  assert.deepEqual([list.getState().editing, list.getState().selectedId, changes], [undefined, "i1", 1]);
  list.askVault();
  await list.addVault(" New ");
  assert.deepEqual([list.getState().newVault, list.getState().addFailed, changes], [false, true, 1]);
  list.choose("i2");
  assert.equal(list.getState().addFailed, false);
});

test("the list says why it or the detail pane is empty", () => {
  const one = itemSummary();
  assert.deepEqual([vaultListView(undefined, [one], undefined).empty, vaultListView(undefined, [one], undefined).detail], [undefined, "searching"]);
  assert.deepEqual([vaultListView([], [], undefined).empty, vaultListView([], [], undefined).detail], ["no-items", "no-items"]);
  assert.deepEqual([vaultListView([], [one], undefined).empty, vaultListView([], [one], undefined).detail], ["no-results", "unselected"]);
  assert.equal(vaultListView([one], [one], "gone").current, one);
});

test("the form refuses an unnamed secret, saves a new item with the chosen collection and hands it back", async () => {
  const sent: unknown[] = [];
  const got: unknown[] = [];
  const sources: ItemFormSources = {
    guard,
    client: {
      listTemplates: async () => [],
      checkItem: async () => true,
      editItem: async () => assert.fail("a new item is not an edit"),
      trashItem: async () => ({ trashed: true }),
    },
    save: async (draft) => { sent.push(draft); return itemSummary(); },
    onSaved: (saved) => got.push(saved?.id),
    words: formWords,
  };
  const form = createItemForm(sources);
  form.load();
  await flush();
  assert.equal(form.getState().ready, true);
  form.addSecretField();
  assert.equal(form.getState().error, "name-missing");
  form.setTitle("Site");
  form.setNewSecretName(" Api Key ");
  form.addSecretField();
  assert.deepEqual(form.shape().secretNames, ["api_key"]);
  form.setDraft("api_key", "test-value");
  await form.save("c1");
  assert.deepEqual([got, form.getState().drafts, form.getState().busy], [["i1"], {}, false]);
  assert.equal((sent[0] as { collection: string }).collection, "c1");
});

test("the form can open with the generator showing for a secret", () => {
  const form = createItemForm({
    guard,
    client: { listTemplates: async () => [], checkItem: async () => true, editItem: async () => itemSummary(), trashItem: async () => ({ trashed: true }) },
    save: async () => itemSummary(),
    item: itemSummary(),
    onSaved: () => undefined,
    words: formWords,
    generateFor: "password",
  });
  assert.equal(form.getState().generatingFor, "password");
});

test("moving an item to trash hands back nothing", async () => {
  const got: unknown[] = [];
  const form = createItemForm({
    guard,
    client: { listTemplates: async () => [], checkItem: async () => true, editItem: async () => itemSummary(), trashItem: async () => ({ trashed: true }) },
    save: async () => itemSummary(),
    item: itemSummary(),
    onSaved: (saved) => got.push(saved),
    words: formWords,
  });
  form.askDelete();
  await form.trash();
  assert.deepEqual([got, form.getState().confirmDelete], [[undefined], false]);
});
