import test from "node:test";
import assert from "node:assert/strict";
import { initialOf } from "../src/lib/avatar.ts";

test("the account avatar shows an upper-cased initial, and ? for an empty name", () => {
  assert.equal(initialOf("adrian"), "A");
  assert.equal(initialOf("  bob "), "B");
  assert.equal(initialOf(""), "?");
});
