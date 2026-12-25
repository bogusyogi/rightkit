import { test } from "node:test";
import assert from "node:assert/strict";
import { movedId } from "../dist/order-rows-logic.js";
import { formatFileSize } from "../dist/primitives.js";
import { claudeWindows } from "../dist/account-logins-logic.js";
import { aliasProblem, hotkeyTakenBy, parseLauncherConfig } from "../dist/launcher-lists-logic.js";
import { asSettingList, listInShapeOf } from "../dist/rows-logic.js";

test("a move swaps neighbours and refuses to leave the list", () => {
  assert.deepEqual(movedId(["a", "b", "c"], "b", -1), ["b", "a", "c"]);
  assert.equal(movedId(["a", "b"], "a", -1), null);
  assert.equal(movedId(["a", "b"], "b", 1), null);
});

test("the session and overall weekly windows are picked, else the first two", () => {
  const w = (label, seconds) => ({ label, seconds, usedFraction: 0, resetsAt: 0 });
  const rows = claudeWindows([w("one model", 604800), w("five", 18000), w("all", 604800)], "all");
  assert.deepEqual(rows.map((r) => [r.title, r.window.label]), [["Session", "five"], ["Weekly", "all"]]);
  assert.deepEqual(claudeWindows([w("x", 1), w("y", 2), w("z", 3)], "all").map((r) => r.title), ["x", "y"]);
});

test("a published list keeps its shape", () => {
  assert.deepEqual(asSettingList('["a","b"]'), ["a", "b"]);
  assert.deepEqual(asSettingList("not json"), []);
  assert.equal(listInShapeOf("[]", ["a"]), '["a"]');
  assert.deepEqual(listInShapeOf([], ["a"]), ["a"]);
});

test("launcher lists parse with defaults and report clashes", () => {
  assert.equal(parseLauncherConfig("{").notesEnabled, true);
  assert.deepEqual(parseLauncherConfig('{"pinnedApps":["a"]}').pinnedApps, ["a"]);
  const labels = { aliasNeedsNameAndAlias: "need", aliasFormat: "format", aliasTaken: "taken" };
  assert.equal(aliasProblem(labels, [{ shortcut: "s", alias: "a b" }], 0), "format");
  assert.equal(aliasProblem(labels, [{ shortcut: "s", alias: "x" }, { shortcut: "t", alias: "X" }], 1), "taken");
  assert.equal(hotkeyTakenBy([{ shortcut: "s", hotkey: "cmd+1" }], "t", "cmd+1"), "s");
});

test("a file size is 1024-based and a small file is never 0 KB", () => {
  assert.deepEqual([formatFileSize(0), formatFileSize(1536)], ["1 KB", "2 KB"]);
  assert.equal(formatFileSize(1024 * 1024), "1.0 MB");
  assert.equal(formatFileSize(1.5 * 1024 ** 3), "1.50 GB");
});
