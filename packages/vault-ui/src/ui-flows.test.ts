import { test } from "node:test";
import assert from "node:assert/strict";
import { EngineError } from "./engine.js";
import { createPairingController, type PairingOptions } from "./pairingController.js";
import { createJoinController, type JoinOptions } from "./joinController.js";
import { createEnrollController, type EnrollOptions } from "./enrollController.js";
import { createImportController, importSource, type ImportOptions } from "./importController.js";
import { formAttempt, itemFormShape, saveItemForm, secretFieldName, type ItemSaveOptions } from "./itemForm.js";
import { createOwnerQueue, type OwnerRequest } from "./owner.js";
import { createApprovalQueue, type ApprovalQueueOptions } from "./approvals.js";
import { agentDraftReducer, newAgentDraft, shareableItems } from "./workloads.js";
import { createSyncClient, syncIssues, type SyncCommand, type SyncStatus } from "./sync.js";
import { filterHealth, hasIssue, type ItemHealth } from "./health.js";
import { parseBackupForm, recoveryAction, recoveryReady, spendSecrets, type RecoveryStatus } from "./recovery.js";
import { travelAvailable, travelLeaveRequest } from "./travel.js";
import { saveAttachment } from "./records.js";
import { changeConfirmedPassword, type ItemSummary } from "./vault.js";
import type { ViewGuard } from "./records.js";
import type { PollHost } from "./requestQueue.js";

const guard: ViewGuard = async (work, fail) => {
  try {
    return await work();
  } catch (e) {
    if (!(e instanceof EngineError && e.code === "locked")) fail?.((e as Error).message);
    return undefined;
  }
};
const refuse = (code: string) => async (): Promise<never> => { throw new EngineError(code, `${code}: synthetic`); };
const idle: PollHost = { every: () => () => {}, visible: () => true, onVisibility: () => () => {} };
const words = { notJson: "not-json", refusal: (reason: string) => reason };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const copyText = async () => {};

test("pairing refuses a paste that is not a message, and a fatal refusal returns to the start", async () => {
  let sent = 0;
  const sync = { pairBegin: async () => { sent += 1; return { session: "s", offer: {} }; }, pairReveal: refuse("pairing_burned") };
  const c = createPairingController({ sync, guard, words, copyText, host: idle } as unknown as PairingOptions);
  c.setInput("nope");
  await c.begin();
  assert.deepEqual([c.get().notice, sent], ["not-json", 0]);
  c.setInput("{}");
  await c.begin();
  assert.equal(c.get().step, "offer");
  c.offerShown();
  c.setInput("{}");
  await c.reveal();
  assert.deepEqual([c.get().step, c.get().session, c.get().notice], ["request", "", "burned"]);
});

test("an answer for an abandoned pairing is dropped", async () => {
  let answer: (value: unknown) => void = () => {};
  const sync = { pairInvite: () => new Promise((resolve) => { answer = resolve; }) };
  const c = createPairingController({ sync, guard, words, copyText, host: idle } as unknown as PairingOptions);
  const pending = c.invite();
  c.reset();
  answer({ session: "s", invitation: "i" });
  await pending;
  assert.deepEqual([c.get().step, c.get().session], ["request", ""]);
});

/** Timers and visibility the test fires by hand. */
function manualHost() {
  const at = { tick: () => {}, shown: () => {}, visible: true, stopped: 0 };
  const host: PollHost = {
    every: (run) => { at.tick = run; return () => { at.stopped += 1; }; },
    visible: () => at.visible,
    onVisibility: (run) => { at.shown = run; return () => {}; },
  };
  return { at, host };
}

/** A guard that counts the `locked` refusals handed to it. */
function lockingGuard() {
  const seen = { locked: 0 };
  const counting: ViewGuard = async (work, fail) => {
    try {
      return await work();
    } catch (e) {
      if (e instanceof EngineError && e.code === "locked") seen.locked += 1;
      else fail?.((e as Error).message);
      return undefined;
    }
  };
  return { seen, guard: counting };
}

