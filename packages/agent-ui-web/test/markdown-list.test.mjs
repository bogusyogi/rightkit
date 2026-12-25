import { test } from "node:test";
import assert from "node:assert/strict";
import { listItems, parseBlocks } from "@rightkit/agent-ui-web/markdownParser";

test("a list block gives back its items and no blank line", () => {
  const [bulleted] = parseBlocks("- one\n- \n- two");
  assert.deepEqual(listItems(bulleted.content), ["one", "two"]);
  const [numbered] = parseBlocks("1. first\n2. second");
  assert.deepEqual(listItems(numbered.content), ["first", "second"]);
});
