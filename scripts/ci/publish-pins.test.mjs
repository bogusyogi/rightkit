// G02's closure pins, both sides: a pin that waits on an unpublished sibling does not stop a build and does stop that unit's
// publish; a pin a published version could satisfy stops both (23 December 2026: 24 waiting pins stopped every local build).
import assert from "node:assert/strict";
import test from "node:test";
import { npmSurface, publishPinProblems } from "../preflight.mjs";

const unit = "@rightkit/uses", file = "packages/uses/package.json";
const tree = (siblingVersion) => new Map([
  [unit, { file, manifest: { name: unit, version: "1.1.0", dependencies: { "@rightkit/sibling": "workspace:^" } } }],
  ["@rightkit/sibling", { manifest: { name: "@rightkit/sibling", version: siblingVersion } }],
]);
const inventory = { npm: { [unit]: { closure: { install: { "@rightkit/sibling": "0.1.4" } } } } };
const pins = (problems) => problems.filter((p) => p.problem.includes(": reviewed closure pins ")).map((p) => p.problem);
const wanted = [`${unit}: reviewed closure pins @rightkit/sibling 0.1.4, outside the ^0.1.5 that ${file} declares`];

test("a pin waiting on an unpublished sibling: the build is allowed, the unit's publish is refused", () => {
  const packages = tree("0.1.5"), pending = new Set([unit, "@rightkit/sibling"]);
  assert.deepEqual(pins(npmSurface({ root: null, inventory, packages, pending })), []);
  const refused = publishPinProblems({ root: null, unit, inventory, packages, pending });
  assert.deepEqual(pins(refused), wanted);
  assert.match(refused[0].fix, /^publish @rightkit\/sibling 0\.1\.5 first/);
});

test("a pin a published version could satisfy: build and publish are both refused", () => {
  const packages = tree("0.1.5"), pending = new Set([unit]);
  assert.deepEqual(pins(npmSurface({ root: null, inventory, packages, pending })), wanted);
  assert.deepEqual(pins(publishPinProblems({ root: null, unit, inventory, packages, pending })), wanted);
});

test("the sibling's publish is not refused for the unit that waits on it", () => {
  const packages = tree("0.1.5"), pending = new Set([unit, "@rightkit/sibling"]);
  assert.deepEqual(publishPinProblems({ root: null, unit: "@rightkit/sibling", inventory, packages, pending }), []);
});
