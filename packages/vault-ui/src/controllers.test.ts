import { test } from "node:test";
import assert from "node:assert/strict";
import { createActivity, createKillSwitch, createPairAgent, createPrincipals, type ActivityOptions, type KillSwitchOptions, type PairAgentOptions, type PrincipalsOptions } from "./agentsController.js";
import { createApprovalCard, type ApprovalCardOptions } from "./approvalCardController.js";
import type { ApprovalRequest } from "./agents.js";
import { createBackupPanel, type BackupPanelOptions } from "./backupController.js";
import { EngineError } from "./engine.js";
import { createPlainExport, createSealedExport, type PlainExportOptions, type SealedExportOptions } from "./exportController.js";
import { MAX_DEV_FOLDERS } from "./health.js";
import { addDevFolder, createHealthView, healthRows, type HealthViewOptions } from "./healthController.js";
import { createJoinController, type JoinOptions } from "./joinController.js";
import { createPairingController, type PairingOptions } from "./pairingController.js";
import type { ViewGuard } from "./records.js";
import { classifyRecoveryRefusal, createBackupExport, createEmergencyKit, createAccessCode, createRestore, type BackupExportOptions, type EmergencyKitOptions, type AccessCodeOptions, type RestoreOptions } from "./recoveryController.js";
import { createRecoveryCodes, type RecoveryCodesOptions } from "./recoveryCodesController.js";
import type { PollHost } from "./requestQueue.js";
import { createSyncClient } from "./sync.js";
import { createSyncConflicts, createSyncDevices, createSyncSettings, createSyncStatus, type SyncConflictsOptions, type SyncDevicesOptions, type SyncSettingsOptions, type SyncStatusOptions } from "./syncController.js";
import { createTravelPanel, type TravelPanelOptions } from "./travelController.js";
import { createAccountDefaults, createDeviceUnlock, createPasswordChange, deviceUnlockAction, type AccountDefaultsOptions, type DeviceUnlockOptions, type PasswordChangeOptions } from "./vaultSettingsController.js";
import { createWorkloadList, type WorkloadListOptions } from "./workloadListController.js";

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
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const options = <T>(value: unknown): T => value as T;
const recoveryWords = { refusal: (reason: string) => (reason === "other" ? "" : reason), failed: "failed" };

test("the status is read at once and on each tick while visible, and the poll stops with the view", async () => {
  let reads = 0;
  let stopped = 0;
  let tick = () => {};
  let visible = true;
  const host: PollHost = { every: (run) => { tick = run; return () => { stopped += 1; }; }, visible: () => visible, onVisibility: () => () => {} };
  const c = createSyncStatus(options<SyncStatusOptions>({ sync: { status: async () => { reads += 1; return { state: "idle" }; }, now: refuse("offline") }, guard, words: { failed: "failed" }, pollMs: 1, host }));
  c.start();
  tick();
  visible = false;
  tick();
  await settle();
  assert.equal(reads, 2);
  await c.now();
  assert.deepEqual([c.get().notice, c.get().busy], ["failed", false]);
  c.stop();
  assert.equal(stopped, 1);
});

test("a typed sync token leaves state whether the write is accepted or refused", async () => {
  const sent: string[] = [];
  let accept = true;
  const sync = {
    status: async () => ({ host: "h", token_present: false }),
    configure: refuse("invalid"),
    setToken: async (token: string) => { sent.push(token); if (!accept) return refuse("key_store")(); return { token_present: token !== "" }; },
  };
  const c = createSyncSettings(options<SyncSettingsOptions>({ sync, guard, words: { failed: "failed" } }));
  c.start();
  await settle();
  assert.deepEqual([c.get().host, c.get().loaded], ["h", true]);
  c.setToken(" t ");
  await c.saveToken();
  assert.deepEqual([c.get().token, c.get().tokenPresent, c.get().done], ["", true, "token_stored"]);
  accept = false;
  c.setToken("u");
  await c.saveToken();
  assert.deepEqual([c.get().token, c.get().done, c.get().busy], ["", undefined, false]);
  assert.match(c.get().notice, /key_store/);
  assert.deepEqual(sent, ["t", "u"]);
});

