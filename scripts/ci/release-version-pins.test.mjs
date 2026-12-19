import assert from "node:assert/strict";
import test from "node:test";
import { satisfiesNpm } from "./release-version-pins.mjs";

test("a full version is read against ^, ~, comparators and ||", () => {
  assert.equal(satisfiesNpm("0.6.120", "^0.4.1 || ^0.5.0 || ^0.6.0"), true);
  assert.equal(satisfiesNpm("0.7.0", "^0.4.1 || ^0.5.0 || ^0.6.0"), false);
  assert.equal(satisfiesNpm("0.6.120", "workspace:*"), true);
  assert.equal(satisfiesNpm("0.6.120", "not a range"), false);
});

test("a pre-release is satisfied only by an alternative that names it exactly", () => {
  const rc = "0.6.120-rc.1";
  assert.equal(satisfiesNpm(rc, "^0.6.0"), false, "a caret range does not reach a pre-release, as in npm");
  assert.equal(satisfiesNpm(rc, "*"), false);
  assert.equal(satisfiesNpm(rc, ">=0.6.0"), false);
  assert.equal(satisfiesNpm(rc, "^0.4.1 || ^0.5.0 || ^0.6.0 || 0.6.120-rc.1"), true);
  assert.equal(satisfiesNpm(rc, "=0.6.120-rc.1"), true);
  assert.equal(satisfiesNpm(rc, "0.6.120-rc.2"), false);
  assert.equal(satisfiesNpm(rc, "0.6.120"), false);
  assert.equal(satisfiesNpm("0.6.120", "0.6.120-rc.1"), false, "the full release is not the pre-release");
});
