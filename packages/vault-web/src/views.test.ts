// The page controllers over a synthetic session and a synthetic enroll client: what the item pane and form keep and drop,
// the pairing screens and gates, the passkey panel, the revoked gate, a sync pass, the worded errors and the view adapters.
import { test } from "node:test";
import assert from "node:assert/strict";
import { VaultCallError, describeVaultError } from "./client.js";
import { buildItemDraft } from "./draft.js";
import { EnrollClient } from "./enroll/client.js";
import { EnrollError, describeEnrollError, type EnrollCopy, type EnrollErrorCode, ENROLL_ERROR_CODES } from "./enroll/errors.js";
import { createPairing } from "./enroll/pairing.js";
import { createPrfPanel } from "./enroll/prf-panel.js";
import { createRevokedGate } from "./enroll/revoked-gate.js";
import { createItemEditor } from "./item-form.js";
import { createItemPane } from "./item-pane.js";
import type { VaultSession } from "./session.js";
import { createSyncPass } from "./sync-pass.js";
import type { ItemSummary } from "./types.js";
import { unlockViewSources } from "./ui-adapters.js";

const settle = () => new Promise((r) => setImmediate(r));
const item: ItemSummary = {
  id: "i1", collection: "own", kind: "card", title: "Name", username: null, origins: ["https://example.com"],
  fields: {}, secretFields: ["password", "totp"], hasCode: true, revision: "r1", updatedAt: 0,
};

function calls(answers: Record<string, unknown> = {}) {
  const log: [string, unknown][] = [];
  const call = (async (command: string, params: unknown) => {
    log.push([command, params]);
    const answer = answers[command];
    if (answer instanceof Error) throw answer;
    return answer;
  }) as unknown as VaultSession["call"];
  return { call, log };
}

test("an empty title builds nothing and an edit keeps the stored kind", () => {
  const input = { collection: "c", kind: "login" as const, title: "   ", username: "", origins: "", secrets: {} };
  assert.deepEqual(buildItemDraft(input), { ok: false });
  const edit = buildItemDraft({ ...input, title: "t", item });
  assert.ok(edit.ok);
  assert.equal(edit.draft.kind, "card");
});

test("the item form saves once with the kept secrets and drops the password, and keeps it on a failure", async () => {
  const good = calls({ save_item: item });
  const saved: ItemSummary[] = [];
  const editor = createItemEditor({ item, collection: "c", call: good.call, describe: () => "said", refusedOrigins: "bad site", onSaved: (s) => saved.push(s) });
  editor.set("kind", "note");
  assert.deepEqual([editor.getState().fields.kind, editor.getState().kindLocked], ["card", true]);
  editor.set("origins", "http://example.com");
  await editor.submit();
  assert.deepEqual([editor.getState().error, good.log.length], ["bad site", 0]);
  editor.set("origins", "https://example.com");
  editor.set("password", "synthetic");
  await editor.submit();
  assert.deepEqual([good.log.map(([c]) => c), saved.length, editor.getState().fields.password], [["save_item"], 1, ""]);
  assert.deepEqual((good.log[0]?.[1] as { keepSecrets: string[] }).keepSecrets, ["totp"]);

  const bad = calls({ save_item: new Error("no") });
  const failing = createItemEditor({ collection: "c", call: bad.call, describe: () => "said", refusedOrigins: "", onSaved: () => assert.fail() });
  await failing.submit();
  assert.equal(bad.log.length, 0);
  failing.set("title", "t");
  failing.set("password", "synthetic");
  await failing.submit();
  assert.deepEqual([failing.getState().error, failing.getState().fields.password, failing.getState().busy], ["said", "synthetic", false]);
});

test("the pane deletes only what was asked about, and moves its version after a save and a delete", async () => {
  const { call, log } = calls({ delete_item: { deleted: true } });
  const pane = createItemPane({ call, describe: () => "said" });
  await pane.remove();
  assert.equal(log.length, 0);
  pane.saved(item);
  assert.deepEqual([pane.getState().selected, pane.getState().version], ["i1", 1]);
  pane.confirmDelete(item);
  await pane.remove();
  assert.deepEqual([log, pane.getState().selected, pane.getState().mode.kind, pane.getState().version], [[["delete_item", { id: "i1" }]], undefined, "view", 2]);

  const failing = createItemPane({ call: calls({ delete_item: new Error("no") }).call, describe: () => "said" });
  failing.confirmDelete(item);
  await failing.remove();
  assert.deepEqual([failing.getState().mode.kind, failing.getState().error, failing.getState().version], ["delete", "said", 0]);
  failing.clearError();
  assert.deepEqual([failing.getState().mode.kind, failing.getState().error], ["delete", ""]);
});