test("a relayed pairing asks one question at a time and follows the answers", async () => {
  let asked = 0;
  let answer: (value: unknown) => void = () => {};
  const sync = {
    pairInvite: async () => ({ session: "s", invitation: "i" }),
    pairCode: async () => ({}),
    pairPoll: () => { asked += 1; return new Promise((resolve) => { answer = resolve; }); },
  };
  const { at, host } = manualHost();
  const c = createPairingController({ sync, guard, words, copyText, host } as unknown as PairingOptions);
  c.start();
  await c.invite();
  at.tick();
  assert.equal(asked, 1);
  answer({ step: "code", code: "123456" });
  await settle();
  assert.deepEqual([c.get().step, c.get().code, at.stopped], ["code", "123456", 1]);
  await c.check();
  answer({ step: "done" });
  await settle();
  assert.deepEqual([c.get().step, asked, at.stopped], ["done", 2, 2]);
});

test("starting over stops the poll and drops its late answer", async () => {
  let asked = 0;
  let answer: (value: unknown) => void = () => {};
  const sync = {
    pairInvite: async () => ({ session: "s", invitation: "i" }),
    pairPoll: () => { asked += 1; return new Promise((resolve) => { answer = resolve; }); },
  };
  const { at, host } = manualHost();
  const c = createPairingController({ sync, guard, words, copyText, host } as unknown as PairingOptions);
  c.start();
  await c.invite();
  c.reset();
  answer({ step: "code", code: "123456" });
  await settle();
  at.tick();
  assert.deepEqual([c.get().step, c.get().code, asked, at.stopped], ["request", "", 1, 1]);
});

test("a relayed join asks one question at a time and follows the answer", async () => {
  let asked = 0;
  let answer: (value: unknown) => void = () => {};
  const sync = {
    join: {
      begin: async () => ({ session: "s", relay: true, request: {} }),
      offer: () => { asked += 1; return new Promise((resolve) => { answer = resolve; }); },
    },
  };
  const { at, host } = manualHost();
  const c = createJoinController({ sync, words, copyText, onJoined: () => {}, host } as unknown as JoinOptions);
  c.start();
  await c.begin();
  at.tick();
  assert.equal(asked, 1);
  answer({ pending: false, code: "123456" });
  await settle();
  assert.deepEqual([c.get().step, c.get().code, at.stopped], ["code", "123456", 1]);
});

test("a locked refusal goes to the guard and leaves no notice", async () => {
  const pairing = lockingGuard();
  const p = createPairingController({ sync: { pairInvite: refuse("locked") }, guard: pairing.guard, words, copyText, host: idle } as unknown as PairingOptions);
  await p.invite();
  assert.deepEqual([pairing.seen.locked, p.get().notice], [1, ""]);
  const enrollment = lockingGuard();
  const e = createEnrollController({ workloads: { catalog: refuse("locked") }, vault: { list: async () => [] }, guard: enrollment.guard, words, copyText } as unknown as EnrollOptions);
  await e.open();
  assert.deepEqual([enrollment.seen.locked, e.get().notice], [1, ""]);
});

test("a hidden window is not polled", async () => {
  let reads = 0;
  const { at, host } = manualHost();
  const q = createApprovalQueue({ agents: { approvals: async () => { reads += 1; return []; } }, guard, host } as unknown as ApprovalQueueOptions);
  q.start();
  at.visible = false;
  at.tick();
  at.shown();
  assert.equal(reads, 1);
  at.visible = true;
  at.shown();
  assert.equal(reads, 2);
  q.stop();
  assert.equal(at.stopped, 1);
});

