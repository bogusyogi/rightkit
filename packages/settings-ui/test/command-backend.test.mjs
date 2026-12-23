import { test } from "node:test";
import assert from "node:assert/strict";
import { createCommandSettingsBackend } from "../dist/command-backend.js";
import { RevisionConflict } from "../dist/backends.js";
import { createProviderKeysPort, createVocabularyPort } from "../dist/command-ports.js";

const appearance = {
  storedKey: "app_theme",
  toShell: (stored) => (stored === "paper" ? "light" : stored === "auto" ? "system" : "dark"),
  fromShell: (choice) => (choice === "light" ? "paper" : choice === "system" ? "auto" : "coal"),
  invalidMessage: "bad appearance",
};

function recorder(reply) {
  const calls = [];
  const invoke = async (command, args) => {
    calls.push([command, args]);
    return reply(command, args);
  };
  return { calls, invoke };
}

test("loads and patches through the named commands, mapping the appearance choice", async () => {
  const events = [];
  globalThis.window = { dispatchEvent: (event) => events.push(event) };
  const { calls, invoke } = recorder(() => ({ values: { app_theme: "auto" }, revision: "r1" }));
  const backend = createCommandSettingsBackend({ invoke, loadCommand: "load", patchCommand: "apply", changedEvent: "changed", appearance });
  assert.deepEqual(await backend.load(), { values: { app_theme: "auto", "appearance.theme": "system" }, revision: "r1" });
  await backend.patch({ "appearance.theme": "light" }, "r1");
  await backend.patch({ other: 1 });
  assert.deepEqual(calls.slice(1), [
    ["apply", { patch: { app_theme: "paper" }, expectedRevision: "r1" }],
    ["apply", { patch: { other: 1 }, expectedRevision: null }],
  ]);
  assert.equal(events.length, 2);
  assert.equal(events[0].type, "changed");
  assert.deepEqual(events[0].detail, { app_theme: "auto" });
  delete globalThis.window;
});

test("an unknown appearance choice is refused before the command", async () => {
  const { calls, invoke } = recorder(() => ({}));
  const backend = createCommandSettingsBackend({ invoke, loadCommand: "load", patchCommand: "apply", appearance });
  await assert.rejects(backend.patch({ "appearance.theme": "sepia" }), /bad appearance/);
  assert.equal(calls.length, 0);
});

test("a revision conflict rejection becomes RevisionConflict", async () => {
  const invoke = async () => {
    throw "revision_conflict: stale";
  };
  const backend = createCommandSettingsBackend({ invoke, loadCommand: "load", patchCommand: "apply" });
  await assert.rejects(backend.patch({ a: 1 }, "r0"), RevisionConflict);
});

test("provider key port builds the command arguments", async () => {
  const { calls, invoke } = recorder(() => ({}));
  const port = createProviderKeysPort({ invoke, statusCommand: "status", validateCommand: "validate", updateCommand: "set" });
  await port.status();
  await port.validate("groq", "k");
  await port.save("groq", "k");
  await port.clear("groq");
  assert.deepEqual(calls, [
    ["status", undefined],
    ["validate", { provider: "groq", key: "k" }],
    ["set", { update: { groq_key: "k" } }],
    ["set", { update: { clear_groq: true } }],
  ]);
});

test("vocabulary port builds the command arguments", async () => {
  const { calls, invoke } = recorder(() => []);
  const port = createVocabularyPort(invoke, {
    list: "l", listSuggestions: "ls", add: "a", importTerms: "i", remove: "r", acceptSuggestion: "as", dismissSuggestion: "ds",
  });
  await port.list();
  await port.listSuggestions();
  await port.add("t", ["s"]);
  await port.importTerms(["t"]);
  await port.remove(3);
  await port.acceptSuggestion("t");
  await port.dismissSuggestion("t");
  assert.deepEqual(calls, [
    ["l", undefined],
    ["ls", undefined],
    ["a", { term: "t", soundsLike: ["s"] }],
    ["i", { terms: ["t"] }],
    ["r", { id: 3 }],
    ["as", { term: "t" }],
    ["ds", { term: "t" }],
  ]);
});
