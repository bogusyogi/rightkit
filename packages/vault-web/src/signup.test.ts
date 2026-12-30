// The pump only: each request the machine asks for is sent once and its answer goes to the matching method. The rules are
// tested in Rust (`signup_tests.rs`); the machine here stands in for it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { driveSignUp, type SignUpMachineHandle } from "./signup.js";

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
