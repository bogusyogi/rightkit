import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { runCommand } from "@rightkit/agent-ui-core/lib/daemon";
import { parseToolList } from "@rightkit/agent-ui-core/lib/utils";

const config = { url: "http://127.0.0.1:5057", token: "fake-token" };
const realFetch = globalThis.fetch;
let answers;
let done;

beforeEach(() => {
  answers = {};
  done = [];
  globalThis.fetch = async (url) => answers[new URL(url).pathname]();
});
afterEach(() => {
  globalThis.fetch = realFetch;
});

const note = (name) => async (...args) => {
  done.push([name, ...args]);
};
const handlers = { clearChat: note("clear"), compact: note("compact"), submitMessage: note("submit"), conductGoal: note("goal") };
const run = (action, output = "text") => {
  answers["/commands/execute"] = () => Response.json({ success: true, action, output });
  return runCommand(config, "s1", "/x", handlers);
};

test("a tool list is split on spaces and commas", () => {
  assert.deepEqual(parseToolList(" read, write\n bash,,"), ["read", "write", "bash"]);
});

test("a command's action is carried out in both of its wire shapes", async () => {
  await run("compact_context");
  await run({ clear_chat: null });
  await run({ submit_message: " go on " });
  await run({ conduct_goal: " map it " });
  await run({ submit_message: "  " });
  await run("list_sessions");
  assert.deepEqual(done, [["compact"], ["clear"], ["submit", "go on"], ["goal", "map it"]]);
});

test("output is shown unless the action already shows the result", async () => {
  assert.equal((await run("none")).output, "text");
  assert.equal((await run("none", " \n")).output, null);
  assert.equal((await run("clear_chat")).output, null);
  assert.equal((await run({ submit_message: "go" })).output, null);
});

test("a failed action fails the command", async () => {
  answers["/commands/execute"] = () => Response.json({ success: true, action: "compact_context", output: "" });
  const compact = () => Promise.reject(new Error("refused"));
  await assert.rejects(runCommand(config, "s1", "/compact", { ...handlers, compact }), /refused/);
});
