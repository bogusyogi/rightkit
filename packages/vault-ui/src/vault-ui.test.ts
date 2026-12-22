import { test } from "node:test";
import assert from "node:assert/strict";
import { classifyPairingError, joinNext, pairNext, parseBundle, parseMessage } from "./pairing.js";
import { createSecretClipboard, type ConcealedClipboard, type TextClipboard } from "./clipboard.js";
import { syncNowAllowed, syncSeverity, type SyncStatus } from "./sync.js";
import { classifyEnrollError, issueReady, newAgentDraft, serviceReady } from "./workloads.js";
import { approveOnceDecision, receiptOutcome } from "./approvals.js";
import { buildItemEdit } from "./itemEdit.js";
import { planCapturedLogin } from "./capture.js";
import { createVaultClient, type ItemSummary } from "./vault.js";

const status = (over: Partial<SyncStatus>): SyncStatus => ({ configured: true, state: "idle", code: "ok", message: "", ...over });

test("every fatal join code ends the session", () => {
  for (const code of ["pairing_burned", "pairing_order", "pairing_expired", "roster_invalid", "bundle_invalid"]) {
    assert.equal(classifyPairingError(code).ends, true, code);
  }
  assert.equal(classifyPairingError("pair_mismatch").ends, false);
  assert.equal(classifyPairingError("unlock_failed").ends, false);
});

test("join and pair step machines", () => {
  assert.equal(joinNext("start", true, "begun"), "offer");
  assert.equal(joinNext("draft", true, "drafted"), "bundle");
  assert.equal(joinNext("draft", false, "drafted"), "signature");
  assert.equal(joinNext("code", false, "drafted"), undefined);
  assert.equal(pairNext("code", true, { type: "checked" }), "waiting");
  assert.equal(pairNext("code", false, { type: "checked" }), "draft");
  assert.equal(pairNext("waiting", true, { type: "polled", to: "done" }), "done");
});

test("parsers reject non-objects and bundles without a roster", () => {
  assert.equal(parseMessage("[1]"), undefined);
  assert.equal(parseMessage("{\"a\":1}")?.["a"], 1);
  assert.equal(parseBundle("{\"roster\":[],\"sealed\":\"x\"}")?.sealed, "x");
  assert.equal(parseBundle("{\"sealed\":\"x\"}"), undefined);
});

test("one sync severity and the stricter reading of a finding", () => {
  assert.equal(syncSeverity(status({ state: "idle" })), "ok");
  assert.equal(syncSeverity(status({ state: "off", code: "rollback" })), "bad");
  assert.equal(syncSeverity(status({ state: "error" })), "bad");
  assert.equal(syncNowAllowed(status({ state: "halted", code: "fork" }), false), false);
  assert.equal(syncNowAllowed(status({ state: "halted", code: "server_contradicts_roster" }), false), true);
});

test("workload draft limits match the engine", () => {
  const agent = { ...newAgentDraft([{ id: "c", actions: ["get"] }]), name: "a", executable: "/bin/a" };
  const service = { ...agent.services[0]!, alias: "x", itemId: "i", field: "f", actions: ["get"] };
  assert.equal(serviceReady(service), true);
  assert.equal(issueReady("123456", [{ ...agent, services: [service] }], "90", "1440"), true);
  assert.equal(issueReady("123456", [{ ...agent, services: [service] }], "91", "60"), false);
});

test("a truncated exact request is never approved once", () => {
  assert.equal(approveOnceDecision({ operation: "connector_call", once: { complete: false } }), undefined);
  assert.deepEqual(approveOnceDecision({ operation: "ssh_sign" }), { decision: "approve", duration_seconds: 600, uses: 1 });
  assert.equal(receiptOutcome({ decision: "approve", status: "error" }).outcome, "failed");
});

test("an edit keeps engine fields and stored secrets it does not touch", () => {
  const result = buildItemEdit({
    kind: "login", collection: "c", title: " t ", username: "", rows: [{ name: "url", value: "x" }],
    managed: new Set(["engine_id"]), stored: { fields: { engine_id: "e1" }, meta: { template: "old", note: "n" } },
    storedSecrets: ["password"], secretNames: ["password"], drafts: {}, removed: new Set(), favorite: false, tagsText: "a, b",
    folder: "", originsText: "https://a\n\n", templateId: "login",
  });
  assert.ok(!("error" in result));
  if ("error" in result) return;
  assert.equal(result.fields["engine_id"], "e1");
  assert.deepEqual(result.keptSecrets, ["password"]);
  assert.deepEqual(result.setSecrets, {});
  assert.equal(result.base.title, "t");
  assert.equal(result.meta["note"], "n");
  assert.deepEqual(result.meta.tags, ["a", "b"]);
});

test("a reserved row name is refused", () => {
  const r = buildItemEdit({
    kind: "login", collection: "c", title: "t", username: "", rows: [{ name: "engine_id", value: "x" }],
    managed: new Set(["engine_id"]), storedSecrets: [], secretNames: [], drafts: {}, removed: new Set(), favorite: false, tagsText: "", folder: "", originsText: "",
  });
  assert.deepEqual(r, { error: "reserved_name" });
});