test("resolving keeps the picked head and revoking reports the rotated keys, then each reads again", async () => {
  const calls: string[] = [];
  const conflicts = createSyncConflicts(options<SyncConflictsOptions>({
    sync: { conflicts: async () => { calls.push("conflicts"); return []; }, resolve: async (id: string, revision: string) => { calls.push(`resolve ${id} ${revision}`); } },
    guard, words: { failed: "failed" }, pollMs: 1, host: idle,
  }));
  await conflicts.resolve({ id: "i" }, { revision: "r" });
  const devices = createSyncDevices(options<SyncDevicesOptions>({
    sync: { devicesOrOff: async () => "off", revoke: async () => ({ rotated_collections: 2 }) },
    guard, words: { failed: "failed" }, pollMs: 1, host: idle,
  }));
  await devices.revoke({ id: "d" }, "typed");
  assert.deepEqual(calls, ["resolve i r", "conflicts"]);
  assert.deepEqual([devices.get().rotated, devices.get().off, devices.get().loaded, devices.get().list.length], [2, true, true, 0]);
});

test("removing a device always sends the password, and the engine's words for a missing one are shown", async () => {
  const sent: unknown[] = [];
  const client = createSyncClient(async (method: string, params?: unknown) => {
    sent.push([method, params]);
    throw new EngineError("password_required", "Enter your master password to remove this device.");
  });
  const devices = createSyncDevices(options<SyncDevicesOptions>({ sync: client, guard, words: { failed: "failed" }, host: idle }));
  await devices.revoke({ id: "d" }, "");
  assert.deepEqual(sent, [["vault.sync.revoke", { device: "d", password: "" }]]);
  assert.equal(devices.get().notice, "Enter your master password to remove this device.");
});

test("join and pairing are ready only when the step's fields are filled", () => {
  const words = { notJson: "not-json", refusal: (reason: string) => reason };
  const join = createJoinController(options<JoinOptions>({ sync: {}, words, copyText: async () => {}, onJoined: () => {}, host: idle }));
  assert.equal(join.ready(), false);
  join.type("account", "  ");
  assert.equal(join.ready(), false);
  join.type("invitation", "i");
  assert.equal(join.ready(), true);
  const pairing = createPairingController(options<PairingOptions>({ sync: {}, guard, words, copyText: async () => {}, host: idle }));
  assert.equal(pairing.ready(), false);
  pairing.setInput("{}");
  assert.equal(pairing.ready(), true);
});

test("a developer folder is added once and never past the engine's limit, and a change drops the findings", async () => {
  const full = Array.from({ length: MAX_DEV_FOLDERS }, (_, i) => `/f${i}`);
  assert.equal(addDevFolder(full, "/f0"), "present");
  assert.equal(addDevFolder(full, "/new"), "full");
  assert.deepEqual(addDevFolder(["/a"], "/b"), { folders: ["/a", "/b"] });
  const scanned: string[][] = [];
  const health = { report: refuse("x"), breachCheck: refuse("offline"), devFiles: async (folders: string[]) => { scanned.push(folders); return { findings: [] }; } };
  let next = "/a";
  const c = createHealthView(options<HealthViewOptions>({ health, guard, pickFolder: async () => next, words: { failed: "failed", scanFailed: "scan", foldersFull: "full" } }));
  await c.load();
  assert.deepEqual([c.get().error, c.get().busy], ["failed", false]);
  await c.addFolder();
  await c.scan();
  assert.deepEqual([scanned, c.get().findings], [[["/a"]], []]);
  next = "/b";
  await c.addFolder();
  assert.equal(c.get().findings, undefined);
  c.removeFolder("/a");
  assert.deepEqual(c.get().folders, ["/b"]);
});

test("health rows carry the item they report on", () => {
  const report = options<NonNullable<Parameters<typeof healthRows>[0]>>({ items: [{ item_id: "1", weak: true }, { item_id: "2", weak: true }] });
  assert.deepEqual(healthRows(report, [{ id: "1" }], "weak").map((r) => r.item?.id), ["1", undefined]);
  assert.deepEqual(healthRows(undefined, [], "all"), []);
});

