import { test } from "node:test";
import assert from "node:assert/strict";
import { growComposerTextarea } from "@rightkit/agent-ui-core/lib/composer/editorProjection";

// A browser's textarea: 24 px lines, 8 px padding above and below, never scrolls less than its box.
function area(rows) {
  const style = { paddingTop: "8px", paddingBottom: "8px", lineHeight: "24px" };
  return {
    value: "typed",
    rows,
    lines: 1,
    style: {},
    ownerDocument: { defaultView: { getComputedStyle: () => style } },
    get scrollHeight() {
      return Math.max(this.rows, this.lines) * 24 + 16;
    },
  };
}

test("the composer is as tall as its text, also after text is deleted", () => {
  const input = area(1);
  assert.equal(growComposerTextarea(input, "typed"), 1);
  assert.equal(growComposerTextarea(input, "typed"), 1);
  input.lines = 7;
  assert.equal(growComposerTextarea(input, "typed"), 7);
  input.lines = 2;
  assert.equal(growComposerTextarea(input, "typed"), 2);
});
