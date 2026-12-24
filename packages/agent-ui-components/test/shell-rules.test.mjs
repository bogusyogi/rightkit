import { test } from "node:test";
import assert from "node:assert/strict";
import { groupMatchCount, searchHitRow } from "../dist/components/panels/useSearchPanel.js";
import { sessionRowTags } from "../dist/components/sessionRowState.js";
import { modelOptionState } from "../dist/hooks/composer/useComposerSelection.js";

test("a file shows its content matches, or that only its path matched", () => {
  assert.equal(groupMatchCount({ hits: [{ kind: "file" }, { kind: "content" }], hasPathMatch: true }), 1);
  assert.equal(groupMatchCount({ hits: [{ kind: "file" }], hasPathMatch: true }), null);
  assert.equal(groupMatchCount({ hits: [], hasPathMatch: false }), 0);
});

test("a path match shows the path without a line", () => {
  const hit = { path: "a/b.ts", line: 7, snippet: "const b" };
  assert.deepEqual(searchHitRow({ ...hit, kind: "content" }), { line: 7, text: "const b" });
  assert.deepEqual(searchHitRow({ ...hit, kind: "file" }), { line: null, text: "a/b.ts" });
});

test("session row tags leave out what a session does not have", () => {
  assert.deepEqual(sessionRowTags("codex", "gpt-5", "feat"), ["codex", "gpt-5", "feat"]);
  assert.deepEqual(sessionRowTags(undefined, "gpt-5"), ["gpt-5"]);
});

test("a model option is in use only under the native conductor, and blocked when it says why", () => {
  assert.deepEqual(modelOptionState({ id: "m" }, "native", "m"), { selected: true, blocked: false });
  assert.deepEqual(modelOptionState({ id: "m" }, "claude", "m"), { selected: false, blocked: false });
  assert.deepEqual(modelOptionState({ id: "m", unavailableReason: "No key" }, "native", "x"), { selected: false, blocked: true });
});
