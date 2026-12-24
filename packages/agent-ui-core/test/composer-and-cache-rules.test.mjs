import { test } from "node:test";
import assert from "node:assert/strict";
import { keptDraft } from "../dist/lib/composer/editorProjection.js";
import { cacheShareTier } from "../dist/lib/usage/usageProjection.js";

const state = (composer, promptHistoryIndex = null, promptHistoryDraft = "") =>
  ({ composer, promptHistoryIndex, promptHistoryDraft });

test("added text follows the unsent draft, including one held behind prompt history", () => {
  assert.equal(keptDraft(state("mine"), "template"), "mine\n\ntemplate");
  assert.equal(keptDraft(state(""), "template"), "template");
  assert.equal(keptDraft(state("earlier", 0, "mine"), "template"), "mine\n\nearlier\n\ntemplate");
  assert.equal(keptDraft(state("", 0, "mine"), "template"), "template");
});

test("a cache share is high from a half and medium from a fifth", () => {
  assert.deepEqual([0.5, 0.49, 0.2, 0.19].map(cacheShareTier), ["high", "medium", "medium", "low"]);
});