test("a capture updates the matched login or creates one in the given collection", () => {
  const capture = { origin: "https://a.example", password: "p", username: "" };
  const created = planCapturedLogin(capture, undefined, "col");
  assert.ok(!("error" in created) && created.op === "create");
  assert.deepEqual(created.input, {
    collection: "col", kind: "login", title: "https://a.example", username: undefined,
    origins: ["https://a.example"], fields: {}, secrets: { password: "p" },
  });
  assert.deepEqual(planCapturedLogin(capture, undefined, undefined), { error: "no_collection" });
  const stored = { id: "i", collection: "c2", kind: "login", title: "T", username: "u", origins: ["https://b.example"], fields: { url: "x" } };
  const updated = planCapturedLogin(capture, stored, undefined);
  assert.ok(!("error" in updated) && updated.op === "update");
  assert.deepEqual(updated.edit, {
    collection: "c2", kind: "login", title: "T", username: "u", origins: ["https://b.example"], fields: { url: "x" },
    secrets: { password: "p" }, removeSecrets: [],
  });
});

test("an update keeps untouched secrets and guards the revision", async () => {
  const sent: Record<string, unknown>[] = [];
  const client = createVaultClient(async <T>(_cmd: string, input?: Record<string, unknown>) => {
    sent.push(input ?? {});
    return {} as T;
  });
  const current: ItemSummary = {
    id: "i", collection: "c", kind: "login", title: "T", username: null, origins: [], fields: {},
    secret_fields: ["password", "totp", "note"], hidden_fields: [], codes: { totp: true, hotp: false, recovery: false },
    meta: {}, revision: 4, updated_at: 0,
  };
  await client.update(current, {
    collection: "c", kind: "login", title: "T", origins: [], fields: {}, secrets: { password: "new", totp: "" }, removeSecrets: ["note"],
  });
  assert.deepEqual(sent, [{
    collection: "c", kind: "login", title: "T", origins: [], fields: {}, id: "i",
    secrets: { password: "new" }, keep_secrets: ["totp"], expected_revision: 4,
  }]);
});

test("a refused reveal ends the enrollment", () => {
  assert.equal(classifyEnrollError("reveal", "pairing").ends, true);
  assert.equal(classifyEnrollError("reveal", "invalid").ends, false);
  assert.equal(classifyEnrollError("scope", "pair_mismatch").ends, false);
});

test("a failed concealed copy never falls back to the page clipboard", async () => {
  let writes = 0;
  const text: TextClipboard = { writeText: async () => { writes += 1; }, readText: async () => "" };
  const concealed: ConcealedClipboard = { copy: async () => { throw new Error("refused"); }, clear: async () => true };
  const clip = createSecretClipboard({ text, concealed, clearMs: 60_000 });
  await assert.rejects(clip.copySecret("s3cret"));
  assert.equal(writes, 0);
  assert.equal(await clip.clearIfOurs(), "nothing");
});

test("a copied secret is cleared only while it still holds the copy", async () => {
  let value = "";
  const text: TextClipboard = { writeText: async (t) => { value = t; }, readText: async () => value };
  const clip = createSecretClipboard({ text, clearMs: 60_000 });
  await clip.copySecret("s3cret");
  value = "someone else";
  assert.equal(await clip.clearIfOurs(), "changed");
  assert.equal(value, "someone else");
  await clip.copySecret("again");
  assert.equal(await clip.clearIfOurs(), "cleared");
  assert.equal(value, "");
});

/** A host clipboard whose copy finishes only when the test says so. */
function heldClipboard() {
  const state = { board: "", ours: "", copies: 0 };
  const waiting: (() => void)[] = [];
  const concealed: ConcealedClipboard = {
    copy: (value) => new Promise((done) => { waiting.push(() => { state.copies += 1; state.board = value; state.ours = value; done(); }); }),
    clear: async () => { if (state.board !== state.ours) return false; state.board = ""; return true; },
  };
  const text: TextClipboard = { writeText: async () => undefined, readText: async () => "" };
  return { state, concealed, text, finish: () => { for (const run of waiting.splice(0)) run(); } };
}

test("a lock while a copy is under way leaves no secret behind", async () => {
  const held = heldClipboard();
  const clip = createSecretClipboard({ text: held.text, concealed: held.concealed, clearMs: 60_000 });
  const copy = clip.copySecret("synthetic");
  assert.equal(await clip.clearIfOurs(), "nothing");
  held.finish();
  await assert.rejects(copy, /cleared before the copy finished/);
  assert.equal(held.state.copies, 1);
  assert.equal(held.state.board, "");
});

test("a lock while the secret is still being read stops the copy", async () => {
  const held = heldClipboard();
  const clip = createSecretClipboard({ text: held.text, concealed: held.concealed, clearMs: 60_000 });
  let give: (value: string) => void = () => undefined;
  const copy = clip.copySecret(() => new Promise((done) => { give = done; }));
  await clip.clearIfOurs();
  give("synthetic");
  await assert.rejects(copy, /cleared before the copy finished/);
  held.finish();
  assert.equal(held.state.copies, 0);
});

test("the timer of an earlier copy does not undo one under way", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const held = heldClipboard();
  const clip = createSecretClipboard({ text: held.text, concealed: held.concealed, clearMs: 1_000 });
  const first = clip.copySecret("first"); held.finish(); await first;
  const second = clip.copySecret("second");
  t.mock.timers.tick(1_000);
  held.finish();
  await second;
  assert.equal(held.state.board, "second");
  t.mock.timers.tick(1_000);
  await Promise.resolve();
  assert.equal(held.state.board, "");
});
