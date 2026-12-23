// One secret field, a code read on request, a password-only generator and an unlock that always asks for the Secret Key.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createGenerator, type GeneratorSettings } from "./generator.js";
import type { ViewGuard } from "./records.js";
import { createSecretReveal } from "./reveal.js";
import { createTotpReveal } from "./totp.js";
import { createUnlock } from "./unlock.js";

const settle = () => new Promise((r) => setImmediate(r));
const guard: ViewGuard = async (work, fail) => {
  try {
    return await work();
  } catch (e) {
    fail?.((e as Error).message);
    return undefined;
  }
};

test("a secret field reads for each reveal and copy, and words a browser refusal apart from a read refusal", async () => {
  let reads = 0;
  let refuse: Error | undefined;
  const field = createSecretReveal({
    load: async () => { reads++; return "synthetic"; },
    copySecret: async (load) => { await load(); if (refuse) throw refuse; },
    describe: () => "said",
    copyFailed: "no copy",
  });
  const seen: string[] = [];
  await field.reveal(async (load) => { seen.push(await load()); });
  await field.copy();
  assert.deepEqual([reads, seen, field.getState()], [2, ["synthetic"], { copied: true, error: "" }]);
  refuse = new DOMException("x", "NotAllowedError");
  await field.copy();
  assert.deepEqual(field.getState(), { copied: false, error: "no copy" });
  refuse = new Error("locked");
  await field.copy();
  assert.equal(field.getState().error, "said");
});

test("a code is read only when asked for and is dropped on hide", async () => {
  let reads = 0;
  const code = createTotpReveal(async () => { reads++; return { code: "000000", valid_for_seconds: 30, period: 30 }; }, guard);
  assert.equal(reads, 0);
  code.show();
  code.show();
  await settle();
  assert.deepEqual([reads, code.getState().shown, code.getState().code], [1, true, "000000"]);
  code.hide();
  assert.deepEqual(code.getState(), { shown: false, code: undefined, secondsLeft: 0, failed: false, error: "" });
});

test("a refused code read shows nothing", async () => {
  const code = createTotpReveal(async () => { throw new Error("no"); }, guard);
  code.show();
  await settle();
  assert.deepEqual(code.getState(), { shown: false, code: undefined, secondsLeft: 0, failed: true, error: "no" });
});

test("keepTypedOnFailure keeps what was typed for a refused unlock or create, and drops it on success", async () => {
  for (const creating of [false, true]) {
    let refuse: Error | undefined = new Error("Said");
    const answer = async () => { if (refuse) throw refuse; return { account: "a", secret_key: "k" }; };
    const unlock = createUnlock({
      vault: { create: answer, unlock: answer, unlockDevice: answer },
      needKey: !creating,
      keepTypedOnFailure: true,
      onUnlocked: () => {},
    });
    const typed = () => [unlock.getState().password, unlock.getState().confirm, unlock.getState().secretKey];
    unlock.setPassword("pw");
    unlock.setConfirm("pw");
    unlock.setSecretKey("key");
    await unlock.submit(creating);
    assert.deepEqual([unlock.getState().error, typed()], [{ reason: "other", message: "Said" }, ["pw", "pw", "key"]]);
    refuse = undefined;
    await unlock.submit(creating);
    assert.deepEqual(typed(), ["", "", ""]);
  }
});

test("a generator with no store and no other modes copies passwords and keeps nothing", async () => {
  const copied: string[] = [];
  const initial: GeneratorSettings = { mode: "password", length: 24, lower: true, upper: true, digits: true, symbols: true, words: 0, separator: "", capitalize: false, addDigit: false, style: "words" as GeneratorSettings["style"] };
  const generator = createGenerator(
    { vault: { generate: async () => "synthetic" }, guard, copySecret: async (value) => { copied.push(value); }, initial },
    { hideValue: () => {}, hideKept: () => {}, showKept: () => assert.fail() },
  );
  const stop = generator.start();
  await settle();
  generator.copy();
  generator.keep();
  await settle();
  assert.deepEqual([copied, generator.getState().keptValues, generator.getState().note, generator.getState().error], [["synthetic"], undefined, "copiedSecret", undefined]);
  stop();
  assert.equal(generator.getState().generated, undefined);
});

test("needKey overrides the status, and a refusal is read by its code", async () => {
  const refusal = Object.assign(new Error("Wrong"), { code: "unlock_failed" });
  const unlock = createUnlock({
    vault: { create: async () => assert.fail(), unlock: async () => { throw refusal; }, unlockDevice: async () => assert.fail() },
    needKey: true,
    onUnlocked: () => assert.fail(),
  });
  assert.equal(unlock.getState().needKey, true);
  unlock.setPassword("pw");
  await unlock.submit(false);
  assert.deepEqual([unlock.getState().error, unlock.getState().password], [{ reason: "wrong" }, ""]);
});
