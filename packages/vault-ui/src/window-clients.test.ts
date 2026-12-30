import { test } from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { EngineError, type EngineCall } from "./engine.js";
import { createRecordClient, explainRefusal, runAction, shownSecrets, type ViewGuard } from "./records.js";
import { createBackupClient, createRecoveryClient } from "./recovery.js";
import { createGeneratorClient, createKeptClient } from "./generated.js";
import { createHealthClient } from "./health.js";
import { createTravelClient } from "./travel.js";
import { createTrashClient, hostOf, kindLabel, primarySecretField, secretLabel } from "./items.js";
import { createOwnerClient } from "./owner.js";
import { createBrowserClient } from "./browsers.js";
import { createBrowserPairings } from "./browserConnect.js";
import { createEventsClient } from "./events.js";
import { SEARCH_LIMIT, createSearchClient, scopeFor } from "./search.js";
import { createDefaultsClient } from "./defaults.js";
import { createTemplateClient } from "./templates.js";
import type { ItemSummary } from "./vault.js";

interface Sent {
  cmd: string;
  input: Record<string, unknown> | undefined;
}

/** A fake engine: records each command and answers every call with `reply`. */
function fake(reply: unknown) {
  const sent: Sent[] = [];
  const call: EngineCall<string> = async <T>(cmd: string, input?: Record<string, unknown>) => {
    sent.push({ cmd, input });
    return reply as T;
  };
  return { call, sent };
}

const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

test("secret reads send one field and unwrap the value", async () => {
  const f = fake({ value: "test-value" });
  assert.equal(await createRecordClient(f.call).reveal("item-1", "password"), "test-value");
  assert.deepEqual(f.sent, [{ cmd: "vault.reveal", input: { id: "item-1", field: "password" } }]);
});

test("hotp and recovery-code take send the expected revision", async () => {
  const f = fake({ code: "123456", counter: 2, revision: 7, value: "test-code" });
  const rec = createRecordClient(f.call);
  await rec.hotp("item-1", 6);
  assert.equal(await rec.recoveryCodes.take("item-1", 7), "test-code");
  assert.deepEqual(f.sent.map((s) => s.input), [{ id: "item-1", expected_revision: 6 }, { id: "item-1", expected_revision: 7 }]);
});

test("attachment save passes the replace flag through unchanged", async () => {
  const f = fake({ saved: true });
  await createRecordClient(f.call).attachments.save("item-1", "att-1", "/scratch/file.bin", false);
  assert.deepEqual(f.sent, [{ cmd: "vault.attachment.save", input: { id: "item-1", attachment: "att-1", path: "/scratch/file.bin", replace: false } }]);
});

test("explainRefusal maps the engine's codes and hands every other refusal to the fallback", () => {
  const words = { conflict: "Changed elsewhere.", alreadyExists: "A file is already there.", attachmentMissing: "The file is missing." };
  const fallback = () => "fallback";
  assert.equal(explainRefusal(new EngineError("conflict", "conflict: stale"), words, fallback), "Changed elsewhere.");
  assert.equal(explainRefusal(new EngineError("already_exists", "already_exists: x"), words, fallback), "A file is already there.");
  assert.equal(explainRefusal(new EngineError("attachment_missing", "attachment_missing: x"), words, fallback), "The file is missing.");
  assert.equal(explainRefusal(new EngineError("locked", "locked: x"), words, fallback), "fallback");
  assert.equal(explainRefusal(new Error("plain"), words, fallback), "fallback");
});

test("runAction shows a refusal as words and hands a lock to the guard", async () => {
  let lockSeen = false;
  const guard: ViewGuard = async (work, fail) => {
    try {
      return await work();
    } catch (e) {
      if (e instanceof EngineError && e.code === "locked") {
        lockSeen = true;
        return undefined;
      }
      fail?.("guard-failed");
      return undefined;
    }
  };
  const explain = (e: unknown) => `explained:${e instanceof EngineError ? e.code : "other"}`;
  const saved: string[] = [];
  const refused: string[] = [];
  const locked: string[] = [];
  runAction(guard, async () => "Saved.", (m) => saved.push(m), explain);
  runAction(guard, async () => { throw new EngineError("conflict", "conflict: stale"); }, (m) => refused.push(m), explain);
  runAction(guard, async () => { throw new EngineError("locked", "locked: x"); }, (m) => locked.push(m), explain);
  await settle();
  assert.deepEqual(saved, ["", "Saved."]);
  assert.deepEqual(refused, ["", "explained:conflict"]);
  assert.deepEqual(locked, [""]);
  assert.equal(lockSeen, true);
});

