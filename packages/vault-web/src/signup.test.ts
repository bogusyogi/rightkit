// The pump only: each request the machine asks for is sent once and its answer goes to the matching method. The rules are
// tested in Rust (`signup_tests.rs`); the machine here stands in for it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { accountHttp, driveSignUp, recoverBindSession, recoverOpenVault, signInSession, type SignInMachineHandle, type RecoveryMachineHandle, type SignUpMachineHandle } from "./signup.js";

test("a request is carried to its answer method and a redirect is passed back", async () => {
  const view = { stage: "provisioning" };
  const reply = (effect: object) => JSON.stringify({ view, checkpoint: "c", effect });
  const called: unknown[][] = [];
  const machine = {
    connect: () => reply({ kind: "sign_in", url: "https://a.example/login", body: "{}" }),
    signInAnswer: (status: number, body: string) => { called.push(["signInAnswer", status, body]); return reply({ kind: "redirect", url: "https://cf.example", tabKey: "k", sealed: "s" }); },
  } as unknown as SignUpMachineHandle;
  const out = await driveSignUp(machine, { kind: "connect" }, async (url) => { called.push(["http", url]); return { status: 200, body: "ok" }; }, () => 1);
  assert.deepEqual(called, [["http", "https://a.example/login"], ["signInAnswer", 200, "ok"]]);
  assert.deepEqual(out.redirect, { url: "https://cf.example", tabKey: "k", sealed: "s" });
  assert.equal(out.forgetRedirect, false);
});

test("recoverOpenVault only pumps Rust-driven beginOpen/stepOpen requests without TS step sequencing", async () => {
  const log: unknown[][] = [];
  let steps = 0;
  const machine = {
    beginOpenWithCode: (code: string, pw: string) => {
      log.push(["begin", code, pw]);
      return JSON.stringify({ done: false, request: { url: "https://w.example/v2/auth/header", bearer: "rt", body: "" } });
    },
    stepOpen: (status: number, body: string) => {
      log.push(["step", status, body]);
      steps += 1;
      if (steps === 1) {
        return JSON.stringify({ done: false, request: { url: "https://w.example/v2/auth/recover", bearer: "rt", body: "{}" } });
      }
      return JSON.stringify({ done: true });
    },
  } as unknown as RecoveryMachineHandle;
  await recoverOpenVault(machine, { method: "code", secret: "RPR1-TEST" }, "new-master-pass",async (url, body, bearer) => {
    log.push(["http", url, body, bearer]);
    return { status: 200, body: `ans-${steps}` };
  });
  assert.deepEqual(log, [
    ["begin", "RPR1-TEST", "new-master-pass"],
    ["http", "https://w.example/v2/auth/header", "", "rt"],
    ["step", 200, "ans-0"],
    ["http", "https://w.example/v2/auth/recover", "{}", "rt"],
    ["step", 200, "ans-1"],
  ]);
});

test("the account site's cookie goes only with the request the core marks", async () => {
  const sent: unknown[] = [];
  const real = globalThis.fetch;
  globalThis.fetch = (async (_url: string, init: RequestInit) => { sent.push(init.credentials); return new Response("{}"); }) as typeof fetch;
  try {
    const machine = {
      sessionRequest: () => JSON.stringify({ url: "https://a.example/session", bearer: null, body: "{}", withSession: true }),
      sessionAnswer: () => JSON.stringify({ state: "signed_out", email: null, syncAddress: null }),
    } as unknown as SignInMachineHandle;
    assert.equal((await signInSession(machine, accountHttp)).state, "signed_out");
    await accountHttp("https://w.example/v2/auth/prove", "{}", "ticket");
  } finally {
    globalThis.fetch = real;
  }
  assert.deepEqual(sent, ["include", "omit"]);
});

test("moving a vault to the signed-in person sends the cookie and reads its own answer", async () => {
  const log: unknown[][] = [];
  const machine = {
    bindSessionRequest: () => JSON.stringify({ url: "https://a.example/login/bind", bearer: null, body: "{}", withSession: true }),
    bindSessionAnswer: (status: number, body: string) => { log.push(["bindSessionAnswer", status, body]); return JSON.stringify({ syncAddress: "https://w.example" }); },
  } as unknown as RecoveryMachineHandle;
  const moved = await recoverBindSession(machine, async (url, _body, bearer, withSession) => {
    log.push(["http", url, bearer, withSession]);
    return { status: 200, body: "ok" };
  });
  assert.equal(moved.syncAddress, "https://w.example");
  assert.deepEqual(log, [["http", "https://a.example/login/bind", undefined, true], ["bindSessionAnswer", 200, "ok"]]);
});