test("starting over waits for a package or a bundle that cannot be asked for again", async () => {
  let answer: (value: unknown) => void = () => {};
  const pending = () => new Promise((resolve) => { answer = resolve; });
  const workloads = {
    catalog: async () => [{ id: "c", actions: ["get"] }],
    begin: async () => ({ session: "s", label: "l", offer: {} }),
    reveal: async () => ({ code: "123456" }),
    issue: pending,
  };
  const e = createEnrollController({ workloads, vault: { list: async () => [] }, guard, words, copyText } as unknown as EnrollOptions);
  await e.open();
  e.type("input", "{}");
  await e.begin();
  e.offerShown();
  e.type("input", "{}");
  await e.reveal();
  e.edit({ type: "patch_agent", agent: 0, patch: { name: "n", executable: "x" } });
  e.edit({ type: "patch_service", agent: 0, service: 0, patch: { alias: "a", itemId: "i" } });
  e.edit({ type: "patch_service", agent: 0, service: 0, patch: { field: "f" } });
  e.edit({ type: "toggle_action", agent: 0, service: 0, action: "get", on: true });
  e.type("typed", "123456");
  const issued = e.issue();
  e.reset();
  answer({ package: "p" });
  await issued;
  assert.deepEqual([e.get().step, e.get().out], ["package", "p"]);

  const sync = {
    pairBegin: async () => ({ session: "s", offer: {} }),
    pairReveal: async () => ({ code: "123456" }),
    pairCode: async () => ({ draft: {} }),
    pairFinish: pending,
  };
  const p = createPairingController({ sync, guard, words, copyText, host: idle } as unknown as PairingOptions);
  p.setInput("{}");
  await p.begin();
  p.offerShown();
  p.setInput("{}");
  await p.reveal();
  await p.check();
  const finished = p.finish();
  p.reset();
  answer({ bundle: {} });
  await finished;
  assert.equal(p.get().step, "bundle");
  assert.notEqual(p.get().out, "");
});

test("join sends the server and token first and keeps no secret after a call", async () => {
  const order: string[] = [];
  let joined = 0;
  const sync = {
    configure: async () => { order.push("configure"); },
    setToken: async () => { order.push("token"); },
    join: {
      begin: async () => { order.push("begin"); return { session: "s", relay: false, request: {} }; },
      finish: refuse("unlock_failed"),
    },
  };
  const c = createJoinController({ sync, words, copyText, onJoined: () => { joined += 1; }, host: idle } as unknown as JoinOptions);
  c.type("host", "sync.invalid");
  c.type("token", "test-token");
  c.type("account", "a");
  await c.begin();
  assert.deepEqual(order, ["configure", "token", "begin"]);
  assert.equal(c.get().token, "");
  c.type("password", "test-password");
  await c.open();
  assert.deepEqual([c.get().password, c.get().notice, joined], ["", "wrong_password", 0]);
});

test("join drops the typed token when the server is refused", async () => {
  const sync = { configure: refuse("invalid"), join: {} };
  const c = createJoinController({ sync, words, copyText, onJoined: () => {}, host: idle } as unknown as JoinOptions);
  c.type("host", "x");
  c.type("token", "test-token");
  await c.begin();
  assert.deepEqual([c.get().token, c.get().step], ["", "start"]);
});

test("workload drafts offer API credentials only and drop dependent choices", () => {
  assert.deepEqual(shareableItems([{ kind: "login" }, { kind: "api_credential" }] as ItemSummary[]).map((i) => i.kind), ["api_credential"]);
  const connectors = [{ id: "c", actions: ["get"] }];
  const drafts = [newAgentDraft(connectors)];
  drafts[0]!.services[0] = { ...drafts[0]!.services[0]!, itemId: "i", field: "f", actions: ["get"] };
  const moved = agentDraftReducer(drafts, { type: "patch_service", agent: 0, service: 0, patch: { connector: "d" } }, connectors);
  assert.deepEqual(moved[0]!.services[0]!.actions, []);
  assert.equal(moved[0]!.services[0]!.field, "f");
  const picked = agentDraftReducer(drafts, { type: "patch_service", agent: 0, service: 0, patch: { itemId: "j" } }, connectors);
  assert.equal(picked[0]!.services[0]!.field, "");
});

