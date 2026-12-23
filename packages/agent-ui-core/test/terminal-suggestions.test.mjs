import { test } from "node:test";
import assert from "node:assert/strict";
import { createHistoryProvider, suggest } from "@rightkit/agent-ui-core/lib/terminal/suggest/suggestionEngine";
import { renderGhostText } from "@rightkit/agent-ui-core/lib/terminal/suggest/ghostText";

const bare = { hasGit: false, packageManager: null, languages: [], frameworks: [] };

test("empty input gives no suggestions", () => {
  assert.deepEqual(suggest("  ", bare, createHistoryProvider(["docker ps"])), []);
});

test("an unknown command gives no suggestions", () => {
  assert.deepEqual(suggest("not-a-command", bare, createHistoryProvider()), []);
});

test("a partial first word finds that tool's commands", () => {
  const result = suggest("kub", bare, createHistoryProvider());
  assert.ok(result.length > 0);
  assert.ok(result.every((item) => item.text.startsWith("kubectl")));
});

test("a history match ranks above the catalog", () => {
  const result = suggest("docker p", bare, createHistoryProvider(["docker pull registry.invalid/app"]));
  assert.equal(result[0].text, "docker pull registry.invalid/app");
  assert.equal(result[0].source, "history");
  assert.ok(result[0].score > 300);
});

test("a command in both history and catalog is suggested once", () => {
  const result = suggest("docker ps", bare, createHistoryProvider(["docker ps"]));
  assert.equal(result.filter((item) => item.text === "docker ps").length, 1);
});

test("suggestions are limited to fifteen", () => {
  const history = createHistoryProvider(Array.from({ length: 20 }, (_, index) => `zz-command ${index}`));
  assert.equal(suggest("zz-command", bare, history).length, 15);
});

test("a catalog suggestion carries its description and category badge", () => {
  const [first] = suggest("pnpm install", { ...bare, packageManager: "pnpm" }, createHistoryProvider());
  assert.equal(first.text, "pnpm install");
  assert.equal(first.description, "Install dependencies");
  assert.equal(first.badge, "pnpm");
});

test("history is matched by trimmed prefix, newest first, with use counts", () => {
  const history = createHistoryProvider();
  for (const command of ["git status", "git log", "git status", "git diff"]) history.addCommand(command);
  assert.deepEqual(history.match("  git  ").map((item) => item.command), ["git diff", "git status", "git log"]);
  assert.deepEqual(history.match("git status"), [{ command: "git status", frequency: 2, recencyIndex: 1 }]);
});

test("a tool the project does not use gets no relevance boost", () => {
  assert.equal(suggest("docker p", bare, createHistoryProvider())[0].score, 200);
  assert.equal(suggest("docker p", { ...bare, frameworks: ["docker"] }, createHistoryProvider())[0].score, 350);
});

test("history holds 500 commands and drops the oldest", () => {
  const history = createHistoryProvider();
  history.addCommand("target-for-eviction");
  for (let index = 1; index < 500; index += 1) history.addCommand(`fill-${index}`);
  assert.equal(history.match("target-for-eviction").length, 1);
  history.addCommand("overflow");
  assert.deepEqual(history.match("target-for-eviction"), []);
});

test("no ghost text is drawn for a detached, unopened or empty terminal", () => {
  const entry = (attached, opened) => ({ container: {}, ghostText: null, ghostOverlay: null, attached, opened });
  for (const [target, text] of [[entry(false, true), " x"], [entry(true, false), " x"], [entry(true, true), ""]]) {
    renderGhostText(target, text);
    assert.equal(target.ghostText, null);
  }
});
