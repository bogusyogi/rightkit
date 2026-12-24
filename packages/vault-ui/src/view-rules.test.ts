import { contentView } from "./session.js";
import { revealKeys } from "./reveal.js";
import { test } from "node:test";
import assert from "node:assert/strict";
import { createConfirm } from "./confirm.js";
import { shellTransport } from "./engine.js";
import { createEnrollController, type EnrollOptions } from "./enrollController.js";
import { sourceLabel } from "./migration.js";
import { ownerDisclosure } from "./owner.js";
import { pairingRefusal } from "./pairingController.js";
import { recoverySeverity, staleReasons, type RecoveryStatus } from "./recovery.js";
import { canTakeCode } from "./recoveryCodesController.js";
import type { ViewGuard } from "./records.js";
import { canRevokeDevice, syncRetryAt, syncShownState, type SyncStatus } from "./sync.js";
import { createSyncSettings, syncSettingsReady, type SyncSettingsOptions } from "./syncController.js";
import { unlockOffers } from "./unlock.js";
import type { VaultStatus } from "./vault.js";
import { vaultNameReady } from "./vaultList.js";
import { agentDraftReducer, canRevokeWorkload, newAgentDraft, serviceOffers, workloadSeverity } from "./workloads.js";

const guard: ViewGuard = async (work) => work();

test("a question acts once on confirm and never on cancel", () => {
  const done: string[] = [];
  const c = createConfirm<string>((value) => done.push(value));
  c.ask("a");
  c.cancel();
  c.confirm();
  c.ask("b");
  c.confirm();
  c.confirm();
  assert.deepEqual([done, c.get().pending], [["b"], undefined]);
});

test("an empty token save does not clear the stored token", async () => {
  const sent: string[] = [];
  const sync = { setToken: async (token: string) => { sent.push(token); return { token_present: false }; } };
  const c = createSyncSettings({ sync, guard, words: { failed: "failed" } } as unknown as SyncSettingsOptions);
  c.setToken("  ");
  await c.saveToken();
  assert.deepEqual([sent, syncSettingsReady(c.get())], [[], { saveHost: false, saveToken: false, clearToken: false }]);
});

test("a pasted step needs its message", async () => {
  const e = createEnrollController({ workloads: { catalog: async () => [] }, vault: { list: async () => [] }, guard } as unknown as EnrollOptions);
  await e.open();
  assert.equal(e.ready(), false);
  e.type("input", "{}");
  assert.equal(e.ready(), true);
});

test("the last agent and service stay, and a service is offered only its own choices", () => {
  const agents = [newAgentDraft([])];
  assert.equal(agentDraftReducer(agents, { type: "remove_agent", agent: 0 }, []).length, 1);
  assert.equal(agentDraftReducer(agents, { type: "remove_service", agent: 0, service: 0 }, [])[0]?.services.length, 1);
  assert.deepEqual(serviceOffers({ connector: "c", itemId: "i" }, [{ id: "c", actions: ["get"] }], [{ id: "i", secret_fields: ["f"] }]), { actions: ["get"], fields: ["f"] });
  assert.deepEqual(serviceOffers({ connector: "", itemId: "" }, [], []), { actions: [], fields: [] });
});

test("what can be revoked or taken, and how a status reads", () => {
  assert.deepEqual([canRevokeDevice({ status: "active", this_device: true }), canRevokeDevice({ status: "active", this_device: false })], [false, true]);
  assert.deepEqual([canRevokeWorkload({ status: "expired" }), canRevokeWorkload({ status: "revoked" })], [true, false]);
  assert.deepEqual([canTakeCode(undefined), canTakeCode("failed"), canTakeCode({ total: 2, left: 0 }), canTakeCode({ total: 2, left: 1 })], [false, false, false, true]);
  assert.deepEqual([workloadSeverity("active"), workloadSeverity("revoked"), workloadSeverity("expired")], ["ok", "bad", "idle"]);
  const stale = { state: "stale", reasons: ["header"] } as unknown as RecoveryStatus;
  const active = { state: "active", reasons: ["header"] } as unknown as RecoveryStatus;
  assert.deepEqual([recoverySeverity(stale), recoverySeverity(active), staleReasons(stale), staleReasons(active)], ["bad", "ok", ["header"], []]);
  const waiting = { state: "idle", retry_at: 5 } as unknown as SyncStatus;
  assert.deepEqual([syncRetryAt(waiting), syncRetryAt({ ...waiting, state: "backoff" }), syncShownState({ ...waiting, state: "off" }), syncShownState(waiting)], [undefined, 5, undefined, "idle"]);
});

test("a request discloses only what its action does", () => {
  const request = { program: "p", args: ["a"], origin: "o" };
  assert.deepEqual(ownerDisclosure({ ...request, action: "run" }), { run: { program: "p", args: ["a"] } });
  assert.deepEqual(ownerDisclosure({ ...request, action: "fill" }), { page: "o" });
  assert.deepEqual(ownerDisclosure({ ...request, action: "read" }), {});
});

test("offers, names, labels and refusals", async () => {
  const none = { exists: false } as unknown as VaultStatus;
  assert.deepEqual(unlockOffers(none), { deviceInvalidated: false, joinOffered: true, restoreOffered: true });
  assert.deepEqual(unlockOffers(undefined), { deviceInvalidated: false, joinOffered: false, restoreOffered: false });
  assert.deepEqual([vaultNameReady("  "), vaultNameReady(" a ")], [false, true]);
  assert.deepEqual([sourceLabel({ title: "", record: "r" }), sourceLabel({ title: "t", record: "r" })], ["r", "t"]);
  const refusal = pairingRefusal({ burned: "gone" }, "failed");
  assert.deepEqual([refusal("burned", new Error("x")), refusal("other", new Error("code: words")), refusal("other", new Error(""))], ["gone", "Words", "failed"]);
  await assert.rejects(shellTransport(undefined, "no shell")("doctor", {}), /no shell/);
});

test("reveal keys: a new revision drops a secret and a time code but not a counter code; another item drops all", () => {
  const before = revealKeys({ id: "a", revision: 1 }), after = revealKeys({ id: "a", revision: 2 }), other = revealKeys({ id: "b", revision: 1 });
  assert.notEqual(after.secret("password"), before.secret("password"));
  assert.notEqual(after.totp, before.totp);
  assert.equal(after.hotp, before.hotp);
  for (const key of [other.secret("password"), other.totp, other.hotp]) assert.equal([before.secret("password"), before.totp, before.hotp].includes(key), false);
  assert.notEqual(before.secret("password"), before.secret("pin"));
});

test("content view: settings always, then error, loading, locked, open; only an unlocked status is unlocked", () => {
  const locked = { unlocked: false }, open = { unlocked: true };
  assert.deepEqual(contentView(true, "error", undefined), { view: "settings", unlocked: false });
  assert.deepEqual(contentView(true, "open", open), { view: "settings", unlocked: true });
  assert.deepEqual(contentView(false, "error", open), { view: "error", unlocked: true });
  assert.deepEqual(contentView(false, "loading", locked), { view: "loading", unlocked: false });
  assert.deepEqual(contentView(false, "open", undefined), { view: "loading", unlocked: false });
  assert.deepEqual(contentView(false, "locked", locked), { view: "locked", unlocked: false, status: locked });
  assert.deepEqual(contentView(false, "open", open), { view: "open", unlocked: true });
});