test("an enrollment is not issued until the draft is ready", async () => {
  let issued = 0;
  const workloads = { issue: async () => { issued += 1; return { package: "p" }; } };
  const c = createEnrollController({ workloads, vault: {}, guard, words, copyText } as unknown as EnrollOptions);
  c.type("typed", "123456");
  await c.issue();
  assert.equal(issued, 0);
});

test("only a preview of the current inputs can be imported", async () => {
  let commits = 0;
  let answer: (value: unknown) => void = () => {};
  const migration = { preview: () => new Promise((resolve) => { answer = resolve; }), commit: async () => { commits += 1; return {}; } };
  const defaults = { newItemCollection: async () => "b" };
  const collections = [{ id: "a" }, { id: "b" }];
  const c = createImportController({ migration, defaults, guard, collections, onImported: () => {} } as unknown as ImportOptions);
  const stale = c.preview();
  c.change({ path: "/x" });
  answer({ plan: {} });
  await stale;
  await c.commit();
  assert.deepEqual([c.get().preview, commits], [undefined, 0]);
  const current = c.preview();
  answer({ plan: {} });
  await current;
  c.start();
  await settle();
  assert.deepEqual([c.get().collection, c.get().preview], ["b", undefined]);
});

test("a password or key file goes only to a format that takes one", () => {
  const choices = { format: "chrome_csv" as const, path: " /x ", keyFile: "/k", password: "test", collection: "", folders: "tags" as const, duplicates: "skip" as const };
  assert.equal(importSource(choices).password, undefined);
  assert.equal(importSource(choices).keyFile, undefined);
  assert.equal(importSource({ ...choices, format: "keepass_kdbx" }).keyFile, "/k");
  assert.equal(importSource(choices, "sealed").password, "test");
});

test("an item form is written only after its check, and a conflict is read by its code", async () => {
  const notes: string[] = [];
  let writes = 0;
  const form = {
    kind: "login" as const, collection: "c", title: "t", username: "", rows: [], managed: new Set<string>(), secretNames: [],
    drafts: {}, removed: new Set<string>(), favorite: false, tagsText: "", folder: "", originsText: "",
  };
  const options = {
    guard, fail: (m: string) => notes.push(m), conflictText: "changed-elsewhere", writing: () => {},
    checkItem: refuse("invalid"), save: async () => { writes += 1; return { id: "i" }; },
  } as unknown as ItemSaveOptions;
  assert.deepEqual(await saveItemForm(form, undefined, options), { saved: undefined });
  assert.equal(writes, 0);
  await saveItemForm(form, undefined, { ...options, checkItem: async () => true });
  assert.equal(writes, 1);
  await formAttempt(options, refuse("conflict"));
  assert.equal(notes.at(-1), "changed-elsewhere");
  assert.deepEqual(itemFormShape(undefined, { secret_fields: ["a", "seed"], hidden_fields: ["seed"] }, []).secretNames, ["a"]);
  assert.equal(secretFieldName("  Api  Key "), "api_key");
});

test("an owner request with an unknown action can be refused but never allowed", async () => {
  const decided: boolean[] = [];
  const owner = { pending: async () => [], decide: async (_: string, approve: boolean) => { decided.push(approve); return { approved: approve }; } };
  const q = createOwnerQueue({ owner, host: idle });
  const request = { request: "r", action: "constructor" } as unknown as OwnerRequest;
  await q.answer(request, true);
  assert.deepEqual(decided, []);
  await q.answer(request, false);
  await q.answer({ ...request, action: "read" }, true);
  assert.deepEqual(decided, [false, true]);
});

