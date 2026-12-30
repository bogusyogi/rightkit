import assert from "node:assert/strict";
import { test } from "node:test";
import { createAccountForm } from "./accountController.js";
import { EngineError } from "./engine.js";

// The engine is what decides; this stands in for its answers only.
function engine(refuse?: string) {
  const calls: string[] = [];
  const answer = async (name: string) => {
    calls.push(name);
    if (refuse && calls.length === 1) throw new EngineError(refuse, "refused");
    return { account: "made-up-account" };
  };
  return { calls, vault: { accountCreate: () => answer("create"), accountSignIn: () => answer("signIn"), unlock: () => answer("unlock") } };
}

const fill = (form: ReturnType<typeof createAccountForm>) => {
  form.type("email", "ward-dev@example.com");
  form.type("accountPassword", "made-up account words");
  form.type("password", "made-up master words");
  form.type("confirm", "made-up master words");
};

test("signing in unlocks what it wrote and drops what was typed", async () => {
  const { calls, vault } = engine();
  let opened = 0;
  const form = createAccountForm({ vault, onUnlocked: () => { opened += 1; } });
  fill(form);
  await form.signIn();
  assert.deepEqual(calls, ["signIn", "unlock"]);
  assert.equal(opened, 1);
  assert.equal(form.getState().password, "");
});

test("a wanted code is asked for and the typed values stay; two differing passwords make no call", async () => {
  const { calls, vault } = engine("totp_required");
  const form = createAccountForm({ vault, onUnlocked: () => {} });
  fill(form);
  await form.signIn();
  assert.equal(form.getState().codeWanted, true);
  assert.equal(form.getState().password, "made-up master words");
  form.type("confirm", "something else");
  await form.create();
  assert.equal(form.getState().refusal, "mismatch");
  assert.deepEqual(calls, ["signIn"]);
});
