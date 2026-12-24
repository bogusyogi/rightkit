import { test } from "node:test";
import assert from "node:assert/strict";
import "./client_core.js";

test("live text does not move the resume position", () => {
  const { streamChanges } = globalThis.createAgentWebClient({});
  const view = { lastSeq: 4, live: true, liveReasoning: false, tool: () => null };
  const moved = (event) => streamChanges(view, event).some((change) => change.type === "seq");
  for (const $kind of ["assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed", "streamResyncRequired"]) {
    assert.equal(moved({ $kind, seq: 5 }), false, $kind);
  }
  assert.equal(moved({ $kind: "toolCallStarted", seq: 5 }), true);
});

const core = () => globalThis.createAgentWebClient({});

test("a guest writes nothing, stops nothing and lists no sessions", async () => {
  const { canWrite, canStop, listSessions } = core();
  assert.equal(canWrite(null), true);
  assert.equal(canWrite({ canApprove: true }), false);
  assert.equal(canStop(null, true), true);
  assert.equal(canStop(null, false), false);
  assert.equal(canStop({}, true), false);
  assert.equal(await listSessions({}), null);
});

test("a card takes its first outcome only", () => {
  const { settleFirst } = core();
  const card = {};
  assert.equal(settleFirst(card), true);
  assert.equal(settleFirst(card), false);
  assert.equal(settleFirst(undefined), false);
});

test("the folder field keeps what is there, else takes the first listed folder", () => {
  const { defaultWorkspace } = core();
  const rows = [{ workspaceRoot: "" }, { workspaceRoot: "/a" }, { workspaceRoot: "/b" }];
  assert.equal(defaultWorkspace("/typed", rows), "/typed");
  assert.equal(defaultWorkspace("", rows), "/a");
  assert.equal(defaultWorkspace("", []), "");
});

test("usage leaves out what was not reported", () => {
  const { usageParts } = core();
  const words = (percent) => percent + "%";
  assert.deepEqual(usageParts({ costUsd: 0.5, contextPercent: 12.34 }, words), ["$0.5000", "12.3%"]);
  assert.deepEqual(usageParts({ costUsd: null, contextPercent: null }, words), []);
});

test("slash commands check the mode and need a session to fork or compact", async () => {
  const { runSlash } = core();
  const commands = { mode: "", fork: "", compact: "" };
  const calls = [];
  const host = {
    session: () => null,
    modes: () => ["", "plan", "ask"],
    usage: (name) => calls.push("usage " + name),
    setMode: async (mode) => calls.push("set " + mode),
    done: (name) => calls.push("done " + name),
    failed: (name) => calls.push("failed " + name),
  };
  for (const text of ["/mode", "/mode bypass", "/mode ask", "/fork", "/compact"]) assert.equal(await runSlash(text, commands, host), true, text);
  assert.equal(await runSlash("/unknown", commands, host), false);
  assert.deepEqual(calls, ["usage mode", "usage mode", "set ask"]);
});