const status = (step: string, error?: string) => ({ revoked: false, prf: { present: false }, pair: { step, ...(error ? { error } : {}) } });

function pairingRig(answers: Record<string, unknown>) {
  const log: string[] = [];
  const client = {
    call: async (command: string) => {
      log.push(command);
      return answers[command];
    },
    stop: () => { log.push("stop"); },
  } as unknown as Pick<EnrollClient, "call" | "stop">;
  const session = { call: calls({ unlock: { account: "a" } }).call, opened: () => { log.push("opened"); } };
  return { pairing: createPairing({ client, session, describe: String }), log };
}

test("pairing gates each screen on complete input and drops it once the step succeeds", async () => {
  const { pairing, log } = pairingRig({ pair_start: status("compare"), pair_confirm: status("ready"), pair_finish: status("joined"), status: status("ready") });
  assert.deepEqual([pairing.getState().screen, pairing.getState().ready], ["start", false]);
  pairing.set("invitation", "  ");
  await pairing.submit();
  assert.equal(log.length, 0);
  pairing.set("invitation", "invite");
  await pairing.submit();
  assert.deepEqual([pairing.getState().screen, pairing.getState().fields.invitation], ["compare", ""]);
  pairing.set("code", "12345");
  assert.equal(pairing.getState().ready, false);
  pairing.set("code", "123 456");
  await pairing.submit();
  assert.deepEqual([pairing.getState().screen, pairing.getState().fields.code], ["ready", ""]);
  pairing.set("password", "pw");
  assert.equal(pairing.getState().ready, false);
  pairing.set("secretKey", "key");
  await pairing.submit();
  assert.deepEqual([pairing.getState().fields.password, pairing.getState().fields.secretKey], ["", ""]);
  assert.deepEqual(log.slice(-2), ["opened", "stop"]);
});

test("a failed step with no pairing error shows the start form, and leaving drops the fields and the worker", async () => {
  for (const [error, screen] of [[undefined, "start"], ["pair_burned", "failed"]] as const) {
    const { pairing, log } = pairingRig({ pair_start: status("failed", error) });
    pairing.set("invitation", "invite");
    await pairing.submit();
    assert.equal(pairing.getState().screen, screen);
    pairing.set("password", "pw");
    pairing.leave();
    assert.deepEqual([pairing.getState().fields.password, log.at(-1)], ["", "stop"]);
  }
});

test("the passkey panel offers nothing unless wired, drops the secrets on acceptance and words an unsupported browser", async () => {
  const log: string[] = [];
  const client = { call: async (command: string) => { log.push(command); return status("idle"); } } as unknown as Pick<EnrollClient, "call">;
  const off = createPrfPanel({ client, wired: false, webauthn: () => true, describe: () => "said", unsupportedMessage: "cannot" });
  off.ask();
  assert.deepEqual([off.getState().available, off.getState().asking], [false, false]);

  const unsupported = createPrfPanel({
    client, wired: true, webauthn: () => true, describe: () => "said", unsupportedMessage: "cannot",
    enroll: async (steps) => { steps.accepted?.(); throw new EnrollError("unsupported"); },
  });
  unsupported.ask();
  unsupported.set("password", "pw");
  await unsupported.enable();
  assert.equal(log.length, 0);
  unsupported.set("secretKey", "key");
  await unsupported.enable();
  assert.deepEqual([unsupported.getState().error, unsupported.getState().fields, unsupported.getState().busy], ["cannot", { password: "", secretKey: "" }, false]);
  unsupported.watch()();
  await settle();
  assert.deepEqual(log, ["status", "prf_abort"]);
});

test("the revoked gate follows status and revocation, and reloads only after the acknowledgement", async () => {
  for (const acknowledged of [true, false]) {
    const log: string[] = [];
    const client = {
      call: async (command: string) => {
        log.push(command);
        if (command === "ack_revoked" && !acknowledged) throw new Error("no");
        return { revoked: command === "status" };
      },
      stop: () => { log.push("stop"); },
    } as unknown as Pick<EnrollClient, "call" | "stop">;
    const gate = createRevokedGate({ client, revocation: { onRevoked: () => () => { log.push("off"); } }, reload: () => { log.push("reload"); } });
    const stop = gate.watch();
    await settle();
    assert.equal(gate.getState().revoked, true);
    await gate.setUpAgain();
    stop();
    assert.deepEqual(log, acknowledged ? ["status", "ack_revoked", "stop", "reload", "off"] : ["status", "ack_revoked", "off"]);
  }
});

