// G02's closure pins, both sides: a pin that waits on an unpublished sibling does not stop a build and does stop that unit's
// publish; a pin a published version could satisfy stops both (23 December 2026: 24 waiting pins stopped every local build).
import assert from "node:assert/strict";
import test from "node:test";
import { npmSurface, publishPinProblems } from "../preflight.mjs";
import { refusedPins } from "./publish-pins.mjs";
import { pinManifest, stalePins } from "./recipe-pins.mjs";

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

test("recipe-pins finds the pins behind the tree, direct and indirect, and leaves unrelated, current and reviewed-bytes pins", () => {
  const pkg = (name, version, dependencies = {}) => [name, { manifest: { name, version, dependencies } }];
  const packages = new Map([pkg(unit, "1.1.0", { "@rightkit/sibling": "workspace:^" }), pkg("@rightkit/sibling", "0.1.5", { "@rightkit/deep": "workspace:^" }),
    pkg("@rightkit/deep", "0.2.0"), pkg("@rightkit/unrelated", "3.0.0"), pkg("@rightkit/qa", "1.0.0", { "@rightkit/deep": "workspace:*" })]);
  const install = { "@rightkit/sibling": "0.1.4", "@rightkit/deep": "0.1.0", "@rightkit/unrelated": "2.0.0", react: "19.3.1" };
  const inventory = { npm: { [unit]: { closure: { install } }, "@rightkit/qa": { closure: { install } } } };
  assert.deepEqual(stalePins({ inventory, packages, pending: [unit, "@rightkit/qa"] }), [
    { unit, dep: "@rightkit/sibling", from: "0.1.4", to: "0.1.5" }, { unit, dep: "@rightkit/deep", from: "0.1.0", to: "0.2.0" }]);
  assert.deepEqual(stalePins({ inventory, packages, pending: [] }), []);
  // A sibling that comes with the unit and is not named: the consumer would refuse its lock.
  const short = { npm: { [unit]: { closure: { install: { "@rightkit/sibling": "0.1.5" } } } } };
  assert.deepEqual(stalePins({ inventory: short, packages, pending: [unit] }), [{ unit, dep: "@rightkit/deep", from: undefined, to: "0.2.0" }]);
});

test("a recipe's package.json follows the reviewed closure, and different package sets are left to a person", () => {
  const text = '{\n  "dependencies": {\n    "@rightkit/sibling": "0.1.3",\n    "react": "19.3.1"\n  }\n}\n';
  assert.equal(pinManifest(text, { "@rightkit/sibling": "0.1.5", react: "19.3.1" }, ["@rightkit/sibling"], unit), text.replace("0.1.3", "0.1.5"));
  const added = JSON.parse(pinManifest(text, { "@rightkit/sibling": "0.1.5", react: "19.3.1", "@rightkit/deep": "0.2.0" }, ["@rightkit/sibling", "@rightkit/deep"], unit));
  assert.deepEqual(added.dependencies, { "@rightkit/sibling": "0.1.5", react: "19.3.1", "@rightkit/deep": "0.2.0" });
  assert.throws(() => pinManifest(text, { "@rightkit/sibling": "0.1.5" }, ["@rightkit/sibling"], unit), /name different packages/);
});
