// G02's closure pins, both sides: a pin that waits on an unpublished sibling does not stop a build and does stop that unit's
// publish; a pin a published version could satisfy stops both (23 December 2026: 24 waiting pins stopped every local build).
import assert from "node:assert/strict";
import test from "node:test";
import { npmSurface, publishPinProblems } from "../preflight.mjs";
import { refusedPins } from "./publish-pins.mjs";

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
  assert.match(refused[0].fix, /^pin @rightkit\/sibling 0\.1\.5, the version in this tree/);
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

// The registry's own answer decides, never this tree's record of it.
const pinned = (pin) => ({ npm: { [unit]: { closure: { install: { "@rightkit/sibling": pin, react: "19.3.1" } } } } });
const npm = (...versions) => async (url) => {
  assert.equal(url, "https://registry.npmjs.org/@rightkit%2fsibling"); // third-party pins are not asked here
  return versions.length ? new Response(JSON.stringify({ name: "@rightkit/sibling", versions: Object.fromEntries(versions.map((v) => [v, {}])) })) : new Response("", { status: 404 });
};
const asked = async (pin, fetchImpl) => (await refusedPins([unit], { root: null, inventory: pinned(pin), packages: tree("0.1.5"), pending: new Set([unit, "@rightkit/sibling"]), fetchImpl })).map((p) => p.problem);
const absent = (pin) => `${unit}: reviewed closure pins @rightkit/sibling ${pin}, which npm does not hold`;

test("a pin on the tree's version of an unpublished sibling: the build is allowed, the publish is refused until npm holds it", async () => {
  const packages = tree("0.1.5"), pending = new Set([unit, "@rightkit/sibling"]);
  assert.deepEqual(pins(npmSurface({ root: null, inventory: pinned("0.1.5"), packages, pending })), []);
  assert.deepEqual(await asked("0.1.5", npm("0.1.4")), [absent("0.1.5")]);
  assert.deepEqual(await asked("0.1.5", npm()), [absent("0.1.5")]);
  assert.deepEqual(await asked("0.1.5", npm("0.1.4", "0.1.5")), []);
});

test("a wrong version is refused: inside the range but never published, or published but outside the range", async () => {
  assert.deepEqual(await asked("0.1.9", npm("0.1.4", "0.1.5")), [absent("0.1.9")]);
  assert.deepEqual(await asked("0.1.4", npm("0.1.4", "0.1.5")), wanted);
});

test("an npm answer that cannot be read refuses the publish", async () => {
  await assert.rejects(asked("0.1.5", async () => new Response("", { status: 503 })), /npm registry returned 503/);
  await assert.rejects(asked("0.1.5", async () => new Response(JSON.stringify({ name: "@rightkit/other", versions: { "0.1.5": {} } }))), /malformed or foreign packument/);
  await assert.rejects(asked("0.1.5", async () => { throw new Error("offline"); }), /offline/);
});