test("shownSecrets leaves out the hidden names", () => {
  assert.deepEqual(shownSecrets(["password", "pin", "seed"], ["seed"]), ["password", "pin"]);
});

test("version and attachment calls send the engine's command and input", async () => {
  const f = fake({ versions: [], attachments: [], value: "test-value" });
  const rec = createRecordClient(f.call);
  await rec.versions.list("item-1");
  await rec.versions.reveal("item-1", "rev-2", "password");
  await rec.attachments.remove("item-1", 4, "att-1");
  assert.deepEqual(f.sent, [
    { cmd: "vault.versions", input: { id: "item-1" } },
    { cmd: "vault.version.reveal", input: { id: "item-1", revision: "rev-2", field: "password" } },
    { cmd: "vault.attachment.remove", input: { id: "item-1", expected_revision: 4, attachment: "att-1" } },
  ]);
});

test("backup configure sends nulls for the engine's usual values, and restore sends the password alone", async () => {
  const f = fake({});
  await createBackupClient(f.call).configure("", null, null);
  const password = randomUUID();
  await createRecoveryClient(f.call).restoreBackup("/scratch/backup.rpbak", password);
  assert.deepEqual(f.sent, [
    { cmd: "vault.backup.configure", input: { folder: "", every_hours: null, keep: null } },
    { cmd: "vault.backup.restore", input: { path: "/scratch/backup.rpbak", password } },
  ]);
});

test("export defaults to no overwrite, and drill and run use the engine's commands", async () => {
  const f = fake({});
  await createRecoveryClient(f.call).exportBackup("/scratch/out.rpbak");
  await createBackupClient(f.call).run();
  assert.deepEqual(f.sent.map((s) => s.cmd), ["vault.backup.export", "vault.backup.run"]);
  assert.deepEqual(f.sent[0]?.input, { path: "/scratch/out.rpbak", overwrite: false });
});

test("the health client omits an unset age and always sends confirm for the opt-in calls", async () => {
  const f = fake({});
  const h = createHealthClient(f.call);
  await h.report();
  await h.report(30);
  await h.breachCheck();
  await h.devFiles(["/scratch/project"]);
  assert.deepEqual(f.sent.map((s) => s.input), [{}, { old_after_days: 30 }, { confirm: true }, { folders: ["/scratch/project"], confirm: true }]);
});

test("generator and kept-value calls send the kind and value the engine reads", async () => {
  const f = fake({ value: "test-value", id: "kept-1", values: [] });
  const gen = createGeneratorClient(f.call);
  const kept = createKeptClient(f.call);
  assert.equal(await gen.username("words"), "test-value");
  assert.equal(await gen.pin({ length: 6 }), "test-value");
  assert.equal(await kept.keep("username", "test-value"), "kept-1");
  await kept.list();
  assert.deepEqual(f.sent, [
    { cmd: "vault.generate.username", input: { style: "words" } },
    { cmd: "vault.generate.pin", input: { length: 6 } },
    { cmd: "vault.generated.keep", input: { kind: "username", value: "test-value" } },
    { cmd: "vault.generated.list", input: undefined },
  ]);
});

test("template client lists forms and creates custom item types through the engine", async () => {
  const f = fake({ forms: [{ template: "login", kind: "login", username: true, websites: true, addresses: false, custom_fields: true, editable: true, fields: [] }], meta: {}, form: { template: "user.1", kind: "record", username: false, websites: false, addresses: false, custom_fields: true, editable: true, fields: [] } });
  const tpl = createTemplateClient(f.call);
  assert.equal((await tpl.listForms())[0]?.template, "login");
  await tpl.getForm("item-1");
  await tpl.newItemType("def-1");
  assert.deepEqual(f.sent, [
    { cmd: "vault.forms", input: undefined },
    { cmd: "vault.form", input: { id: "item-1" } },
    { cmd: "vault.item_type.new", input: { id: "def-1" } },
  ]);
});

test("travel leave sends the folder and the collections it was given", async () => {
  const f = fake({ away: [], sync_state: false });
  await createTravelClient(f.call).leave("/scratch/folder", ["work"]);
  assert.deepEqual(f.sent, [{ cmd: "vault.travel.leave", input: { folder: "/scratch/folder", collections: ["work"] } }]);
});

test("owner requests map the raw reply and a refusal is sent as approve false", async () => {
  const f = fake({
    requests: [{ request: "req-1", action: "run", program: "git", args: ["status"], origin: null, wanted: [], expires_in: 30 }],
  });
  const owner = createOwnerClient(f.call);
  const [req] = await owner.pending();
  assert.equal(req?.action, "run");
  assert.equal(req?.program, "git");
  await owner.decide("req-1", false);
  assert.deepEqual(f.sent[1], { cmd: "vault.owner.decide", input: { request: "req-1", approve: false } });
});

