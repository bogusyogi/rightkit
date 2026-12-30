import assert from "node:assert/strict";
import { test } from "node:test";
import { createAccountForm } from "./accountController.js";
import { EngineError } from "./engine.js";

const PAGE = "https://ward.example.test/sign-in/app";

/** The engine is what decides; this stands in for its answers only. */
function engine(refuseAt?: string) {
  const calls: string[] = [];
  const answer = async <T>(name: string, value: T): Promise<T> => {
    calls.push(name);
    if (name === refuseAt) throw new EngineError("login_refused", "refused");
    return value;
  };
  return {
    calls,
    vault: {
      accountBrowserBegin: () => answer("begin", { page: PAGE }),
      accountBrowserFinish: () => answer("finish", { account: "made-up-account" }),
      unlock: () => answer("unlock", {}),
    },
  };
}

test("the browser is opened after the engine listens, and the vault is unlocked and the password dropped", async () => {
  const { calls, vault } = engine();
  let opened = 0;
  const form = createAccountForm({ vault, open: (page) => { calls.push(page); }, onUnlocked: () => { opened += 1; } });
  form.type("made-up master words");
  await form.signIn();
  assert.deepEqual(calls, ["begin", PAGE, "finish", "unlock"]);
  assert.equal(opened, 1);
  assert.equal(form.getState().password, "");
});

test("a refusal keeps what was typed and gives the engine's code", async () => {
  const { vault } = engine("finish");
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => assert.fail("nothing was unlocked") });
  form.type("made-up master words");
  await form.signIn();
  assert.deepEqual(form.getState(), { password: "made-up master words", step: "form", refusal: "login_refused" });
});

test("pressing again starts over, and the end of the first says nothing", async () => {
  let refuseFirst = (_: Error): void => undefined;
  let waits = 0;
  const vault = {
    accountBrowserBegin: async () => ({ page: PAGE }),
    accountBrowserFinish: () => {
      waits += 1;
      return waits === 1 ? new Promise<never>((_, reject) => { refuseFirst = reject; }) : new Promise<never>(() => undefined);
    },
    unlock: async () => undefined,
  };
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => undefined });
  const first = form.signIn();
  await new Promise((resolve) => { setImmediate(resolve); });
  void form.signIn();
  await new Promise((resolve) => { setImmediate(resolve); });
  assert.equal(waits, 2);
  refuseFirst(new EngineError("browser", "ended"));
  await first;
  assert.deepEqual(form.getState(), { password: "", step: "browser", refusal: undefined });
});