test("each recovery refusal has its own reason", () => {
  const reasons = ["offline", "recovery_server_newer", "not_configured", "exists", "vault_exists", "unlock_failed", "locked"].map((code) => classifyRecoveryRefusal(new EngineError(code, code)));
  assert.deepEqual(reasons, ["offline", "server_newer", "not_configured", "exists", "vault_exists", "unlock_failed", "other"]);
  assert.equal(classifyRecoveryRefusal(new Error("offline: x")), "other");
});

test("a new recovery code is held until written down, and the status is read again after a refusal", async () => {
  let reads = 0;
  let answer = async (): Promise<unknown> => ({ code: "test-code" });
  const recovery = { status: async () => { reads += 1; return { state: "active" }; }, setup: () => answer(), rotate: () => answer() };
  const c = createAccessCode(options<AccessCodeOptions>({ recovery, guard, words: recoveryWords }));
  await c.issue(false);
  assert.equal(c.get().issued?.code, "test-code");
  c.written();
  assert.equal(c.get().issued, undefined);
  answer = refuse("offline");
  await c.issue(true);
  assert.deepEqual([c.get().notice, c.get().issued, c.get().busy, reads], ["offline", undefined, false, 2]);
});

test("the kit is read once per view and holds no secret", async () => {
  let asked = 0;
  const recovery = { kit: async () => { asked += 1; return { account: "a", generation: 1, root_device: true }; } };
  const c = createEmergencyKit(options<EmergencyKitOptions>({ recovery, guard }));
  c.start();
  await settle();
  assert.deepEqual([asked, c.get().kit?.account], [1, "a"]);
});

test("a backup export says why it was refused", async () => {
  const sent: unknown[] = [];
  const recovery = { exportBackup: async (path: string, overwrite: boolean) => { sent.push([path, overwrite]); return refuse("exists")(); } };
  const c = createBackupExport(options<BackupExportOptions>({ recovery, guard, pickPath: async () => " /out ", words: recoveryWords }));
  await c.browse();
  await c.run();
  assert.deepEqual([sent, c.get().notice, c.get().written, c.get().busy], [[["/out", false]], "exists", undefined, false]);
});

test("a restore drops the typed secrets however it ends and reports moved sync state", async () => {
  let restored = 0;
  let answer = async (): Promise<unknown> => refuse("unlock_failed")();
  const recovery = { restoreBackup: () => answer() };
  const c = createRestore(options<RestoreOptions>({ recovery, pickPath: async () => "/in", words: recoveryWords, onRestored: () => { restored += 1; } }));
  const type = () => { c.setPassword("test"); };
  await c.browse();
  type();
  assert.equal(c.ready(), true);
  await c.run();
  assert.deepEqual([c.get().password, c.get().notice, c.get().path, restored], ["", "unlock_failed", "/in", 0]);
  answer = async () => ({ old_sync_state: "moved" });
  type();
  await c.run();
  assert.deepEqual([c.get().password, c.get().done, c.get().path, c.get().notice, restored], ["", { movedOldState: true }, "", "", 1]);
});

const panel = (backup: unknown) => createBackupPanel(options<BackupPanelOptions>({
  backup, guard, pickFolder: async () => "/b", pickFile: async () => "/f",
  words: {
    ...recoveryWords, notWholeHours: "hours", notWholeKeep: "keep", saved: "saved", turnedOff: "off",
    ran: (items: number) => `ran ${items}`, missingFiles: (n: number) => `missing ${n}`, drillDone: "checked",
  },
}));

test("backup settings are checked before they are sent, and missing files are a warning", async () => {
  let configured = 0;
  const status = { configured: true, folder: "/b", every_hours: 24, keep: null };
  const c = panel({
    status: async () => status,
    configure: async () => { configured += 1; return status; },
    run: async () => ({ items: 2, attachments: 1, attachments_missing: 1, file: "f" }),
    drill: refuse("unlock_failed"),
  });
  c.setEveryHours("1.5");
  await c.save();
  assert.deepEqual([c.get().notice, configured], [{ tone: "bad", text: "hours" }, 0]);
  c.setEveryHours("24");
  await c.save();
  assert.deepEqual([c.get().notice, c.get().everyHours, c.get().keep], [{ tone: "info", text: "saved" }, "24", ""]);
  await c.runNow();
  assert.deepEqual(c.get().notice, { tone: "warn", text: "ran 2 missing 1" });
  c.setDrillPath("/f");
  c.setDrillPassword("test");
  assert.equal(c.drillReady(), true);
  await c.drill();
  assert.deepEqual([c.get().drillPassword, c.get().drillNotice], ["", { tone: "bad", text: "unlock_failed" }]);
});

