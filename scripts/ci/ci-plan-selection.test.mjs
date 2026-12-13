import test from "node:test";
import assert from "node:assert/strict";
import { selectRust, selectNpm } from "./select.mjs";
import { selectionArgs } from "./shards.mjs";

const bridge = "rightkit-chat-bridge";
const members = [bridge, "dependent", "other", "unrelated"].map((name) => ({ name, dir: `crates/${name}` }));
const packages = ["ci", "consumer", "other", "unrelated"].map((name) => ({
  name: `@rightkit/${name}`, dir: `packages/${name}`, deps: name === "consumer" ? ["@rightkit/ci"] : [],
}));
const dependents = (names) => new Set(names.includes(bridge) ? ["dependent"] : []);
const rust = (changedPaths) => selectRust({ changedPaths, members, dependents });
const npm = (changedPaths) => selectNpm({ changedPaths, packages });

for (const file of ["ci-plan", "select", "gate-evidence", "ci-plan-command-coverage.test", "ci-plan-selection.test"]) {
  test(`planner change ${file} has bounded coverage in both registries`, () => {
    const paths = [`scripts/ci/${file}.mjs`];
    assert.deepEqual(rust(paths), { all: false, test: [bridge], check: ["dependent"] });
    assert.deepEqual(npm(paths), { all: false, test: ["packages/ci"] });
  });
}

test("planning changes add coverage without dropping units or overriding global refusals", () => {
  const paths = ["scripts/ci/ci-plan.mjs", "scripts/ci/select.mjs", "crates/other/src/lib.rs", "packages/other/index.js"];
  assert.deepEqual(rust(paths), { all: false, test: ["other", bridge], check: ["dependent"] });
  assert.deepEqual(npm(paths), { all: false, test: ["packages/ci", "packages/other"] });
  assert.deepEqual(npm([...paths, "packages/ci/manifest.mjs"]).test, ["packages/ci", "packages/consumer", "packages/other"]);
  for (const global of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "scripts/ci/shards.mjs"]) {
    for (const select of [rust, npm]) assert.throws(() => select([...paths, global]), /global input/);
  }
  assert.throws(() => selectRust({ changedPaths: paths, members: [] }), /requires rightkit-chat-bridge/);
  assert.throws(() => selectNpm({ changedPaths: paths, packages: [] }), /requires @rightkit\/ci/);
});

test("the #2332 planner fix and a simultaneous contract pin still cover the release package", () => {
  const changedPaths = ["scripts/ci/ci-plan.mjs", "scripts/ci/ci-plan-command-coverage.test.mjs", "packages/release/contract-nn.json"];
  assert.deepEqual(rust(changedPaths), { all: false, test: [bridge], check: ["dependent"] });
  const release = { name: "@rightkit/release", dir: "packages/release", deps: [] };
  assert.deepEqual(selectNpm({ changedPaths, packages: [...packages, release] }), { all: false, test: ["packages/ci", "packages/release"] });
});

test("a push without a baseline and gate dispatch both select the parent diff", () => {
  const parent = "a".repeat(40);
  assert.deepEqual(selectionArgs({ event: "push", parent }).args, ["--base", parent]);
  assert.deepEqual(selectionArgs({ event: "workflow_dispatch", request: { kind: "gate" }, parent }).args, ["--base", parent]);
});
