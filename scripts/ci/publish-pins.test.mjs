// G02's closure pins, both sides: a pin that waits on an unpublished sibling does not stop a build and does stop that unit's
// publish; a pin a published version could satisfy stops both (23 December 2026: 24 waiting pins stopped every local build).
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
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

// The real check, as a publish runs it, on a copy of this repository and against the real npm. Each case changes one reviewed
// version in the copy. The check only reads; nothing is packed or uploaded.
const repository = path.resolve(import.meta.dirname, "../..");
const checked = "@rightkit/onboarding", dep = "@rightkit/legal-ui"; // the unit declares a range for this one
test("the publish check on a copy of the repository: a right pin passes; a wrong one, or no answer from npm, refuses", (t) => {
  const copy = fs.mkdtempSync(path.join(os.tmpdir(), "publish-pins-"));
  t.after(() => fs.rmSync(copy, { recursive: true, force: true }));
  for (const file of execFileSync("git", ["ls-files", "scripts", "packages", "ci", "package.json", "pnpm-workspace.yaml"], { cwd: repository, encoding: "utf8", maxBuffer: 1 << 26 }).split("\n").filter(Boolean)) {
    if (!/^(scripts|packages\/release|ci)\/|package\.json$|\.yaml$/.test(file)) continue;
    fs.mkdirSync(path.dirname(path.join(copy, file)), { recursive: true });
    fs.copyFileSync(path.join(repository, file), path.join(copy, file));
  }
  for (const modules of ["node_modules", "packages/release/node_modules"]) fs.symlinkSync(path.join(repository, modules), path.join(copy, modules), "junction");
  const recipes = path.join(copy, "ci/consumer-recipes.json"), reviewed = JSON.parse(fs.readFileSync(recipes, "utf8"));
  const right = "0.4.1"; // on npm, inside the range
  const check = (pin, env = {}) => {
    reviewed.npm[checked].closure.install = { [dep]: pin }; // its other pins may wait on a sibling still to be published
    fs.writeFileSync(recipes, JSON.stringify(reviewed));
    const { status, stderr } = spawnSync(process.execPath, ["scripts/ci/publish-pins.mjs", checked], { cwd: copy, encoding: "utf8", env: { ...process.env, ...env } });
    return { status, stderr };
  };
  assert.deepEqual(check(right), { status: 0, stderr: "" });
  const never = right.replace(/\d+$/, "9999"); // inside the declared range, never published
  const absent = check(never);
  assert.equal(absent.status, 1);
  assert.match(absent.stderr, new RegExp(`pins ${dep} ${never.replaceAll(".", "\\.")}, which npm does not hold`));
  const old = check("0.1.0"); // published, but outside the declared range
  assert.equal(old.status, 1);
  assert.match(old.stderr, new RegExp(`pins ${dep} 0\\.1\\.0, outside the `));
  assert.doesNotMatch(old.stderr, /npm does not hold/);
  // The same right pin, with npm out of reach.
  const silent = check(right, { NODE_USE_ENV_PROXY: "1", HTTPS_PROXY: "http://127.0.0.1:9", https_proxy: "http://127.0.0.1:9", NO_PROXY: "", no_proxy: "" });
  assert.notEqual(silent.status, 0);
  assert.match(silent.stderr, /fetch failed|ECONNREFUSED/);
});
