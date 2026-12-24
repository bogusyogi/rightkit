import { test } from "node:test";
import assert from "node:assert/strict";
import { ignoreHeldEnter } from "../dist/held-key.js";

const refused = (key, repeat) => {
  let prevented = false;
  ignoreHeldEnter({ key, repeat, preventDefault: () => (prevented = true) });
  return prevented;
};

test("only a repeated Enter is refused", () => {
  assert.equal(refused("Enter", true), true);
  assert.equal(refused("Enter", false), false);
  assert.equal(refused(" ", true), false);
  assert.equal(refused("Tab", true), false);
});