test("travel sends only chosen collections still here and says what stays away", async () => {
  const left: unknown[] = [];
  const travel = {
    status: async () => ({ away: true, collections: ["b"] }),
    leave: async (folder: string, collections: string[]) => { left.push([folder, collections]); return { away: [{}], sync_state: true }; },
    back: async () => ({ returned: ["b"], away: ["c"] }),
  };
  const words = { failed: "failed", chooseOne: "choose", left: (n: number, moved: boolean) => `left ${n} ${moved}`, returned: (n: number, away: number) => `returned ${n} ${away}` };
  const c = createTravelPanel(options<TravelPanelOptions>({ travel, vault: { collections: async () => [{ id: "a", name: "A" }, { id: "b", name: "B" }] }, guard, pickFolder: async () => "/t", words }));
  await c.load();
  await c.leave();
  assert.deepEqual([c.get().notice, left], [{ tone: "bad", text: "choose" }, []]);
  c.toggle("a", true);
  c.toggle("b", true);
  await c.browse("leaveFolder");
  await c.leave();
  assert.deepEqual([left, c.get().chosen, c.get().notice], [[["/t", ["a"]]], [], { tone: "info", text: "left 1 true" }]);
  await c.browse("returnFolder");
  await c.bringBack();
  assert.deepEqual(c.get().notice, { tone: "warn", text: "returned 1 1" });
});

test("device unlock offers one action per state and reports a change only when it happened", async () => {
  assert.deepEqual((["enrolled", "available", "invalidated", "unavailable", "unsupported"] as const).map(deviceUnlockAction), ["unenroll", "enroll", "enroll", undefined, undefined]);
  let changed = 0;
  const vault = { enrollDevice: async () => ({}), unenrollDevice: refuse("locked") };
  const c = createDeviceUnlock(options<DeviceUnlockOptions>({ vault, guard, words: { failed: "failed", done: (on: boolean) => `done ${on}` }, onChanged: () => { changed += 1; } }));
  await c.toggle(true);
  assert.deepEqual([c.get().notice, changed], [{ tone: "info", text: "done true" }, 1]);
  await c.toggle(false);
  assert.deepEqual([c.get().notice, c.get().busy, changed], [undefined, false, 1]);
});

test("a password change sends nothing on a mismatch and always drops what was typed", async () => {
  const sent: string[] = [];
  let changed = 0;
  const c = createPasswordChange(options<PasswordChangeOptions>({
    vault: { changePassword: async (current: string, next: string) => { sent.push([current, next].join(" > ")); } }, guard,
    words: { failed: "failed", mismatch: "mismatch", changed: "changed" }, onChanged: () => { changed += 1; },
  }));
  c.setCurrent("old");
  c.setPassword("a");
  c.setConfirmation("b");
  await c.submit();
  assert.deepEqual([sent, c.get().password, c.get().confirmation, c.get().notice?.text], [[], "", "", "mismatch"]);
  assert.equal(c.get().current, "");
  c.setPassword("a");
  c.setConfirmation("a");
  assert.equal(c.ready(), false, "the current password is needed");
  c.setCurrent("old");
  await c.submit();
  assert.deepEqual([sent, c.get().password, c.get().notice?.text, changed, c.get().busy], [["old > a"], "", "changed", 1, false]);
});

test("account defaults are read once all three answer and saved with empty meaning none", async () => {
  const saved: unknown[] = [];
  const c = createAccountDefaults(options<AccountDefaultsOptions>({
    vault: { collections: async () => [{ id: "c" }], list: async () => [{ id: "k", kind: "card", title: "K" }] },
    defaults: { get: async () => ({ collection: "c" }), set: async (next: unknown) => { saved.push(next); return next; } },
    guard, words: { failed: "failed", saved: "saved" },
  }));
  c.start();
  await settle();
  assert.deepEqual([c.get().chosen, c.get().options?.cards], [{ collection: "c", card: "", identity: "" }, [{ id: "k", title: "K" }]]);
  c.choose("card", "k");
  await c.save();
  assert.deepEqual([saved, c.get().notice?.text], [[{ collection: "c", card: "k", identity: undefined }], "saved"]);
});

