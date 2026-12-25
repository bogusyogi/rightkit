import test from "node:test";
import assert from "node:assert/strict";
import { followedChoice } from "../dist/index.js";

test("follows the stored language, and the system once a read ends without one", () => {
  assert.equal(followedChoice("de", false), "de");
  assert.equal(followedChoice("de", true), "de");
  assert.equal(followedChoice(undefined, false), undefined);
  assert.equal(followedChoice(undefined, true), "system");
  assert.equal(followedChoice(null, true), "system");
});
