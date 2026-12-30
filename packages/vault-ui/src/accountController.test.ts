import assert from "node:assert/strict";
import { test } from "node:test";
import { createAccountForm } from "./accountController.js";
import { EngineError } from "./engine.js";

const PAGE = "https://ward.example.test/sign-in/app";

/** The engine is what decides; this stands in for its answers only. */
function engine(refuse: Record<string, string> = {}) {
  const calls: string[] = [];
  const answer = async <T>(name: string, value: T): Promise<T> => {
    calls.push(name);
    const code = refuse[name];
    if (code !== undefined) throw new EngineError(code, "refused");
    return value;
  };
  return {
    calls,
    refuse,
    vault: {
      accountBrowserBegin: (isNew?: boolean) => answer(isNew ? "begin new" : "begin", { page: PAGE }),
      accountBrowserFinish: () => answer("finish", { account: "made-up-account" }),
      accountBrowserOpen: () => answer("open", { account: "made-up-account" }),
      accountBrowserCancel: () => answer("cancel", {}),
      accountResetPage: () => answer("reset page", { page: "https://ward.example.test/start" }),
      unlock: () => answer("unlock", {}),
    },
  };
}

test("the browser comes first, then the master password, which is dropped once the vault is open", async () => {
  const { calls, vault } = engine();
  let unlocked = 0;
  const form = createAccountForm({ vault, open: (page) => { calls.push(page); }, onUnlocked: () => { unlocked += 1; } });
  await form.start(true);
  assert.deepEqual(form.getState(), { password: "", step: "password", refusal: undefined });
  await form.open();
  form.type("made-up master words");
  await form.open();
  assert.deepEqual(calls, ["begin new", PAGE, "finish", "open", "unlock"], "an empty password asks nothing");
  assert.equal(unlocked, 1);
  assert.equal(form.getState().password, "");
});

test("a wrong master password is tried again here, and a sign-in that ran out goes back to the start", async () => {
  const { calls, refuse, vault } = engine({ open: "login_refused" });
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => assert.fail("nothing was unlocked") });
  await form.start();
  form.type("not the one");
  await form.open();
  assert.deepEqual(form.getState(), { password: "", step: "password", refusal: "login_refused" });
  refuse["open"] = "signed_out";
  form.type("made-up master words");
  await form.open();
  assert.deepEqual(form.getState(), { password: "", step: "start", refusal: "signed_out" });
  assert.equal(calls.filter((c) => c === "begin").length, 1, "the browser was opened once");
});

test("an account without a vault says so before a master password is asked for", async () => {
  const { vault } = engine({ finish: "no_vault" });
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => undefined });
  await form.start();
  assert.deepEqual(form.getState(), { password: "", step: "start", refusal: "no_vault" });
});

test("starting again or leaving silences the wait before it", async () => {
  const ends: Array<(e: Error) => void> = [];
  const comes: Array<(answer: { account: string }) => void> = [];
  let cancels = 0;
  const vault = {
    accountBrowserBegin: async () => ({ page: PAGE }),
    accountBrowserFinish: () => new Promise<{ account: string }>((resolve, reject) => { comes.push(resolve); ends.push(reject); }),
    accountBrowserOpen: async () => ({ account: "a" }),
    accountBrowserCancel: async () => { cancels += 1; },
    accountResetPage: async () => ({ page: PAGE }),
    unlock: async () => undefined,
  };
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => undefined });
  const settle = () => new Promise((resolve) => { setImmediate(resolve); });
  const first = form.start();
  await settle();
  const second = form.start();
  await settle();
  ends[0]?.(new EngineError("browser", "ended"));
  await first;
  assert.equal(form.getState().step, "browser");
  form.cancel();
  assert.equal(cancels, 1, "the engine stops waiting too");
  // The browser comes back after the person left: no password is asked for.
  comes[1]?.({ account: "late" });
  await second;
  assert.deepEqual(form.getState(), { password: "", step: "start", refusal: undefined });
});