test("search sends the engine's query, the default limit and no collection unless one is given", async () => {
  const f = fake({ items: [] });
  const search = createSearchClient(f.call);
  await search.items({ text: "mail", sort: "title", favoritesOnly: true });
  await search.items({ text: "", sort: "relevance", favoritesOnly: false, collection: "work", limit: 5 });
  assert.deepEqual(f.sent[0]?.input, { query: { text: "mail", sort: "title", favorites_only: true, kinds: [], limit: SEARCH_LIMIT } });
  assert.deepEqual(f.sent[1]?.input, { query: { text: "", sort: "relevance", favorites_only: false, kinds: [], limit: 5, collection: "work" } });
});

test("scopeFor reads the sidebar destinations and treats anything else as everything", () => {
  assert.deepEqual(scopeFor("vault:work"), { collection: "work" });
  assert.deepEqual(scopeFor("kind:login"), { kinds: ["login"] });
  assert.deepEqual(scopeFor("all"), {});
});

test("new items go to the default collection while it exists, else to the first, else to none", async () => {
  const collections = [
    { id: "a", name: "A", items: 0 },
    { id: "b", name: "B", items: 1 },
  ];
  assert.equal(await createDefaultsClient(fake({ collection: "b" }).call).newItemCollection(collections), "b");
  assert.equal(await createDefaultsClient(fake({ collection: "gone" }).call).newItemCollection(collections), "a");
  assert.equal(await createDefaultsClient(fake({}).call).newItemCollection([]), undefined);
});

test("defaults set sends null for every field left unset", async () => {
  const f = fake({});
  await createDefaultsClient(f.call).set({ card: "card-1" });
  assert.deepEqual(f.sent, [{ cmd: "vault.defaults.set", input: { collection: null, card: "card-1", identity: null } }]);
});

test("trash list unwraps the items and purge reports the count", async () => {
  const f = fake({ items: [{ item: { id: "i" }, trashed_at: 1 }], purged: 2 });
  const trash = createTrashClient(f.call);
  assert.equal((await trash.list()).length, 1);
  assert.equal((await trash.purgeExpired()).purged, 2);
  assert.deepEqual(f.sent.map((s) => s.cmd), ["vault.trash.list", "vault.trash.purge"]);
});

test("a Quick Access secret skips hidden names and prefers the password", () => {
  const item = (secret_fields: string[], hidden_fields: string[]) => ({ secret_fields, hidden_fields }) as unknown as ItemSummary;
  assert.equal(primarySecretField(item(["pin", "password"], ["pin"])), "password");
  assert.equal(primarySecretField(item(["pin", "password"], ["password"])), "pin");
  assert.equal(primarySecretField(item(["seed"], ["seed"])), undefined);
});

test("labels take the app's words and fall back to the field name or the engine's kind", () => {
  assert.equal(secretLabel("password", "Password"), "Password");
  assert.equal(secretLabel("api_key", "Password"), "api key");
  assert.equal(kindLabel("login", { login: "Logins" }), "Logins");
  assert.equal(kindLabel("record", {}), "record");
});

test("hostOf shows the host of an origin and the origin itself when it does not parse", () => {
  assert.equal(hostOf("https://example.com/path"), "example.com");
  assert.equal(hostOf("not a url"), "not a url");
});

test("browser and event calls unwrap the engine's replies", async () => {
  const f = fake({ browsers: [{ browser: "test", state: "present" }], events: [{ kind: "unlocked", at: 1, ok: true }] });
  assert.deepEqual(await createBrowserClient(f.call).install(), [{ browser: "test", state: "present" }]);
  assert.equal((await createEventsClient(f.call).list())[0]?.kind, "unlocked");
  assert.deepEqual(f.sent.map((s) => s.cmd), ["browser.install", "vault.events"]);
});

test("a pairing is decided by its key, and the list is read again after", async () => {
  const f = fake({ paired: [], pending: [{ key: "k", code: "000042" }] });
  const pairings = createBrowserPairings(createBrowserClient(f.call));
  await pairings.decide("k", true);
  assert.deepEqual(f.sent.map((s) => [s.cmd, s.input]), [
    ["vault.browser.pair_decide", { key: "k", approve: true }],
    ["vault.browser.pairings", undefined],
  ]);
  assert.equal(pairings.getState().pending[0]?.code, "000042");
});