test("the stop switch reports what the engine answered, not what was asked", async () => {
  const agents = {
    grants: async () => ({ grants: [], halted: false }),
    halt: async () => ({ halted: true, stored: false }),
    resume: async () => ({ halted: true, stored: true }),
  };
  const c = createKillSwitch(options<KillSwitchOptions>({ agents, guard }));
  await c.load();
  await c.toggle(true);
  assert.deepEqual([c.get().halted, c.get().outcome], [true, "stop_not_saved"]);
  await c.toggle(false);
  assert.equal(c.get().outcome, "resume_failed");
});

test("revoking an agent reads the list again, and activity names fall back to the id", async () => {
  const calls: string[] = [];
  const agents = {
    principals: async () => { calls.push("principals"); return [{ id: "p", display_name: "Name" }]; },
    grants: async () => ({ grants: [], halted: false }),
    revoke: async (id: string) => { calls.push(`revoke ${id}`); },
    receipts: async (_id: unknown, limit: number) => { calls.push(`receipts ${limit}`); return []; },
  };
  await createPrincipals(options<PrincipalsOptions>({ agents, guard, words: { failed: "failed" } })).revoke({ id: "p" });
  const activity = createActivity(options<ActivityOptions>({ agents, guard }));
  await activity.load();
  assert.deepEqual([activity.nameOf("p"), activity.nameOf("q")], ["Name", "q"]);
  assert.deepEqual(calls, ["revoke p", "principals", "receipts 50", "principals"]);
});

test("a pairing needs the name, program and user, and words only the refusals a person can correct", async () => {
  let answer = async (): Promise<unknown> => refuse("limit")();
  const sent: unknown[] = [];
  let paired = 0;
  const c = createPairAgent(options<PairAgentOptions>({
    agents: { pair: async (input: unknown) => { sent.push(input); return answer(); } }, guard,
    words: { failed: "failed", refusal: (reason: string) => reason }, onPaired: () => { paired += 1; },
  }));
  await c.submit();
  assert.deepEqual([c.get().tried, c.missing("user"), sent.length], [true, true, 0]);
  c.type("name", " n ");
  c.type("executable", "/p");
  c.type("user", "u");
  await c.submit();
  assert.deepEqual(sent[0], { display_name: "n", harness: "", executable: "/p", user: "u" });
  assert.deepEqual([c.get().notice, paired], ["limit", 0]);
  answer = refuse("engine");
  await c.submit();
  assert.equal(c.get().notice, "failed");
  answer = async () => ({});
  await c.submit();
  assert.deepEqual([c.get().notice, c.get().busy, paired], ["", false, 1]);
});

test("a decision carries the plan shown now, and nothing is approved without both choices or with a cut request", async () => {
  const sent: unknown[] = [];
  let decided = 0;
  const c = createApprovalCard(options<ApprovalCardOptions>({ agents: { decide: async (input: unknown) => { sent.push(input); return { status: "ok" }; } }, guard, words: { failed: "failed" }, onDecided: () => { decided += 1; } }));
  const req = options<ApprovalRequest>({ request_id: "r", plan_hash: "h1", operation: "connector_call" });
  await c.approve(req);
  c.chooseDuration(900);
  await c.approve(req);
  await c.approveOnce({ ...req, once: { query: "", body: "", complete: false } });
  assert.deepEqual(sent, []);
  c.chooseUses(10);
  await c.approve({ ...req, plan_hash: "h2" });
  await c.deny(req);
  assert.deepEqual(sent, [
    { request_id: "r", plan_hash: "h2", decision: "approve", duration_seconds: 900, uses: 10 },
    { request_id: "r", plan_hash: "h1", decision: "deny" },
  ]);
  assert.equal(decided, 2);

  // Tier-2 token cap (15 min) and allowOutput default-off behavior.
  assert.equal(c.get().allowOutput, false);
  const tokenReq = options<ApprovalRequest>({ request_id: "r2", plan_hash: "h3", operation: "connector_call", checked: { tier: 2, use: "token" } });
  c.chooseDuration(3600);
  assert.equal(c.ready(tokenReq), false);
  await c.approve(tokenReq);
  assert.equal(sent.length, 2);
  c.chooseDuration(900);
  assert.equal(c.ready(tokenReq), true);
  c.setAllowOutput(true);
  await c.approve(tokenReq);
  assert.deepEqual(sent[2], { request_id: "r2", plan_hash: "h3", decision: "approve", duration_seconds: 900, uses: 10 });
  const runReq = options<ApprovalRequest>({ request_id: "r3", plan_hash: "h4", operation: "connector_call", checked: { tier: 1, use: "run" } });
  await c.approve(runReq);
  assert.deepEqual(sent[3], { request_id: "r3", plan_hash: "h4", decision: "approve", duration_seconds: 900, uses: 10, allow_output: true });
  c.choose(false);
  assert.equal(c.get().allowOutput, false);
});