test("a vault that is here but does not open leaves this form for the locked screen", async () => {
  const cases: Array<Record<string, string>> = [{ unlock: "locked" }, { open: "exists" }];
  for (const refuse of cases) {
    const { vault } = engine(refuse);
    let read = 0;
    const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => { read += 1; } });
    await form.start();
    form.type("made-up master words");
    await form.open();
    assert.equal(read, 1);
    assert.equal(form.getState().step, "start");
  }
});

test("leaving before the page is known opens no browser", async () => {
  const { calls, vault } = engine();
  const form = createAccountForm({ vault, open: (page) => { calls.push(page); }, onUnlocked: () => undefined });
  const going = form.start();
  form.cancel();
  await going;
  assert.ok(!calls.includes(PAGE));
});

test("a try that fails after the person left does not bring the password back", async () => {
  const { vault } = engine();
  let fail: (e: Error) => void = () => undefined;
  const form = createAccountForm({
    vault: { ...vault, accountBrowserOpen: () => new Promise((_, reject) => { fail = reject; }) },
    open: () => undefined,
    onUnlocked: () => undefined,
  });
  await form.start();
  form.type("made-up master words");
  const opening = form.open();
  form.cancel();
  fail(new EngineError("wrong_password", "no"));
  await opening;
  assert.equal(form.getState().step, "start");
  assert.equal(form.getState().refusal, undefined);
});

test("a forgotten password: the reset page, the sign-in, the new password, and no second unlock", async () => {
  const { calls, refuse, vault } = engine({ open: "login_refused" });
  let unlocked = 0;
  const form = createAccountForm({ vault, open: (page) => { calls.push(page); }, onUnlocked: () => { unlocked += 1; } });
  await form.resetPassword();
  assert.equal(form.getState().step, "reset");
  await form.haveNewPassword();
  form.type("made-up new words");
  await form.open();
  assert.deepEqual(form.getState(), { password: "", step: "password", refusal: "login_refused" });
  delete refuse.open;
  form.type("made-up new words");
  await form.open();
  assert.deepEqual(calls, ["reset page", "https://ward.example.test/start", "begin", PAGE, "finish", "open", "open"]);
  assert.equal(unlocked, 1);
  assert.equal(form.getState().step, "start");
});

test("a sign-in for another account waits for a new try on the reset step", async () => {
  const { vault } = engine({ finish: "other_account" });
  const form = createAccountForm({ vault, open: () => undefined, onUnlocked: () => assert.fail("nothing was unlocked") });
  await form.haveNewPassword();
  assert.deepEqual(form.getState(), { password: "", step: "reset", refusal: "other_account" });
});

test("an open that succeeds after the person left changes nothing", async () => {
  for (const forgot of [false, true]) {
    const { calls, vault } = engine();
    let done: (answer: { account: string }) => void = () => undefined;
    const form = createAccountForm({
      vault: { ...vault, accountBrowserOpen: () => new Promise<{ account: string }>((resolve) => { done = resolve; }) },
      open: () => undefined,
      onUnlocked: () => assert.fail("the person had left"),
    });
    await (forgot ? form.haveNewPassword() : form.start());
    form.type("made-up master words");
    const opening = form.open();
    form.cancel();
    done({ account: "made-up-account" });
    await opening;
    assert.deepEqual(form.getState(), { password: "", step: "start", refusal: undefined });
    assert.ok(!calls.includes("unlock"));
  }
});

test("asking for the reset page leaves a sign-in that is still waiting", async () => {
  const { calls, vault } = engine();
  const form = createAccountForm({
    vault: { ...vault, accountBrowserFinish: () => new Promise<{ account: string }>(() => undefined) },
    open: () => undefined,
    onUnlocked: () => undefined,
  });
  void form.haveNewPassword();
  await new Promise((resolve) => { setImmediate(resolve); });
  await form.resetPassword();
  assert.equal(calls.filter((call) => call === "cancel").length, 1);
  assert.equal(form.getState().step, "reset");
});