test("the approval queue names only requests that are new since the last read", async () => {
  let list = [{ request_id: "1", principal: { display_name: "a" } }];
  const q = createApprovalQueue({ agents: { approvals: async () => list }, guard, host: idle } as unknown as ApprovalQueueOptions);
  await q.load();
  assert.deepEqual(q.get().fresh, []);
  list = [...list, { request_id: "2", principal: { display_name: "b" } }];
  await q.load();
  assert.deepEqual(q.get().fresh, ["b"]);
});

test("only sync_off with nothing configured reads as off", async () => {
  const client = (code: string) => createSyncClient((async (cmd: SyncCommand) => {
    if (cmd === "vault.sync.status") return { code };
    throw new EngineError("sync_off", "sync_off: synthetic");
  }) as never);
  assert.equal(await client("not_configured").devicesOrOff(), "off");
  await assert.rejects(client("locked").devicesOrOff(), EngineError);
  const status = { state: "idle", refused_ops: 1, import_refused: 2 } as SyncStatus;
  assert.deepEqual(syncIssues(status), [{ id: "refused", count: 3 }]);
  assert.deepEqual(syncIssues({ ...status, state: "off" }), []);
  const missing = { state: "ok", missing_items: [{ collection: "col_1", item: "item_1" }] } as unknown as SyncStatus;
  assert.deepEqual(syncIssues(missing), [{ id: "missing_items", count: 1 }]);
});

test("an unchecked breach is not a problem and a found one is", () => {
  const clean = { weak: false, old: false, missing_2fa_hint: false, breached: null } as ItemHealth;
  assert.equal(hasIssue(clean), false);
  assert.equal(filterHealth([clean, { ...clean, breached: true }], "all").length, 1);
});

test("recovery follows the engine's offer and refuses a number that is not whole", () => {
  const status = { configured: true, token_present: false, state: "active", offer: null } as RecoveryStatus;
  assert.equal(recoveryReady({ ...status, configured: true, token_present: false }), true, "a device signs in with its own key");
  assert.equal(recoveryReady({ ...status, configured: false, token_present: true }), false, "a token without a server leads nowhere");
  assert.equal(recoveryReady(undefined), false);
  assert.equal(recoveryAction(status), "rotate");
  assert.equal(recoveryAction({ ...status, state: "not_set", offer: "setup" }), "setup");
  assert.deepEqual(parseBackupForm({ folder: "/b", everyHours: "1.5", keep: "" }), { error: "every_hours" });
  assert.deepEqual(parseBackupForm({ folder: " /b ", everyHours: "24", keep: "" }), { folder: "/b", everyHours: 24, keep: null });
});

test("typed secrets are dropped on refusal, and a mismatch sends nothing", async () => {
  let dropped = 0;
  const drop = () => { dropped += 1; };
  await assert.rejects(spendSecrets("test", refuse("unlock_failed"), drop));
  let sent = 0;
  assert.equal(await changeConfirmedPassword(async () => { sent += 1; }, "a", "b", drop), false);
  assert.equal(await changeConfirmedPassword(async () => { sent += 1; }, "a", "a", drop), true);
  assert.deepEqual([dropped, sent], [3, 1]);
});

test("travel takes only collections still here, and an existing file is not replaced unasked", async () => {
  const available = travelAvailable([{ id: "a" }, { id: "b" }], ["b"]);
  assert.equal(travelLeaveRequest("/t", ["b"], available), undefined);
  assert.deepEqual(travelLeaveRequest("/t", ["a", "b"], available), { folder: "/t", collections: ["a"] });
  const flags: boolean[] = [];
  const attachments = { save: async (_i: string, _a: string, _p: string, replace: boolean) => { flags.push(replace); return refuse("already_exists")(); } };
  assert.deepEqual(await saveAttachment(attachments, "i", "f", "/p"), { attachment: "f", path: "/p" });
  assert.deepEqual(flags, [false]);
});