test("the revocation list is shown after a revoke, hidden on toggle and copied only while shown", async () => {
  const copied: string[] = [];
  const workloads = { list: async () => ({ workloads: [], revocation_seq: 3 }), revoke: async () => ({ document: "doc" }), revocations: async () => ({ document: "current" }) };
  const c = createWorkloadList(options<WorkloadListOptions>({ workloads, guard, words: { failed: "failed" }, copyText: async (t: string) => { copied.push(t); } }));
  await c.revoke({ id: "w" });
  assert.deepEqual([c.get().document, c.get().seq], ["doc", 3]);
  await c.copy();
  await c.toggleDocument();
  await c.copy();
  assert.equal(c.get().document, undefined);
  await c.toggleDocument();
  assert.deepEqual([c.get().document, c.get().copied, copied], ["current", false, ["doc"]]);
});

test("a taken recovery code is held until hidden, and each write sends the revision shown now", async () => {
  const sent: unknown[] = [];
  const records = {
    recoveryCodes: {
      status: refuse("x"),
      take: async (id: string, revision: number) => { sent.push(["take", id, revision]); return "test-code"; },
      replace: async (id: string, revision: number, codes: string) => { sent.push(["replace", id, revision, codes]); return { total: 1, left: 1 }; },
    },
  };
  let changed = 0;
  const c = createRecoveryCodes(options<RecoveryCodesOptions>({ records, guard, explain: () => "explained", copySecret: async () => {}, words: { taken: "taken", replaced: "replaced", copied: "copied" }, onChanged: () => { changed += 1; } }));
  c.watch("i");
  await settle();
  assert.equal(c.get().status, "failed");
  c.take({ id: "i", revision: 4 });
  await settle();
  assert.deepEqual([c.get().taken, c.get().note], ["test-code", "taken"]);
  c.hide();
  assert.equal(c.get().taken, undefined);
  c.toggleEditing();
  c.setDraft("one\ntwo");
  c.save({ id: "i", revision: 5 });
  await settle();
  assert.deepEqual(sent, [["take", "i", 4], ["replace", "i", 5, "one\ntwo"]]);
  assert.deepEqual([c.get().draft, c.get().editing, c.get().note, changed], ["", false, "replaced", 2]);
});

test("an export drops its passphrase, and a plain export is written only after a yes", async () => {
  const sent: unknown[] = [];
  const migration = {
    exportSealed: async (...args: unknown[]) => { sent.push(args); return refuse("exists")(); },
    exportPlaintext: async (...args: unknown[]) => { sent.push(args); return { bytes: 1 }; },
  };
  const sealed = createSealedExport(options<SealedExportOptions>({ migration, guard, pickPath: async () => "/s" }));
  await sealed.choose();
  sealed.setPassphrase("test");
  await sealed.run();
  assert.deepEqual([sealed.get().passphrase, sealed.get().busy, sealed.get().done], ["", false, undefined]);
  const plain = createPlainExport(options<PlainExportOptions>({ migration, guard, pickPath: async () => "/p", kind: "csv" }));
  await plain.choose();
  await plain.confirm();
  plain.ask();
  plain.cancel();
  await plain.confirm();
  assert.equal(sent.length, 1);
  plain.ask();
  await plain.confirm();
  assert.deepEqual(sent, [["/s", "test", false], ["csv", "/p", false]]);
  assert.equal(plain.get().asking, false);
});