test("a sync pass reports its outcome, or the worded error it threw", async () => {
  const revocation = { reconcilePass: async () => "unchecked" as const, serverSaysRevoked: async () => "unverified" as const };
  const done = createSyncPass({ pass: async () => ({ status: { code: "ok" }, serverRefused: false, roster: null }), revocation, lock: () => assert.fail(), describe: () => "said" });
  await done.run();
  assert.deepEqual(done.getState(), { busy: false, outcome: "done", error: "" });
  const threw = createSyncPass({ pass: async () => { throw new Error("no"); }, revocation, lock: () => assert.fail(), describe: () => "said" });
  await threw.run();
  assert.deepEqual(threw.getState(), { busy: false, outcome: undefined, error: "said" });
});

test("vault and enroll errors are worded from the app's copy", () => {
  const vault = describeVaultError({ generic: "g", wrong: "w", kdfUnsupported: "k", memory: "m", storageBlocked: "s", locked: "l" });
  for (const [code, words] of [["unlock_failed", "w"], ["kdf_unsupported", "k"], ["memory", "m"], ["unavailable", "s"], ["blocked", "s"], ["locked", "l"], ["sync", "as sent"]] as const) {
    assert.equal(vault(new VaultCallError(code, "as sent")), words);
  }
  assert.equal(vault(new Error("x")), "g");
  const codes = Object.fromEntries(ENROLL_ERROR_CODES.map((c) => [c, `code:${c}`])) as Record<EnrollErrorCode, string>;
  const copy: EnrollCopy = { codes, storageUnavailable: "u", storageBlocked: "b", workerUnavailable: "", hasVault: "", invitationInvalid: "", noVault: "" };
  const enroll = describeEnrollError(copy, vault);
  assert.equal(enroll(new EnrollError("relay")), "code:relay");
  assert.equal(enroll({ code: "expired" }), "code:expired");
  assert.equal(enroll({ code: "invalid", message: "an exact case" }), "an exact case");
  assert.equal(enroll({ code: "invalid", message: "x".repeat(201) }), "code:invalid");
  assert.equal(enroll({ code: "blocked" }), "b");
  assert.equal(enroll({ code: "unavailable" }), "u");
  assert.equal(enroll(new Error("x")), "code:internal");
  assert.equal(enroll(new VaultCallError("memory", "")), "m");
});

test("the enroll client stops when its page is hidden", () => {
  let hide: (() => void) | undefined;
  let terminated = 0;
  const client = new EnrollClient({
    createWorker: () => ({ addEventListener: () => {}, terminate: () => { terminated++; } }) as unknown as Worker,
    copy: { codes: { cancelled: "c" } as Record<EnrollErrorCode, string>, workerUnavailable: "" },
    page: { addEventListener: (_type, listener) => { hide = listener; } },
  });
  void client.call("status", {}).catch(() => undefined);
  hide?.();
  assert.equal(terminated, 1);
});

test("the unlock sources keep a refusal's code under the app's sentence, and open a new vault on acknowledgement only", async () => {
  const log: string[] = [];
  const session = {
    call: calls({ enroll: { account: "a", kit: "k" } }).call,
    unlock: async () => { throw new VaultCallError("secret_key_needed", "raw"); },
    opened: (account: string | undefined) => { log.push(`opened:${account}`); },
  };
  const sources = unlockViewSources(session, { creating: false, describe: () => "Said" });
  assert.equal(sources.needKey, true);
  assert.equal(sources.keepTypedOnFailure, true);
  await assert.rejects(sources.vault.unlock("pw"), { message: "Said", code: "secret_key_needed" });
  sources.onUnlocked();
  assert.deepEqual(log, []);
  assert.deepEqual(await sources.vault.create("pw"), { account: "a", secret_key: "k" });
  sources.onUnlocked();
  sources.onUnlocked();
  assert.deepEqual(log, ["opened:a"]);
});

test("a sync pass given the session's call sends its sync command", async () => {
  const revocation = { reconcilePass: async () => "unchecked" as const, serverSaysRevoked: async () => "unverified" as const };
  const { call, log } = calls({ "sync.pass": { status: { code: "ok" }, serverRefused: false, roster: null } });
  const sync = createSyncPass({ call, revocation, lock: () => assert.fail(), describe: () => "said" });
  await sync.run();
  assert.deepEqual([sync.getState().outcome, log], ["done", [["sync.pass", {}]]]);
});
